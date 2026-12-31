//! `applyOneShotLaptopControl` through the installed dispatcher on exact
//! RZ09-0581 over the scripted fixture: managed's replies, pending record
//! and published members for each control, every gate, stop-on-ambiguity
//! and the read-only reconciliation, before and after a restart.
use super::*;
use crate::discovery::performance::mutation_fixture::OneShotFault;

/// The record's name in the rig's files (`laptop_pending_store`).
pub(super) const RECORD: &str = "laptop-control-pending.json";
const IDENTITY: &str = "RZ09-0581|1532:02E0";
/// The owner nonce of every run, unless a test names another.
const OWNER: &str = "7777777777777777777777777777777777777777777777777777777777777777";
const LATER_OWNER: &str = "8888888888888888888888888888888888888888888888888888888888888888";

const ACTIVE_USER: &str = "The active interactive Windows user is required.";
const UNAVAILABLE: &str = "This laptop control is unavailable right now.";
const AUTHORITY_CHANGED: &str = "Laptop-control write authority changed before submission.";
const NOT_APPLIED: &str = "The laptop control was not applied.";
const INDETERMINATE: &str =
    "The laptop-control write is unconfirmed: The laptop control may or may not have been applied.";
const MISACKNOWLEDGED: &str = "The laptop-control write is unconfirmed: The acknowledged payload did not match the admitted command response.";
const MISMATCH: &str = "The laptop control did not match the requested setting.";
const PENDING: &str =
    "OpenBlade must read the pending laptop-control state before further control writes.";
const MICROPHONE_INDETERMINATE: &str = "The microphone mute indicator update is unconfirmed: The laptop control may or may not have been applied.";
const MICROPHONE_MISACKNOWLEDGED: &str = "The microphone mute indicator update is unconfirmed: The acknowledged payload did not match the admitted command response.";
const RECONCILED: &str = "Laptop-control state was read. An unconfirmed request will not be replayed automatically; use its explicit control to request it again.";
const RECOVERED: &str = "Laptop-control recovery was read and reconciled without writes. Unconfirmed intent will not be replayed automatically; use the explicit laptop control to request it again.";
const IDENTITY_MISMATCH: &str =
    "The laptop identity does not match the retained laptop-control recovery record.";
const MICROPHONE_APPLIED: &str =
    "Microphone mute indicator was applied. OpenBlade cannot read its current firmware value.";

/// The one-shot pending record in the rig's files, as the owner custody
/// keeps it (`Store::laptop_pending_read/replace` behind `ReadLease`):
/// bytes only, a compare-and-swap replace, only as this process's own
/// writable owner. It can fail replaces and run a step before one.
#[derive(Default)]
pub(super) struct LaptopRecord {
    files: StdMutex<Option<MemoryFiles>>,
    /// The replace attempt (1-based) that fails; 0 never.
    fail_at: AtomicUsize,
    /// The failing attempt publishes its bytes before it fails.
    published_failure: AtomicBool,
    attempts: AtomicUsize,
    /// Every read fails with an ordinary error.
    unreadable: AtomicBool,
    /// How many reads were attempted.
    reads: AtomicUsize,
    /// Runs once at the start of the next replace, as the world changing
    /// while the record is saved.
    before: StdMutex<Option<Box<dyn FnOnce() + Send>>>,
    /// This process's run, when it is not `OWNER`.
    later_owner: AtomicBool,
}

impl LaptopRecord {
    pub(super) fn owner(&self) -> String {
        if self.later_owner.load(Ordering::Acquire) {
            LATER_OWNER.into()
        } else {
            OWNER.into()
        }
    }
    pub(super) fn bind(&self, files: &MemoryFiles) {
        *self.files.lock().unwrap() = Some(files.clone());
    }
    fn files(&self) -> io::Result<MemoryFiles> {
        self.files
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| io::ErrorKind::PermissionDenied.into())
    }
    pub(super) fn read(&self) -> io::Result<Option<Vec<u8>>> {
        self.reads.fetch_add(1, Ordering::AcqRel);
        if self.unreadable.load(Ordering::Acquire) {
            return Err(io::Error::other("injected laptop record read failure"));
        }
        self.files()?.read(RECORD)
    }
    pub(super) fn replace(
        &self,
        writable: bool,
        expected: Option<&[u8]>,
        next: &[u8],
    ) -> io::Result<()> {
        let attempt = self.attempts.fetch_add(1, Ordering::AcqRel) + 1;
        if let Some(before) = self.before.lock().unwrap().take() {
            before();
        }
        let failing = self.fail_at.load(Ordering::Acquire) == attempt;
        if failing && !self.published_failure.load(Ordering::Acquire) {
            return Err(io::Error::other("injected laptop record failure"));
        }
        if !writable || self.read()?.as_deref() != expected {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.files()?
            .bytes
            .lock()
            .unwrap()
            .insert(RECORD.into(), next.to_vec());
        if failing {
            return Err(io::Error::other("injected failure after publishing"));
        }
        Ok(())
    }
    /// Fails the `nth` replace attempt from now.
    fn fail(&self, nth: usize) {
        self.fail_at.store(
            self.attempts.load(Ordering::Acquire) + nth,
            Ordering::Release,
        );
    }
    /// Fails the `nth` replace attempt from now after it published its
    /// bytes, as a flush or rename confirmation that fails.
    fn fail_published(&self, nth: usize) {
        self.published_failure.store(true, Ordering::Release);
        self.fail(nth);
    }
}

/// The request as managed's client writes it.
fn request(n: u8, control: i32, enabled: Option<bool>, mode: Option<i32>) -> Value {
    json!({
        "operation": "applyOneShotLaptopControl",
        "version": 95,
        "requestId": format!("aaaaaaaa-bbbb-cccc-1111-{n:012}"),
        "value": {"control": control, "enabled": enabled, "functionKeyMode": mode},
    })
}

async fn apply_as(rig: &Rig, request: Value, caller: Caller) -> (i64, String) {
    let response = rig.request_as(request, caller, SID).await;
    assert_eq!(response["success"], true, "{response}");
    assert!(
        response["status"].is_null(),
        "no status follows: {response}"
    );
    let result = &response["result"];
    (
        result["status"].as_i64().unwrap(),
        result["message"].as_str().unwrap().to_owned(),
    )
}

async fn apply(
    rig: &Rig,
    n: u8,
    control: i32,
    enabled: Option<bool>,
    mode: Option<i32>,
) -> (i64, String) {
    apply_as(rig, request(n, control, enabled, mode), USER).await
}

/// The one-shot reports sent, as (class, command, mutation).
fn sent(rig: &Rig) -> Vec<(u8, u8, bool)> {
    let s = rig.port.state.lock().unwrap();
    s.one_shot_sent.iter().map(|s| (s.0, s.1, s.3)).collect()
}

fn setters(rig: &Rig) -> usize {
    sent(rig).iter().filter(|s| s.2).count()
}

fn firmware(rig: &Rig) -> [u8; 4] {
    rig.port.state.lock().unwrap().one_shot
}

fn fault(rig: &Rig, fault: OneShotFault) {
    rig.port.state.lock().unwrap().one_shot_fault = Some(fault);
}

/// The record's document.
fn record(rig: &Rig) -> Option<Value> {
    rig.files
        .read(RECORD)
        .unwrap()
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
}

