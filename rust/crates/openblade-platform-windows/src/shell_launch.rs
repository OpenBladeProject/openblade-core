//! Opening an application or a website for the current user's Session Agent:
//! managed `WindowsSpecialKeyInputSender.Launch`, which is
//! `Process.Start(new ProcessStartInfo(target) { UseShellExecute = true })`.
//!
//! The target is one `ShellExecuteExW` file name, whole: no parameters are
//! split from it, no environment variable in it is expanded, no verb is asked
//! for (so never `runas`), and no command interpreter reads it. The program
//! starts with the calling process's token, so a caller that is the signed-in
//! user at normal integrity starts it as that user at that integrity.
#![allow(unsafe_code)]

use std::{marker::PhantomData, ptr::null};

use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_BAD_PATHNAME, ERROR_FILENAME_EXCED_RANGE, GetLastError, HANDLE, S_FALSE,
        S_OK,
    },
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
    UI::{
        Shell::{
            SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
            ShellExecuteExW,
        },
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

/// Managed `SpecialKeyBindingDefaults.MaximumTargetLength`, in UTF-16 units.
pub const MAXIMUM_TARGET: usize = 2048;

/// A single-threaded apartment of this thread, balanced on drop. Shell
/// extensions need one, so .NET starts a thread for it too.
struct Apartment(PhantomData<*const ()>);

impl Apartment {
    fn enter() -> Result<Self, u32> {
        // SAFETY: the reference is this thread's, balanced on drop.
        let status = unsafe { CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) };
        if status != S_OK && status != S_FALSE {
            return Err(status as u32);
        }
        Ok(Self(PhantomData))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: the one balancing call for the successful initialization.
        unsafe { CoUninitialize() };
    }
}

/// Ask the shell to open `target`: `Ok` once Windows accepted it, otherwise the
/// Win32 error. The calling thread must be one the caller owns, with no
/// apartment of its own: the shell can take as long as it likes.
pub fn open(target: &str) -> Result<(), u32> {
    let target = file_name(target)?;
    let _apartment = Apartment::enter()?;
    open_with(
        &target,
        |request| {
            // SAFETY: a complete request whose one string outlives the call.
            if unsafe { ShellExecuteExW(request) } != 0 {
                return Ok(());
            }
            // SAFETY: reads this thread's last error right after the call.
            Err(unsafe { GetLastError() })
        },
        |process| {
            // SAFETY: the shell gave this call the handle, and nothing else has it.
            unsafe { CloseHandle(process) };
        },
    )
}

/// The target as the shell reads it. One with a NUL would be cut short there,
/// so it is not the file the user named.
fn file_name(target: &str) -> Result<Vec<u16>, u32> {
    if target.trim().is_empty() || target.contains('\0') {
        return Err(ERROR_BAD_PATHNAME);
    }
    let mut wide: Vec<u16> = target.encode_utf16().collect();
    if wide.len() > MAXIMUM_TARGET {
        return Err(ERROR_FILENAME_EXCED_RANGE);
    }
    wide.push(0);
    Ok(wide)
}

/// .NET `StartWithShellExecuteEx`: the file alone, a window as the program
/// normally shows it, no error dialog, and no return before the shell is done
/// with the calling thread.
fn request(target: &[u16]) -> SHELLEXECUTEINFOW {
    SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: target.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..SHELLEXECUTEINFOW::default()
    }
}

/// The request, the call and the release of the process handle it may return.
/// A target the shell handed to a program that already runs, as a browser
/// takes an address, starts no process and returns none.
fn open_with(
    target: &[u16],
    call: impl FnOnce(&mut SHELLEXECUTEINFOW) -> Result<(), u32>,
    close: impl FnOnce(HANDLE),
) -> Result<(), u32> {
    let mut request = request(target);
    let result = call(&mut request);
    if !request.hProcess.is_null() {
        close(request.hProcess);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every call is scripted: no test reaches the shell or starts a program.

    #[test]
    fn the_whole_target_is_the_file_and_nothing_is_interpreted() {
        let target = r"C:\Tools\a b.exe /c %PATH% & calc";
        let wide = file_name(target).unwrap();
        let result = open_with(
            &wide,
            |request| {
                assert_eq!(request.cbSize as usize, size_of::<SHELLEXECUTEINFOW>());
                assert_eq!(request.fMask, 0x40 | 0x100 | 0x400);
                assert!(request.lpVerb.is_null(), "no verb, so never runas");
                assert!(request.lpParameters.is_null());
                assert!(request.lpDirectory.is_null());
                assert!(request.lpClass.is_null() && request.hwnd.is_null());
                assert_eq!(request.nShow, 1);
                // SAFETY: the NUL-terminated target, alive for this call.
                let file = unsafe { std::slice::from_raw_parts(request.lpFile, wide.len()) };
                assert_eq!(String::from_utf16(file).unwrap(), format!("{target}\0"));
                Ok(())
            },
            |_| panic!("no process, no handle"),
        );
        assert_eq!(result, Ok(()));
    }

    #[test]
    fn a_returned_process_handle_is_closed_once_and_a_failure_keeps_its_error() {
        let wide = file_name("notepad.exe").unwrap();
        for result in [Ok(()), Err(2)] {
            let handle = 0x1234 as HANDLE;
            let mut closed = Vec::new();
            assert_eq!(
                open_with(
                    &wide,
                    |request| {
                        request.hProcess = handle;
                        result
                    },
                    |process| closed.push(process),
                ),
                result
            );
            assert_eq!(closed, [handle]);
        }
    }

    #[test]
    fn a_target_the_shell_would_read_differently_is_refused() {
        for blank in ["", "   ", "\t"] {
            assert_eq!(file_name(blank), Err(ERROR_BAD_PATHNAME), "{blank:?}");
        }
        assert_eq!(
            file_name("notepad.exe\0.txt"),
            Err(ERROR_BAD_PATHNAME),
            "cut short at the NUL"
        );
        let longest = "a".repeat(MAXIMUM_TARGET);
        assert_eq!(file_name(&longest).unwrap().len(), MAXIMUM_TARGET + 1);
        assert_eq!(
            file_name(&format!("{longest}a")),
            Err(ERROR_FILENAME_EXCED_RANGE)
        );
        // The limit is of UTF-16 units, as managed counts them.
        assert_eq!(
            file_name(&"\u{1F600}".repeat(MAXIMUM_TARGET / 2 + 1)),
            Err(ERROR_FILENAME_EXCED_RANGE)
        );
    }
}
