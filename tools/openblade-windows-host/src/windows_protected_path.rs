//! Shared retained-path and descriptor checks for local Windows storage.
#![allow(unsafe_code)]

use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr, slice,
};
use windows_sys::{
    Wdk::Storage::FileSystem::{FILE_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT},
    Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_OPLOCK_BREAK_IN_PROGRESS, GENERIC_EXECUTE, GENERIC_READ,
            HLOCAL, LocalFree,
        },
        Security::{
            Authorization::{GetSecurityInfo, SE_FILE_OBJECT},
            DACL_SECURITY_INFORMATION, GetSecurityDescriptorLength, OWNER_SECURITY_INFORMATION,
            SE_DACL_PRESENT, SE_DACL_PROTECTED, SE_SELF_RELATIVE,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ADD_SUBDIRECTORY, FILE_ALL_ACCESS,
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
            FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FILE_TYPE_DISK, GetDriveTypeW, GetFileInformationByHandle, GetFileType,
            GetFinalPathNameByHandleW, READ_CONTROL, SYNCHRONIZE,
        },
        System::WindowsProgramming::DRIVE_FIXED,
    },
};

pub(crate) fn open_relative(
    parent: &File,
    name: &OsStr,
    access: u32,
    share: u32,
    disposition: u32,
    options: u32,
) -> io::Result<File> {
    open_relative_with_security(parent, name, access, share, disposition, options, None)
}

pub(crate) fn open_relative_with_security(
    parent: &File,
    name: &OsStr,
    access: u32,
    share: u32,
    disposition: u32,
    options: u32,
    security: Option<&LocalDescriptor>,
) -> io::Result<File> {
    use windows_sys::Wdk::Storage::FileSystem::{
        FILE_COMPLETE_IF_OPLOCKED, FILE_SYNCHRONOUS_IO_NONALERT,
    };

    let (file, breaking) = nt_open_relative(
        parent,
        name,
        access,
        share,
        disposition,
        options | FILE_SYNCHRONOUS_IO_NONALERT | FILE_COMPLETE_IF_OPLOCKED,
        security,
    )?;
    if breaking
        && !usable_during_oplock_break(access)
        && !await_oplock_break(parent, name, &file, options)
    {
        // Dropping the handle closes it; the holder's break stays pending.
        return Err(io::Error::from_raw_os_error(
            ERROR_OPLOCK_BREAK_IN_PROGRESS as i32,
        ));
    }
    Ok(file)
}

/// `NtCreateFile` of one child name below a retained parent, with exactly the
/// given create options. Returns the handle and whether the open started
/// another handle's oplock break (`STATUS_OPLOCK_BREAK_IN_PROGRESS`).
fn nt_open_relative(
    parent: &File,
    name: &OsStr,
    access: u32,
    share: u32,
    disposition: u32,
    options: u32,
    security: Option<&LocalDescriptor>,
) -> io::Result<(File, bool)> {
    use std::{os::windows::io::FromRawHandle, ptr};
    use windows_sys::{
        Wdk::{
            Foundation::OBJECT_ATTRIBUTES,
            Storage::FileSystem::{FILE_DIRECTORY_FILE, NtCreateFile},
        },
        Win32::{
            Foundation::{
                OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, RtlNtStatusToDosError,
                STATUS_OPLOCK_BREAK_IN_PROGRESS, UNICODE_STRING,
            },
            System::IO::IO_STATUS_BLOCK,
        },
    };

    let mut wide: Vec<u16> = name.encode_wide().collect();
    let length = u16::try_from(wide.len() * size_of::<u16>()).map_err(io::Error::other)?;
    let mut name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: wide.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &mut name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: security.map_or(ptr::null(), |descriptor| descriptor.0.cast()),
        ..Default::default()
    };
    let mut handle = ptr::null_mut();
    let mut io_status = IO_STATUS_BLOCK::default();
    let file_attributes = if options & FILE_DIRECTORY_FILE != 0 {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        0
    };
    // SAFETY: The retained parent owns its handle, and all buffers stay live
    // for this synchronous call. The only callers supply a single child name.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access,
            &attributes,
            &mut io_status,
            ptr::null(),
            file_attributes,
            share,
            disposition,
            options,
            ptr::null(),
            0,
        )
    };
    if status < 0 {
        // SAFETY: The returned NTSTATUS is the sole input.
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ));
    }
    if handle.is_null() || handle == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
        return Err(io::Error::other("relative open returned no handle"));
    }
    // SAFETY: A successful open transferred ownership of the handle.
    let file = unsafe { File::from_raw_handle(handle) };
    Ok((file, status == STATUS_OPLOCK_BREAK_IN_PROGRESS))
}