/// The run that made the request of each entry, by control.
fn owners(rig: &Rig) -> Vec<(i64, String)> {
    record(rig).unwrap()["Entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["Requested"]["Control"].as_i64().unwrap(),
                e["Owner"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// The record's entries as (control, enabled, mode, reconciliation required).
fn entries(rig: &Rig) -> Vec<(i64, Value, Value, bool)> {
    let Some(document) = record(rig) else {
        return Vec::new();
    };
    assert_eq!(document["Version"], 2);
    assert_eq!(document["Identity"], IDENTITY);
    document["Entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["Requested"]["Control"].as_i64().unwrap(),
                e["Requested"]["Enabled"].clone(),
                e["Requested"]["FunctionKeyMode"].clone(),
                e["ReconciliationRequired"].as_bool().unwrap(),
            )
        })
        .collect()
}

/// A fresh observation's published status.
async fn status(rig: &Rig) -> Value {
    assert_eq!(rig.get().await["success"], true);
    let observed = rig.request(json!({"operation":"observeState","version":95,"requestId":"eeeeeeee-bbbb-cccc-1111-000000000001","includeLiveReadings":false,"requestedLiveReadings":0,"effectiveLiveReadings":0})).await;
    assert_eq!(observed["success"], true, "{observed}");
    observed["status"].clone()
}

/// The latest publication, as a subscriber receives it.
async fn published_status(rig: &Rig) -> Value {
    let publications = rig.source.lock().await.publications().unwrap();
    let active = publications.borrow().active.clone();
    serde_json::to_value(&active).unwrap()
}

fn published(status: &Value) -> (Value, Value, Value) {
    (
        status["startupAnimationEnabled"].clone(),
        status["functionKeyPrimary"].clone(),
        status["gamingModeEnabled"].clone(),
    )
}

/// An admitted rig: its first observation published the exact device.
async fn admitted() -> Rig {
    let rig = Rig::new(MemoryFiles::default());
    let status = status(&rig).await;
    assert_eq!(
        status["capabilities"]["oneShotLaptopControls"],
        json!([0, 1, 2, 3]),
        "{status}"
    );
    rig
}

/// Each readable control: managed's message, the exact setter, one readback,
/// a record left with no entry, and the confirmed member published.
#[tokio::test]
async fn each_readable_control_is_applied_and_read_back() {
    let rig = admitted().await;
    for (n, (control, enabled, mode, message, byte, member, value)) in [
        (
            0,
            Some(false),
            None,
            "Startup animation is off.",
            (0, 1),
            "startupAnimationEnabled",
            json!(false),
        ),
        (
            0,
            Some(true),
            None,
            "Startup animation is on.",
            (0, 0),
            "startupAnimationEnabled",
            json!(true),
        ),
        (
            1,
            None,
            Some(1),
            "Function key behavior is Media keys.",
            (1, 1),
            "functionKeyPrimary",
            json!(1),
        ),
        (
            1,
            None,
            Some(0),
            "Function key behavior is Function keys.",
            (1, 0),
            "functionKeyPrimary",
            json!(0),
        ),
        (
            2,
            Some(true),
            None,
            "Gaming Mode is on.",
            (2, 1),
            "gamingModeEnabled",
            json!(true),
        ),
        (
            2,
            Some(false),
            None,
            "Gaming Mode is off.",
            (2, 0),
            "gamingModeEnabled",
            json!(false),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let before = sent(&rig).len();
        assert_eq!(
            apply(&rig, n as u8, control, enabled, mode).await,
            (1, message.to_owned())
        );
        let (class, setter, query) = match control {
            0 => (0x0f, 0x18, 0x98),
            1 => (2, 0x06, 0x86),
            _ => (0, 0x08, 0x88),
        };
        assert_eq!(
            sent(&rig)[before..],
            [(class, setter, true), (class, query, false)],
            "{message}"
        );
        assert_eq!(firmware(&rig)[byte.0], byte.1, "{message}");
        assert!(entries(&rig).is_empty(), "{message}");
        let latest = published_status(&rig).await;
        assert_eq!(latest[member], value, "{message}");
        assert_eq!(latest["message"], message, "{message}");
    }
    // The members survive later observations.
    let status = status(&rig).await;
    assert_eq!(published(&status), (json!(true), json!(0), json!(false)));
    rig.stop().await;
}

/// The microphone indicator has no getter: its exact acknowledgement
/// completes it, nothing is read and no member is published.
#[tokio::test]
async fn the_microphone_indicator_is_write_only() {
    let rig = admitted().await;
    for (n, enabled, byte) in [(1, true, 1), (2, false, 0)] {
        assert_eq!(
            apply(&rig, n, 3, Some(enabled), None).await,
            (1, MICROPHONE_APPLIED.to_owned())
        );
        assert_eq!(firmware(&rig)[3], byte);
        assert!(entries(&rig).is_empty());
    }
    assert_eq!(sent(&rig), [(0x18, 0x04, true), (0x18, 0x04, true)]);
    let status = status(&rig).await;
    assert_eq!(published(&status), (Value::Null, Value::Null, Value::Null));
    rig.stop().await;
}

/// A request managed's `IsWellFormed` refuses is closed at decode without
/// a reply, reaching nothing.
#[tokio::test]
async fn a_malformed_request_is_closed_unanswered() {
    let rig = admitted().await;
    for (control, enabled, mode) in [
        (0, None, None),
        (0, Some(true), Some(0)),
        (1, Some(true), None),
        (1, None, Some(2)),
        (1, None, Some(-1)),
        (3, None, Some(0)),
        (4, Some(true), None),
        (-1, Some(true), None),
    ] {
        let reply = exchange(&rig, &request(1, control, enabled, mode)).await;
        assert!(reply.is_empty(), "{control} {enabled:?} {mode:?}");
    }
    let mut unknown = request(1, 0, Some(true), None);
    unknown["value"]["extra"] = json!(1);
    assert!(exchange(&rig, &unknown).await.is_empty());
    let mut absent = request(1, 0, Some(true), None);
    absent["value"].as_object_mut().unwrap().remove("control");
    assert!(exchange(&rig, &absent).await.is_empty());
    // The optional members may be absent, as managed's constructor defaults
    // them.
    let mut short = request(2, 2, Some(true), None);
    short["value"]
        .as_object_mut()
        .unwrap()
        .remove("functionKeyMode");
    assert_eq!(
        apply_as(&rig, short, USER).await,
        (1, "Gaming Mode is on.".into())
    );
    assert_eq!(setters(&rig), 1);
    rig.stop().await;
}

/// One framed exchange's reply, empty when the Service closes unanswered.
async fn exchange(rig: &Rig, request: &Value) -> Vec<u8> {
    let (fatal, reply) = exchange_served(rig, request).await;
    assert!(!fatal);
    reply
}

/// One framed exchange: whether the connection ended with a runtime error,
/// and its reply.
async fn exchange_served(rig: &Rig, request: &Value) -> (bool, Vec<u8>) {
    let (mut client, server) = duplex(65536);
    let source = rig.source.clone();
    let publications = source.lock().await.publications();
    let served = serve_connection(
        Box::new(SidStream {
            inner: test_stream(server, USER, Fault::None),
            sid: SID.to_owned(),
        }),
        source,
        publications,
        Rc::new(Subscriptions::new(2)),
    );
    let payload = serde_json::to_vec(request).unwrap();
    let exchange = async {
        crate::service_frame::write_payload(&mut client, &payload)
            .await
            .unwrap();
        let mut reply = Vec::new();
        tokio::io::AsyncReadExt::read_to_end(&mut client, &mut reply)
            .await
            .unwrap();
        reply
    };
    let (served, reply) = tokio::join!(served, exchange);
    (matches!(served, Err(ExchangeError::Runtime(_))), reply)
}

/// The gates before the record is touched: the interactive caller, the
/// published exact device and the fresh write capture. Each refuses with
/// managed's message, saves nothing and sends nothing.
#[tokio::test]
async fn each_gate_before_the_record_refuses_without_effect() {
    // Before an observation published the exact device.
    let rig = Rig::new(MemoryFiles::default());
    assert_eq!(
        apply(&rig, 1, 0, Some(false), None).await,
        (2, UNAVAILABLE.into())
    );
    status(&rig).await;
    // SYSTEM is answered without a user whose admission it could take.
    let system = Caller {
        logon: Logon::System,
        ..USER
    };
    assert_eq!(
        apply_as(&rig, request(2, 0, Some(false), None), system).await,
        (2, ACTIVE_USER.into())
    );
    // A competing controller refuses the write capture, and a refused fresh
    // admission refuses after it.
    rig.custody.controller.store(true, Ordering::Release);
    assert_eq!(
        apply(&rig, 3, 0, Some(false), None).await,
        (2, UNAVAILABLE.into())
    );
    rig.custody.controller.store(false, Ordering::Release);
    rig.custody.fresh_refuse.store(true, Ordering::Release);
    assert_eq!(
        apply(&rig, 4, 0, Some(false), None).await,
        (2, UNAVAILABLE.into())
    );
    rig.custody.fresh_refuse.store(false, Ordering::Release);
    // A capture for another session is refused.
    let session = rig.custody.current_session.load(Ordering::Acquire);
    rig.custody
        .current_session
        .store(session + 1, Ordering::Release);
    assert_eq!(
        apply(&rig, 5, 0, Some(false), None).await,
        (2, UNAVAILABLE.into())
    );
    rig.custody
        .current_session
        .store(session, Ordering::Release);
    assert!(sent(&rig).is_empty());
    assert_eq!(rig.files.read(RECORD).unwrap(), None);
    // Admitted again, the request applies.
    assert_eq!(
        apply(&rig, 6, 0, Some(false), None).await,
        (1, "Startup animation is off.".into())
    );
    rig.stop().await;
}

/// A record for another laptop identity refuses before anything is saved
/// or sent, and is kept, while it holds any readable entry, a tombstone
/// included, beside the indicator's.
#[tokio::test]
async fn a_record_of_another_identity_refuses_and_is_kept() {
    let rig = admitted().await;
    let tombstone = json!({"Requested":{"Control":2,"Enabled":true,"FunctionKeyMode":null},"ReconciliationRequired":false,"Owner":OWNER});
    let indicator = json!({"Requested":{"Control":3,"Enabled":true,"FunctionKeyMode":null},"ReconciliationRequired":false,"Owner":OWNER});
    for (n, entries) in [
        (1, json!([tombstone.clone()])),
        (2, json!([indicator, tombstone])),
    ] {
        let other =
            json!({"Version":2,"Machine":"PC","Identity":"RZ09-0528|1532:02C6","Entries":entries});
        rig.files.put(RECORD, other.clone());
        assert_eq!(
            apply(&rig, n, 3, Some(false), None).await,
            (2, IDENTITY_MISMATCH.into())
        );
        assert!(sent(&rig).is_empty());
        assert_eq!(record(&rig).unwrap(), other);
    }
    rig.stop().await;
}

/// A record for another laptop identity that holds only the indicator's
/// entries, advisory or in the blocking form earlier releases saved, has no
/// recovery or replay meaning: it does not lock this laptop out, and the
/// write rebinds the record to it. A known non-submission restores the
/// record as it was loaded, the other identity's included.
#[tokio::test]
async fn an_indicator_only_record_of_another_identity_yields_to_this_laptop() {
    for (n, legacy) in [(1, false), (2, true)] {
        let files = MemoryFiles::default();
        let other = json!({"Version":2,"Machine":"PC","Identity":"RZ09-0528|1532:02C6","Entries":[{"Requested":{"Control":3,"Enabled":true,"FunctionKeyMode":null},"ReconciliationRequired":legacy,"Owner":OWNER}]});
        files.put(RECORD, other.clone());
        let rig = Rig::new(files);
        status(&rig).await;
        fault(&rig, OneShotFault::Reject(3));
        assert_eq!(
            apply(&rig, n + 10, 2, Some(true), None).await,
            (2, NOT_APPLIED.into())
        );
        assert_eq!(record(&rig).unwrap(), other, "the prior record, as loaded");
        assert_eq!(
            apply(&rig, n, 2, Some(true), None).await,
            (1, "Gaming Mode is on.".into())
        );
        // `entries` asserts this laptop's identity.
        assert!(entries(&rig).is_empty(), "{:?}", entries(&rig));
        rig.stop().await;
    }
}

/// The pending record cannot be saved: nothing is sent, the reply carries
/// the failure, and the next request is admitted.
#[tokio::test]
async fn a_failed_pending_save_sends_nothing() {
    let rig = admitted().await;
    rig.custody.laptop.fail(1);
    assert_eq!(
        apply(&rig, 1, 2, Some(true), None).await,
        (
            2,
            "Laptop-control recovery could not be saved: injected laptop record failure".into()
        )
    );
    assert!(sent(&rig).is_empty());
    assert_eq!(rig.files.read(RECORD).unwrap(), None);
    status(&rig).await;
    assert_eq!(
        apply(&rig, 2, 2, Some(true), None).await,
        (1, "Gaming Mode is on.".into())
    );
    rig.stop().await;
}

/// The session or the power state changes while the record is saved:
/// managed's second `writeAllowed` refuses the setter, nothing is sent, the
/// prior record is restored, and the next request is admitted.
#[tokio::test]
async fn a_change_between_admission_and_submission_sends_nothing() {
    use windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT as POWER;
    const SUSPEND: u32 = 4;
    const RESUME: u32 = 18;
    let rig = admitted().await;
    let session = rig.custody.current_session.load(Ordering::Acquire);
    // A changed session.
    rig.custody.scoped_fresh.store(true, Ordering::Release);
    let custody = rig.custody.clone();
    *rig.custody.laptop.before.lock().unwrap() = Some(Box::new(move || {
        custody
            .current_session
            .store(session + 1, Ordering::Release);
    }));
    assert_eq!(
        apply(&rig, 1, 0, Some(false), None).await,
        (2, AUTHORITY_CHANGED.into())
    );
    assert!(sent(&rig).is_empty());
    assert_eq!(firmware(&rig), [0; 4]);
    // The prior record, the empty one managed's executor starts from.
    assert!(record(&rig).is_some() && entries(&rig).is_empty());
    rig.custody
        .current_session
        .store(session, Ordering::Release);
    rig.custody.scoped_fresh.store(false, Ordering::Release);
    // Low power.
    rig.custody.pinned_fresh.store(true, Ordering::Release);
    let custody = rig.custody.clone();
    *rig.custody.laptop.before.lock().unwrap() = Some(Box::new(move || {
        custody.lifecycle.ingress(POWER, SUSPEND);
    }));
    assert_eq!(
        apply(&rig, 2, 1, None, Some(1)).await,
        (2, AUTHORITY_CHANGED.into())
    );
    assert!(sent(&rig).is_empty());
    assert!(entries(&rig).is_empty());
    rig.custody.lifecycle.ingress(POWER, RESUME);
    rig.custody.pinned_fresh.store(false, Ordering::Release);
    status(&rig).await;
    assert_eq!(
        apply(&rig, 3, 1, None, Some(1)).await,
        (1, "Function key behavior is Media keys.".into())
    );
    assert_eq!(setters(&rig), 1);
    rig.stop().await;
}

/// A refusal at each fresh admission before the setter, in order: the
/// write capture's, the Reader's, managed's first `writeAllowed` before the
/// record is saved, and its second after it, which restores the prior
/// record. Nothing is sent, no entry is kept, and the next request is
/// admitted.
#[tokio::test]
async fn a_refusal_before_the_setter_saves_nothing_or_restores_the_record() {
    let mut refusals = Vec::new();
    for at in 1..20 {
        let rig = admitted().await;
        let attempts = rig.custody.laptop.attempts.load(Ordering::Acquire);
        rig.custody.refuse_at.store(at, Ordering::Release);
        let (_, message) = apply(&rig, 1, 2, Some(true), None).await;
        rig.custody.refuse_at.store(0, Ordering::Release);
        rig.custody.fresh_refuse.store(false, Ordering::Release);
        let submitted = setters(&rig) != 0;
        if !submitted {
            let saves = rig.custody.laptop.attempts.load(Ordering::Acquire) - attempts;
            assert!(entries(&rig).is_empty(), "{at}");
            refusals.push((message, saves));
            assert_eq!(
                apply(&rig, 2, 2, Some(true), None).await,
                (1, "Gaming Mode is on.".into()),
                "{at}"
            );
        }
        rig.stop().await;
        if submitted {
            break;
        }
    }
    // The write capture's admission; the mutation Reader's three before the
    // recipe and the first checkpoint's two (each checkpoint admits on both
    // sides of its port verification), none of which saves; and the second
    // checkpoint's two, each of which saves the intent and restores the
    // prior record.
    let mut expected = vec![(UNAVAILABLE.to_owned(), 0)];
    expected.extend(std::iter::repeat_n((AUTHORITY_CHANGED.to_owned(), 0), 5));
    expected.extend(std::iter::repeat_n((AUTHORITY_CHANGED.to_owned(), 2), 2));
    assert_eq!(refusals, expected);
}

/// Fatal admission evidence after the write capture fails the request: the
/// connection ends with the runtime error, and nothing is saved or sent.
#[tokio::test]
async fn fatal_admission_evidence_fails_the_request() {
    let rig = admitted().await;
    rig.custody.fatal_health.store(true, Ordering::Release);
    let (fatal, reply) = exchange_served(&rig, &request(1, 2, Some(true), None)).await;
    rig.custody.fatal_health.store(false, Ordering::Release);
    assert!(fatal && reply.is_empty());
    assert!(sent(&rig).is_empty());
    assert!(record(&rig).is_none());
}

/// A completed FAILED or NOT_SUPPORTED reply is managed's known
/// non-submission: the prior record is restored and nothing pauses.
#[tokio::test]
async fn a_completed_rejection_restores_the_prior_record() {
    let rig = admitted().await;
    for (n, status) in [(1, 3), (2, 5)] {
        fault(&rig, OneShotFault::Reject(status));
        assert_eq!(
            apply(&rig, n, 2, Some(true), None).await,
            (2, NOT_APPLIED.into())
        );
        assert!(entries(&rig).is_empty());
        assert_eq!(firmware(&rig)[2], 0);
    }
    assert_eq!(sent(&rig), [(0, 0x08, true), (0, 0x08, true)]);
    assert_eq!(
        apply(&rig, 3, 2, Some(true), None).await,
        (1, "Gaming Mode is on.".into())
    );
    rig.stop().await;
}

/// A setter that may have reached the firmware without its exact
/// acknowledgement stops further one-shot writes: the entry stays pending
/// and writes are published blocked until the next observation reads it
/// instead of writing, as managed's does (ServiceControlRuntime.cs
/// 17919-17922). A matching reading resolves it; nothing is replayed.
#[tokio::test]
async fn an_ambiguous_submission_stops_further_writes_until_read() {
    for (fault_kind, message) in [
        (OneShotFault::Timeout, INDETERMINATE),
        (OneShotFault::Fail, INDETERMINATE),
        (OneShotFault::BadAck, MISACKNOWLEDGED),
    ] {
        let rig = admitted().await;
        fault(&rig, fault_kind);
        assert_eq!(
            apply(&rig, 1, 0, Some(false), None).await,
            (3, message.into()),
            "{fault_kind:?}"
        );
        assert_eq!(entries(&rig), [(0, json!(false), Value::Null, true)]);
        assert_eq!(rig.get().await["status"]["writesBlocked"], true);
        // The next observation reconciles the pending entry read-only,
        // before its own read. Managed publishes the reading with its message
        // before the observation publishes its own status.
        let latest = status(&rig).await;
        assert_eq!(latest["writesBlocked"], false);
        assert_eq!(setters(&rig), 1, "{fault_kind:?}: nothing replayed");
        assert_eq!(sent(&rig).last(), Some(&(0x0f, 0x98, false)));
        let applied = fault_kind != OneShotFault::Fail;
        assert_eq!(latest["startupAnimationEnabled"], json!(!applied));
        // A reading that differs leaves a tombstone, which requires nothing.
        let expected: Vec<(i64, Value, Value, bool)> = if applied {
            Vec::new()
        } else {
            vec![(0, json!(false), Value::Null, false)]
        };
        assert_eq!(entries(&rig), expected, "{fault_kind:?}");
        // Another observation has nothing to read.
        status(&rig).await;
        assert_eq!(sent(&rig).len(), 2, "{fault_kind:?}");
        assert_eq!(
            apply(&rig, 3, 2, Some(true), None).await,
            (1, "Gaming Mode is on.".into()),
            "{fault_kind:?}"
        );
        assert_eq!(entries(&rig), expected, "{fault_kind:?}");
        rig.stop().await;
    }
}

/// A readback that differs is managed's mismatch: the entry becomes a
/// tombstone that requires nothing and is never replayed, before or after a
/// restart; a later explicit request replaces it.
#[tokio::test]
async fn a_mismatch_leaves_a_tombstone_that_is_never_replayed() {
    let rig = admitted().await;
    fault(&rig, OneShotFault::Ignore);
    assert_eq!(
        apply(&rig, 1, 2, Some(true), None).await,
        (3, MISMATCH.into())
    );
    assert_eq!(entries(&rig), [(2, json!(true), Value::Null, false)]);
    let latest = status(&rig).await;
    assert_eq!(published(&latest), (Value::Null, Value::Null, json!(false)));
    assert_eq!(
        apply(&rig, 2, 0, Some(false), None).await,
        (1, "Startup animation is off.".into())
    );
    assert_eq!(entries(&rig), [(2, json!(true), Value::Null, false)]);
    let files = rig.files.clone();
    rig.stop().await;
    let restarted = Rig::restarted(files);
    status(&restarted).await;
    assert_eq!(
        apply(&restarted, 3, 1, None, Some(1)).await,
        (1, "Function key behavior is Media keys.".into())
    );
    assert_eq!(sent(&restarted), [(2, 0x06, true), (2, 0x86, false)]);
    assert_eq!(entries(&restarted), [(2, json!(true), Value::Null, false)]);
    // The explicit control requests it again.
    assert_eq!(
        apply(&restarted, 4, 2, Some(true), None).await,
        (1, "Gaming Mode is on.".into())
    );
    assert!(entries(&restarted).is_empty());
    restarted.stop().await;
}

/// Each entry names the run that made the request, whatever a later run does
/// with it: a reading, a request for another control and the restore of a
/// known non-submission keep the name, and the same request made again takes
/// the later run's.
#[tokio::test]
async fn an_entry_keeps_the_run_that_made_the_request() {
    let rig = admitted().await;
    fault(&rig, OneShotFault::Timeout);
    assert_eq!(
        apply(&rig, 1, 2, Some(true), None).await,
        (3, INDETERMINATE.into())
    );
    assert_eq!(owners(&rig), [(2, OWNER.into())]);
    let files = rig.files.clone();
    rig.stop().await;
    let later = Rig::restarted(files);
    later
        .custody
        .laptop
        .later_owner
        .store(true, Ordering::Release);
    status(&later).await;
    assert_eq!(entries(&later), [(2, json!(true), Value::Null, false)]);
    assert_eq!(owners(&later), [(2, OWNER.into())], "read by a later run");
    fault(&later, OneShotFault::Reject(3));
    assert_eq!(
        apply(&later, 2, 2, Some(true), None).await,
        (2, NOT_APPLIED.into())
    );
    assert_eq!(owners(&later), [(2, OWNER.into())], "restored");
    fault(&later, OneShotFault::Ignore);
    assert_eq!(
        apply(&later, 3, 0, Some(false), None).await,
        (3, MISMATCH.into())
    );
    assert_eq!(
        owners(&later),
        [(2, OWNER.into()), (0, LATER_OWNER.into())],
        "kept beside a later request"
    );
    fault(&later, OneShotFault::Ignore);
    assert_eq!(
        apply(&later, 4, 2, Some(true), None).await,
        (3, MISMATCH.into())
    );
    assert_eq!(
        owners(&later),
        [(0, LATER_OWNER.into()), (2, LATER_OWNER.into())],
        "the same request, made again"
    );
    later.stop().await;
}

/// An exact acknowledgement whose readback cannot be read keeps the entry
/// pending with managed's message.
#[tokio::test]
async fn an_unreadable_readback_keeps_the_entry_pending() {
    let rig = admitted().await;
    rig.port.state.lock().unwrap().one_shot_query_timeout = true;
    assert_eq!(apply(&rig, 1, 1, None, Some(1)).await, (3, PENDING.into()));
    assert_eq!(entries(&rig), [(1, Value::Null, json!(1), true)]);
    assert_eq!(firmware(&rig)[1], 1);
    status(&rig).await;
    rig.stop().await;
}

/// A restarted Service reads the pending record: writes are published
/// blocked from the first status, the first observation reconciles
/// read-only, and nothing is replayed.
#[tokio::test]
async fn a_restart_reconciles_the_pending_record_before_any_write() {
    let rig = admitted().await;
    fault(&rig, OneShotFault::Timeout);
    assert_eq!(
        apply(&rig, 1, 2, Some(true), None).await,
        (3, INDETERMINATE.into())
    );
    let files = rig.files.clone();
    rig.stop().await;
    let restarted = Rig::restarted(files);
    // The restarted firmware never applied it. The reading leaves a
    // tombstone that requires nothing.
    status(&restarted).await;
    assert_eq!(sent(&restarted), [(0, 0x88, false)]);
    assert_eq!(entries(&restarted), [(2, json!(true), Value::Null, false)]);
    let latest = status(&restarted).await;
    assert_eq!(published(&latest), (Value::Null, Value::Null, json!(false)));
    assert_eq!(
        apply(&restarted, 3, 0, Some(false), None).await,
        (1, "Startup animation is off.".into())
    );
    restarted.stop().await;
}

/// An uncertain microphone indicator submission has no getter to resolve
/// it, so, as managed's (#1025), it replies Failed with managed's indicator
/// message and keeps an advisory entry that pauses nothing, also across a
/// restart: no observation reads it, other controls apply beside it, and the
/// next indicator request supersedes it.
#[tokio::test]
async fn an_unconfirmed_microphone_indicator_is_advisory() {
    for (fault_kind, message) in [
        (OneShotFault::Timeout, MICROPHONE_INDETERMINATE),
        (OneShotFault::Fail, MICROPHONE_INDETERMINATE),
        (OneShotFault::BadAck, MICROPHONE_MISACKNOWLEDGED),
    ] {
        let rig = observed_thermal().await;
        fault(&rig, fault_kind);
        assert_eq!(
            apply(&rig, 1, 3, Some(true), None).await,
            (3, message.into()),
            "{fault_kind:?}"
        );
        let advisory = (3, json!(true), Value::Null, false);
        assert_eq!(
            entries(&rig),
            std::slice::from_ref(&advisory),
            "{fault_kind:?}"
        );
        let latest = status(&rig).await;
        assert_ne!(latest["message"], RECOVERED, "no recovery observation");
        let thermal = rig.set(2, value(1, 1)).await;
        assert_eq!(thermal["result"]["status"], 1, "{thermal}");
        assert_eq!(
            apply(&rig, 3, 2, Some(true), None).await,
            (1, "Gaming Mode is on.".into())
        );
        assert_eq!(
            entries(&rig),
            std::slice::from_ref(&advisory),
            "{fault_kind:?}"
        );
        assert_eq!(
            sent(&rig),
            [(0x18, 0x04, true), (0, 0x08, true), (0, 0x88, false)],
            "the indicator is never read or replayed"
        );
        let files = rig.files.clone();
        rig.stop().await;
        let restarted = Rig::restarted(files);
        let latest = status(&restarted).await;
        assert_ne!(latest["message"], RECOVERED, "no recovery observation");
        assert!(sent(&restarted).is_empty(), "nothing is read at restart");
        assert_eq!(
            apply(&restarted, 4, 3, Some(false), None).await,
            (1, MICROPHONE_APPLIED.into())
        );
        assert!(entries(&restarted).is_empty(), "superseded");
        restarted.stop().await;
    }
}

/// An indicator entry earlier releases saved as blocking is read as
/// advisory after an upgrade: no write pauses, nothing is read for it, a
/// readable control applies beside it, and the next indicator request
/// supersedes it.
#[tokio::test]
async fn a_legacy_blocking_microphone_entry_pauses_nothing() {
    let files = MemoryFiles::default();
    files.profiles(1);
    files.put(
        RECORD,
        json!({"Version":2,"Machine":"PC","Identity":IDENTITY,"Entries":[{"Requested":{"Control":3,"Enabled":true,"FunctionKeyMode":null},"ReconciliationRequired":true,"Owner":OWNER}]}),
    );
    let rig = Rig::new(files);
    consoled(&rig);
    let latest = status(&rig).await;
    assert_ne!(latest["message"], RECOVERED, "no recovery observation");
    tick(&rig).await;
    assert!(sent(&rig).is_empty(), "nothing is read for it");
    let thermal = rig.set(1, value(1, 1)).await;
    assert_eq!(thermal["result"]["status"], 1, "{thermal}");
    assert_eq!(
        apply(&rig, 2, 1, None, Some(1)).await,
        (1, "Function key behavior is Media keys.".into())
    );
    let legacy = (3, json!(true), Value::Null, true);
    assert_eq!(entries(&rig), [legacy], "kept as saved");
    assert_eq!(
        apply(&rig, 3, 3, Some(true), None).await,
        (1, MICROPHONE_APPLIED.into())
    );
    assert!(entries(&rig).is_empty(), "superseded");
    assert_eq!(setters(&rig), 2);
    rig.stop().await;
}

/// An indicator request the firmware refused never reached it, so its
/// claim restores the prior record. When that restore fails, the advisory
/// claim pauses nothing, and the next ordinary observation, or the origin
/// tick with no client observing, retries the restore storage only, as
/// managed's `RetryAdvisoryCleanupAsync` does, without a recovery
/// observation or a replay.
#[tokio::test]
async fn an_unsubmitted_indicator_claim_is_restored_by_ordinary_observation() {
    for by_tick in [false, true] {
        let rig = observed_thermal().await;
        fault(&rig, OneShotFault::Timeout);
        assert_eq!(
            apply(&rig, 1, 3, Some(true), None).await,
            (3, MICROPHONE_INDETERMINATE.into())
        );
        let earlier = (3, json!(true), Value::Null, false);
        assert_eq!(entries(&rig), std::slice::from_ref(&earlier));
        // The claim saves, the setter is refused, and the restore fails.
        fault(&rig, OneShotFault::Reject(3));
        rig.custody.laptop.fail(2);
        assert_eq!(
            apply(&rig, 2, 3, Some(false), None).await,
            (2, NOT_APPLIED.into())
        );
        assert_eq!(entries(&rig), [(3, json!(false), Value::Null, false)]);
        let thermal = rig.set(3, value(1, 1)).await;
        assert_eq!(thermal["result"]["status"], 1, "nothing pauses: {thermal}");
        if by_tick {
            tick(&rig).await;
        } else {
            let latest = status(&rig).await;
            assert_ne!(latest["message"], RECOVERED, "no recovery observation");
        }
        assert_eq!(entries(&rig), [earlier], "by tick: {by_tick}");
        assert_eq!(setters(&rig), 2, "nothing replayed");
        // Restored, the next observation and tick have nothing to retry.
        let attempts = rig.custody.laptop.attempts.load(Ordering::Acquire);
        status(&rig).await;
        tick(&rig).await;
        assert_eq!(
            rig.custody.laptop.attempts.load(Ordering::Acquire),
            attempts
        );
        rig.stop().await;
    }
}

/// An indicator claim's restore that keeps failing is retried by the origin
/// tick at most every pace, not at every tick.
#[tokio::test]
async fn a_failing_advisory_restore_is_retried_by_the_tick_once_per_pace() {
    let rig = observed_thermal().await;
    fault(&rig, OneShotFault::Reject(3));
    rig.custody.laptop.fail(2);
    assert_eq!(
        apply(&rig, 1, 3, Some(true), None).await,
        (2, NOT_APPLIED.into())
    );
    assert_eq!(entries(&rig), [(3, json!(true), Value::Null, false)]);
    let attempts = || rig.custody.laptop.attempts.load(Ordering::Acquire);
    let before = attempts();
    rig.custody.laptop.fail(1);
    tick(&rig).await;
    assert_eq!(attempts(), before + 1, "the first tick retries");
    for _ in 0..3 {
        rig.custody.laptop.fail(1);
        tick(&rig).await;
    }
    assert_eq!(attempts(), before + 1, "within the pace");
    rig.custody.laptop.fail_at.store(0, Ordering::Release);
    rig.runtime.age_one_shot_tick(pace());
    tick(&rig).await;
    assert_eq!(attempts(), before + 2, "once past the pace");
    assert!(record(&rig).is_some() && entries(&rig).is_empty());
    assert_eq!(setters(&rig), 1, "nothing replayed");
    rig.stop().await;
}

/// A claim known unsubmitted whose restore published but reported failure:
/// the record no longer holds the claim, yet a readable control's claim
/// pauses writes until a read finds the restore, while the indicator's
/// advisory claim pauses nothing.
#[tokio::test]
async fn a_blocking_claim_known_unsubmitted_pauses_until_its_restore_is_read() {
    for (control, blocks) in [(2, true), (3, false)] {
        let rig = observed_thermal().await;
        fault(&rig, OneShotFault::Reject(3));
        rig.custody.laptop.fail_published(2);
        assert_eq!(apply(&rig, 1, control, Some(true), None).await.0, 2);
        assert!(entries(&rig).is_empty(), "the restore published");
        let thermal = rig.set(3, value(1, 1)).await;
        let expected = if blocks { 2 } else { 1 };
        assert_eq!(thermal["result"]["status"], expected, "{thermal}");
        status(&rig).await;
        let thermal = rig.set(4, value(1, 1)).await;
        assert_eq!(thermal["result"]["status"], 1, "{thermal}");
        assert_eq!(setters(&rig), 1, "nothing replayed");
        rig.stop().await;
    }
}

/// A microphone-indicator request dropped while its setter was in flight,
/// as past its deadline, may have been applied: once its job is read, its
/// advisory claim stays without a getter or a replay, and writes go.
#[tokio::test]
async fn a_microphone_request_dropped_after_its_setter_stays_advisory() {
    let rig = observed_thermal().await;
    let (holding, release) = hold_next_frame(&rig);
    serve_until(
        &rig,
        &request(1, 3, Some(true), None),
        async move { holding.notified().await },
        move || release.store(true, Ordering::Release),
        Ends::Drop,
    )
    .await;
    status(&rig).await;
    assert_eq!(entries(&rig), [(3, json!(true), Value::Null, false)]);
    assert_eq!(sent(&rig), [(0x18, 0x04, true)], "no getter, no replay");
    let thermal = rig.set(2, value(1, 1)).await;
    assert_eq!(thermal["result"]["status"], 1, "{thermal}");
    rig.stop().await;
}

/// An unreadable or invalid record pauses every one-shot write with
/// managed's message and is kept as it is.
#[tokio::test]
async fn an_unreadable_or_invalid_record_pauses_writes() {
    let rig = admitted().await;
    rig.files
        .bytes
        .lock()
        .unwrap()
        .insert(RECORD.into(), b"not json".to_vec());
    assert_eq!(
        apply(&rig, 1, 0, Some(false), None).await,
        (
            2,
            "Laptop-control recovery is paused: The laptop-control recovery record is unsupported or invalid.".into()
        )
    );
    assert_eq!(rig.files.read(RECORD).unwrap().unwrap(), b"not json");
    rig.files.bytes.lock().unwrap().remove(RECORD);
    rig.custody.laptop.unreadable.store(true, Ordering::Release);
    assert_eq!(
        apply(&rig, 2, 0, Some(false), None).await,
        (
            2,
            "Laptop-control recovery is paused: injected laptop record read failure".into()
        )
    );
    assert!(sent(&rig).is_empty());
    rig.stop().await;
}

/// Managed records each executed request's result in the diagnostic
/// history; a refusal before the executor records nothing.
#[cfg(feature = "service-diagnostics-export-v1")]
#[tokio::test]
async fn each_executed_request_is_recorded_in_the_history() {
    let rig = admitted().await;
    let history = rig.runtime.diagnostic_history();
    let before = history.snapshot().unwrap().results.len();
    assert_eq!(apply(&rig, 1, 2, Some(true), None).await.0, 1);
    fault(&rig, OneShotFault::Timeout);
    assert_eq!(apply(&rig, 2, 0, Some(false), None).await.0, 3);
    // The reconciliation's refusal is not the executor's.
    assert_eq!(apply(&rig, 3, 0, Some(false), None).await.0, 2);
    let recorded: Vec<(String, String, String, Option<String>)> =
        history.snapshot().unwrap().results[before..]
            .iter()
            .map(|r| {
                (
                    r.subsystem.clone(),
                    r.action.clone(),
                    r.status.clone(),
                    r.detail.clone(),
                )
            })
            .collect();
    let row = |status: &str, detail: &str| {
        (
            "Service".into(),
            "Reconcile".into(),
            status.into(),
            Some(detail.into()),
        )
    };
    assert_eq!(
        recorded,
        [
            row("Applied", "Gaming Mode is on."),
            row("Failed", INDETERMINATE)
        ]
    );
    rig.stop().await;
}

/// Leaves the record requiring reconciliation, as a sibling writer's test
/// sets it up: an admitted one-shot setter whose reply times out, so the
/// entry stays pending (the fixture applied it).
pub(super) async fn pend(rig: &Rig) {
    status(rig).await;
    fault(rig, OneShotFault::Timeout);
    assert_eq!(
        apply(rig, 200, 0, Some(false), None).await,
        (3, INDETERMINATE.into())
    );
    assert_eq!(entries(rig), [(0, json!(false), Value::Null, true)]);
}

/// Reads the pending entry back: another control's request reconciles it
/// read-only and is refused, and the record then requires nothing.
pub(super) async fn reconcile(rig: &Rig) {
    let setters_before = setters(rig);
    assert_eq!(
        apply(rig, 201, 2, Some(true), None).await,
        (2, UNAVAILABLE.into())
    );
    assert_eq!(setters(rig), setters_before, "nothing replayed");
    let latest = published_status(rig).await;
    assert!(
        latest["message"].as_str().unwrap().starts_with(RECONCILED),
        "{latest}"
    );
    assert!(
        entries(rig).iter().all(|entry| !entry.3),
        "{:?}",
        entries(rig)
    );
}

/// The pending record's pause, as every sibling writer replies it.
pub(super) const PAUSED: &str = PENDING;

/// An unsettled thermal journal row (a setter whose acknowledgement is
/// corrupt) refuses a one-shot write with managed's `WritesBlocked` reply
/// (ServiceControlRuntime.cs 5713-5721): nothing is saved or sent.
#[tokio::test]
async fn an_unsettled_thermal_journal_refuses_a_one_shot_write() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let rig = Rig::new(files);
    status(&rig).await;
    rig.port.state.lock().unwrap().corrupt_ack = Some(1);
    let thermal = rig.set(1, value(1, 1)).await;
    assert_ne!(thermal["result"]["status"], 1, "{thermal}");
    assert!(
        Storage::open(Box::new(rig.files.clone()), SID)
            .unwrap()
            .pending()
    );
    assert_eq!(
        apply(&rig, 2, 2, Some(true), None).await,
        (2, UNAVAILABLE.into())
    );
    assert!(sent(&rig).is_empty());
    assert_eq!(firmware(&rig), [0; 4]);
    assert!(record(&rig).is_none());
    rig.stop().await;
}

/// A pending record pauses a thermal write with managed's pending message,
/// nothing sent, until a read clears it; the write then goes.
#[tokio::test]
async fn a_pending_record_pauses_thermal_writes_until_read() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let rig = Rig::new(files);
    pend(&rig).await;
    let writes = rig.port.state.lock().unwrap().writes;
    let thermal = rig.set(1, value(1, 1)).await;
    assert_eq!(thermal["result"]["status"], 2, "{thermal}");
    assert_eq!(thermal["result"]["message"], PAUSED);
    assert_eq!(rig.port.state.lock().unwrap().writes, writes);
    reconcile(&rig).await;
    let thermal = rig.set(2, value(1, 1)).await;
    assert_eq!(thermal["result"]["status"], 1, "{thermal}");
    assert!(rig.port.state.lock().unwrap().writes > writes);
    rig.stop().await;
}

