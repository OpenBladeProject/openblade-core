//! An owner directory on real files in a private directory under the
//! temporary directory. Only the security verifier is injected; every open,
//! rename, sharing and link rule is the system's.
use super::*;
use std::os::windows::fs::OpenOptionsExt;
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;

pub(in crate::installed) struct OwnerRoot(PathBuf);

impl OwnerRoot {
    pub(in crate::installed) fn new(tag: &str) -> Self {
        let name = format!("openblade-owner-store-{tag}-{}", std::process::id());
        let root = Self(std::env::temp_dir().join(name));
        let _ = std::fs::remove_dir_all(&root.0);
        std::fs::create_dir_all(&root.0).unwrap();
        std::fs::write(root.path("writer.lock"), b"").unwrap();
        root
    }

    pub(in crate::installed) fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// The Store over this directory, as a process that has not activated.
    pub(in crate::installed) fn store(&self) -> io::Result<Store> {
        self.store_verified(Arc::new(|_| Ok(())))
    }

    pub(in crate::installed) fn store_verified(
        &self,
        verify: crate::installed::FileVerifier,
    ) -> io::Result<Store> {
        let root = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&self.0)?;
        Store::injected(root, self.0.clone(), verify)
    }

    /// The Store of a process that activated as owner `nonce`.
    pub(in crate::installed) fn active(&self, nonce: char) -> Store {
        let mut store = self.store().unwrap();
        store.activate_injected(reservation(nonce)).unwrap();
        store
    }
}

impl Drop for OwnerRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A program that has a file open and lets go of it when the test says so.
#[cfg(feature = "service-thermal-mutation-v1")]
#[derive(Clone, Default)]
pub(in crate::installed) struct Program(Arc<std::sync::Mutex<Option<Has>>>);
#[cfg(feature = "service-thermal-mutation-v1")]
enum Has {
    Open(#[allow(dead_code)] File),
    Oplock(std::sync::mpsc::Sender<()>, std::thread::JoinHandle<()>),
}
#[cfg(feature = "service-thermal-mutation-v1")]
impl Program {
    pub(in crate::installed) fn opens(&self, path: &std::path::Path) {
        *self.0.lock().unwrap() = Some(Has::Open(File::open(path).unwrap()));
    }
    /// Opens the file so that nobody else can.
    pub(in crate::installed) fn opens_alone(&self, path: &std::path::Path) {
        let mut open = std::fs::OpenOptions::new();
        let file = open.read(true).share_mode(0).open(path).unwrap();
        *self.0.lock().unwrap() = Some(Has::Open(file));
    }
    /// Takes an oplock on the file and does not answer for it.
    pub(in crate::installed) fn holds(&self, path: &std::path::Path) {
        use std::sync::mpsc::channel;
        let (path, (taken, wait), (end, ended)) = (path.to_owned(), channel(), channel());
        let thread = std::thread::spawn(move || {
            let held = crate::windows_protected_path::oplock_tests::Oplock::attributes(&path);
            taken.send(()).unwrap();
            // A wait without a bound ends too, and fails its test.
            let _ = ended.recv_timeout(std::time::Duration::from_secs(30));
            drop(held);
        });
        wait.recv().unwrap();
        *self.0.lock().unwrap() = Some(Has::Oplock(end, thread));
    }
    pub(in crate::installed) fn closes(&self) {
        if let Some(Has::Oplock(end, thread)) = self.0.lock().unwrap().take() {
            drop(end);
            thread.join().unwrap();
        }
    }
}

impl Store {
    /// Runs `step` before every try of a replace to put its file in place, with
    /// the number of the try, from 1. Returns how many there were.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(in crate::installed) fn before_each_try(
        &mut self,
        step: impl Fn(usize) -> io::Result<()> + Send + Sync + 'static,
    ) -> Arc<std::sync::atomic::AtomicUsize> {
        let tries = Arc::<std::sync::atomic::AtomicUsize>::default();
        let seen = tries.clone();
        self.history_boundary = Some(Arc::new(move |point| {
            if point.ends_with(":replacing") {
                return step(seen.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1);
            }
            Ok(())
        }));
        tries
    }
    /// `retire_active` for a test that is not about its time. The
    /// whole Stop shares it, and a loaded computer can use up a few seconds.
    pub(in crate::installed) fn retire_unhurried(&mut self) -> io::Result<()> {
        self.retire_active(Instant::now() + std::time::Duration::from_secs(60))
    }
}

