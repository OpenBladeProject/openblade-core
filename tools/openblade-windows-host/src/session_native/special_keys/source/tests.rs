//! The binding file's reader over a scripted disk, and over a real temporary
//! file for the disk adapter. No test reaches the user's preferences.
use std::{
    cell::RefCell,
    fs,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::{Duration, Instant, SystemTime},
};

use openblade_domain::special_keys::{ActionKind, Slot};
use openblade_platform_windows::agent_diagnostics::SpecialKeysNotice as Notice;
use tokio::sync::watch;

use super::{Bound, DiskFile, File, MAXIMUM_RETRY, Outcome, POLL, Poller, Read, Signature};
use crate::session_native::special_keys::bindings::{MAXIMUM_BYTES, Unreadable};
use crate::session_native::special_keys::read_bindings;

const DISABLE_M2: &str = r#"{"specialKeyBindings":[{"slot":"M2","action":{"kind":"Disabled"}}]}"#;
const SHORTCUT_M1: &str = r#"{"specialKeyBindings":[{"slot":"M1","action":{"kind":"KeyboardShortcut","value":"Ctrl+M"}}]}"#;

/// A disk the test edits between polls.
#[derive(Default)]
struct Disk {
    content: Option<Vec<u8>>,
    version: u64,
    broken: bool,
    /// How many times the bytes were actually read.
    reads: u32,
}

impl Disk {
    fn write(&mut self, content: &str) {
        self.content = Some(content.as_bytes().to_vec());
        self.version += 1;
    }
}

struct Scripted(Rc<RefCell<Disk>>);

impl File for Scripted {
    fn read(&mut self, known: Option<Signature>) -> Result<Option<Read>, Unreadable> {
        let mut disk = self.0.borrow_mut();
        if disk.broken {
            return Err(Unreadable);
        }
        let Some(content) = disk.content.clone() else {
            return Ok(None);
        };
        let signature = (
            content.len() as u64,
            SystemTime::UNIX_EPOCH + Duration::from_secs(disk.version),
        );
        if known == Some(signature) {
            return Ok(Some(Read {
                signature,
                content: None,
            }));
        }
        disk.reads += 1;
        Ok(Some(Read {
            signature,
            content: Some(content),
        }))
    }
}

fn rig() -> (Rc<RefCell<Disk>>, Arc<Bound>, Poller<Scripted>) {
    let disk = Rc::new(RefCell::new(Disk::default()));
    let bound = Arc::new(Bound::default());
    let poller = Poller::new(Scripted(Rc::clone(&disk)), Arc::clone(&bound));
    (disk, bound, poller)
}

fn kind(bound: &Bound, slot: Slot) -> ActionKind {
    bound.current().action(slot).kind
}

#[test]
fn a_missing_file_is_every_slot_default_and_is_not_a_failure() {
    let (_disk, bound, mut poller) = rig();
    let now = Instant::now();
    assert_eq!(poller.poll(now), Outcome::Quiet);
    for slot in Slot::ALL {
        assert_eq!(kind(&bound, slot), ActionKind::Default);
    }
    // Default M3 and M5 are the keys the driver mode keeps.
    assert!(bound.overrides(Slot::M3) && bound.overrides(Slot::M5));
    assert!(!bound.overrides(Slot::M1) && !bound.overrides(Slot::M4));
}

#[test]
fn a_changed_file_replaces_the_bindings_and_an_unchanged_one_is_not_read_again() {
    let (disk, bound, mut poller) = rig();
    let mut now = Instant::now();
    disk.borrow_mut().write(DISABLE_M2);
    assert_eq!(poller.poll(now), Outcome::Quiet);
    assert_eq!(kind(&bound, Slot::M2), ActionKind::Disabled);
    assert!(bound.overrides(Slot::M2));
    assert_eq!(disk.borrow().reads, 1);

    // The poll interval has not passed, and then the file has not changed.
    assert_eq!(poller.wait(now), POLL);
    assert_eq!(poller.poll(now), Outcome::Quiet);
    now += POLL;
    assert_eq!(poller.poll(now), Outcome::Quiet);
    assert_eq!(disk.borrow().reads, 1);

    disk.borrow_mut().write(SHORTCUT_M1);
    now += POLL;
    assert_eq!(poller.poll(now), Outcome::Quiet);
    assert_eq!(disk.borrow().reads, 2);
    assert_eq!(kind(&bound, Slot::M2), ActionKind::Default);
    assert_eq!(kind(&bound, Slot::M1), ActionKind::KeyboardShortcut);
    assert!(bound.overrides(Slot::M1) && !bound.overrides(Slot::M2));

    // A deleted file is the defaults again.
    disk.borrow_mut().content = None;
    now += POLL;
    assert_eq!(poller.poll(now), Outcome::Quiet);
    assert_eq!(kind(&bound, Slot::M1), ActionKind::Default);
}

