//! A user who returns after another one, over real writer locks: each store
//! holds its user's `configuration.writer-lock` for as long as anything keeps
//! it, so a second store of that user could not open (`StoreCache`).
use super::tfc_cancel_retry::{caller, console, limit, opens, plug_in, refused_unplug};
use super::tfc_release::{policy_and_enable, scoped_rig_with, writes};
use super::*;
use crate::installed::readiness::thermal_mutation::StoreCache;
use crate::installed::readiness::thermal_native::ProtectedFiles;
use openblade_domain::thermal_mutation::{Destination, Preset, Progress};
use std::path::PathBuf;
use std::sync::Weak;

/// A private directory under the temporary one, for one user or the machine.
pub(super) struct PrivateRoot(PathBuf);
impl PrivateRoot {
    fn new() -> Arc<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!(
            "openblade-user-switch-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let root = Self(std::env::temp_dir().join(name));
        let _ = std::fs::remove_dir_all(&root.0);
        std::fs::create_dir_all(&root.0).unwrap();
        Arc::new(root)
    }
    /// The protected files of the directory, whose writer lock is real. Only
    /// the security descriptors are not checked.
    pub(super) fn files(&self) -> io::Result<ProtectedFiles> {
        use std::os::windows::fs::OpenOptionsExt;
        let root = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS)
            .open(&self.0)?;
        ProtectedFiles::injected(root, Arc::new(|_| Ok(())))
    }
}
impl Drop for PrivateRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One user's files beside the machine's journal, as `CustodialFiles` has
/// them, every one of them real.
struct OnDisk {
    user: ProtectedFiles,
    machine: Arc<ProtectedFiles>,
}
impl OnDisk {
    fn holder(&self, name: &str) -> &ProtectedFiles {
        if name.starts_with(CUSTODY_JOURNAL) {
            &self.machine
        } else {
            &self.user
        }
    }
}
impl Files for OnDisk {
    fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        self.holder(name).read(name)
    }
    fn replace(&self, name: &str, expected: Option<&[u8]>, bytes: &[u8]) -> io::Result<()> {
        self.holder(name).replace(name, expected, bytes)
    }
}