/// Rights a handle can use while another handle's oplock break is still
/// unacknowledged: its descriptor and attributes, which are all that relative
/// callers request without data access. Reading, writing, executing or
/// deleting through it waits for the holder.
const OPLOCK_INDEPENDENT_ACCESS: u32 = READ_CONTROL | FILE_READ_ATTRIBUTES | SYNCHRONIZE;

/// How long an open that started an oplock break waits for the holder to
/// acknowledge it. An indexer, backup or antivirus holder acknowledges within
/// milliseconds; a holder that never does leaves the open contention after
/// this wait, well inside any caller's retry budget.
const OPLOCK_BREAK_WAIT_MS: u32 = 250;

/// Waits at most [`OPLOCK_BREAK_WAIT_MS`] for the oplock break `opened`
/// started to complete, and reports whether it did. `FSCTL_OPLOCK_BREAK_NOTIFY`
/// is the documented companion of `FILE_COMPLETE_IF_OPLOCKED`, but `opened` is
/// synchronous, so a request on it could not be bounded. The request runs on
/// an asynchronous probe of the same file instead, opened with only
/// `FILE_READ_ATTRIBUTES` and `SYNCHRONIZE`, which neither breaks an oplock
/// nor takes part in share accounting, and is cancelled at the bound. A probe
/// that reaches another file, or any failure, reports an unfinished break.
fn await_oplock_break(parent: &File, name: &OsStr, opened: &File, options: u32) -> bool {
    use windows_sys::{
        Wdk::Storage::FileSystem::{
            FILE_COMPLETE_IF_OPLOCKED, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE,
            FILE_OPEN_FOR_BACKUP_INTENT,
        },
        Win32::{
            Foundation::{CloseHandle, ERROR_IO_PENDING, WAIT_OBJECT_0},
            System::{
                IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED},
                Threading::{CreateEventW, WaitForSingleObject},
            },
        },
    };
    const FSCTL_OPLOCK_BREAK_NOTIFY: u32 = 0x0009_0014;

    let kind = options
        & (FILE_DIRECTORY_FILE
            | FILE_NON_DIRECTORY_FILE
            | FILE_OPEN_REPARSE_POINT
            | FILE_OPEN_FOR_BACKUP_INTENT);
    let Ok((probe, _)) = nt_open_relative(
        parent,
        name,
        FILE_READ_ATTRIBUTES | SYNCHRONIZE,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        FILE_OPEN,
        kind | FILE_COMPLETE_IF_OPLOCKED,
        None,
    ) else {
        return false;
    };
    match (handle_information(opened), handle_information(&probe)) {
        (Ok(opened), Ok(probed)) if file_identity(&opened) == file_identity(&probed) => {}
        _ => return false,
    }
    // SAFETY: Creates a manual-reset event with default security.
    let event = unsafe { CreateEventW(ptr::null(), 1, 0, ptr::null()) };
    if event.is_null() {
        return false;
    }
    let mut request = Box::new(OVERLAPPED {
        hEvent: event,
        ..Default::default()
    });
    // SAFETY: The probe owns a live asynchronous handle. The boxed OVERLAPPED
    // stays allocated until the request has completed, or is leaked below.
    let started = unsafe {
        DeviceIoControl(
            probe.as_raw_handle(),
            FSCTL_OPLOCK_BREAK_NOTIFY,
            ptr::null(),
            0,
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            &mut *request,
        )
    };
    let completed = if started != 0 {
        true
    } else if io::Error::last_os_error().raw_os_error() != Some(ERROR_IO_PENDING as i32) {
        false
    // SAFETY: The event is owned here.
    } else if unsafe { WaitForSingleObject(event, OPLOCK_BREAK_WAIT_MS) } == WAIT_OBJECT_0 {
        let mut ignored = 0;
        // SAFETY: The request has completed; its OVERLAPPED is still live.
        unsafe { GetOverlappedResult(probe.as_raw_handle(), &*request, &mut ignored, 0) != 0 }
    } else {
        // SAFETY: Cancels only this request, on the probe that issued it.
        unsafe { CancelIoEx(probe.as_raw_handle(), &*request) };
        // SAFETY: The event is owned here.
        if unsafe { WaitForSingleObject(event, OPLOCK_BREAK_WAIT_MS) } != WAIT_OBJECT_0 {
            // The kernel may still write the request: never free it. Closing
            // the event handle is safe, since the request holds the object.
            Box::leak(request);
            // SAFETY: The event handle is owned here and closed once.
            unsafe { CloseHandle(event) };
            return false;
        }
        false
    };
    // SAFETY: The event handle is owned here and closed once.
    unsafe { CloseHandle(event) };
    completed
}