/// A pending record pauses a fan write the same way.
#[cfg(feature = "service-fan-mutation-v2")]
#[tokio::test]
async fn a_pending_record_pauses_fan_writes_until_read() {
    let rig = fan_rig_with(0, 0, 2);
    pend(&rig).await;
    let writes = rig.port.state.lock().unwrap().writes;
    let fan = rig.request(fan_request(1, Some(1), 3700)).await;
    assert_eq!(fan["result"]["status"], 2, "{fan}");
    assert_eq!(fan["result"]["message"], PAUSED);
    assert_eq!(rig.port.state.lock().unwrap().writes, writes);
    reconcile(&rig).await;
    let fan = rig.request(fan_request(2, Some(1), 3700)).await;
    assert_eq!(fan["result"]["status"], 1, "{fan}");
    assert!(rig.port.state.lock().unwrap().writes > writes);
    rig.stop().await;
}

/// A pending record pauses a battery write the same way.
#[cfg(feature = "service-battery-policy-v1")]
#[tokio::test]
async fn a_pending_record_pauses_battery_writes_until_read() {
    let files = MemoryFiles::default();
    files.profiles(1);
    let rig = Rig::new(files);
    pend(&rig).await;
    let raw = rig.port.state.lock().unwrap().battery_raw;
    let request = || battery_request(1, "setBatteryPolicy", json!({"chargeLimitPercent":70}));
    let battery = rig.request(request()).await;
    assert_eq!(battery["result"]["status"], 2, "{battery}");
    assert_eq!(battery["result"]["message"], PAUSED);
    assert_eq!(rig.port.state.lock().unwrap().battery_raw, raw);
    reconcile(&rig).await;
    let mut again = request();
    again["requestId"] = json!("aaaaaaaa-bbbb-cccc-dddd-000000000002");
    let battery = rig.request(again).await;
    assert_eq!(battery["result"]["status"], 1, "{battery}");
    assert_eq!(rig.port.state.lock().unwrap().battery_raw, 0xc6);
    rig.stop().await;
}