/// Two users of one machine, and the cache that serves them.
struct Disk {
    machine: Arc<ProtectedFiles>,
    users: [(&'static str, Arc<PrivateRoot>); 2],
    stores: StoreCache,
    // The machine's directory outlives the files opened in it.
    _root: Arc<PrivateRoot>,
}
const A: usize = 0;
const B: usize = 1;
impl Disk {
    fn new() -> Self {
        let root = PrivateRoot::new();
        Self {
            machine: Arc::new(root.files().unwrap()),
            users: [(SID, PrivateRoot::new()), (SECOND_SID, PrivateRoot::new())],
            stores: StoreCache::default(),
            _root: root,
        }
    }
    fn select(&self, user: usize) -> io::Result<Arc<Storage>> {
        let (sid, root) = &self.users[user];
        self.stores.select(sid, || {
            let files = OnDisk {
                user: root.files()?,
                machine: self.machine.clone(),
            };
            Storage::open(Box::new(files), sid)
        })
    }
    fn path(&self, user: usize, name: &str) -> PathBuf {
        self.users[user].1.0.join(name)
    }
}
/// One row of a performance request that submits nothing.
fn journal(storage: &Storage, n: u32, progress: Progress) -> io::Result<()> {
    use sha2::Digest;
    let none = None::<crate::installed::readiness::thermal_storage::Override>;
    let intent = sha2::Sha256::digest(serde_json::to_vec(&none).unwrap());
    storage.record(
        &format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}"),
        &"a".repeat(64),
        Destination::Preset(Preset::Balanced),
        &format!("{intent:x}"),
        &none,
        43,
        7,
        progress,
        Instant::now() + Duration::from_secs(1),
    )
}
fn journal_two_rows(storage: &Storage, n: u32) -> io::Result<()> {
    journal(storage, n, Progress::Prepared)?;
    journal(storage, n, Progress::KnownNotSubmitted)
}

#[test]
fn a_returning_user_gets_the_store_that_something_still_holds() {
    let disk = Disk::new();
    let held = disk.select(A).unwrap();
    disk.select(B).unwrap();
    // The system refuses a second store of that user, whoever asks.
    let refused = disk.users[A].1.files().err().unwrap();
    assert_eq!(refused.raw_os_error(), Some(32));
    let again = disk.select(A).unwrap();
    assert!(Arc::ptr_eq(&held, &again));
    // Both users write over what the other one journaled meanwhile.
    journal_two_rows(&again, 1).unwrap();
    let other = disk.select(B).unwrap();
    journal_two_rows(&other, 2).unwrap();
    journal_two_rows(&disk.select(A).unwrap(), 3).unwrap();
    assert!(!held.pending());
}
#[test]
fn a_store_that_nothing_holds_is_opened_again() {
    let disk = Disk::new();
    let first = Arc::downgrade(&disk.select(A).unwrap());
    disk.select(B).unwrap();
    assert_eq!(first.strong_count(), 0);
    disk.users[A].1.files().unwrap();
    // Nothing stays behind for the users who are gone.
    assert_eq!(disk.stores.earlier_for_tests(), 0);
    let held = disk.select(A).unwrap();
    for _ in 0..3 {
        disk.select(B).unwrap();
        assert_eq!(disk.stores.earlier_for_tests(), 1);
        assert!(Arc::ptr_eq(&held, &disk.select(A).unwrap()));
        assert_eq!(disk.stores.earlier_for_tests(), 0);
    }
}
/// A row left open refuses the other user too, and the job that wrote it
/// still settles it after its user returned.
#[test]
fn a_return_loses_no_row_that_is_still_to_settle() {
    let disk = Disk::new();
    let held = disk.select(A).unwrap();
    journal(&held, 1, Progress::Prepared).unwrap();
    let other = disk.select(B).unwrap();
    assert!(other.pending());
    journal_two_rows(&other, 2).unwrap_err();
    assert!(disk.select(A).unwrap().pending());
    journal(&held, 1, Progress::KnownNotSubmitted).unwrap();
    assert!(!held.pending());
    journal_two_rows(&disk.select(B).unwrap(), 3).unwrap();
}
/// Managed activates a returning user with the saved settings alone
/// (ServiceControlRuntime.cs 1456-1487), whether or not anything held the
/// store.
#[test]
fn a_returning_user_finds_the_saved_settings_alone() {
    const TEMPORARY: u8 = 0;
    const PERSISTENT: u8 = 1;
    for held in [false, true] {
        for lifetime in [TEMPORARY, PERSISTENT] {
            let disk = Disk::new();
            let store = disk.select(A).unwrap();
            let request = serde_json::from_value(value(2, lifetime)).unwrap();
            store.save(Some(request), 0).unwrap();
            assert!(saved_desired(&store, 0).unwrap().is_some());
            let store = held.then_some(store);
            disk.select(B).unwrap();
            let again = disk.select(A).unwrap();
            assert!(store.is_none_or(|store| Arc::ptr_eq(&store, &again)));
            let found = saved_desired(&again, 0).unwrap();
            assert_eq!(found.is_some(), lifetime == PERSISTENT, "{held}");
        }
    }
}
/// A store that does not open leaves the one in use, whichever user's it is.
#[test]
fn a_store_that_does_not_open_replaces_nothing() {
    const RECOVERY: &str = "manual-overrides.json.pending";
    let disk = Disk::new();
    let held = disk.select(A).unwrap();
    std::fs::write(disk.path(B, RECOVERY), b"{}").unwrap();
    disk.select(B).err().unwrap();
    assert!(Arc::ptr_eq(&held, &disk.select(A).unwrap()));
    journal_two_rows(&held, 1).unwrap();
    std::fs::remove_file(disk.path(B, RECOVERY)).unwrap();
    let other = disk.select(B).unwrap();
    journal_two_rows(&other, 2).unwrap();
    // The returning user's store is read as strictly as a new one.
    std::fs::write(disk.path(A, RECOVERY), b"{}").unwrap();
    disk.select(A).err().unwrap();
    journal_two_rows(&disk.select(B).unwrap(), 3).unwrap();
    std::fs::remove_file(disk.path(A, RECOVERY)).unwrap();
    assert!(Arc::ptr_eq(&held, &disk.select(A).unwrap()));
    journal_two_rows(&held, 4).unwrap();
}

/// A rig that serves both users, each store under its own real writer lock.
/// Nothing of the test holds the first user's store.
struct TwoUsers {
    r: Rig,
    first: Weak<Storage>,
    files: [MemoryFiles; 2],
}
impl std::ops::Deref for TwoUsers {
    type Target = Rig;
    fn deref(&self) -> &Rig {
        &self.r
    }
}
fn two_users() -> TwoUsers {
    let files = [(); 2].map(|()| {
        let mut files = MemoryFiles::default();
        files.profiles(1);
        files.commit_configuration();
        files.root = Some(PrivateRoot::new());
        files
    });
    let mut r = scoped_rig_with(files[A].clone());
    *r.custody.origin_for_fan.lock().unwrap() = Some(r.origin.clone());
    let custody = r.custody.clone();
    r.runtime
        .read_cleanup(move |passed, scope| capture_cleanup(custody.clone(), passed, scope));
    *r.custody.second_user.lock().unwrap() = Some(files[B].clone());
    let other = Storage::open(Box::new(MemoryFiles::default()), SID).unwrap();
    let first = Arc::downgrade(&std::mem::replace(&mut r.storage, other));
    TwoUsers { r, first, files }
}
impl TwoUsers {
    /// `request` from `sid` at the console.
    async fn send(&self, sid: &str, request: Value) -> Value {
        let session = if sid == SID { 7 } else { 8 };
        console(self, session, sid);
        self.request_as(request, caller(session), sid).await
    }
    /// A performance request, which leaves nothing of its own behind that
    /// holds a store.
    async fn performance(&self, n: u32, sid: &str, value: Value) -> Value {
        let id = format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}");
        let request =
            json!({"operation":"setPerformanceOverride","version":95,"requestId":id,"value":value});
        self.send(sid, request).await["result"].clone()
    }
    /// The first user returns to a store that something still holds.
    async fn first_returns(&self, n: u32) {
        assert_eq!(opens(self), [SECOND_SID]);
        assert_ne!(self.first.strong_count(), 0);
        let reply = self.performance(n, SID, value(1, 1)).await;
        assert_eq!(reply["status"], 1, "{reply}");
        assert_eq!(opens(self), [SECOND_SID]);
        assert_ne!(self.first.strong_count(), 0);
    }
}

