//! `CreateProcessW` with an explicit inherited-handle list: the guardian
//! proxy's owner launch (`So6120GuardianProcess.Start`) and the Service's
//! proxy launch (`WindowsFanStopGuardianClient.cs` 84-94) share it, so
//! neither can inherit a handle it did not name.
#![allow(unsafe_code)]

use crate::fan_stop_process::launch;
use std::io;
use std::os::windows::io::{FromRawHandle, OwnedHandle, RawHandle};
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, GetLastError};
use windows_sys::Win32::System::Threading::{
    self, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, STARTUPINFOEXW,
    UpdateProcThreadAttribute,
};

/// How the child's standard handles and window are set up.
pub(crate) enum Console {
    /// Its own console, hidden (`SW_HIDE`); standard handles from it.
    #[cfg(feature = "service-fan-stop-guardian-host-v1")]
    Hidden,
    /// No console window; standard output to `output`, standard input and
    /// error to no handle at all. `output` must be in the inherited list.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    Output(RawHandle),
}

/// One child launch.
pub(crate) struct Child<'a> {
    pub image: &'a Path,
    /// The arguments after the image, quoted as managed quotes them.
    pub arguments: &'a [String],
    /// Exactly the handles the child inherits; each must be inheritable.
    pub inherit: &'a [RawHandle],
    pub console: Console,
    /// Creation flags beyond `EXTENDED_STARTUPINFO_PRESENT`.
    pub flags: u32,
    /// The working directory, or this process's own.
    pub directory: Option<&'a Path>,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    text.encode_wide().chain([0]).collect()
}

fn check(success: i32) -> io::Result<()> {
    if success == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

impl Child<'_> {
    /// Starts the child. The process handle and id, or the error before
    /// the process existed: `CreateProcessW` is the last fallible call.
    pub(crate) fn spawn(&self) -> io::Result<(OwnedHandle, u32)> {
        let image = self
            .image
            .to_str()
            .ok_or_else(|| invalid("The guardian executable must have a fully qualified path."))?;
        let mut line: Vec<String> = vec![image.into()];
        line.extend(self.arguments.iter().cloned());
        let line = launch::command_line(&line)
            .ok_or_else(|| invalid("A guardian argument cannot contain a null character."))?;
        let mut line: Vec<u16> = line.encode_utf16().chain([0]).collect();
        let image = wide(self.image.as_os_str());
        let directory = self.directory.map(|path| wide(path.as_os_str()));
        let mut size = 0usize;
        // SAFETY: the sizing call writes only size.
        let sized = unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
        // SAFETY: GetLastError reads this thread's error.
        if sized != 0 || unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER || size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0u64; size.div_ceil(8)];
        let list: LPPROC_THREAD_ATTRIBUTE_LIST = storage.as_mut_ptr().cast();
        // SAFETY: the list has the reported, aligned capacity, is deleted
        // once after initialization, and the handle array, the command line
        // and the directory outlive CreateProcessW.
        unsafe {
            check(InitializeProcThreadAttributeList(list, 1, 0, &mut size))?;
            let started = (|| {
                check(UpdateProcThreadAttribute(
                    list,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    self.inherit.as_ptr().cast(),
                    size_of_val(self.inherit),
                    null_mut(),
                    null(),
                ))?;
                let mut startup = STARTUPINFOEXW::default();
                startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
                match self.console {
                    #[cfg(feature = "service-fan-stop-guardian-host-v1")]
                    Console::Hidden => {
                        startup.StartupInfo.dwFlags = Threading::STARTF_USESHOWWINDOW;
                        startup.StartupInfo.wShowWindow = 0; // SW_HIDE
                    }
                    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
                    Console::Output(output) => {
                        startup.StartupInfo.dwFlags = Threading::STARTF_USESTDHANDLES;
                        startup.StartupInfo.hStdOutput = output;
                    }
                }
                startup.lpAttributeList = list;
                let mut process = PROCESS_INFORMATION::default();
                check(CreateProcessW(
                    image.as_ptr(),
                    line.as_mut_ptr(),
                    null(),
                    null(),
                    1,
                    EXTENDED_STARTUPINFO_PRESENT | self.flags,
                    null(),
                    directory.as_ref().map_or(null(), |path| path.as_ptr()),
                    (&raw const startup).cast(),
                    &mut process,
                ))?;
                // Both handles are this process's from here on; neither
                // conversion can fail.
                drop(OwnedHandle::from_raw_handle(process.hThread));
                Ok((
                    OwnedHandle::from_raw_handle(process.hProcess),
                    process.dwProcessId,
                ))
            })();
            DeleteProcThreadAttributeList(list);
            started
        }
    }
}
