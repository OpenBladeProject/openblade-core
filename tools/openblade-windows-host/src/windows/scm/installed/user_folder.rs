//! A user's saved-settings folder, `ProgramData\OpenBlade\users\<SID>`,
//! created as managed `UserConfigurationRepository.LoadAsync` creates it
//! (`Directory.CreateDirectory`) for an account that has none.
//!
//! Managed names no owner and no permissions: the folder inherits what Setup
//! protected `ProgramData\OpenBlade` with, full control for SYSTEM and
//! Administrators and nobody else. So does this, but it creates only below a
//! folder it has checked and holds open, one level at a time and without
//! following a link, and it checks every folder again on the handle that
//! created or found it. Windows creates a folder with its permissions in one
//! step, so an interrupted run leaves either no folder or a whole one, and
//! the next open finishes the rest. Nothing here repairs or adopts a folder
//! whose owner or permissions differ.
use super::*;
use std::path::PathBuf;
use windows_sys::{
    Wdk::Storage::FileSystem::FILE_DIRECTORY_FILE,
    Win32::Storage::FileSystem::{
        FILE_ALL_ACCESS, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_WRITE, SYNCHRONIZE,
    },
};

const USERS: &str = "users";
/// The account a release before per-user settings was installed for.
const SINGLE_USER: &str = "authorized-user.sid";
/// Left in that account's folder once managed has moved its settings there.
const IMPORTED: &str = ".legacy-migration-complete";
/// What such a release saved, in the machine data folder itself.
const SINGLE_USER_DOCUMENTS: [&str; 4] = [
    "profiles.json",
    "battery-preferences.json",
    "battery-configuration.commit.json",
    "manual-overrides.json",
];
const NOT_IMPORTED: &str = "The settings an earlier OpenBlade version saved for this account have not been moved to its folder yet. They were not changed.";

/// The machine data folder, `ProgramData\OpenBlade`. Setup creates and
/// protects it; nothing here ever does.
#[cfg_attr(test, allow(dead_code))] // Only the native factory names the installed folder; tests inject theirs.
pub(in super::super) struct MachineFolder(pub(in super::super) PathBuf);

#[cfg_attr(test, allow(dead_code))] // As above.
impl MachineFolder {
    /// `sid`'s protected store. Its folder is created when it is missing, and
    /// opened and checked in full either way.
    pub(in super::super) fn open_user(&self, sid: &str) -> io::Result<ProtectedFiles> {
        let user = self.0.join(USERS).join(sid);
        match ProtectedFiles::open_at(&user) {
            Err(error) if paths::missing_leaf(&error) => {
                let (machine, _ancestors) = pin(&self.0, Policy::ROOT, 1)?;
                create(&machine, sid, &|folder| {
                    paths::verify_descriptor(folder, accepts_private_folder)
                })?;
                ProtectedFiles::open_at(&user)
            }
            opened => opened,
        }
    }

    /// One reading of `sid`'s saved documents for a status, which creates and
    /// locks nothing.
    pub(in super::super) fn view_user(&self, sid: &str) -> io::Result<impl Files + use<>> {
        saved_files::SavedFiles::open_at(&self.0.join(USERS).join(sid))
    }

    /// Refuses while managed would still import `sid`'s single-user settings
    /// into an account that has none.
    pub(in super::super) fn require_no_import(&self, sid: &str) -> io::Result<()> {
        let (machine, _ancestors) = pin(&self.0, Policy::ROOT, 1)?;
        require_no_import(&machine, sid)
    }
}

/// Managed `MigrateLegacyOwnerAsync` moves the settings of the one account an
/// early release served into that account's folder, and only while the folder
/// holds none. The native Service does not import them, so it must not put
/// defaults in their place: managed would then never import them either.
fn require_no_import(machine: &File, sid: &str) -> io::Result<()> {
    let Some(mut owner) = child(machine, SINGLE_USER, FILE_GENERIC_READ)? else {
        return Ok(());
    };
    // A longer file names no account; reading one byte past the longest SID
    // string is enough to see that.
    let mut bytes = Vec::new();
    (&mut owner).take(256).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    if !text
        .trim_start_matches('\u{feff}')
        .trim()
        .eq_ignore_ascii_case(sid)
    {
        return Ok(());
    }
    if imported(machine, sid)? {
        return Ok(());
    }
    for name in SINGLE_USER_DOCUMENTS {
        if child(machine, name, FILE_READ_ATTRIBUTES)?.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                NOT_IMPORTED,
            ));
        }
    }
    Ok(())
}