/// A first or later reservation whose epoch and nonce repeat `nonce`.
pub(in crate::installed) fn reservation(nonce: char) -> Record {
    Record {
        phase: Phase::Reserved,
        sequence: 1,
        predecessor: "0".repeat(64),
        installation: "1".repeat(32),
        epoch: nonce.to_string().repeat(32),
        artifact: format!("{}-service", "3".repeat(64)),
        process: "17:1".into(),
        nonce: nonce.to_string().repeat(64),
    }
}

/// The ends a Service can leave, as both readers judge them: here what a
/// later start finds, in NativeHandbackTests.UncleanEnds.cs what
/// Setup does.
#[derive(serde::Deserialize)]
pub(super) struct Ends {
    pub(super) cases: Vec<End>,
    journals: std::collections::BTreeMap<String, String>,
}

#[derive(serde::Deserialize)]
pub(super) struct End {
    pub(super) name: String,
    /// Each process of the generation, and whether it drained.
    pub(super) launches: Vec<(String, bool)>,
    /// The process and the phases of each owner run.
    runs: Vec<(String, String)>,
    /// Whose rows the journal holds, and which.
    journal: Vec<(String, String)>,
    /// Other files, or other bytes of these: directory, name and text. The
    /// `handoff` and `staging` folders are Setup's to read.
    #[serde(default)]
    files: Vec<(String, String, String)>,
    /// Why a later start stays recovery-only, `unreadable` when it cannot
    /// even read the history.
    pub(super) next: Option<String>,
}

impl Ends {
    pub(super) fn read() -> Self {
        serde_json::from_str(include_str!(
            "../../../../tests/data/native-unclean-ends-v1.json"
        ))
        .unwrap()
    }

    /// The rows `kind` of the owner `nonce`, as request `number`.
    pub(super) fn rows(&self, kind: &str, nonce: &str, number: usize) -> Vec<u8> {
        self.journals[kind]
            .replace("OWNER", nonce)
            .replace("REQUEST", &format!("aaaaaaaa-bbbb-cccc-dddd-{number:012}"))
            .into_bytes()
    }

    /// Writes the owner directory of `end`.
    pub(super) fn write(&self, end: &End, root: &OwnerRoot) {
        let nonce = |process: &str| digest(process.as_bytes());
        let mut last: Option<Record> = None;
        for (process, phases) in &end.runs {
            for phase in phases.split(' ') {
                let record = Record {
                    phase: crate::native_owner_record::RUN
                        .into_iter()
                        .find(|known| format!("{known:?}") == phase)
                        .unwrap(),
                    sequence: last.as_ref().map_or(1, |prior| prior.sequence + 1),
                    predecessor: last
                        .as_ref()
                        .map_or("0".repeat(64), |prior| digest(&prior.bytes())),
                    process: process.clone(),
                    nonce: nonce(process),
                    ..reservation('2')
                };
                let name = history::record_name(record.sequence);
                std::fs::write(root.path(&name), record.bytes()).unwrap();
                last = Some(record);
            }
        }
        let rows: Vec<u8> = end
            .journal
            .iter()
            .enumerate()
            .flat_map(|(at, (process, kind))| self.rows(kind, &nonce(process), at + 1))
            .collect();
        if !rows.is_empty() {
            std::fs::write(root.path("thermal-mutation.journal"), rows).unwrap();
        }
        for (_, name, text) in end.files.iter().filter(|(at, ..)| at == "owner") {
            let path = root.path(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }
}

impl End {
    /// Whether a later start cannot read what `directory` holds.
    pub(super) fn unreadable(&self, directory: &str) -> bool {
        self.next.as_deref() == Some("unreadable")
            && self.files.iter().any(|(at, ..)| at == directory)
    }
}