/// The claim finds the record changed since the request read it (managed
/// `TrySaveAsync` returns false): the reply is the record's pending message,
/// and nothing is sent.
#[tokio::test]
async fn a_claim_that_finds_the_record_changed_replies_its_pending_message() {
    // A record another request left pending.
    let other = admitted().await;
    pend(&other).await;
    let pending = other.files.read(RECORD).unwrap().unwrap();
    other.stop().await;
    let rig = admitted().await;
    let files = rig.files.clone();
    *rig.custody.laptop.before.lock().unwrap() = Some(Box::new(move || {
        files.bytes.lock().unwrap().insert(RECORD.into(), pending);
    }));
    assert_eq!(
        apply(&rig, 1, 2, Some(true), None).await,
        (2, PENDING.into())
    );
    assert!(sent(&rig).is_empty());
    assert_eq!(entries(&rig), [(0, json!(false), Value::Null, true)]);
    rig.stop().await;
}

/// A completion save that published its bytes before failing saved the
/// completion: the reply is managed's applied one and nothing pauses.
#[tokio::test]
async fn a_completion_save_that_published_before_failing_is_applied() {
    let rig = admitted().await;
    rig.custody.laptop.fail_published(2);
    assert_eq!(
        apply(&rig, 1, 2, Some(true), None).await,
        (1, "Gaming Mode is on.".into())
    );
    assert!(entries(&rig).is_empty());
    status(&rig).await;
    assert_eq!(
        apply(&rig, 2, 2, Some(false), None).await,
        (1, "Gaming Mode is off.".into())
    );
    rig.stop().await;
}