/// Whether an open that started an oplock break can keep its handle.
///
/// Every relative open passes `FILE_COMPLETE_IF_OPLOCKED`, so none waits for
/// another handle's oplock break (#1028). A standard user who can open an
/// entry can take a batch oplock on it, or a handle-caching oplock on a
/// directory it holds sharing nothing, and never acknowledge the break; an
/// open that waited for it would wait without a bound. With the flag, an open
/// that conflicts with the holder's share mode fails at once as a sharing
/// violation, and one that only starts a break succeeds with
/// `STATUS_OPLOCK_BREAK_IN_PROGRESS`. An attribute-only handle is usable
/// then. Any other handle would wait at its first read, write or delete, so
/// the open waits a short bounded time for the holder to acknowledge (see
/// [`await_oplock_break`]). If it does not, the open closes the handle and
/// reports `ERROR_OPLOCK_BREAK_IN_PROGRESS`: the entry is held, like a sharing
/// violation, and callers bound any retry.
fn usable_during_oplock_break(access: u32) -> bool {
    access & !OPLOCK_INDEPENDENT_ACCESS == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileIdentity {
    pub(crate) volume: u32,
    pub(crate) index: u64,
}

pub(crate) fn check_regular_file(file: &File) -> io::Result<FileIdentity> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("configuration entry is not a plain file"));
    }
    let info = handle_information(file)?;
    if info.nNumberOfLinks != 1 {
        return Err(io::Error::other("configuration entry has multiple links"));
    }
    Ok(file_identity(&info))
}

pub(crate) fn handle_information(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: The file owns the live handle and info is writable for the call.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

pub(crate) fn file_identity(info: &BY_HANDLE_FILE_INFORMATION) -> FileIdentity {
    FileIdentity {
        volume: info.dwVolumeSerialNumber,
        index: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    }
}

/// Metadata-only access for a pinned ancestor. An open that requests no read,
/// write, append, execute or delete access is neither checked against nor
/// recorded in a file's share access, so no other handle, whatever its share
/// mode, can make it fail with a sharing violation. It still reads the owner,
/// DACL, attributes and reparse state, file information, volume information
/// and final path, and it can be the parent of a relative open.
const ANCESTOR_ACCESS: u32 = READ_CONTROL | FILE_READ_ATTRIBUTES | SYNCHRONIZE;

/// Pins `root` from its drive down. Returns the leaf, its ancestors (the drive
/// first) and the leaf's information.
///
/// The drive and every ancestor are held with [`ANCESTOR_ACCESS`], so a
/// standard user who holds `C:\` or ProgramData sharing nothing cannot fail or
/// delay a pin (#1022). Only the leaf takes part in share accounting, through
/// [`open_directory`], which denies delete sharing: nobody can rename or delete
/// it while it is held. NTFS refuses to rename a directory while any handle
/// below it is open, whatever that handle's access, and refuses to delete a
/// directory that is not empty, so the held leaf protects its real ancestors.
/// Until the leaf is open, any attribute-only ancestor can still be moved by a
/// principal with DELETE on it or DELETE_CHILD on its parent, and the chain can
/// be rebuilt so that a held ancestor handle is no longer the leaf's real
/// ancestor. Callers' ancestor policies admit only trusted principals with
/// those rights. After the leaf opens, the leaf's final path and every
/// retained ancestor's final path must equal the requested path and its
/// prefixes, which refuses either case.
pub(crate) fn pin_root(root: &Path) -> io::Result<(File, Vec<File>, BY_HANDLE_FILE_INFORMATION)> {
    pin_root_observed(root, |_| {})
}

/// [`pin_root`], calling `opened` with the number of retained ancestors after
/// each one is open. Tests use it to move an ancestor before the leaf opens.
fn pin_root_observed(
    root: &Path,
    mut opened: impl FnMut(usize),
) -> io::Result<(File, Vec<File>, BY_HANDLE_FILE_INFORMATION)> {
    let (drive, names) = split_path(root)?;
    let wide: Vec<u16> = drive.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: wide is a NUL-terminated local drive root.
    if unsafe { GetDriveTypeW(wide.as_ptr()) } != DRIVE_FIXED {
        return Err(denied("configuration drive is not fixed"));
    }
    let drive_handle = OpenOptions::new()
        .access_mode(ANCESTOR_ACCESS)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&drive)?;
    require_final_path(&drive_handle, &drive, "configuration drive is redirected")?;
    let volume = directory_info(&drive_handle)?.dwVolumeSerialNumber;
    let mut ancestors = vec![drive_handle];
    opened(ancestors.len());
    let mut names = names.into_iter().peekable();
    while let Some(name) = names.next() {
        let parent = ancestors.last().expect("the drive is pinned");
        let is_leaf = names.peek().is_none();
        let file = if is_leaf {
            open_directory(parent, name)?
        } else {
            open_ancestor(parent, name)?
        };
        let info = directory_info(&file)?;
        if info.dwVolumeSerialNumber != volume {
            return Err(denied("configuration directory changed volumes"));
        }
        if is_leaf {
            // The held leaf now freezes its real ancestry. Its final path
            // proves only its own location: a held ancestor could have been
            // moved aside and replaced before the leaf opened. A retained
            // handle at its expected prefix is that frozen real ancestor.
            require_final_path(
                &file,
                root,
                "configuration path does not name the pinned directory",
            )?;
            for (ancestor, prefix) in ancestors.iter().rev().zip(root.ancestors().skip(1)) {
                require_final_path(
                    ancestor,
                    prefix,
                    "a pinned configuration ancestor is not on the configuration path",
                )?;
            }
            return Ok((file, ancestors, info));
        }
        ancestors.push(file);
        opened(ancestors.len());
    }
    unreachable!("split_path requires a directory below the drive")
}