#[tokio::test]
async fn a_user_returns_beside_the_notice_of_a_released_charge() {
    let r = two_users();
    policy_and_enable(&r, 1200).await;
    refused_unplug(&r).await;
    r.custody.fresh_refuse.store(false, Ordering::Release);
    plug_in(&r);
    r.performance(1202, SECOND_SID, value(1, 1)).await;
    r.first_returns(1204).await;
    r.stop().await;
}
#[tokio::test]
async fn a_user_returns_beside_the_view_of_a_battery_change() {
    let r = two_users();
    r.get().await;
    assert_eq!(limit(&r, 1210, SID, 70).await["status"], 1);
    r.performance(1212, SECOND_SID, value(1, 1)).await;
    r.first_returns(1214).await;
    // The view follows the last battery change, so the second user's store is
    // the held one now.
    assert_eq!(limit(&r, 1216, SECOND_SID, 60).await["status"], 1);
    for n in [1218, 1222] {
        for (n, sid) in [(n, SID), (n + 2, SECOND_SID)] {
            let reply = r.performance(n, sid, value(1, 1)).await;
            assert_eq!(reply["status"], 1, "{reply}");
        }
    }
    r.stop().await;
}
#[tokio::test]
async fn a_user_returns_beside_a_settled_fan_change() {
    let r = two_users();
    r.get().await;
    r.performance(1228, SID, value(1, 1)).await;
    let reply = r.send(SID, fan_request(1230, Some(0), 3000)).await;
    assert_eq!(reply["result"]["status"], 1, "{reply}");
    r.performance(1232, SECOND_SID, value(1, 1)).await;
    r.first_returns(1234).await;
    r.stop().await;
}
/// A write in doubt stays in doubt for both users, and is not replayed for
/// the one who returns to it.
#[tokio::test]
async fn a_user_returns_beside_a_write_that_nobody_waited_for() {
    const DOUBT: &str = "A thermal command may have been submitted.";
    let r = two_users();
    r.get().await;
    let release = Arc::new(AtomicBool::new(false));
    r.port.state.lock().unwrap().held_write = Some((1, release.clone()));
    {
        // The client leaves while the first write is under way.
        let left = r.performance(1240, SID, value(2, 1));
        tokio::pin!(left);
        let entered = async {
            while writes(&r) == 0 {
                tokio::task::yield_now().await;
            }
        };
        tokio::select! {
            _ = &mut left => panic!("held mutation completed"),
            entered = tokio::time::timeout(HANG_GUARD, entered) => entered.unwrap(),
        }
    }
    release.store(true, Ordering::Release);
    let first = r.first.upgrade().unwrap();
    for (n, sid) in [(1242, SECOND_SID), (1244, SID), (1246, SECOND_SID)] {
        let refused = r.performance(n, sid, value(1, 1)).await;
        assert_eq!(refused["status"], 2, "{refused}");
        let message = refused["message"].as_str().unwrap();
        assert!(message.starts_with(DOUBT), "{message}");
        assert!(first.pending());
    }
    assert_eq!(writes(&r), 1);
    r.stop().await;
}
#[tokio::test]
async fn a_second_user_whose_store_does_not_open_changes_nothing() {
    const RECOVERY: &str = "manual-overrides.json.pending";
    let r = two_users();
    r.get().await;
    assert_eq!(limit(&r, 1260, SID, 70).await["status"], 1);
    let before = writes(&r);
    r.files[B].put(RECOVERY, json!({}));
    let refused = r.performance(1262, SECOND_SID, value(2, 1)).await;
    assert_eq!(refused["status"], 2, "{refused}");
    assert_eq!(writes(&r), before);
    r.first_returns(1264).await;
    r.stop().await;
}
/// A Stop hands back the fans of a user who returned, through the one store
/// that user ever had.
#[tokio::test]
async fn a_stop_returns_the_fans_of_a_user_who_came_back() {
    let r = two_users();
    r.get().await;
    assert_eq!(limit(&r, 1270, SID, 70).await["status"], 1);
    r.performance(1272, SECOND_SID, value(1, 1)).await;
    r.first_returns(1274).await;
    let manual = r.send(SID, fan_request(1276, Some(1), 3000)).await;
    assert_eq!(manual["result"]["status"], 1, "{manual}");
    let first = r.first.upgrade().unwrap();
    assert!(first.outstanding_fan());
    r.origin.stop();
    r.stop().await;
    assert!(!first.outstanding_fan() && !first.pending());
    assert_eq!(r.port.state.lock().unwrap().fans, [0; 2]);
    assert_eq!(fan_rows(&r).last().unwrap()["user_sid"], SID);
}
/// A Stop while the second user is served needs nothing of the first one's.
#[tokio::test]
async fn a_stop_beside_a_held_store_of_another_user_is_clean() {
    let r = two_users();
    r.get().await;
    assert_eq!(limit(&r, 1280, SID, 70).await["status"], 1);
    r.performance(1282, SECOND_SID, value(1, 1)).await;
    assert_ne!(r.first.strong_count(), 0);
    let before = writes(&r);
    r.stop().await;
    assert_eq!(writes(&r), before);
}
