//! The folder a new account gets, on real files in a private directory under
//! the temporary directory. The security verifier is injected; every create,
//! open and link rule is the system's. The permissions rule itself runs on
//! literal descriptors.
use super::super::tests::descriptor;
use super::*;
use std::{cell::RefCell, os::windows::fs::OpenOptionsExt, path::PathBuf, process::Command};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

const SID: &str = "S-1-5-21-111-222-333-1001";

struct Machine(PathBuf);

impl Machine {
    fn new(tag: &str) -> Self {
        let name = format!("openblade-user-folder-{tag}-{}", std::process::id());
        let machine = Self(paths::long_temp_dir().join(name));
        let _ = std::fs::remove_dir_all(&machine.0);
        std::fs::create_dir(&machine.0).unwrap();
        machine
    }
    fn open(&self) -> File {
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&self.0)
            .unwrap()
    }
    fn users(&self) -> PathBuf {
        self.0.join(USERS)
    }
    fn user(&self) -> PathBuf {
        self.users().join(SID)
    }
    fn create(&self) -> io::Result<()> {
        create(&self.open(), SID, &|_| Ok(()))
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The name `folder` was opened as.
fn name(folder: &File) -> String {
    let path = String::from_utf16(&paths::final_path(folder).unwrap()).unwrap();
    path.rsplit('\\').next().unwrap().to_owned()
}

fn is_empty(path: &Path) -> bool {
    std::fs::read_dir(path).unwrap().next().is_none()
}

#[test]
fn a_new_account_gets_its_folder_and_an_interrupted_run_is_finished() {
    let machine = Machine::new("new");
    // As a crash leaves it at each step: nothing, `users` alone, both.
    for _ in 0..2 {
        machine.create().unwrap();
        assert!(machine.user().is_dir());
        assert!(is_empty(&machine.user()));
        std::fs::remove_dir(machine.user()).unwrap();
    }
    machine.create().unwrap();
    // An existing folder keeps what it holds.
    std::fs::write(machine.user().join("profiles.json"), b"saved").unwrap();
    machine.create().unwrap();
    assert_eq!(
        std::fs::read(machine.user().join("profiles.json")).unwrap(),
        b"saved"
    );
}

#[test]
fn nothing_is_created_in_a_folder_that_is_not_trusted() {
    let machine = Machine::new("untrusted");
    let checked = RefCell::new(Vec::new());
    let refuse = |refused: &'static str| {
        let checked = &checked;
        move |folder: &File| {
            let name = name(folder);
            checked.borrow_mut().push(name.clone());
            if name == refused { Err(deny()) } else { Ok(()) }
        }
    };

    let error = create(&machine.open(), SID, &refuse(USERS)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(!machine.user().exists());

    // The user's own folder is checked on the handle that created it too.
    let error = create(&machine.open(), SID, &refuse(SID)).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(*checked.borrow(), [USERS, USERS, SID]);
}

#[test]
fn a_link_or_a_file_in_the_way_is_refused_and_not_followed() {
    let elsewhere = Machine::new("elsewhere");
    let link = |path: &Path| {
        let status = Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(path)
            .arg(&elsewhere.0)
            .output()
            .unwrap()
            .status;
        assert!(status.success());
    };

    let machine = Machine::new("linked-users");
    link(&machine.users());
    assert!(machine.create().is_err());
    assert!(is_empty(&elsewhere.0));
    std::fs::remove_dir(machine.users()).unwrap();

    std::fs::create_dir(machine.users()).unwrap();
    link(&machine.user());
    assert!(machine.create().is_err());
    assert!(is_empty(&elsewhere.0));
    std::fs::remove_dir(machine.user()).unwrap();

    std::fs::write(machine.user(), b"").unwrap();
    assert!(machine.create().is_err());
}

/// Two openers of a new account's folder both find the same whole folder.
#[test]
fn a_folder_another_opener_creates_first_is_used() {
    let machine = Machine::new("race");
    let created = std::cell::Cell::new(false);
    create(&machine.open(), SID, &|folder| {
        if name(folder) == USERS && !created.replace(true) {
            std::fs::create_dir(machine.user())?;
        }
        Ok(())
    })
    .unwrap();
    assert!(created.get() && machine.user().is_dir());
}

/// The folder cannot be moved aside between its check and what is created in
/// it.
#[test]
fn a_checked_folder_stays_in_place_while_its_child_is_created() {
    let machine = Machine::new("moved");
    create(&machine.open(), SID, &|folder| {
        let checked = machine.0.join(if name(folder) == USERS {
            USERS.into()
        } else {
            Path::new(USERS).join(SID)
        });
        assert!(std::fs::rename(&checked, machine.0.join("aside")).is_err());
        Ok(())
    })
    .unwrap();
}

#[test]
fn only_a_folder_as_private_as_setup_makes_it_is_trusted() {
    for (sddl, accepted) in [
        // What Setup protects, and what a child created below it inherits.
        ("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)", true),
        ("O:SYD:AI(A;OICIID;FA;;;SY)(A;OICIID;FA;;;BA)", true),
        ("O:BAD:AI(A;OICIID;FA;;;BA)(A;OICIID;FA;;;SY)", true),
        // Another owner could give itself any right.
        (
            "O:S-1-5-21-1-2-3-1001D:AI(A;OICIID;FA;;;SY)(A;OICIID;FA;;;BA)",
            false,
        ),
        ("O:BUD:AI(A;OICIID;FA;;;SY)(A;OICIID;FA;;;BA)", false),
        (
            "O:S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464D:AI(A;OICIID;FA;;;SY)(A;OICIID;FA;;;BA)",
            false,
        ),
        // Anyone else, read access and inherit-only grants included.
        (
            "O:BAD:AI(A;OICIID;FA;;;SY)(A;OICIID;FA;;;BA)(A;OICIID;FR;;;BU)",
            false,
        ),
        (
            "O:BAD:AI(A;OICIID;FA;;;SY)(A;OICIID;FA;;;BA)(A;OICIIO;FA;;;CO)",
            false,
        ),
        ("O:BAD:AI(A;OICIID;FA;;;SY)(A;OICIID;FA;;;BU)", false),
        (
            "O:BAD:AI(A;OICIID;FA;;;SY)(A;OICIID;FA;;;S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464)",
            false,
        ),
        // Not both of them, or not everything, or not passed on.
        ("O:BAD:AI(A;OICIID;FA;;;SY)", false),
        ("O:BAD:AI(A;OICIID;FA;;;SY)(A;OICIID;FA;;;SY)", false),
        ("O:BAD:AI(A;OICIID;FA;;;SY)(A;OICIID;FR;;;BA)", false),
        ("O:BAD:AI(A;ID;FA;;;SY)(A;ID;FA;;;BA)", false),
        ("O:BAD:AI(A;OICIID;FA;;;SY)(D;OICIID;FA;;;BA)", false),
        ("O:BAD:NO_ACCESS_CONTROL", false),
    ] {
        assert_eq!(
            accepts_private_folder(&descriptor(sddl)).unwrap_or(false),
            accepted,
            "{sddl}"
        );
    }
}

/// The production check over a folder this account owns: refused before
/// anything is created in it.
#[test]
fn a_folder_a_standard_user_made_is_refused() {
    let machine = Machine::new("own");
    let own = |folder: &File| paths::verify_descriptor(folder, accepts_private_folder);
    std::fs::create_dir(machine.users()).unwrap();
    assert!(create(&machine.open(), SID, &own).is_err());
    assert!(!machine.user().exists());
}

/// Settings that managed would still move into the account's folder are never
/// hidden behind an empty folder or new defaults.
#[test]
fn an_account_whose_single_user_settings_were_not_moved_is_refused() {
    const OTHER: &str = "S-1-5-21-111-222-333-1002";
    let machine = Machine::new("single-user");
    let pending = || require_no_import(&machine.open(), SID);
    let write = |name: &str, bytes: &[u8]| std::fs::write(machine.0.join(name), bytes).unwrap();

    // Settings with no recorded account belong to nobody.
    write("profiles.json", b"{}");
    assert!(pending().is_ok());
    write(SINGLE_USER, OTHER.as_bytes());
    assert!(pending().is_ok());

    for owner in [
        SID.to_owned(),
        format!("\u{feff}{}\r\n", SID.to_lowercase()),
    ] {
        write(SINGLE_USER, owner.as_bytes());
        assert_eq!(pending().unwrap_err().to_string(), NOT_IMPORTED);
    }
    // Any one of the documents is enough, and none leaves nothing to move.
    std::fs::remove_file(machine.0.join("profiles.json")).unwrap();
    assert!(pending().is_ok());
    for name in SINGLE_USER_DOCUMENTS {
        write(name, b"{}");
        assert!(pending().is_err(), "{name}");
        std::fs::remove_file(machine.0.join(name)).unwrap();
    }

    // Managed's marker says it has moved them; it leaves the originals.
    write("manual-overrides.json", b"{}");
    assert_eq!(machine.create().unwrap_err().to_string(), NOT_IMPORTED);
    assert!(!machine.users().exists());
    std::fs::create_dir_all(machine.user()).unwrap();
    assert!(pending().is_err());
    std::fs::write(machine.user().join(IMPORTED), b"migrated").unwrap();
    assert!(pending().is_ok());
}
