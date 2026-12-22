//! Renaming and deleting a protected record that someone else may hold, with
//! a bound on the wait for that holder.
//!
//! Both calls break another handle's oplock and wait until its holder
//! acknowledges. Every user may list some of the folders records live in, and
//! a handle that asks for attributes alone can take such an oplock past any
//! share mode, so a holder that never answers would keep the caller waiting
//! for as long as it likes. Each call therefore runs on a thread of its own
//! and is cancelled after [`Bounds::holder`], as Setup's WithinPublicationWait
//! cancels its own (WindowsNativeEpochFiles.cs, #1036). `open_relative`
//! bounds the opens.
//!
//! What a cancelled rename did is read from the file's own final path, never
//! assumed. A call that does not end within [`Bounds::cancel`] either is left
//! on its thread, which keeps the handle, and its outcome is unknown: the
//! caller gets an error and must not delete anything that relies on it. Such
//! a thread may still finish the one change it was given, on the one file its
//! handle names, until the process ends:
//!
//! - A late rename gives a complete, flushed file the name it was meant for,
//!   and only while that name is free. Whatever the file stands for is still
//!   there too, since nothing was deleted, and a reader accepts both.
//! - A late delete removes the file that was compared before it, not a later
//!   file of that name.
use crate::windows_protected_path::{self as paths, denied, final_path};
use std::{
    fs::File,
    io,
    os::windows::io::AsRawHandle,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_OPERATION_ABORTED, ERROR_OPLOCK_BREAK_IN_PROGRESS},
    Storage::FileSystem::{
        FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
        FILE_DISPOSITION_INFO_EX, FileDispositionInfoEx, SetFileInformationByHandle,
    },
    System::IO::CancelSynchronousIo,
};

struct Bounds {
    /// How long a call may wait for a holder.
    holder: Duration,
    /// How long a cancelled call may take to end.
    cancel: Duration,
}
/// Setup's PublicationOplockWait and CancellationBound.
const BOUNDS: Bounds = Bounds {
    holder: Duration::from_secs(1),
    cancel: Duration::from_secs(5),
};
/// A cancellation that arrives before the call waits finds nothing to cancel,
/// so it is repeated.
const CANCEL_RETRY: Duration = Duration::from_millis(10);

/// Gives `file`, a file of `directory`, the new name `target` in it. The file
/// has that name when this returns `Ok`. A name that is taken refuses.
pub(crate) fn rename_new(directory: &File, file: &File, target: &str) -> io::Result<()> {
    let before = final_path(file)?;
    let mut published = final_path(directory)?;
    published.push(u16::from(b'\\'));
    published.extend(target.encode_utf16());
    let name = target.to_owned();
    let ended = within(&BOUNDS, file, move |file| {
        paths::rename_same_directory(file, &name, false)
    })?;
    let cancelled = match ended {
        Ended::Returned(result) => {
            result?;
            false
        }
        Ended::Cancelled => true,
    };
    let now = final_path(file)?;
    if cancelled && now == before {
        return Err(held());
    }
    if now != published {
        return Err(denied("a renamed record is not where it was published"));
    }
    Ok(())
}

/// Deletes `file`, which was opened with DELETE access and is closed here.
/// With POSIX semantics its name goes at once, whatever handles others keep.
/// A cancelled delete is reported as held whether or not it took effect.
pub(crate) fn delete(file: File) -> io::Result<()> {
    match within(&BOUNDS, &file, mark_deleted)? {
        Ended::Returned(result) => result,
        Ended::Cancelled => Err(held()),
    }
}

/// Whether `error` says that a holder outlasted a bound of this module or of
/// `open_relative`. The next such file would cost the caller as much again.
pub(crate) fn outlasted(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_OPLOCK_BREAK_IN_PROGRESS as i32)
        || error.kind() == io::ErrorKind::TimedOut
}

fn held() -> io::Error {
    io::Error::from_raw_os_error(ERROR_OPLOCK_BREAK_IN_PROGRESS as i32)
}

#[allow(unsafe_code)]
fn mark_deleted(file: &File) -> io::Result<()> {
    let disposition = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    };
    // SAFETY: The file owns a live handle, and disposition is the structure
    // FileDispositionInfoEx takes.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfoEx,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// How a call within its bounds ended.
#[derive(Debug)]
enum Ended {
    Returned(io::Result<()>),
    Cancelled,
}

/// Runs `call`, one synchronous change through `file`, within `bounds`. An
/// error means that it never began, or that its outcome is unknown.
///
/// After an unknown outcome the caller may close `file` but not use it: the
/// thread left behind still has a synchronous call on it, and another one
/// would wait for that.
#[allow(unsafe_code)]
fn within(
    bounds: &Bounds,
    file: &File,
    call: impl FnOnce(&File) -> io::Result<()> + Send + 'static,
) -> io::Result<Ended> {
    let file = file.try_clone()?;
    let (send, returned) = mpsc::channel();
    let worker = thread::Builder::new()
        .name("OpenBlade record change".into())
        .spawn(move || {
            let result = call(&file);
            // The caller's handle is the last one once it has the result.
            drop(file);
            let _ = send.send(result);
        })?;
    let mut wait = bounds.holder;
    let mut cancelling = None::<Instant>;
    let result = loop {
        match returned.recv_timeout(wait) {
            Ok(result) => break result,
            Err(RecvTimeoutError::Disconnected) => match worker.join() {
                Err(panic) => std::panic::resume_unwind(panic),
                Ok(()) => return Err(unknown()),
            },
            Err(RecvTimeoutError::Timeout) => {}
        }
        if cancelling.get_or_insert_with(Instant::now).elapsed() >= bounds.cancel {
            return Err(unknown());
        }
        // SAFETY: The worker owns the live handle of its thread, and only
        // synchronous calls of that thread are cancelled.
        unsafe { CancelSynchronousIo(worker.as_raw_handle()) };
        wait = CANCEL_RETRY;
    };
    Ok(match result {
        Err(error) if error.raw_os_error() == Some(ERROR_OPERATION_ABORTED as i32) => {
            Ended::Cancelled
        }
        result => Ended::Returned(result),
    })
}

fn unknown() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "a record is held, and whether it was changed is unknown",
    )
}

#[cfg(test)]
#[path = "held_file_tests.rs"]
mod tests;
