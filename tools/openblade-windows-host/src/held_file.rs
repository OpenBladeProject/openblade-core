//! Renaming and deleting a protected record that someone else may hold, with
//! a bound on the wait for that holder.
//!
//! Each call breaks another handle's oplock and waits until its holder
//! acknowledges. Every user may list some of the folders records live in, and
//! a handle that asks for attributes alone can take such an oplock past any
//! share mode, so a holder that never answers would keep the caller waiting
//! for as long as it likes. Each call therefore runs on a thread of its own
//! and is cancelled after [`Bounds::holder`], as Setup's WithinPublicationWait
//! cancels its own (WindowsNativeEpochFiles.cs, #1036). `open_relative`
//! bounds the opens. A holder that answers just in time costs that much for
//! each file it holds, so the caller also names the end of all its changes,
//! and none starts or waits past it.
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
//! - A late [`rename_over`] replaces what has the name then. The caller opened
//!   its file sharing nothing, so until that happens the file keeps its old
//!   name, and nobody can publish through the same stage in between.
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
    Foundation::{
        ERROR_ACCESS_DENIED, ERROR_OPERATION_ABORTED, ERROR_OPLOCK_BREAK_IN_PROGRESS,
        ERROR_SHARING_VIOLATION,
    },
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
impl Bounds {
    /// The bounds of a call that waits for nobody past `until`.
    fn until(until: Instant) -> io::Result<Self> {
        Ok(Self {
            holder: BOUNDS.holder.min(left(until)?),
            ..BOUNDS
        })
    }
}
/// A cancellation that arrives before the call waits finds nothing to cancel,
/// so it is repeated.
const CANCEL_RETRY: Duration = Duration::from_millis(10);

/// Gives `file`, a file of `directory`, the new name `target` in it. The file
/// has that name when this returns `Ok`. A name that is taken refuses.
pub(crate) fn rename_new(
    directory: &File,
    file: &File,
    target: &str,
    until: Instant,
) -> io::Result<()> {
    rename(directory, file, target, false, until)
}

/// [`rename_new`] for a name that may be taken: the file that has it is
/// replaced, and is untouched by an error that `changed_nothing` names.
pub(crate) fn rename_over(
    directory: &File,
    file: &File,
    target: &str,
    until: Instant,
) -> io::Result<()> {
    rename(directory, file, target, true, until)
}

fn rename(
    directory: &File,
    file: &File,
    target: &str,
    replace: bool,
    until: Instant,
) -> io::Result<()> {
    let bounds = Bounds::until(until)?;
    let before = final_path(file)?;
    let published = paths::final_path_in(directory, target)?;
    let name = target.to_owned();
    let ended = within(&bounds, file, move |file| {
        paths::rename_same_directory(file, &name, replace)
    })?;
    let cancelled = match ended {
        // What Windows says of a target that anyone has open, however they
        // share it. The call ended, and the file is where it was.
        Ended::Returned(Err(error))
            if replace
                && error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32)
                && final_path(file)? == before =>
        {
            return Err(io::Error::new(error.kind(), NotReplaced(error)));
        }
        Ended::Returned(result) => {
            result?;
            false
        }
        Ended::Cancelled => true,
    };
    renamed(cancelled, &before, &final_path(file)?, &published)
}

/// What a rename to `published` did to the file that is at `now` and was at
/// `before`. A cancelled one may have taken effect, and only one that did
/// not is reported as held.
fn renamed(cancelled: bool, before: &[u16], now: &[u16], published: &[u16]) -> io::Result<()> {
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
pub(crate) fn delete(file: File, until: Instant) -> io::Result<()> {
    match within(&Bounds::until(until)?, &file, mark_deleted)? {
        Ended::Returned(result) => result,
        Ended::Cancelled => Err(held()),
    }
}

/// How long is left until `until`, or an error that `outlasted` names and
/// that says that nothing was begun (`changed_nothing`).
pub(crate) fn left(until: Instant) -> io::Result<Duration> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::Error::new(io::ErrorKind::TimedOut, TimeOver));
    }
    Ok(left)
}

/// What `step` returns once nobody holds a file that it opens, or its error
/// at `until`. `held` says whether a holder was the reason. A `step` that may
/// have published something does not belong here, whatever it returned.
pub(crate) fn while_held<T>(
    until: Instant,
    held: impl Fn(&io::Error) -> bool,
    mut step: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    loop {
        match step() {
            Err(error) if held(&error) && left(until).is_ok() => {
                thread::sleep(crate::sealed_files::HELD_RETRY);
            }
            ended => return ended,
        }
    }
}

/// The caller's time was over before a change began.
#[derive(Debug)]
struct TimeOver;
impl std::fmt::Display for TimeOver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the time for changing these records is over")
    }
}
impl std::error::Error for TimeOver {}

/// Windows refused to replace a file, which somebody may have open.
#[derive(Debug)]
struct NotReplaced(io::Error);
impl std::fmt::Display for NotReplaced {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the record cannot be replaced now: {}", self.0)
    }
}
impl std::error::Error for NotReplaced {}

/// Whether `error` says that a rename certainly gave no file its name:
/// somebody held a file, Windows refused to replace the one that has the
/// name, or the time was over before it began. Any other error leaves that
/// open.
pub(crate) fn changed_nothing(error: &io::Error) -> bool {
    is_held(error)
        || error
            .get_ref()
            .is_some_and(|cause| cause.is::<TimeOver>() || cause.is::<NotReplaced>())
}

/// Whether `error` says that a holder outlasted a bound of this module or of
/// `open_relative`, or that the caller's time is over. The next file would
/// cost the caller as much again.
pub(crate) fn outlasted(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_OPLOCK_BREAK_IN_PROGRESS as i32)
        || error.kind() == io::ErrorKind::TimedOut
}

/// Whether `error` says that somebody holds a file, by an oplock or by a
/// handle that shares nothing, and that the call therefore changed nothing.
/// A call whose outcome is unknown is not one of these.
pub(crate) fn is_held(error: &io::Error) -> bool {
    [ERROR_OPLOCK_BREAK_IN_PROGRESS, ERROR_SHARING_VIOLATION]
        .iter()
        .any(|held| error.raw_os_error() == Some(*held as i32))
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
        "a change of a record did not end in time, and whether it was made is unknown",
    )
}

#[cfg(test)]
#[path = "held_file_tests.rs"]
mod tests;