/// Whether managed left its marker in `sid`'s folder.
fn imported(machine: &File, sid: &str) -> io::Result<bool> {
    let mut parent = machine.try_clone()?;
    for name in [USERS, sid] {
        parent = match paths::open_directory(&parent, OsStr::new(name)) {
            Ok(folder) => folder,
            Err(error) if paths::missing_leaf(&error) => return Ok(false),
            Err(error) => return Err(error),
        };
        paths::directory_info(&parent)?;
    }
    Ok(child(&parent, IMPORTED, FILE_READ_ATTRIBUTES)?.is_some())
}

/// The plain file `name` in the held `parent`, or `None` when it is missing.
fn child(parent: &File, name: &str, access: u32) -> io::Result<Option<File>> {
    let file = match paths::open_relative(
        parent,
        OsStr::new(name),
        access | SYNCHRONIZE,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        FILE_OPEN,
        FILE_NON_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    ) {
        Err(error) if paths::missing_leaf(&error) => return Ok(None),
        opened => opened?,
    };
    paths::check_regular_file(&file)?;
    Ok(Some(file))
}

/// `users`, then `<sid>` in it. `verify` admits a folder before anything is
/// created in it, and once more when it is the one created.
fn create(machine: &File, sid: &str, verify: &dyn Fn(&File) -> io::Result<()>) -> io::Result<()> {
    require_no_import(machine, sid)?;
    let users = folder(machine, USERS, verify)?;
    folder(&users, sid, verify).map(drop)
}

/// The plain folder `name` in the held `parent`, created when it is missing.
/// It cannot be renamed or deleted while the returned handle is open.
fn folder(parent: &File, name: &str, verify: &dyn Fn(&File) -> io::Result<()>) -> io::Result<File> {
    let folder = paths::open_relative(
        parent,
        OsStr::new(name),
        FILE_GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        FILE_OPEN_IF,
        FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT,
    )?;
    paths::directory_info(&folder)?;
    verify(&folder)?;
    Ok(folder)
}

/// Whether a folder is as private as the one Setup protects: owned by SYSTEM
/// or Administrators, with full control for exactly those two, granted or
/// inherited, and passed on to everything created in it.
fn accepts_private_folder(bytes: &[u8]) -> Option<bool> {
    const OBJECT_AND_CONTAINER_INHERIT: u8 = 3;
    const INHERITED: u8 = 0x10;
    // The control flags and the ACL's own form.
    if !paths::accepts_descriptor(bytes, USER_ROOT)? {
        return Some(false);
    }
    let trusted = |sid: &[u8]| sid == paths::SYSTEM || sid == paths::ADMINISTRATORS;
    let acl = paths::section(bytes, 16)?;
    let mut entries = acl.get(8..usize::from(paths::word(acl, 2)?))?;
    let mut seen = [false; 2];
    for _ in 0..paths::word(acl, 4)? {
        let entry = entries.get(..usize::from(paths::word(entries, 2)?))?;
        let principal = paths::sid(entry.get(8..)?)?;
        if entry[0] != 0
            || entry[1] & !INHERITED != OBJECT_AND_CONTAINER_INHERIT
            || paths::dword(entry, 4)? != FILE_ALL_ACCESS
            || !trusted(principal)
            || std::mem::replace(&mut seen[usize::from(principal == paths::SYSTEM)], true)
        {
            return Some(false);
        }
        entries = &entries[entry.len()..];
    }
    Some(trusted(paths::sid(paths::section(bytes, 4)?)?) && seen == [true; 2])
}

#[cfg(test)]
#[path = "user_folder_tests.rs"]
mod tests;