fn open_ancestor(parent: &File, name: &OsStr) -> io::Result<File> {
    // The share mode is not recorded for this access; it states that the
    // ancestor handle restricts nobody. The held leaf protects it instead.
    open_relative(
        parent,
        name,
        ANCESTOR_ACCESS,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        FILE_OPEN,
        FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    )
}

pub(crate) fn require_ntfs(volume: &File) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationByHandleW;

    let mut filesystem = [0u16; 16];
    // SAFETY: The retained drive handle is live and the output buffer is writable.
    if unsafe {
        GetVolumeInformationByHandleW(
            volume.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            filesystem.as_mut_ptr(),
            filesystem.len() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    if !filesystem
        .into_iter()
        .take(5)
        .eq("NTFS".encode_utf16().chain([0]))
    {
        return Err(denied("protected writer requires NTFS"));
    }
    Ok(())
}

pub(crate) fn missing_leaf(error: &io::Error) -> bool {
    // The open is relative to an already pinned directory. PATH_NOT_FOUND,
    // access failures, reparse errors and sharing violations remain errors.
    error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32)
}

pub(crate) fn split_path(path: &Path) -> io::Result<(PathBuf, Vec<&OsStr>)> {
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(denied("configuration root is not a local absolute path"));
    };
    if !matches!(prefix.kind(), Prefix::Disk(_)) || components.next() != Some(Component::RootDir) {
        return Err(denied("configuration root is not a local absolute path"));
    }
    let drive: PathBuf = [Component::Prefix(prefix), Component::RootDir]
        .into_iter()
        .collect();
    let mut names = Vec::new();
    let mut exact = drive.clone();
    for component in components {
        let Component::Normal(name) = component else {
            return Err(denied("unexpected configuration path component"));
        };
        let name_text = name
            .to_str()
            .ok_or_else(|| denied("invalid configuration path text"))?;
        if name_text
            .chars()
            .any(|ch| ch < ' ' || r#"<>:"|?*"#.contains(ch))
            || name_text.ends_with([' ', '.'])
            || reserved_device(name_text)
        {
            return Err(denied("ambiguous configuration path component"));
        }
        names.push(name);
        exact.push(name);
    }
    if names.is_empty() || exact.as_os_str() != path.as_os_str() {
        return Err(denied(
            "configuration root must be an exact path below a drive",
        ));
    }
    Ok((drive, names))
}

pub(crate) fn reserved_device(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    let base = base.to_ascii_uppercase();
    matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

/// Refuses `file` unless Windows reports `path` as its normalized final path.
/// The report is the held object's current location, so it refuses a
/// component moved after its handle was opened, a SUBST drive, and a short or
/// otherwise aliased spelling. ASCII letters compare without case.
fn require_final_path(file: &File, path: &Path, mismatch: &'static str) -> io::Result<()> {
    let expected: Vec<_> = OsStr::new(r"\\?\")
        .encode_wide()
        .chain(path.as_os_str().encode_wide())
        .collect();
    // One spare unit for the terminator. A longer final path does not fit, so
    // Windows returns the larger size it needs, which cannot match.
    let mut actual = vec![0u16; expected.len() + 1];
    // SAFETY: The file owns a live handle and actual is writable UTF-16 storage.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            actual.as_mut_ptr(),
            actual.len() as u32,
            0,
        )
    } as usize;
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    let matches = actual.get(..len).is_some_and(|actual| {
        actual.len() == expected.len()
            && actual.iter().zip(expected).all(|(&left, right)| {
                left == right
                    || left < 128
                        && right < 128
                        && (left as u8).eq_ignore_ascii_case(&(right as u8))
            })
    });
    if !matches {
        return Err(denied(mismatch));
    }
    Ok(())
}

pub(crate) fn open_directory(parent: &File, name: &OsStr) -> io::Result<File> {
    // Allow same-directory replacement after admission. Withholding delete
    // sharing pins this directory without interfering with child renames.
    // This is the share-accounted pin: a holder that shares nothing makes it
    // fail with a sharing violation, which callers treat as contention.
    open_relative(
        parent,
        name,
        FILE_GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        FILE_OPEN,
        FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    )
}