/// A thermal rig whose first observation published the exact device.
async fn observed_thermal() -> Rig {
    let files = MemoryFiles::default();
    files.profiles(1);
    let rig = Rig::new(files);
    status(&rig).await;
    rig
}

/// A job whose worker is not confirmed stopped may still save its claim
/// and send its setter, although it had not started: the reply is Failed
/// with the pending message, nothing was saved or sent, and every writer
/// pauses (`ReadSource::laptop_control_pause`), the next one-shot request
/// and an observation's reconciliation included, which read nothing while
/// it runs.
#[tokio::test]
async fn a_job_whose_worker_is_not_confirmed_stopped_replies_pending() {
    let rig = observed_thermal().await;
    {
        let mut state = rig.port.state.lock().unwrap();
        state.mutation_open_fails = 1;
        state.mutation_worker_error = Some(Arc::new(|| io::Error::other("injected")));
    }
    assert_eq!(
        apply(&rig, 1, 2, Some(true), None).await,
        (3, PENDING.into())
    );
    assert!(record(&rig).is_none() && sent(&rig).is_empty());
    let writes = rig.port.state.lock().unwrap().writes;
    let thermal = rig.set(2, value(1, 1)).await;
    assert_eq!(thermal["result"]["message"], PAUSED, "{thermal}");
    let observed = rig.request(json!({"operation":"observeState","version":95,"requestId":"eeeeeeee-bbbb-cccc-1111-000000000002","includeLiveReadings":false,"requestedLiveReadings":0,"effectiveLiveReadings":0})).await;
    assert_eq!(observed["success"], false, "{observed}");
    assert_eq!(
        apply(&rig, 3, 2, Some(true), None).await,
        (2, PENDING.into())
    );
    assert!(sent(&rig).is_empty());
    assert_eq!(rig.port.state.lock().unwrap().writes, writes);
}

/// How a served one-shot request's connection ends once its job reached a
/// held point (`serve_until`).
#[derive(Clone, Copy)]
enum Ends {
    /// The client closes the connection; the request runs on.
    Disconnect,
    /// The request itself is dropped, as past its deadline.
    Drop,
}

/// Holds the next one-shot frame after it is sent (`State::one_shot_held`):
/// the job's signal and its release.
fn hold_next_frame(rig: &Rig) -> (Arc<tokio::sync::Notify>, Arc<AtomicBool>) {
    let release = Arc::new(AtomicBool::new(false));
    let mut state = rig.port.state.lock().unwrap();
    state.one_shot_held = Some(release.clone());
    (state.holding.clone(), release)
}