#[test]
fn a_corrupt_file_keeps_the_last_bindings_and_reports_once_with_a_backoff() {
    let (disk, bound, mut poller) = rig();
    let mut now = Instant::now();
    disk.borrow_mut().write(DISABLE_M2);
    poller.poll(now);
    disk.borrow_mut().write("{ not json");
    now += POLL;
    assert_eq!(poller.poll(now), Outcome::Failed);
    // Nothing is read before the retry is due, however often the loop asks.
    let reads = disk.borrow().reads;
    for _ in 0..3 {
        assert_eq!(poller.poll(now), Outcome::Quiet);
    }
    assert_eq!(disk.borrow().reads, reads, "a poll before the retry reads");
    assert_eq!(
        kind(&bound, Slot::M2),
        ActionKind::Disabled,
        "last bindings stay"
    );
    // Retried after 1 s, 2 s, 4 s, 8 s, 16 s, then every 30 s; reported once.
    let mut waits = Vec::new();
    for _ in 0..7 {
        waits.push(poller.wait(now));
        now += poller.wait(now);
        assert_eq!(poller.poll(now), Outcome::Quiet);
    }
    assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30].map(Duration::from_secs));
    assert_eq!(MAXIMUM_RETRY, Duration::from_secs(30));
    // The file is fixed: read again at the next retry, the failure run is over.
    disk.borrow_mut().write(SHORTCUT_M1);
    now += poller.wait(now);
    assert_eq!(poller.poll(now), Outcome::Quiet);
    assert_eq!(kind(&bound, Slot::M1), ActionKind::KeyboardShortcut);
    assert_eq!(poller.wait(now), POLL);
    // The next failure is reported again.
    disk.borrow_mut().write("[");
    now += POLL;
    assert_eq!(poller.poll(now), Outcome::Failed);
}

#[test]
fn an_unreadable_disk_and_an_oversize_file_fail_without_losing_the_bindings() {
    let (disk, bound, mut poller) = rig();
    let mut now = Instant::now();
    disk.borrow_mut().write(DISABLE_M2);
    poller.poll(now);
    disk.borrow_mut().broken = true;
    now += POLL;
    assert_eq!(poller.poll(now), Outcome::Failed);
    disk.borrow_mut().broken = false;
    // The read that failed is repeated even though the file never changed.
    now += poller.wait(now);
    assert_eq!(poller.poll(now), Outcome::Quiet);
    assert_eq!(kind(&bound, Slot::M2), ActionKind::Disabled);

    let oversize = format!("{{}}{}", " ".repeat(MAXIMUM_BYTES as usize));
    disk.borrow_mut().write(&oversize);
    now += POLL;
    assert_eq!(poller.poll(now), Outcome::Failed);
    assert_eq!(kind(&bound, Slot::M2), ActionKind::Disabled);
}