pub(crate) fn directory_info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let info = handle_information(file)?;
    // SAFETY: file owns a live handle.
    if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK
        || info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
            != FILE_ATTRIBUTE_DIRECTORY
    {
        return Err(denied(
            "configuration path component is not a plain disk directory",
        ));
    }
    Ok(info)
}

#[derive(Clone, Copy)]
pub(crate) enum Policy {
    Directory { extra_rights: u32 },
    Setup { ace_flags: u8 },
    Record,
    PrivateCustody,
}

impl Policy {
    pub(crate) const ANCESTOR: Self = Self::Directory {
        extra_rights: FILE_ADD_SUBDIRECTORY,
    };
    pub(crate) const PROGRAM_DATA: Self = Self::Directory {
        // Fixed ProgramData only: child creation and ordinary metadata.
        // No delete-child, replacement, or security mutation rights.
        extra_rights: FILE_ADD_SUBDIRECTORY | 2 | 0x10 | 0x100,
    };
    pub(crate) const ROOT: Self = Self::Setup {
        ace_flags: OBJECT_AND_CONTAINER_INHERIT,
    };
    #[cfg(feature = "vm-scm-fixture")]
    pub(crate) const VM_FILE: Self = Self::Setup { ace_flags: 0 };
}

pub(crate) fn denied(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, message)
}

pub(crate) struct LocalDescriptor(pub(crate) HLOCAL);

impl Drop for LocalDescriptor {
    fn drop(&mut self) {
        // SAFETY: Windows allocated the non-null descriptor for the caller.
        unsafe { LocalFree(self.0) };
    }
}

pub(crate) fn verify_security(file: &File, policy: Policy) -> io::Result<()> {
    verify_descriptor(file, |bytes| accepts_descriptor(bytes, policy))
}

pub(crate) fn verify_descriptor(
    file: &File,
    accepts: impl FnOnce(&[u8]) -> Option<bool>,
) -> io::Result<()> {
    let descriptor = retain_descriptor(file)?;
    // SAFETY: The live self-relative descriptor and its allocation come from Windows.
    let size = unsafe { GetSecurityDescriptorLength(descriptor.0) } as usize;
    const MAX_DESCRIPTOR: usize = 20 + u16::MAX as usize + 2 * (8 + 15 * 4);
    if !(20..=MAX_DESCRIPTOR).contains(&size) {
        return Err(denied("invalid configuration security descriptor size"));
    }
    // SAFETY: Windows reports the size of this descriptor. The allocation
    // remains owned by descriptor for the duration of validation.
    let bytes = unsafe { slice::from_raw_parts(descriptor.0.cast(), size) };
    if !accepts(bytes).unwrap_or(false) {
        return Err(denied("untrusted configuration security descriptor"));
    }
    Ok(())
}