/// Serves `request` as USER until `held` signals that its job is inside a
/// held point, ends the connection as `ends` says, and then runs `release`.
async fn serve_until(
    rig: &Rig,
    request: &Value,
    held: impl std::future::Future<Output = ()>,
    release: impl FnOnce(),
    ends: Ends,
) {
    let (mut client, server) = duplex(65536);
    let source = rig.source.clone();
    let publications = source.lock().await.publications();
    let served = serve_connection(
        Box::new(SidStream {
            inner: test_stream(server, USER, Fault::None),
            sid: SID.to_owned(),
        }),
        source,
        publications,
        Rc::new(Subscriptions::new(2)),
    );
    let payload = serde_json::to_vec(request).unwrap();
    let client_side = async move {
        crate::service_frame::write_payload(&mut client, &payload)
            .await
            .unwrap();
        held.await;
        client
    };
    match ends {
        Ends::Disconnect => {
            let client_side = async move {
                drop(client_side.await);
                release();
            };
            let (served, ()) = tokio::join!(served, client_side);
            assert!(!matches!(served, Err(ExchangeError::Runtime(_))));
        }
        Ends::Drop => {
            let client = tokio::select! {
                biased;
                client = client_side => client,
                served = served => panic!("served before the hold: {}", served.is_ok()),
            };
            release();
            drop(client);
        }
    }
}

/// A client that disconnects while its microphone-indicator setter is in
/// flight does not cancel the request, as managed runs it on the listener's
/// token (NamedPipeControlServer.cs 401): the request saves its completion
/// itself, so nothing is left pending once it returns, and writes go.
#[tokio::test]
async fn a_disconnected_microphone_request_runs_to_completion() {
    let rig = observed_thermal().await;
    let (holding, release) = hold_next_frame(&rig);
    serve_until(
        &rig,
        &request(1, 3, Some(true), None),
        async move { holding.notified().await },
        move || release.store(true, Ordering::Release),
        Ends::Disconnect,
    )
    .await;
    assert!(entries(&rig).is_empty(), "{:?}", entries(&rig));
    assert_eq!(sent(&rig), [(0x18, 0x04, true)]);
    let thermal = rig.set(2, value(1, 1)).await;
    assert_eq!(thermal["result"]["status"], 1, "{thermal}");
    rig.stop().await;
}

/// Holds the next mutation job's worker after its job finished, before it
/// retires (`State::on_mutation_retired`): the job's signal and its release.
fn hold_after_the_job(
    rig: &Rig,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    std::sync::mpsc::Sender<()>,
) {
    let (reached, signal) = tokio::sync::oneshot::channel();
    let reached = StdMutex::new(Some(reached));
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = StdMutex::new(held);
    rig.port.state.lock().unwrap().on_mutation_retired = Some(Arc::new(move || {
        if let Some(reached) = reached.lock().unwrap().take() {
            reached.send(()).ok();
            held.lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(30))
                .ok();
        }
    }));
    (signal, release)
}

/// A microphone-indicator request of an observed rig, dropped after its job
/// was acknowledged and before its completion is saved.
pub(super) async fn drop_acknowledged_microphone(rig: &Rig) {
    let (reached, release) = hold_after_the_job(rig);
    serve_until(
        rig,
        &request(1, 3, Some(true), None),
        async move { reached.await.unwrap() },
        move || release.send(()).unwrap(),
        Ends::Drop,
    )
    .await;
    assert_eq!(entries(rig), [(3, json!(true), Value::Null, false)]);
}

/// A microphone-indicator request dropped after its job was acknowledged,
/// as its deadline can drop it while the worker retires: once it retires, the
/// next observation saves the completion the request's reply would have,
/// since the write-only indicator has no getter to read back. Nothing is
/// replayed, and writes go.
#[tokio::test]
async fn a_dropped_acknowledged_microphone_request_saves_its_completion_when_read() {
    let rig = observed_thermal().await;
    drop_acknowledged_microphone(&rig).await;
    status(&rig).await;
    assert!(entries(&rig).is_empty(), "{:?}", entries(&rig));
    assert_eq!(sent(&rig), [(0x18, 0x04, true)], "nothing replayed");
    let thermal = rig.set(2, value(1, 1)).await;
    assert_eq!(thermal["result"]["status"], 1, "{thermal}");
    rig.stop().await;
}

/// A readable control's request dropped after its job read the applied
/// value back: the next observation saves the completion from that reading
/// and publishes the member, with no getter of its own; writes go.
#[tokio::test]
async fn a_dropped_request_that_read_its_value_back_completes_from_that_reading() {
    let rig = observed_thermal().await;
    let (reached, release) = hold_after_the_job(&rig);
    serve_until(
        &rig,
        &request(1, 2, Some(true), None),
        async move { reached.await.unwrap() },
        move || release.send(()).unwrap(),
        Ends::Drop,
    )
    .await;
    assert_eq!(entries(&rig), [(2, json!(true), Value::Null, true)]);
    status(&rig).await;
    assert!(entries(&rig).is_empty(), "{:?}", entries(&rig));
    assert_eq!(
        sent(&rig),
        [(0, 0x08, true), (0, 0x88, false)],
        "the job's own readback only"
    );
    assert_eq!(published(&published_status(&rig).await).2, json!(true));
    let thermal = rig.set(3, value(1, 1)).await;
    assert_eq!(thermal["result"]["status"], 1, "{thermal}");
    rig.stop().await;
}

/// A readable control's request dropped while its setter was in flight,
/// as past its deadline, cancels its job, so the setter may
/// have been applied: the next observation reads it back with one getter,
/// the entry resolves, the member is published, and writes go.
#[tokio::test]
async fn a_request_dropped_after_its_setter_is_read_back() {
    let rig = observed_thermal().await;
    let (holding, release) = hold_next_frame(&rig);
    serve_until(
        &rig,
        &request(1, 2, Some(true), None),
        async move { holding.notified().await },
        move || release.store(true, Ordering::Release),
        Ends::Drop,
    )
    .await;
    assert_eq!(entries(&rig), [(2, json!(true), Value::Null, true)]);
    let thermal = rig.set(2, value(1, 1)).await;
    assert_eq!(thermal["result"]["message"], PAUSED, "{thermal}");
    let frames = sent(&rig).len();
    status(&rig).await;
    assert!(entries(&rig).is_empty(), "{:?}", entries(&rig));
    assert_eq!(setters(&rig), 1);
    assert_eq!(sent(&rig).len(), frames + 1, "one getter");
    assert_eq!(published(&published_status(&rig).await).2, json!(true));
    let thermal = rig.set(3, value(1, 1)).await;
    assert_eq!(thermal["result"]["status"], 1, "{thermal}");
    rig.stop().await;
}

/// A request dropped while its job's worker is inside its claim, as past
/// its deadline: no reply restores the record. A writer that
/// drains the retired worker first reads the saved claim afresh and pauses
/// (the drain forgets the cached pause). The next observation then reads
/// the dropped job: its claim never reached the setter, so the prior record
/// is restored, as the request's own reply would have, and writes go again
/// with nothing sent.
#[tokio::test]
async fn a_request_dropped_inside_its_claim_restores_the_prior_record() {
    #[cfg(feature = "service-fan-mutation-v2")]
    let rig = {
        let rig = fan_rig_with(0, 0, 2);
        status(&rig).await;
        rig
    };
    #[cfg(not(feature = "service-fan-mutation-v2"))]
    let rig = observed_thermal().await;
    let (claimed_tx, claimed_rx) = tokio::sync::oneshot::channel::<()>();
    let (release, held) = std::sync::mpsc::channel::<()>();
    *rig.custody.laptop.before.lock().unwrap() = Some(Box::new(move || {
        claimed_tx.send(()).ok();
        held.recv_timeout(std::time::Duration::from_secs(30)).ok();
    }));
    serve_until(
        &rig,
        &request(1, 2, Some(true), None),
        async move { claimed_rx.await.unwrap() },
        move || release.send(()).unwrap(),
        Ends::Drop,
    )
    .await;
    #[cfg(feature = "service-fan-mutation-v2")]
    {
        let writes = rig.port.state.lock().unwrap().writes;
        let fan = rig.request(fan_request(2, Some(1), 3700)).await;
        assert_eq!(fan["result"]["message"], PAUSED, "{fan}");
        assert_eq!(entries(&rig), [(2, json!(true), Value::Null, true)]);
        assert_eq!(rig.port.state.lock().unwrap().writes, writes);
    }
    status(&rig).await;
    assert!(entries(&rig).is_empty(), "{:?}", entries(&rig));
    assert_eq!(setters(&rig), 0, "the setter was never sent");
    let thermal = rig.set(3, value(1, 1)).await;
    assert_eq!(thermal["result"]["status"], 1, "{thermal}");
    rig.stop().await;
}

/// Managed's laptop-recovery observation ends with the recovery's message
/// (ServiceControlRuntime.cs 17938-17942): that it was read and reconciled
/// once nothing pends, and the record's pending message while it still
/// does. An observation with nothing to recover keeps its own message.
#[tokio::test]
async fn a_recovery_observation_ends_with_the_recovery_message() {
    let rig = observed_thermal().await;
    pend(&rig).await;
    let recovered = status(&rig).await;
    assert_eq!(recovered["message"], RECOVERED, "{recovered}");
    assert_eq!(published_status(&rig).await["message"], RECOVERED);
    let ordinary = status(&rig).await;
    assert_ne!(ordinary["message"], RECOVERED, "{ordinary}");
    // An unconfirmed indicator owes no recovery.
    fault(&rig, OneShotFault::Timeout);
    assert_eq!(
        apply(&rig, 1, 3, Some(true), None).await,
        (3, MICROPHONE_INDETERMINATE.into())
    );
    let ordinary = status(&rig).await;
    assert_ne!(ordinary["message"], RECOVERED, "{ordinary}");
    assert_ne!(ordinary["message"], PENDING, "{ordinary}");
    // A readable control that cannot be read back stays unresolved.
    rig.port.state.lock().unwrap().one_shot_query_timeout = true;
    assert_eq!(apply(&rig, 2, 1, None, Some(1)).await, (3, PENDING.into()));
    rig.port.state.lock().unwrap().one_shot_query_timeout = true;
    let unresolved = status(&rig).await;
    assert_eq!(unresolved["message"], PENDING, "{unresolved}");
    assert_eq!(published_status(&rig).await["message"], PENDING);
    rig.stop().await;
}

/// Wires the console user and the lifecycle's write epoch in, as
/// `Runtime::native` does: whether a user is at the console, and how often
/// the console was read.
fn consoled(rig: &Rig) -> (Arc<AtomicBool>, Arc<AtomicUsize>) {
    let present = Arc::new(AtomicBool::new(true));
    let reads = Arc::new(AtomicUsize::new(0));
    let custody = rig.custody.clone();
    let (at_console, counted) = (present.clone(), reads.clone());
    rig.runtime.read_console(move || {
        counted.fetch_add(1, Ordering::AcqRel);
        at_console.load(Ordering::Acquire).then(|| {
            (
                custody.current_sid.lock().unwrap().clone(),
                custody.current_session.load(Ordering::Acquire) as u32,
            )
        })
    });
    let custody = rig.custody.clone();
    rig.runtime
        .read_admission_epoch(move || custody.lifecycle.active());
    (present, reads)
}

/// The origin tick's pace between two reconciliations of a paused record.
fn pace() -> std::time::Duration {
    crate::installed::readiness::thermal_mutation::Runtime::one_shot_tick_pace()
}