#[test]
fn the_disk_file_reads_a_real_file_and_reports_what_it_cannot_read() {
    let directory = std::env::temp_dir().join(format!(
        "openblade-special-keys-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join("preferences.json");
    let mut file = DiskFile(path.clone());
    assert!(matches!(file.read(None), Ok(None)));

    fs::write(&path, DISABLE_M2).unwrap();
    let first = file.read(None).unwrap().unwrap();
    assert_eq!(first.content.as_deref(), Some(DISABLE_M2.as_bytes()));
    let again = file.read(Some(first.signature)).unwrap().unwrap();
    assert!(again.content.is_none() && again.signature == first.signature);

    fs::write(&path, vec![b' '; MAXIMUM_BYTES as usize + 1]).unwrap();
    assert!(file.read(None).is_err());

    // A directory where the file should be is a failed read, not a missing file.
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert!(file.read(None).is_err());
    fs::remove_dir_all(&directory).unwrap();
}

/// Marks that the reader thread has ended: the poller, which the thread owns,
/// is dropped when the thread returns.
struct Ended(Arc<AtomicBool>);

impl Drop for Ended {
    fn drop(&mut self) {
        self.0.store(true, SeqCst);
    }
}

// `Scripted` holds an `Rc`, which a thread cannot own; the thread tests use
// this `Send` file over a mutex-shared script instead.
struct SharedFile {
    content: Arc<std::sync::Mutex<Option<Vec<u8>>>>,
    gate: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    _ended: Ended,
}

impl File for SharedFile {
    fn read(&mut self, _known: Option<Signature>) -> Result<Option<Read>, Unreadable> {
        // Block while the gate is closed: a disk that does not answer.
        let (lock, condition) = &*self.gate;
        let mut open = lock.lock().unwrap();
        while !*open {
            open = condition.wait(open).unwrap();
        }
        drop(open);
        let content = self.content.lock().unwrap().clone();
        Ok(content.map(|content| Read {
            signature: (content.len() as u64, SystemTime::UNIX_EPOCH),
            content: Some(content),
        }))
    }
}

struct Shared {
    content: Arc<std::sync::Mutex<Option<Vec<u8>>>>,
    gate: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
    ended: Arc<AtomicBool>,
    bound: Arc<Bound>,
    notices: Arc<std::sync::Mutex<Vec<Notice>>>,
}

impl Shared {
    fn new(open: bool) -> (Self, Poller<SharedFile>) {
        let content = Arc::new(std::sync::Mutex::new(None));
        let gate = Arc::new((std::sync::Mutex::new(open), std::sync::Condvar::new()));
        let ended = Arc::new(AtomicBool::new(false));
        let bound = Arc::new(Bound::default());
        let poller = Poller::new(
            SharedFile {
                content: Arc::clone(&content),
                gate: Arc::clone(&gate),
                _ended: Ended(Arc::clone(&ended)),
            },
            Arc::clone(&bound),
        );
        (
            Self {
                content,
                gate,
                ended,
                bound,
                notices: Arc::default(),
            },
            poller,
        )
    }

    fn open(&self) {
        *self.gate.0.lock().unwrap() = true;
        self.gate.1.notify_all();
    }

    async fn ended(&self) {
        for _ in 0..200 {
            if self.ended.load(SeqCst) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the reader thread did not end");
    }
}

fn reader(
    poller: Poller<SharedFile>,
    shared: &Shared,
    retire: Duration,
) -> (
    watch::Sender<bool>,
    watch::Sender<bool>,
    impl Future<Output = std::io::Result<()>> + use<>,
) {
    let (stop, stopped) = watch::channel(false);
    let (retired, retired_rx) = watch::channel(false);
    let notices = Arc::clone(&shared.notices);
    let future = read_bindings(
        poller,
        stopped,
        retired_rx,
        move |notice| notices.lock().unwrap().push(notice),
        retire,
    );
    (stop, retired, future)
}

#[tokio::test]
async fn the_reader_loads_the_file_and_ends_with_the_agent() {
    let (shared, poller) = Shared::new(true);
    *shared.content.lock().unwrap() = Some(DISABLE_M2.as_bytes().to_vec());
    let (stop, _retired, future) = reader(poller, &shared, Duration::from_secs(5));
    let handle = tokio::spawn(future);
    for _ in 0..200 {
        if shared.bound.overrides(Slot::M2) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(shared.bound.overrides(Slot::M2));
    stop.send(true).unwrap();
    handle.await.unwrap().unwrap();
    // The thread is joined before the role returns: nothing keeps polling.
    assert!(shared.ended.load(SeqCst));
}

#[tokio::test]
async fn the_reader_ends_when_the_transport_retires_it() {
    let (shared, poller) = Shared::new(true);
    let (_stop, retired, future) = reader(poller, &shared, Duration::from_secs(5));
    let handle = tokio::spawn(future);
    tokio::time::sleep(Duration::from_millis(50)).await;
    retired.send(true).unwrap();
    handle.await.unwrap().unwrap();
    assert!(shared.ended.load(SeqCst));
}

#[tokio::test]
async fn a_failing_file_is_reported_once_by_the_reader() {
    let (shared, poller) = Shared::new(true);
    *shared.content.lock().unwrap() = Some(b"{ broken".to_vec());
    let (stop, _retired, future) = reader(poller, &shared, Duration::from_secs(5));
    let handle = tokio::spawn(future);
    for _ in 0..200 {
        if !shared.notices.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    stop.send(true).unwrap();
    handle.await.unwrap().unwrap();
    assert_eq!(
        *shared.notices.lock().unwrap(),
        [Notice::BindingsUnreadable]
    );
    // The bindings stayed at their defaults.
    assert!(!shared.bound.overrides(Slot::M2));
}

#[tokio::test]
async fn a_reader_stuck_in_a_read_is_released_without_waiting_for_the_disk() {
    let (shared, poller) = Shared::new(false);
    let (stop, _retired, future) = reader(poller, &shared, Duration::from_millis(100));
    let handle = tokio::spawn(future);
    tokio::time::sleep(Duration::from_millis(50)).await;
    stop.send(true).unwrap();
    // The stop is answered within the retire budget, though the read is stuck.
    let error = handle.await.unwrap().unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    assert!(!shared.ended.load(SeqCst));
    // When the disk finally answers, the thread sees the stop and ends alone.
    shared.open();
    shared.ended().await;
}