pub(crate) const SYSTEM: &[u8] = &[1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
pub(crate) const ADMINISTRATORS: &[u8] = &[1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 32, 2, 0, 0];
// Windows Modules Installer is trusted on ancestors only, using the same SID as the
// managed guardian path policy. It is not part of setup's machine-data ACL.
pub(crate) const TRUSTED_INSTALLER: &[u8] = &[
    1, 6, 0, 0, 0, 0, 0, 5, 80, 0, 0, 0, 181, 137, 251, 56, 25, 132, 194, 203, 92, 108, 35, 109,
    87, 0, 119, 110, 192, 2, 100, 135,
];
const OBJECT_AND_CONTAINER_INHERIT: u8 = 0x03;
const INHERIT_ONLY_ACE: u8 = 0x08;
const DIRECTORY_ACE_FLAGS: u8 = 0x1f;
const INHERITED_ACE: u8 = 0x10;
const SAFE_RECORD_RIGHTS: u32 =
    FILE_GENERIC_READ | FILE_GENERIC_EXECUTE | GENERIC_READ | GENERIC_EXECUTE;

// Parse only the self-relative owner and DACL from GetSecurityInfo. Reject
// ambiguous ACE formats rather than treating unknown grants as harmless.
pub(crate) fn accepts_descriptor(bytes: &[u8], policy: Policy) -> Option<bool> {
    let control = word(bytes, 2)?;
    if *bytes.first()? != 1
        || control & (SE_SELF_RELATIVE | SE_DACL_PRESENT) != SE_SELF_RELATIVE | SE_DACL_PRESENT
    {
        return Some(false);
    }
    let owner = sid(section(bytes, 4)?)?;
    let setup = matches!(policy, Policy::Setup { .. } | Policy::PrivateCustody);
    if match policy {
        Policy::Record => owner != ADMINISTRATORS && owner != SYSTEM,
        Policy::PrivateCustody => {
            !matches!(owner, ADMINISTRATORS | SYSTEM) || control & SE_DACL_PROTECTED == 0
        }
        Policy::Directory { .. } => !matches!(owner, ADMINISTRATORS | SYSTEM | TRUSTED_INSTALLER),
        Policy::Setup { .. } => owner != ADMINISTRATORS || control & SE_DACL_PROTECTED == 0,
    } {
        return Some(false);
    }
    let acl = section(bytes, 16)?;
    if !matches!(acl.first()?, 2 | 4) {
        return Some(false);
    }
    let count = word(acl, 4)?;
    let mut aces = acl.get(8..usize::from(word(acl, 2)?))?;
    if count == 0 || setup && count != 2 {
        return Some(false);
    }
    let mut setup_principals = 0;
    for _ in 0..count {
        let length = usize::from(word(aces, 2)?);
        let ace = aces.get(..length)?;
        let (kind, flags) = (*ace.first()?, *ace.get(1)?);
        let mask = dword(ace, 4)?;
        let trustee = sid(ace.get(8..)?)?;
        if trustee.len() + 8 != length {
            return Some(false);
        }
        let principal = match trustee {
            SYSTEM => 1,
            ADMINISTRATORS => 2,
            _ => 0,
        };
        match policy {
            // An ancestor may allow creation of a subdirectory. Direct grants
            // that can replace an existing child, redirect traversal or change
            // security are refused. Inherit-only grants are checked where
            // they apply, on the next directory or record's own descriptor.
            Policy::Directory { extra_rights } => {
                if !matches!(kind, 0 | 1)
                    || flags & !DIRECTORY_ACE_FLAGS != 0
                    || kind == 0
                        && flags & INHERIT_ONLY_ACE == 0
                        && principal == 0
                        && trustee != TRUSTED_INSTALLER
                        && mask & !(SAFE_RECORD_RIGHTS | extra_rights) != 0
                {
                    return Some(false);
                }
            }
            // Legacy files may have explicit or inherited grants. Denies and
            // read/execute grants convey no write authority.
            Policy::Record => {
                if !matches!(kind, 0 | 1)
                    || flags & !INHERITED_ACE != 0
                    || kind == 0 && principal == 0 && mask & !SAFE_RECORD_RIGHTS != 0
                {
                    return Some(false);
                }
            }
            // Setup grants FullControl to exactly SYSTEM and Administrators.
            Policy::Setup { ace_flags } => {
                if kind != 0 || flags != ace_flags || mask != FILE_ALL_ACCESS || principal == 0 {
                    return Some(false);
                }
                setup_principals |= principal;
            }
            Policy::PrivateCustody => {
                if kind != 0 || flags != 0 || mask != FILE_ALL_ACCESS || principal == 0 {
                    return Some(false);
                }
                setup_principals |= principal;
            }
        }
        aces = &aces[length..];
    }
    Some(!setup || setup_principals == 3)
}

// Fixed public native root only. Never use this policy for broker/private data.
pub(crate) fn accepts_public_native_root(bytes: &[u8]) -> Option<bool> {
    if !accepts_descriptor(bytes, Policy::Directory { extra_rights: 0 })?
        || word(bytes, 2)? & SE_DACL_PROTECTED == 0
        || sid(section(bytes, 4)?)? != ADMINISTRATORS
    {
        return Some(false);
    }
    let acl = section(bytes, 16)?;
    if word(acl, 4)? != 3 {
        return Some(false);
    }
    let mut aces = acl.get(8..usize::from(word(acl, 2)?))?;
    let mut seen = 0;
    for _ in 0..3 {
        let n = word(aces, 2)? as usize;
        let ace = aces.get(..n)?;
        if ace[0] != 0 || ace[1] != 3 {
            return Some(false);
        }
        let trustee = sid(ace.get(8..)?)?;
        let mask = dword(ace, 4)?;
        let bit = if trustee == ADMINISTRATORS && mask == FILE_ALL_ACCESS {
            1
        } else if trustee == SYSTEM && mask == FILE_ALL_ACCESS {
            2
        } else if trustee == [1, 2, 0, 0, 0, 0, 0, 5, 32, 0, 0, 0, 33, 2, 0, 0]
            && mask == FILE_GENERIC_READ | FILE_GENERIC_EXECUTE
        {
            4
        } else {
            return Some(false);
        };
        if seen & bit != 0 {
            return Some(false);
        }
        seen |= bit;
        aces = &aces[n..];
    }
    Some(seen == 7)
}

pub(crate) fn section(bytes: &[u8], field: usize) -> Option<&[u8]> {
    let offset = dword(bytes, field)? as usize;
    if offset < 20 || !offset.is_multiple_of(4) {
        return None;
    }
    bytes.get(offset..)
}

pub(crate) fn sid(bytes: &[u8]) -> Option<&[u8]> {
    let count = usize::from(*bytes.get(1)?);
    if bytes[0] != 1 || count > 15 {
        return None;
    }
    bytes.get(..8 + 4 * count)
}

pub(crate) fn word(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

pub(crate) fn dword(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

pub(crate) fn rename_same_directory(file: &File, target: &str, replace: bool) -> io::Result<()> {
    use windows_sys::{
        Wdk::Storage::FileSystem::{
            FILE_RENAME_INFORMATION, FileRenameInformation, NtSetInformationFile,
        },
        Win32::{
            Foundation::{HANDLE, RtlNtStatusToDosError},
            System::IO::IO_STATUS_BLOCK,
        },
    };

    #[repr(C)]
    struct Rename {
        replace: u32,
        root: HANDLE,
        byte_len: u32,
        name: [u16; 128],
    }
    // The handle was opened relative to the pinned root. A simple name
    // with no RootDirectory renames within that same directory.
    let mut info = Rename {
        replace: u32::from(replace),
        root: ptr::null_mut(),
        byte_len: 0,
        name: [0; 128],
    };
    if target.is_empty()
        || !target
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
    {
        return Err(denied("configuration rename target must be a simple name"));
    }
    let name: Vec<u16> = target.encode_utf16().collect();
    if name.len() > info.name.len() {
        return Err(denied("configuration rename target is too long"));
    }
    info.name[..name.len()].copy_from_slice(&name);
    info.byte_len = (name.len() * size_of::<u16>()) as u32;
    debug_assert_eq!(
        std::mem::offset_of!(Rename, name),
        std::mem::offset_of!(FILE_RENAME_INFORMATION, FileName)
    );
    let mut status_block = IO_STATUS_BLOCK::default();
    // SAFETY: The source and buffers stay live throughout the synchronous call.
    let status = unsafe {
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut status_block,
            (&raw const info).cast(),
            size_of::<Rename>() as u32,
            FileRenameInformation,
        )
    };
    if status < 0 {
        // SAFETY: This only translates the returned status code.
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ));
    }
    Ok(())
}