/// One origin tick's laptop-control reconciliation, as the serving loop
/// runs it.
async fn tick(rig: &Rig) {
    let reconcile = rig.source.lock().await.reconcile_paused_laptop_controls();
    if let Some(reconcile) = reconcile {
        reconcile.await.unwrap();
    }
}

/// With no client observing, the origin tick reconciles a restarted
/// Service's paused record for the console user, as managed's startup
/// observation does (ServiceStartupCoordinator.cs 85): writes go before any
/// observation, and nothing is replayed.
#[tokio::test]
async fn the_first_origin_tick_reconciles_a_paused_record_at_startup() {
    let rig = observed_thermal().await;
    pend(&rig).await;
    let files = rig.files.clone();
    rig.stop().await;
    let restarted = Rig::restarted(files);
    consoled(&restarted);
    // A status read starts the publisher, as serving does; it reads no
    // firmware and reconciles nothing.
    assert_eq!(restarted.get().await["success"], true);
    assert!(sent(&restarted).is_empty());
    tick(&restarted).await;
    assert_eq!(sent(&restarted), [(0x0f, 0x98, false)]);
    assert!(
        entries(&restarted).iter().all(|e| !e.3),
        "{:?}",
        entries(&restarted)
    );
    assert_eq!(published_status(&restarted).await["message"], RECOVERED);
    let thermal = restarted.set(2, value(1, 1)).await;
    assert_eq!(thermal["result"]["status"], 1, "{thermal}");
    tick(&restarted).await;
    assert_eq!(sent(&restarted).len(), 1, "nothing pends, nothing is read");
    restarted.stop().await;
}

/// One origin tick whose one-shot query, if it sends one, is not answered.
async fn unanswered_tick(rig: &Rig) {
    rig.port.state.lock().unwrap().one_shot_query_timeout = true;
    tick(rig).await;
}

/// While a paused record stays unresolved, the origin tick reconciles once
/// per write epoch, at most every pace: an unmoved epoch or a burst of
/// notices captures nothing more, and a lifecycle notice past the pace
/// reconciles again.
#[tokio::test]
async fn the_origin_tick_reconciles_a_paused_record_once_per_epoch_and_pace() {
    let rig = observed_thermal().await;
    consoled(&rig);
    // A readback that never answers keeps the record paused (`unanswered_tick`).
    rig.port.state.lock().unwrap().one_shot_query_timeout = true;
    assert_eq!(apply(&rig, 1, 1, None, Some(1)).await, (3, PENDING.into()));
    let captures = || rig.factory_calls.load(Ordering::Acquire);
    let before = captures();
    unanswered_tick(&rig).await;
    let first = captures();
    assert_eq!(first, before + 1, "the first tick reconciles");
    for _ in 0..3 {
        unanswered_tick(&rig).await;
    }
    let epoch = rig.custody.lifecycle.active();
    rig.custody.lifecycle.ingress(
        windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT,
        10,
    );
    assert_ne!(rig.custody.lifecycle.active(), epoch);
    unanswered_tick(&rig).await;
    assert_eq!(captures(), first, "the epoch moved within the pace");
    rig.runtime.age_one_shot_tick(pace());
    for _ in 0..3 {
        unanswered_tick(&rig).await;
    }
    assert_eq!(captures(), first + 1, "once past the pace at a moved epoch");
    rig.runtime.age_one_shot_tick(pace());
    unanswered_tick(&rig).await;
    assert_eq!(captures(), first + 1, "an unmoved epoch past the pace");
    assert_eq!(entries(&rig), [(1, Value::Null, json!(1), true)]);
    assert_eq!(setters(&rig), 1, "nothing replayed");
    rig.stop().await;
}

/// A pending record pauses writes only until the next observation, which
/// reads it back (managed reconciles at each observation,
/// ServiceControlRuntime.cs 17919-17922).
#[tokio::test]
async fn an_observation_reads_a_pending_record_back() {
    let rig = observed_thermal().await;
    pend(&rig).await;
    let reads = sent(&rig).len();
    for _ in 0..3 {
        status(&rig).await;
    }
    assert_eq!(sent(&rig).len(), reads + 1, "one read, then nothing pends");
    let thermal = rig.set(1, value(1, 1)).await;
    assert_eq!(thermal["result"]["status"], 1, "{thermal}");
    rig.stop().await;
}

/// How long a reconciling tick may take past its observation budget
/// (`FRAME_TIMEOUT`) on a loaded host.
const TICK_BOUND: std::time::Duration = std::time::Duration::from_secs(4);

/// A dropped request's worker that has not retired holds the origin tick's
/// reconciliation, and the operation gate with it, only for an observation's
/// budget, as every other tick step bounds its waits: the tick then
/// returns, and once the worker retires the next paced tick settles the
/// dropped job without an epoch move or an observation.
#[tokio::test]
async fn the_tick_is_bounded_while_a_dropped_request_has_not_retired() {
    let rig = observed_thermal().await;
    consoled(&rig);
    let (reached, release) = hold_after_the_job(&rig);
    serve_until(
        &rig,
        &request(1, 3, Some(true), None),
        async move { reached.await.unwrap() },
        || {},
        Ends::Drop,
    )
    .await;
    let begun = std::time::Instant::now();
    tokio::time::timeout(std::time::Duration::from_secs(10), tick(&rig))
        .await
        .expect("the tick returned");
    assert!(begun.elapsed() < TICK_BOUND, "{:?}", begun.elapsed());
    assert_eq!(entries(&rig), [(3, json!(true), Value::Null, false)]);
    release.send(()).unwrap();
    rig.runtime.age_one_shot_tick(pace());
    tick(&rig).await;
    assert!(entries(&rig).is_empty(), "{:?}", entries(&rig));
    assert_eq!(sent(&rig), [(0x18, 0x04, true)], "nothing replayed");
    let thermal = rig.set(2, value(1, 1)).await;
    assert_eq!(thermal["result"]["status"], 1, "{thermal}");
    rig.stop().await;
}

/// The tick's own getter, held by a driver that ignores cancellation, holds
/// the tick only for its budget, leaving the getter's job in flight: a
/// thermal write served meanwhile is refused at once with nothing sent, and
/// another tick within the pace takes nothing. Once the getter returns, the
/// next paced tick retires it with no dropped request to read
/// (`settle_orphan`), reads the record back, and writes go with no
/// observation.
#[tokio::test]
async fn the_tick_is_bounded_while_its_own_getter_has_not_returned() {
    let rig = observed_thermal().await;
    pend(&rig).await;
    let (_, reads) = consoled(&rig);
    let (_holding, release) = hold_next_frame(&rig);
    let begun = std::time::Instant::now();
    tokio::time::timeout(std::time::Duration::from_secs(10), tick(&rig))
        .await
        .expect("the tick returned");
    assert!(begun.elapsed() < TICK_BOUND, "{:?}", begun.elapsed());
    // Served on a raw connection, off the rig's held clock, which does not
    // advance while a port job thread runs.
    let frames = sent(&rig).len();
    let reply = exchange(&rig, &thermal_request(2)).await;
    let reply = crate::service_frame::read_payload(&mut reply.as_slice())
        .await
        .unwrap();
    let thermal: Value = serde_json::from_slice(&reply).unwrap();
    assert_eq!(thermal["result"]["status"], 2, "{thermal}");
    assert_eq!(sent(&rig).len(), frames, "the paused write sends nothing");
    let console = reads.load(Ordering::Acquire);
    let begun = std::time::Instant::now();
    tick(&rig).await;
    assert!(begun.elapsed() < std::time::Duration::from_millis(500));
    assert_eq!(sent(&rig).len(), frames, "within the pace");
    assert_eq!(reads.load(Ordering::Acquire), console, "within the pace");
    release.store(true, Ordering::Release);
    rig.runtime.age_one_shot_tick(pace());
    tick(&rig).await;
    assert!(entries(&rig).iter().all(|e| !e.3), "{:?}", entries(&rig));
    assert_eq!(setters(&rig), 1, "nothing replayed");
    let thermal = rig.set(3, value(1, 1)).await;
    assert_eq!(thermal["result"]["status"], 1, "{thermal}");
    rig.stop().await;
}

/// In confirmed low power the tick takes nothing, reading neither the
/// console nor the firmware, and clears its pace: the first tick after a
/// resume reconciles at once, even when a tick spent the pace just before
/// the suspend.
#[tokio::test]
async fn the_tick_takes_nothing_in_low_power_and_reconciles_at_resume() {
    let rig = observed_thermal().await;
    pend(&rig).await;
    let (present, reads) = consoled(&rig);
    present.store(false, Ordering::Release);
    tick(&rig).await;
    assert_eq!(reads.load(Ordering::Acquire), 1, "the pace is spent");
    present.store(true, Ordering::Release);
    let power = windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT;
    let frames = sent(&rig).len();
    let captures = rig.factory_calls.load(Ordering::Acquire);
    rig.custody.lifecycle.ingress(power, 4);
    assert_eq!(rig.custody.lifecycle.active(), None);
    tick(&rig).await;
    tick(&rig).await;
    assert_eq!(sent(&rig).len(), frames, "no frame in low power");
    assert_eq!(rig.factory_calls.load(Ordering::Acquire), captures);
    assert_eq!(reads.load(Ordering::Acquire), 1, "no console read");
    rig.custody.lifecycle.ingress(power, 18);
    tick(&rig).await;
    assert_eq!(sent(&rig).len(), frames + 1, "one getter at resume");
    assert!(entries(&rig).iter().all(|e| !e.3), "{:?}", entries(&rig));
    rig.stop().await;
}

/// A pause the tick cleared itself leaves the next pause to the next tick,
/// with no epoch move or pace to wait for.
#[tokio::test]
async fn a_pause_after_a_tick_cleared_one_is_read_at_the_next_tick() {
    let rig = observed_thermal().await;
    pend(&rig).await;
    consoled(&rig);
    tick(&rig).await;
    assert!(entries(&rig).iter().all(|e| !e.3), "{:?}", entries(&rig));
    fault(&rig, OneShotFault::Timeout);
    assert_eq!(
        apply(&rig, 2, 2, Some(true), None).await,
        (3, INDETERMINATE.into())
    );
    let frames = sent(&rig).len();
    tick(&rig).await;
    assert_eq!(sent(&rig).len(), frames + 1, "the next tick reads it");
    assert!(entries(&rig).iter().all(|e| !e.3), "{:?}", entries(&rig));
    rig.stop().await;
}

