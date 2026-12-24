//! `InstalledPackage::require_current` over the same real files, with a real
//! process in the place of Setup's.
use super::{super::super::*, *};
use crate::retained_process::RetainedProcessInstance;
use std::{
    os::windows::io::AsHandle,
    process::{Child, Command, Stdio},
};

/// The process that owns the start until the epoch is committed.
struct Setup(Child);
impl Setup {
    /// A command prompt, which waits for its input.
    fn new() -> Self {
        let mut command = Command::new("cmd.exe");
        let command = command.stdin(Stdio::piped()).stdout(Stdio::null());
        Self(command.spawn().unwrap())
    }
    /// Ends it, as Setup ends once it has committed.
    fn end(&mut self) {
        drop(self.0.stdin.take());
        self.0.wait().unwrap();
    }
}
impl Drop for Setup {
    fn drop(&mut self) {
        self.end();
    }
}

/// A Service that Setup started on its provisional epoch.
struct Started {
    package: InstalledPackage,
    setup: Setup,
    root: Root,
    now: Instant,
}
impl Started {
    fn new() -> Self {
        let mut root = Root::loaded("Provisional");
        let setup = Setup::new();
        let app = root.path("epoch/app");
        fs::create_dir(&app).unwrap();
        for image in root.epoch.recipe().images {
            fs::write(app.join(image.file), b"image").unwrap();
        }
        let package = InstalledPackage {
            root: root.files.parent(),
            _ancestors: Vec::new(),
            directories: vec![open_folder(&root.path("epoch")), open_folder(&app)],
            held: Vec::new(),
            commitment: Sha256::digest(&root.selected).into(),
            selection: root.selected.clone(),
            root_selection: root.selection.take().unwrap(),
            mapping: KeptRecord::new("managed-handoff.bin"),
            root_path: root.files.0.clone(),
            service_path: app.join("OpenBlade.Service.exe"),
            agent_path: app.join("OpenBlade.SessionAgent.exe"),
            denied: false,
            epoch: Epoch::parse(&root.selected).unwrap(),
            startup_owner: Some(RetainedProcessInstance::capture(setup.0.as_handle()).unwrap()),
            service_identity: Vec::new(),
            agent_identity: Vec::new(),
            #[cfg(feature = "service-fan-stop-guardian-client-v1")]
            guardian_image: None,
            service_custody: None,
            service_attempt: None,
            unprotected: true,
        };
        let now = root.now;
        let mut started = Self {
            package,
            setup,
            root,
            now,
        };
        started.require(Duration::ZERO).unwrap();
        started
    }
    /// Verifies `after` the first moment.
    fn require(&mut self, after: Duration) -> io::Result<()> {
        self.package.require_current_at(self.now + after)
    }
}

/// Setup commits and ends while somebody holds one of its records, so neither
/// the commit nor its absence can be seen. That denies nothing until the wait
/// is over.
#[test]
fn a_commit_that_is_held_when_setup_ends_is_followed_within_the_wait() {
    for name in [PHASE, COMMITTED, CURRENT] {
        for in_time in [true, false] {
            let mut started = Started::new();
            started
                .root
                .publish_all(&[PHASE, COMMITTED, CURRENT], &record("Committed"));
            let holder = started.root.sharing_nothing(name).unwrap();
            started.setup.end();
            for after in [Duration::ZERO, PROMOTION_BUDGET - TICK] {
                started.require(after).unwrap();
                // Nothing that needs a committed epoch is admitted meanwhile.
                assert!(!started.package.is_committed(), "{name}");
            }
            if !in_time {
                assert!(started.require(PROMOTION_BUDGET).is_err(), "{name}");
            }
            drop(holder);
            let after = started.require(PROMOTION_BUDGET - TICK);
            assert_eq!(after.is_ok(), in_time, "{name}: {after:?}");
            assert_eq!(started.package.is_committed(), in_time, "{name}");
            if in_time {
                let selected: [u8; 32] = Sha256::digest(record("Committed")).into();
                assert_eq!(started.package.commitment, selected, "{name}");
                started.require(PROMOTION_BUDGET * 2).unwrap();
            }
        }
    }
}

/// Every verification that reads the records asks for Setup while the epoch is
/// not committed.
#[test]
fn setups_end_without_a_commit_denies_at_once() {
    let committed = record("Committed");
    let publications = [PHASE, COMMITTED, CURRENT];
    for published in 0..publications.len() {
        let (published, missing) = publications.split_at(published);
        let mut started = Started::new();
        started.root.publish_all(published, &committed);
        started.require(Duration::ZERO).unwrap();
        started.setup.end();
        assert!(started.require(TICK).is_err(), "{published:?}");
        // The denial stays, whatever is published later.
        started.root.publish_all(missing, &committed);
        assert!(started.require(TICK).is_err(), "{published:?}");
    }
    // Nor does an earlier holder put it off once the records can be read.
    let mut started = Started::new();
    started.root.publish_all(&[PHASE, COMMITTED], &committed);
    let holder = started.root.sharing_nothing(COMMITTED).unwrap();
    started.setup.end();
    started.require(Duration::ZERO).unwrap();
    drop(holder);
    assert!(started.require(TICK).is_err());
}