/// Deletes the file when its last handle closes. The handle must have been
/// opened with DELETE access.
pub(crate) fn mark_for_deletion(file: &File) -> io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_DISPOSITION_INFO, FileDispositionInfo, SetFileInformationByHandle,
    };
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: The file owns a live handle opened for DELETE and disposition
    // points to the structure required by FileDispositionInfo.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Retain an existing protected descriptor for a child with the same policy.
/// The caller verifies both parent and new child; this never grants wider ACLs.
pub(crate) fn retain_descriptor(file: &File) -> io::Result<LocalDescriptor> {
    let mut descriptor = ptr::null_mut();
    // SAFETY: file owns the handle opened with READ_CONTROL, and descriptor is
    // writable. Only the owner and DACL are requested.
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    if descriptor.is_null() {
        return Err(denied("missing configuration security descriptor"));
    }
    let descriptor = LocalDescriptor(descriptor);
    Ok(descriptor)
}

/// Managed `FanStopGuardianTransport.VerifyProtectedPath`, shared by the
/// Service's startup read of the guardian store and the guardian process.
#[cfg(any(
    feature = "installed-service-candidate",
    feature = "service-fan-stop-guardian-v1"
))]
pub(crate) mod guardian {
    use super::{ADMINISTRATORS, INHERIT_ONLY_ACE, SYSTEM, TRUSTED_INSTALLER, dword, word};

    /// Managed `VerifyProtectedPath`'s rule check (FanStopGuardianTransport.cs
    /// 106-113): the rights no Allow rule of an untrusted principal may grant,
    /// `Write | Delete | DeleteSubdirectoriesAndFiles | ChangePermissions |
    /// TakeOwnership`, and the generic rights an inherit-only grant carries
    /// unmapped, which map to them on the child they apply to.
    pub(crate) const MUTATION: u32 = 0x0000_0116 // Write: WriteData, AppendData, WriteEA, WriteAttributes.
        | 0x0000_0040 // DeleteSubdirectoriesAndFiles.
        | 0x0001_0000 // Delete.
        | 0x0004_0000 // ChangePermissions.
        | 0x0008_0000 // TakeOwnership.
        | 0x1000_0000 // GENERIC_ALL.
        | 0x4000_0000; // GENERIC_WRITE.
    /// Managed's trusted principals: SYSTEM, Administrators, TrustedInstaller.
    pub(crate) const TRUSTED: [&[u8]; 3] = [SYSTEM, ADMINISTRATORS, TRUSTED_INSTALLER];

    /// Which Allow rules a check reads.
    #[derive(Clone, Copy, Eq, PartialEq)]
    enum Rules {
        /// Explicit, inherited and inherit-only rules alike.
        All,
        /// Only rules that apply to the object itself: an inherit-only rule
        /// grants nothing on it.
        Effective,
    }

