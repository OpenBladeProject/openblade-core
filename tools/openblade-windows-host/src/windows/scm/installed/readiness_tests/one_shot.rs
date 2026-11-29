//! `applyOneShotLaptopControl` through the installed dispatcher on exact
//! RZ09-0581 over the scripted fixture: managed's replies, pending record
//! and published members for each control, every gate, stop-on-ambiguity
//! and the read-only reconciliation, before and after a restart.
use super::*;
use crate::discovery::performance::mutation_fixture::OneShotFault;

/// The record's name in the rig's files (`laptop_pending_store`).
pub(super) const RECORD: &str = "laptop-control-pending.json";
const IDENTITY: &str = "RZ09-0581|1532:02E0";

const ACTIVE_USER: &str = "The active interactive Windows user is required.";
const UNAVAILABLE: &str = "This laptop control is unavailable right now.";
const AUTHORITY_CHANGED: &str = "Laptop-control write authority changed before submission.";
const NOT_APPLIED: &str = "The battery write was definitively not applied.";
const INDETERMINATE: &str =
    "The laptop-control write is unconfirmed: The battery write outcome is indeterminate.";
const MISACKNOWLEDGED: &str = "The laptop-control write is unconfirmed: The acknowledged payload did not match the admitted command response.";
const MISMATCH: &str = "The laptop control did not match the requested setting.";
const PENDING: &str =
    "OpenBlade must read the pending laptop-control state before further control writes.";
const MICROPHONE_PENDING: &str = "The microphone indicator write is unconfirmed. Its firmware state cannot be read; control writes remain paused.";
const RECONCILED: &str = "Laptop-control state was read. An unconfirmed request will not be replayed automatically; use its explicit control to request it again.";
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
    attempts: AtomicUsize,
    /// Every read fails with an ordinary error.
    unreadable: AtomicBool,
    /// Runs once at the start of the next replace, as the world changing
    /// while the record is saved.
    before: StdMutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl LaptopRecord {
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
        if self.fail_at.load(Ordering::Acquire) == attempt {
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
        Ok(())
    }
    /// Fails the `nth` replace attempt from now.
    fn fail(&self, nth: usize) {
        self.fail_at.store(
            self.attempts.load(Ordering::Acquire) + nth,
            Ordering::Release,
        );
    }
}

/// The request as managed's client writes it.
fn request(n: u8, control: i32, enabled: Option<bool>, mode: Option<i32>) -> Value {
    json!({
        "operation": "applyOneShotLaptopControl",
        "version": 91,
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

/// The record's entries as (control, enabled, mode, reconciliation required).
fn entries(rig: &Rig) -> Vec<(i64, Value, Value, bool)> {
    let Some(document) = record(rig) else {
        return Vec::new();
    };
    assert_eq!(document["Version"], 1);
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
    let observed = rig.request(json!({"operation":"observeState","version":91,"requestId":"eeeeeeee-bbbb-cccc-1111-000000000001","includeLiveReadings":false,"requestedLiveReadings":0,"effectiveLiveReadings":0})).await;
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
/// or sent, and is kept.
#[tokio::test]
async fn a_record_of_another_identity_refuses_and_is_kept() {
    let rig = admitted().await;
    let other = json!({"Version":1,"Machine":"PC","Identity":"RZ09-0528|1532:02C6","Entries":[{"Requested":{"Control":2,"Enabled":true,"FunctionKeyMode":null},"ReconciliationRequired":false}]});
    rig.files.put(RECORD, other.clone());
    assert_eq!(
        apply(&rig, 1, 0, Some(false), None).await,
        (2, IDENTITY_MISMATCH.into())
    );
    assert!(sent(&rig).is_empty());
    assert_eq!(record(&rig).unwrap(), other);
    rig.stop().await;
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
/// acknowledgement stops further one-shot writes: the entry stays pending,
/// writes are published blocked, and the next request reads instead of
/// writing. A matching reading resolves it; nothing is replayed.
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
        // An observation reads none of the getters, so it resolves nothing.
        status(&rig).await;
        assert_eq!(entries(&rig), [(0, json!(false), Value::Null, true)]);
        // Another control is refused too, and reconciles the pending one
        // read-only.
        assert_eq!(
            apply(&rig, 2, 2, Some(true), None).await,
            (2, PENDING.into()),
            "{fault_kind:?}"
        );
        assert_eq!(setters(&rig), 1, "{fault_kind:?}: nothing replayed");
        assert_eq!(sent(&rig).last(), Some(&(0x0f, 0x98, false)));
        let latest = published_status(&rig).await;
        assert_eq!(latest["message"], RECONCILED);
        let applied = fault_kind != OneShotFault::Fail;
        assert_eq!(latest["startupAnimationEnabled"], json!(!applied));
        // A reading that differs leaves a tombstone, which requires nothing.
        let expected: Vec<(i64, Value, Value, bool)> = if applied {
            Vec::new()
        } else {
            vec![(0, json!(false), Value::Null, false)]
        };
        assert_eq!(entries(&rig), expected, "{fault_kind:?}");
        status(&rig).await;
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
/// blocked from the first status, the next request reconciles read-only,
/// and nothing is replayed.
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
    // The restarted firmware never applied it.
    status(&restarted).await;
    assert_eq!(
        apply(&restarted, 2, 0, Some(false), None).await,
        (2, PENDING.into())
    );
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

/// A pending microphone indicator has no getter, so it stays paused with
/// managed's message, across a restart.
#[tokio::test]
async fn a_pending_microphone_indicator_stays_paused() {
    let rig = admitted().await;
    fault(&rig, OneShotFault::Timeout);
    assert_eq!(
        apply(&rig, 1, 3, Some(true), None).await,
        (3, INDETERMINATE.into())
    );
    for n in 2..4 {
        assert_eq!(
            apply(&rig, n, 2, Some(true), None).await,
            (2, MICROPHONE_PENDING.into())
        );
    }
    assert_eq!(sent(&rig), [(0x18, 0x04, true)]);
    let files = rig.files.clone();
    rig.stop().await;
    let restarted = Rig::restarted(files);
    status(&restarted).await;
    assert_eq!(
        apply(&restarted, 4, 0, Some(true), None).await,
        (2, MICROPHONE_PENDING.into())
    );
    assert!(sent(&restarted).is_empty());
    restarted.stop().await;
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