/// A pause an observation cleared leaves the next pause to the next tick
/// too (`publish_one_shot`), though the tick before it found no user at the
/// console and spent its pace.
#[tokio::test]
async fn a_pause_after_an_observation_cleared_one_is_read_at_the_next_tick() {
    let rig = observed_thermal().await;
    let (present, reads) = consoled(&rig);
    present.store(false, Ordering::Release);
    pend(&rig).await;
    tick(&rig).await;
    assert_eq!(reads.load(Ordering::Acquire), 1);
    status(&rig).await;
    assert!(entries(&rig).iter().all(|e| !e.3), "{:?}", entries(&rig));
    present.store(true, Ordering::Release);
    fault(&rig, OneShotFault::Timeout);
    assert_eq!(
        apply(&rig, 2, 2, Some(true), None).await,
        (3, INDETERMINATE.into())
    );
    let frames = sent(&rig).len();
    tick(&rig).await;
    assert_eq!(sent(&rig).len(), frames + 1, "the next tick reads it");
    assert!(entries(&rig).iter().all(|e| !e.3), "{:?}", entries(&rig));
    rig.stop().await;
}

/// A one-shot job whose worker is not confirmed stopped is retried at the
/// pace without an epoch move, and nothing is read meanwhile.
#[tokio::test]
async fn an_in_flight_job_is_retried_at_the_pace_without_an_epoch_move() {
    let rig = observed_thermal().await;
    let (_, reads) = consoled(&rig);
    {
        let mut state = rig.port.state.lock().unwrap();
        state.mutation_open_fails = 1;
        state.mutation_worker_error = Some(Arc::new(|| io::Error::other("injected")));
    }
    assert_eq!(
        apply(&rig, 1, 2, Some(true), None).await,
        (3, PENDING.into())
    );
    let epoch = rig.custody.lifecycle.active();
    tick(&rig).await;
    assert_eq!(reads.load(Ordering::Acquire), 1);
    for _ in 0..5 {
        tick(&rig).await;
    }
    assert_eq!(reads.load(Ordering::Acquire), 1, "within the pace");
    rig.runtime.age_one_shot_tick(pace());
    tick(&rig).await;
    assert_eq!(rig.custody.lifecycle.active(), epoch);
    assert_eq!(reads.load(Ordering::Acquire), 2, "retried past the pace");
    assert!(sent(&rig).is_empty());
}

/// A readable control's request dropped after its setter was acknowledged
/// but its readback failed has no evidence of what applied: the next
/// observation reads it back with one getter, rather than saving the
/// completion an acknowledged write-only indicator would.
#[tokio::test]
async fn a_dropped_acknowledged_readable_request_is_read_back() {
    let rig = observed_thermal().await;
    rig.port.state.lock().unwrap().one_shot_query_timeout = true;
    let (reached, release) = hold_after_the_job(&rig);
    serve_until(
        &rig,
        &request(1, 2, Some(true), None),
        async move { reached.await.unwrap() },
        move || release.send(()).unwrap(),
        Ends::Drop,
    )
    .await;
    assert_eq!(entries(&rig), [(2, json!(true), Value::Null, true)]);
    let frames = sent(&rig).len();
    status(&rig).await;
    assert_eq!(sent(&rig).len(), frames + 1, "one getter reads it back");
    assert!(entries(&rig).is_empty(), "{:?}", entries(&rig));
    rig.stop().await;
}

/// A thermal preset request as managed's client writes it.
fn thermal_request(n: u8) -> Value {
    json!({"operation":"setPerformanceOverride","version":95,"requestId":format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}"),"value":value(1, 1)})
}

/// Answers each one-shot transfer after `latency` on the running clock, as
/// a device that is slow to answer while its driver still honours the job's
/// deadline.
fn slow_one_shot_transfers(rig: &Rig, latency: std::time::Duration) {
    let mut state = rig.port.state.lock().unwrap();
    state.one_shot_held = Some(Arc::new(AtomicBool::new(true)));
    state.latency = Some(latency);
}

/// A tick getter that finishes shortly before its job's deadline resolves
/// the entry within the tick, and leaves nothing in flight.
#[tokio::test]
async fn a_tick_getter_finishing_before_its_job_deadline_resolves_the_entry() {
    let rig = observed_thermal().await;
    pend(&rig).await;
    consoled(&rig);
    // The latency passes on the job's paused clock, and the tick runs frozen,
    // so a loaded host spends none of what the deadline leaves after it.
    rig.port.state.lock().unwrap().latency = Some(std::time::Duration::from_millis(800));
    let frames = sent(&rig).len();
    frozen(&rig.port, tick(&rig)).await;
    rig.port.state.lock().unwrap().latency = None;
    assert_eq!(sent(&rig).len(), frames + 1, "one getter");
    assert!(!rig.reader.one_shot_in_flight());
    assert!(entries(&rig).iter().all(|e| !e.3), "{:?}", entries(&rig));
    let thermal = rig.set(2, value(1, 1)).await;
    assert_eq!(thermal["result"]["status"], 1, "{thermal}");
    rig.stop().await;
}

/// A tick getter still waiting on the device at its job's deadline ends
/// early enough for the reader to retire it within the tick's bound
/// (`RETIRE_SLACK`): nothing stays in flight, so the entry pauses with the
/// record's pending message, not the in-flight job's, and the next tick
/// waits for its pace.
#[tokio::test]
async fn a_tick_getter_cut_at_its_job_deadline_is_retired_within_the_tick() {
    let rig = observed_thermal().await;
    pend(&rig).await;
    consoled(&rig);
    // The getter is sent within the job, and its reply would arrive just
    // past the job's deadline.
    slow_one_shot_transfers(&rig, std::time::Duration::from_millis(990));
    let begun = std::time::Instant::now();
    tick(&rig).await;
    assert!(begun.elapsed() < TICK_BOUND, "{:?}", begun.elapsed());
    rig.port.state.lock().unwrap().latency = None;
    assert!(!rig.reader.one_shot_in_flight(), "retired within the tick");
    assert_eq!(entries(&rig), [(0, json!(false), Value::Null, true)]);
    let frames = sent(&rig).len();
    tick(&rig).await;
    assert_eq!(sent(&rig).len(), frames, "within the pace");
    rig.stop().await;
}

/// A record that cannot be read, with no user at the console to reconcile
/// for, is read by the tick once per pace and epoch move, not once per
/// tick.
#[tokio::test]
async fn an_unreadable_record_is_read_by_the_tick_once_per_pace() {
    let rig = observed_thermal().await;
    let files = rig.files.clone();
    rig.stop().await;
    let restarted = Rig::restarted(files);
    restarted
        .custody
        .laptop
        .unreadable
        .store(true, Ordering::Release);
    let (present, _) = consoled(&restarted);
    present.store(false, Ordering::Release);
    assert_eq!(restarted.get().await["success"], true);
    let reads = || restarted.custody.laptop.reads.load(Ordering::Acquire);
    let before = reads();
    tick(&restarted).await;
    let first = reads();
    assert_eq!(first, before + 1, "the first tick reads the record");
    for _ in 0..3 {
        tick(&restarted).await;
    }
    assert_eq!(reads(), first, "within the pace");
    restarted.runtime.age_one_shot_tick(pace());
    restarted.custody.lifecycle.ingress(
        windows_sys::Win32::System::Services::SERVICE_CONTROL_POWEREVENT,
        10,
    );
    tick(&restarted).await;
    assert_eq!(reads(), first + 1, "once past the pace at a moved epoch");
    assert!(sent(&restarted).is_empty());
    restarted.stop().await;
}

/// Fatal admission evidence while the tick retires a job left in flight
/// fails that tick, as it fails every other step, rather than the next.
#[tokio::test]
async fn fatal_admission_evidence_while_retiring_a_job_fails_the_tick() {
    let rig = observed_thermal().await;
    consoled(&rig);
    {
        let mut state = rig.port.state.lock().unwrap();
        state.mutation_open_fails = 1;
        state.mutation_worker_error = Some(Arc::new(|| io::Error::other("injected")));
    }
    assert_eq!(
        apply(&rig, 1, 2, Some(true), None).await,
        (3, PENDING.into())
    );
    // The tick checks custody integrity once before it retires the job, and
    // again as it retires it (`ReadSource::settle_one_shot`), which fails.
    rig.custody.integrity_lost_at.store(2, Ordering::Release);
    let reconcile = rig.source.lock().await.reconcile_paused_laptop_controls();
    let error = reconcile.expect("a publisher").await.unwrap_err();
    assert!(
        crate::installed::readiness::thermal_mutation::is_fatal_admission(&error),
        "{error}"
    );
    assert!(sent(&rig).is_empty());
}

/// While the guardian startup requires recovery, managed answers a one-shot
/// write before it reads anything: the record's pending message while it
/// requires reconciliation (ServiceControlRuntime.cs 5709-5712), else the
/// `WritesBlocked` reply (5713-5721), into which `GetStatus` projects the
/// fence. Nothing is reconciled, claimed or sent.
#[cfg(feature = "service-fan-stop-v1")]
#[tokio::test]
async fn a_fenced_startup_refuses_a_one_shot_write() {
    use openblade_domain::fan_stop::reservation::StartupDisposition;
    // No record: the unavailable reply.
    let rig = admitted().await;
    super::fan_stop::fence(&rig, StartupDisposition::Unresolved);
    assert_eq!(
        apply(&rig, 1, 2, Some(true), None).await,
        (2, UNAVAILABLE.into())
    );
    assert!(sent(&rig).is_empty());
    assert!(record(&rig).is_none());
    rig.stop().await;
    // A pending record: its pending message, without the reconciliation
    // the request would otherwise run.
    let rig = admitted().await;
    pend(&rig).await;
    super::fan_stop::fence(&rig, StartupDisposition::Unknown);
    let (before, captures) = (sent(&rig), rig.factory_calls.load(Ordering::Acquire));
    assert_eq!(
        apply(&rig, 1, 2, Some(true), None).await,
        (2, PENDING.into())
    );
    assert_eq!(sent(&rig), before);
    assert_eq!(rig.factory_calls.load(Ordering::Acquire), captures);
    assert_eq!(entries(&rig), [(0, json!(false), Value::Null, true)]);
    rig.stop().await;
}

/// The origin tick owes no reconciliation under the fence: managed
/// reconciles in `ObserveCoreAsync` (ServiceControlRuntime.cs 17922), which
/// `ObserveAsync` does not reach while the guardian blocks ordinary
/// hardware (11260-11264). A paused record's getter sends no frame, at any
/// tick, and the record stays pending.
#[cfg(feature = "service-fan-stop-v1")]
#[tokio::test]
async fn a_fenced_startup_reconciles_nothing_at_the_origin_tick() {
    use openblade_domain::fan_stop::reservation::StartupDisposition;
    let rig = observed_thermal().await;
    consoled(&rig);
    pend(&rig).await;
    super::fan_stop::fence(&rig, StartupDisposition::Unresolved);
    let (before, captures) = (sent(&rig), rig.factory_calls.load(Ordering::Acquire));
    for _ in 0..3 {
        tick(&rig).await;
    }
    assert_eq!(sent(&rig), before);
    assert_eq!(rig.factory_calls.load(Ordering::Acquire), captures);
    assert_eq!(entries(&rig), [(0, json!(false), Value::Null, true)]);
    rig.stop().await;
}