    /// Whether the self-relative `descriptor`'s DACL grants no untrusted
    /// principal a mutation right (`MUTATION`) through `rules`. `None`, which
    /// refuses too, for a descriptor it cannot parse.
    fn no_untrusted_mutation(descriptor: &[u8], rules: Rules) -> Option<bool> {
        // SE_SELF_RELATIVE and SE_DACL_PRESENT.
        if word(descriptor, 2)? & 0x8004 != 0x8004 {
            return None;
        }
        let acl = descriptor.get(usize::try_from(dword(descriptor, 16)?).ok()?..)?;
        let acl = acl.get(..usize::from(word(acl, 2)?))?;
        let mut aces = acl.get(8..)?;
        for _ in 0..word(acl, 4)? {
            let length = usize::from(word(aces, 2)?);
            let ace = aces.get(..length)?;
            let trustee = ace.get(8..)?;
            let trustee = trustee.get(..8 + 4 * usize::from(*trustee.get(1)?))?;
            let applies = rules == Rules::All || *ace.get(1)? & INHERIT_ONLY_ACE == 0;
            // ACCESS_ALLOWED_ACE_TYPE; the directory policy refuses every other
            // kind but a deny.
            if applies
                && *ace.first()? == 0
                && dword(ace, 4)? & MUTATION != 0
                && !TRUSTED.contains(&trustee)
            {
                return Some(false);
            }
            aces = aces.get(length..)?;
        }
        Some(true)
    }

    /// The store's rule, as managed's `GetAccessRules(true, true)` reads it:
    /// explicit, inherited and inherit-only Allow rules alike. The directory
    /// policy leaves an inherit-only grant to the child that inherits it;
    /// this refuses it on the store itself. Setup creates the store with a
    /// protected SYSTEM and Administrators DACL, which carries no template.
    #[allow(
        dead_code,
        reason = "the installed Service binary includes this file and calls it at startup"
    )]
    pub(crate) fn grants_no_untrusted_mutation(descriptor: &[u8]) -> Option<bool> {
        no_untrusted_mutation(descriptor, Rules::All)
    }

    /// A trusted owner, and no mutation right for an untrusted principal
    /// through `rules`. Managed checks reparse points on the path
    /// separately; the callers' handle-relative opens refuse them.
    #[cfg_attr(not(feature = "service-fan-stop-guardian-v1"), allow(dead_code))]
    fn owned_by_trusted(descriptor: &[u8], rules: Rules) -> Option<bool> {
        let owner = super::sid(super::section(descriptor, 4)?)?;
        if !TRUSTED.contains(&owner) {
            return Some(false);
        }
        no_untrusted_mutation(descriptor, rules)
    }

    /// The whole managed check on a store entry's retained handle.
    #[cfg_attr(not(feature = "service-fan-stop-guardian-v1"), allow(dead_code))]
    pub(crate) fn trusted(descriptor: &[u8]) -> Option<bool> {
        owned_by_trusted(descriptor, Rules::All)
    }

    /// The same check on an installed image and its directory, over the
    /// rules that apply to the object itself. Program Files carries
    /// inherit-only templates such as `(A;OICIIOID;GA;;;CO)`, which grant
    /// nothing on the directory and which managed accepts; an effective
    /// grant, generic rights included, is refused as before.
    #[cfg_attr(not(feature = "service-fan-stop-guardian-v1"), allow(dead_code))]
    pub(crate) fn trusted_image(descriptor: &[u8]) -> Option<bool> {
        owned_by_trusted(descriptor, Rules::Effective)
    }
}

/// The temporary directory in its long final-path spelling. `pin_root`
/// refuses a short alias such as `RUNNER~1`, which `std::env::temp_dir`
/// returns on some hosts, so fixtures that it pins start from this.
#[cfg(test)]
pub(crate) fn long_temp_dir() -> PathBuf {
    let canonical = std::fs::canonicalize(std::env::temp_dir()).expect("temporary directory");
    canonical
        .to_str()
        .and_then(|path| path.strip_prefix(r"\\?\"))
        .map(PathBuf::from)
        .expect("a local temporary directory")
}

// Explicit, because test crates also include this file through #[path].
#[cfg(test)]
#[path = "windows_protected_path/pin_tests.rs"]
mod pin_tests;

#[cfg(test)]
#[path = "windows_protected_path/oplock_tests.rs"]
mod oplock_tests;

#[cfg(test)]
mod native_root_path_tests {
    use super::*;
    #[test]
    fn shared_reserved_device_guard_rejects_superscript_and_numeric_aliases() {
        for name in [
            "COM1",
            "LPT9.txt",
            "COM\u{b9}",
            "LPT\u{b2}",
            "COM\u{b3}.bin",
            "LPT\u{b9} .dat",
        ] {
            assert!(reserved_device(name), "alias accepted: {name}");
        }
        for name in ["COM10", "COMx", "LPT0", "ordinary.bin"] {
            assert!(!reserved_device(name));
        }
    }
}
