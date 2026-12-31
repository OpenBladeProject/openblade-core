//! The order `Storage::open_with` answers in when it writes no migration, on
//! every lane: the aggregate, then the override document, then the journal.

use super::super::thermal_mutation::{fatal_admission, is_fatal_admission};
use super::{Files, Storage, is_configuration_refused};
use std::{
    collections::BTreeMap,
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

const SID: &str = "S-1-5-21-111-222-333-1001";
const JOURNAL: &str = "thermal-mutation.journal";
const STAGE: &str = "thermal-mutation.journal.pending";
const REFUSED: &str = "OpenBlade preserved an unsupported or invalid configuration. Thermal settings are read-only until the service restarts with a valid configuration.";

/// In-memory files that fail the journal read as an owner-binding failure
/// does (fatally), or count the journal reads, which authenticate rows and
/// may publish a roll.
#[derive(Default)]
struct Memory {
    bytes: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    fatal_journal: bool,
    /// A file whose read fails.
    unreadable: Option<&'static str>,
    journal_reads: Arc<AtomicUsize>,
}

impl Memory {
    /// A lone profile that declares a schema: incomplete to every lane.
    fn refused() -> Self {
        let files = Self::default();
        files.put("profiles.json", br#"{"schemaVersion":24}"#);
        files
    }
    fn put(&self, name: &str, bytes: &[u8]) {
        self.bytes
            .lock()
            .unwrap()
            .insert(name.into(), bytes.to_vec());
    }
}

impl Files for Memory {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        if name == JOURNAL {
            self.journal_reads.fetch_add(1, Ordering::AcqRel);
            if self.fatal_journal {
                return Err(fatal_admission("journal owner binding failed"));
            }
        }
        if self.unreadable == Some(name) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(self.bytes.lock().unwrap().get(name).cloned())
    }
    fn replace(&self, name: &str, _expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        self.put(name, bytes);
        Ok(())
    }
}

/// A refused aggregate is answered as one whatever the override document and
/// the journal beside it hold. Only fatal journal evidence, such as a failed
/// owner binding, fails the open, as it does beside a valid one.
#[test]
fn a_refused_aggregate_is_answered_before_the_override_or_the_journal() {
    let files = Memory {
        fatal_journal: true,
        ..Memory::refused()
    };
    let error = Storage::open(Box::new(files), SID).err().unwrap();
    assert!(is_fatal_admission(&error));

    for (name, bytes) in [
        (JOURNAL, &b"not a journal\n"[..]),
        (
            "manual-overrides.json",
            &br#"{"schemaVersion":10,"overrides":{"performance":null,"fans":null,"lighting":{"effect":0}}}"#[..],
        ),
    ] {
        let files = Memory::refused();
        files.put(name, bytes);
        let error = Storage::open(Box::new(files), SID).err().unwrap();
        assert_eq!(error.to_string(), REFUSED, "{name}");
    }
}

/// Production's open keeps a refused store for the status and the Service's
/// own cleanups, with its journal, and it stores nothing even once the file
/// that was refused is gone. A journal it cannot read, or one with a stage no
/// one published, is a doubt that fences it.
#[test]
fn a_refused_store_opens_with_its_journal() {
    let open = |files| Storage::open_with(Box::new(files), SID, str::eq_ignore_ascii_case).unwrap();
    for (name, unreadable, stage) in [
        ("read", None, None),
        ("unreadable", Some(JOURNAL), None),
        ("invalid", None, Some((JOURNAL, &b"not a journal\n"[..]))),
        ("staged", None, Some((STAGE, &b"{}"[..]))),
        ("unreadable stage", Some(STAGE), None),
    ] {
        let files = Memory {
            unreadable,
            ..Memory::refused()
        };
        if let Some((file, bytes)) = stage {
            files.put(file, bytes);
        }
        let reads = files.journal_reads.clone();
        let storage = open(files);
        assert!(storage.refused(), "{name}");
        assert_eq!(storage.pending(), name != "read", "{name}");
        // No record of a change was lost.
        assert!(!storage.journal_held(), "{name}");
        #[cfg(all(
            feature = "service-hyperboost-v1",
            feature = "service-profile-triggers-v1"
        ))]
        assert_eq!(storage.ownership_unknown(), name != "read", "{name}");
        if name == "read" {
            assert_eq!(reads.load(Ordering::Acquire), 1);
        }
    }
    // Beside a valid configuration a stage still refuses the open.
    let staged = Memory::default();
    staged.put(STAGE, b"{}");
    assert!(Storage::open_with(Box::new(staged), SID, str::eq_ignore_ascii_case).is_err());

    let files = Memory::refused();
    let bytes = files.bytes.clone();
    let storage = open(files);
    bytes.lock().unwrap().clear();
    assert!(storage.save(None, 0).is_err());
    #[cfg(feature = "service-fan-mutation-v2")]
    assert!(storage.save_fan(None, None, 0).is_err());
    #[cfg(feature = "service-lighting-v1")]
    assert!(storage.save_lighting(None, 0).is_err());
    assert!(bytes.lock().unwrap().is_empty());
    assert!(
        !Storage::open(Box::new(Memory::default()), SID)
            .unwrap()
            .refused()
    );
}

/// The Automatic handback of owned fans needs whole documents: none, or ones
/// their marker commits, and no unfinished transaction.
#[test]
fn a_fan_release_refuses_documents_that_are_not_whole() {
    let files = Memory::default();
    let bytes = files.bytes.clone();
    let storage = Storage::open(Box::new(files), SID).unwrap();
    storage.verify_fan_configuration().unwrap();
    for (name, document) in [
        ("profiles.json", r#"{"schemaVersion":24}"#),
        ("battery-configuration.commit.json.recovery-required", "{}"),
    ] {
        bytes.lock().unwrap().insert(name.into(), document.into());
        assert!(storage.verify_fan_configuration().is_err(), "{name}");
        bytes.lock().unwrap().clear();
        storage.verify_fan_configuration().unwrap();
    }
}

/// A file that cannot be read says nothing about what it holds, so the next
/// request opens the store again.
#[test]
fn an_unreadable_file_is_not_a_refused_configuration() {
    for name in [
        "profiles.json",
        "battery-preferences.json",
        "battery-configuration.commit.json",
        "battery-configuration.commit.json.recovery-required",
        "manual-overrides.json",
    ] {
        let files = Memory {
            unreadable: Some(name),
            ..Memory::default()
        };
        let opened = Storage::open_with(Box::new(files), SID, str::eq_ignore_ascii_case);
        assert!(!is_configuration_refused(&opened.err().unwrap()), "{name}");
    }
}
