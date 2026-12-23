//! Windows power and session notices that land inside a thermal recipe.
//! Every notice advances the lifecycle epoch the recipe's capture pins
//! (`PinnedFresh`, `CleanupFresh`, as `WindowsGuard` and `CleanupGuard` do).
//! A recipe that has journaled no setter is refused and may be sent again;
//! one in flight goes on when nothing it depends on changed
//! (`origin_lifetime::InFlight`), and stops before its next setter otherwise.
use super::*;
use crate::service_status::PROTOCOL_VERSION;
use windows_sys::Win32::System::Services::{
    SERVICE_CONTROL_POWEREVENT as POWER, SERVICE_CONTROL_SESSIONCHANGE as SESSION,
};

const SUSPEND: u32 = 4;
const RESUME_SUSPEND: u32 = 7;
/// PBT_APMBATTERYLOW, an event the lifecycle gives no meaning.
const BATTERY_LOW: u32 = 9;
/// PBT_APMPOWERSTATUSCHANGE.
const STATUS: u32 = 10;
const RESUME_AUTOMATIC: u32 = 18;
const SESSION_LOGON: u32 = 5;
#[cfg(feature = "service-fan-mutation-v2")]
const SESSION_LOGOFF: u32 = 6;
const SESSION_LOCK: u32 = 7;
const SESSION_UNLOCK: u32 = 8;
/// Adapter readings: battery, and the full adapter.
const ON_BATTERY: u8 = 0;
const FULL: u8 = 15;
/// A second of the lifecycle's test clock.
const SECOND: i64 = 10_000_000;
/// Windows power kinds as `Lifecycle::observe_power_kind` takes them.
const KIND_BATTERY: u8 = 1;
const KIND_AC: u8 = 2;

/// A thermal or battery request, what it sends and the rows it ends with.
#[derive(Clone, Copy, Debug)]
enum Recipe {
    #[cfg(feature = "service-fan-mutation-v2")]
    Fixed,
    Performance,
    Custom,
    #[cfg(feature = "service-hyperboost-v1")]
    HyperBoostEntry,
    /// The restore pair and the battery preset's pair.
    #[cfg(feature = "service-hyperboost-v1")]
    HyperBoostExit,
    #[cfg(feature = "service-battery-policy-v1")]
    BatteryPolicy,
    #[cfg(feature = "service-temporary-charge-v1")]
    FullCharge,
}
impl Recipe {
    /// Each recipe with the adapter readings it runs on.
    fn all() -> Vec<(Self, u8)> {
        vec![
            #[cfg(feature = "service-fan-mutation-v2")]
            (Self::Fixed, ON_BATTERY),
            #[cfg(feature = "service-fan-mutation-v2")]
            (Self::Fixed, FULL),
            (Self::Performance, ON_BATTERY),
            (Self::Performance, FULL),
            (Self::Custom, FULL),
            #[cfg(feature = "service-hyperboost-v1")]
            (Self::HyperBoostEntry, FULL),
            #[cfg(feature = "service-hyperboost-v1")]
            (Self::HyperBoostExit, ON_BATTERY),
            #[cfg(feature = "service-battery-policy-v1")]
            (Self::BatteryPolicy, ON_BATTERY),
            #[cfg(feature = "service-battery-policy-v1")]
            (Self::BatteryPolicy, FULL),
            #[cfg(feature = "service-temporary-charge-v1")]
            (Self::FullCharge, FULL),
        ]
    }
    fn is_battery(self) -> bool {
        #[cfg(feature = "service-battery-policy-v1")]
        if matches!(self, Self::BatteryPolicy) {
            return true;
        }
        #[cfg(feature = "service-temporary-charge-v1")]
        if matches!(self, Self::FullCharge) {
            return true;
        }
        false
    }
    fn setters(self) -> usize {
        match self {
            #[cfg(feature = "service-fan-mutation-v2")]
            Self::Fixed => 4,
            Self::Performance => 2,
            Self::Custom => 4,
            #[cfg(feature = "service-hyperboost-v1")]
            Self::HyperBoostEntry => 2,
            #[cfg(feature = "service-hyperboost-v1")]
            Self::HyperBoostExit => 4,
            #[cfg(feature = "service-battery-policy-v1")]
            Self::BatteryPolicy => 1,
            #[cfg(feature = "service-temporary-charge-v1")]
            Self::FullCharge => 1,
        }
    }
    fn request(self, n: u32, adapter: u8) -> Value {
        let id = format!("aaaaaaaa-bbbb-cccc-dddd-{n:012}");
        let performance = |value: Value| json!({"operation":"setPerformanceOverride","version":PROTOCOL_VERSION,"requestId":id,"value":value});
        #[cfg(feature = "service-hyperboost-v1")]
        let hyperboost = |enabled| json!({"operation":"setHyperBoost","version":PROTOCOL_VERSION,"requestId":id.replace("dddd", "eeee"),"enabled":enabled});
        match self {
            #[cfg(feature = "service-fan-mutation-v2")]
            Self::Fixed => fan_request(n, Some(1), 3700),
            Self::Performance => performance(value(if adapter == ON_BATTERY { 3 } else { 2 }, 1)),
            Self::Custom => performance(
                json!({"value":5,"lifetime":1,"customPerformance":{"cpu":2,"gpu":1,"maximumFans":false,"gpuClockOffsets":null},"gpuClockTuning":null}),
            ),
            #[cfg(feature = "service-hyperboost-v1")]
            Self::HyperBoostEntry => hyperboost(true),
            #[cfg(feature = "service-hyperboost-v1")]
            Self::HyperBoostExit => hyperboost(false),
            #[cfg(feature = "service-battery-policy-v1")]
            Self::BatteryPolicy => {
                battery_request(n, "setBatteryPolicy", json!({"chargeLimitPercent":70}))
            }
            #[cfg(feature = "service-temporary-charge-v1")]
            Self::FullCharge => battery_request(n, "setFullChargeOverride", json!(true)),
        }
    }
    /// A rig whose captures pin the epoch, in the state the recipe leaves.
    async fn rig(self, adapter: u8) -> Rig {
        let files = MemoryFiles::default();
        files.profiles_with(1, Some(3));
        let rig = Rig::new(files);
        *rig.custody.origin_for_fan.lock().unwrap() = Some(rig.origin.clone());
        {
            let mut state = rig.port.state.lock().unwrap();
            // Balanced with Automatic fans.
            state.selectors = [0; 2];
            state.fans = [0; 2];
            state.actual = adapter;
            #[cfg(feature = "service-hyperboost-v1")]
            if matches!(self, Self::HyperBoostExit) {
                state.selectors = [7; 2];
            }
        }
        rig.metadata
            .store(u8::from(adapter == ON_BATTERY), Ordering::Release);
        rig.custody.pinned_fresh.store(true, Ordering::Release);
        rig.get().await;
        rig
    }
}
fn kind(adapter: u8) -> u8 {
    if adapter == ON_BATTERY {
        KIND_BATTERY
    } else {
        KIND_AC
    }
}
/// One notice as native ingress delivers it: a power notice samples the
/// Windows power kind before the lifecycle sees it (`native::set_ingress`).
fn notice(custody: &Custody, sampled: u8, code: u32, event: u32) {
    if code == POWER {
        custody.lifecycle.observe_power_kind(Some(sampled));
    }
    custody.lifecycle.ingress(code, event);
}
fn writes(rig: &Rig) -> usize {
    rig.port.state.lock().unwrap().writes
}
/// Runs `change` as setter `nth` from now is sent, after the rig's own row
/// check. The next admission sees it.
fn at_setter(rig: &Rig, nth: usize, change: impl Fn(&Custody) + Send + Sync + 'static) {
    let custody = Arc::downgrade(&rig.custody);
    let mut state = rig.port.state.lock().unwrap();
    let at = state.writes + nth;
    let previous = state.before_write.take();
    state.before_write = Some(Arc::new(move |number| {
        if let Some(previous) = &previous {
            previous(number);
        }
        if number == at {
            change(&custody.upgrade().unwrap());
        }
    }));
}
/// Whether a restarted Service would find a possibly submitted setter
/// unsettled in the journal, which fences every later write.
fn pending(rig: &Rig) -> bool {
    Storage::open(Box::new(rig.files.clone()), SID)
        .unwrap()
        .pending()
}
/// The progress of each row request `n` journaled, read without the store.
fn progress(rig: &Rig, n: u32) -> Vec<u64> {
    let id = format!("-{n:012}");
    let journal = rig.files.read("thermal-mutation.journal").unwrap();
    journal
        .unwrap_or_default()
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice::<Value>(line).unwrap())
        .filter(|row| row["request"].as_str().unwrap().ends_with(&id))
        .map(|row| row["progress"].as_u64().unwrap())
        .collect()
}
/// What a recipe ended as: its reply, rows, setters and device state.
type Ended = (Value, Vec<u64>, usize, [u8; 2], [u8; 2], bool);
async fn run(rig: &Rig, recipe: Recipe, adapter: u8) -> Ended {
    let before = writes(rig);
    let reply = rig.request(recipe.request(1, adapter)).await;
    let rows = progress(rig, 1);
    let state = rig.port.state.lock().unwrap();
    (
        reply["result"].clone(),
        rows,
        state.writes - before,
        state.selectors,
        state.fans,
        pending(rig),
    )
}
/// Notices that change nothing the recipe depends on, by name.
type Notices = (&'static str, &'static [(u32, u32)]);
const UNCHANGED: [Notices; 4] = [
    ("a power status", &[(POWER, STATUS)]),
    ("two power statuses", &[(POWER, STATUS), (POWER, STATUS)]),
    (
        "the same user's session",
        &[(SESSION, SESSION_LOCK), (SESSION, SESSION_UNLOCK)],
    ),
    (
        "both, and another session",
        &[(SESSION, SESSION_LOGON), (POWER, STATUS)],
    ),
];

/// A notice that changes nothing, after any setter of any recipe, leaves
/// the reply, rows, setters, device state and owner of the same recipe
/// without it. The first kind of notice runs at every setter, the others at
/// the first.
#[tokio::test]
async fn a_recipe_in_flight_passes_a_notice_that_changes_nothing() {
    for (recipe, adapter) in Recipe::all() {
        let expected = run(&recipe.rig(adapter).await, recipe, adapter).await;
        assert_eq!(expected.0["status"], 1, "{recipe:?}: {expected:?}");
        assert_eq!(expected.2, recipe.setters(), "{recipe:?}");
        for (index, (name, notices)) in UNCHANGED.into_iter().enumerate() {
            let last = if index == 0 { recipe.setters() } else { 1 };
            for setter in 1..=last {
                let case = format!("{recipe:?} at {adapter}: {name} at setter {setter}");
                let rig = recipe.rig(adapter).await;
                at_setter(&rig, setter, move |custody| {
                    for (code, event) in notices {
                        notice(custody, kind(adapter), *code, *event);
                    }
                });
                let epoch = rig.custody.lifecycle.active().unwrap();
                let ended = run(&rig, recipe, adapter).await;
                assert!(rig.custody.lifecycle.active().unwrap() > epoch, "{case}");
                assert_eq!(ended, expected, "{case}");
                #[cfg(feature = "service-fan-mutation-v2")]
                if matches!(recipe, Recipe::Fixed) {
                    assert!(rig.storage.outstanding_fan(), "{case}");
                }
                // The next request still writes: nothing was left fenced.
                let next = rig.request(Recipe::Performance.request(2, adapter)).await;
                assert!(!pending(&rig), "{case}: {next}");
                #[cfg(feature = "service-hyperboost-v1")]
                if matches!(recipe, Recipe::HyperBoostEntry) {
                    continue;
                }
                rig.origin.stop();
                let _ = rig.drain().await;
            }
        }
    }
}

/// The resume notice Windows sends when the user returns belongs to the
/// resume the recipe was captured after, and changes nothing: right behind
/// it, and after the two seconds that give it a gate generation of its own.
#[tokio::test]
async fn a_recipe_in_flight_passes_the_second_notice_of_one_resume() {
    for (recipe, adapter) in Recipe::all() {
        for late in [false, true] {
            let case = format!("{recipe:?} at {adapter}, late {late}");
            let rig = recipe.rig(adapter).await;
            let lifecycle = &rig.custody.lifecycle;
            notice(&rig.custody, kind(adapter), POWER, SUSPEND);
            notice(&rig.custody, kind(adapter), POWER, RESUME_AUTOMATIC);
            let resumed = lifecycle.low_power().unwrap();
            assert_eq!(resumed.generation, 2, "{case}");
            at_setter(&rig, 1, move |custody| {
                if late {
                    let returned = resumed.timestamp + 3 * SECOND;
                    let lifecycle = &custody.lifecycle;
                    lifecycle.observe_power_kind(Some(kind(adapter)));
                    lifecycle.ingress_at(POWER, RESUME_SUSPEND, returned);
                } else {
                    notice(custody, kind(adapter), POWER, RESUME_SUSPEND);
                }
            });
            let ended = run(&rig, recipe, adapter).await;
            assert_eq!(ended.0["status"], 1, "{case}: {ended:?}");
            assert_eq!(ended.2, recipe.setters(), "{case}");
            if late {
                let generation = rig.custody.lifecycle.low_power().unwrap().generation;
                assert_eq!(generation, 4, "{case}");
            }
        }
    }
}

/// A resume that lands inside an admission, after its lifecycle check, is
/// refused by its result (`in_flight_proof`): wherever it lands once the
/// first setter is sent, no further setter follows it.
#[tokio::test]
async fn a_resume_inside_an_admission_sends_no_further_setter() {
    let mut between = 0;
    for skipped in 0.. {
        let rig = Recipe::Performance.rig(FULL).await;
        at_setter(&rig, 1, move |custody| {
            custody.notice_skip.store(skipped, Ordering::Release);
            *custody.notice_during_authorize.lock().unwrap() =
                Some((POWER, RESUME_AUTOMATIC, None));
        });
        let landed = |custody: &Custody| custody.notice_during_authorize.lock().unwrap().is_none();
        let late = Arc::new(AtomicBool::new(false));
        let seen = late.clone();
        at_setter(&rig, 2, move |custody| {
            seen.store(landed(custody), Ordering::Release);
        });
        let reply = rig.request(Recipe::Performance.request(1, FULL)).await;
        assert!(!late.load(Ordering::Acquire), "{skipped}: {reply}");
        if writes(&rig) == 2 {
            break;
        }
        assert!(landed(&rig.custody), "{skipped}: {reply}");
        assert_eq!(writes(&rig), 1, "{skipped}: {reply}");
        assert!(pending(&rig), "{skipped}: {reply}");
        between += 1;
    }
    assert!(between > 1, "{between}");
}

/// What still ends a recipe in flight. The first runs at every setter but
/// the last, and at the only one, the others at the first.
type Change = (&'static str, fn(&Custody, u8));
const CHANGES: [Change; 11] = [
    ("a suspend and its resume", |custody, adapter| {
        notice(custody, kind(adapter), POWER, SUSPEND);
        notice(custody, kind(adapter), POWER, RESUME_AUTOMATIC);
    }),
    ("a suspend", |custody, adapter| {
        notice(custody, kind(adapter), POWER, SUSPEND);
    }),
    ("a resume whose suspend was missed", |custody, adapter| {
        notice(custody, kind(adapter), POWER, RESUME_AUTOMATIC);
    }),
    ("an unknown power event", |custody, adapter| {
        notice(custody, kind(adapter), POWER, BATTERY_LOW);
    }),
    // The adapter still reads its old class, so only the sample tells.
    ("a changed Windows source", |custody, adapter| {
        notice(custody, 3 - kind(adapter), POWER, STATUS);
    }),
    ("a source that changed and came back", |custody, adapter| {
        notice(custody, 3 - kind(adapter), POWER, STATUS);
        notice(custody, kind(adapter), POWER, STATUS);
    }),
    // `fresh_refuse` stands for every refused Windows supplier: another
    // console session, user or logon, and a locked one.
    ("a session the capture refuses", |custody, adapter| {
        notice(custody, kind(adapter), SESSION, SESSION_LOCK);
        custody.fresh_refuse.store(true, Ordering::Release);
    }),
    ("a competing controller", |custody, adapter| {
        notice(custody, kind(adapter), POWER, STATUS);
        custody.controller.store(true, Ordering::Release);
    }),
    ("another custody generation", |custody, adapter| {
        notice(custody, kind(adapter), POWER, STATUS);
        custody.generation.store(8, Ordering::Release);
    }),
    ("lost custody", |custody, adapter| {
        notice(custody, kind(adapter), POWER, STATUS);
        custody.authority_for_fan.store(1, Ordering::Release);
    }),
    ("Stop", |custody, adapter| {
        notice(custody, kind(adapter), POWER, STATUS);
        let origin = custody.origin_for_fan.lock().unwrap();
        origin.as_ref().unwrap().stop();
    }),
];

/// Everything the recipe depends on still stops it before its next setter,
/// with the row of the last one unsettled and nothing replayed.
#[tokio::test]
async fn a_recipe_in_flight_stops_before_the_next_setter_at_a_change() {
    for (recipe, adapter) in Recipe::all() {
        for (index, (name, change)) in CHANGES.into_iter().enumerate() {
            let last = if index == 0 {
                recipe.setters().max(2)
            } else {
                2
            };
            for setter in 1..last {
                let case = format!("{recipe:?} at {adapter}: {name} at setter {setter}");
                let rig = recipe.rig(adapter).await;
                let changed = Arc::new(tokio::sync::Notify::new());
                let done = changed.clone();
                at_setter(&rig, setter, move |custody| {
                    change(custody, adapter);
                    done.notify_one();
                });
                let request = recipe.request(1, adapter);
                if name == "Stop" {
                    // Stop ends the exchange with the Service: no reply.
                    let payload = serde_json::to_vec(&request).unwrap();
                    let served =
                        disconnect::serve_disconnected(&rig, payload, changed.notified(), || {});
                    let _ = served.await;
                } else {
                    let reply = rig.request(request).await;
                    assert_ne!(reply["result"]["status"], 1, "{case}: {reply}");
                }
                assert_eq!(writes(&rig), setter, "{case}");
                assert!(pending(&rig), "{case}");
            }
        }
    }
}

/// Before the first setter's row, any notice refuses the recipe as it did:
/// nothing is sent, no setter is journaled, the store is not fenced, and
/// the same request then succeeds. A battery write's second power read is
/// the one after its preparation row, which starts no flight.
#[tokio::test]
async fn a_notice_before_the_first_setter_refuses_and_leaves_nothing_behind() {
    for (recipe, adapter) in Recipe::all() {
        let cases = [
            (1, POWER, STATUS),
            (1, SESSION, SESSION_LOCK),
            (2, POWER, STATUS),
        ];
        for (nth, code, event) in cases {
            if nth == 2 && !recipe.is_battery() {
                continue;
            }
            let case = format!("{recipe:?} at {adapter}: {code}/{event} at read {nth}");
            let rig = recipe.rig(adapter).await;
            let custody = Arc::downgrade(&rig.custody);
            let at = rig.port.state.lock().unwrap().power_reads + nth;
            rig.port.state.lock().unwrap().on_power = Some(Arc::new(move |read| {
                if read == at {
                    notice(&custody.upgrade().unwrap(), kind(adapter), code, event);
                }
            }));
            let refused = run(&rig, recipe, adapter).await;
            assert_ne!(refused.0["status"], 1, "{case}: {refused:?}");
            assert_eq!((refused.2, refused.5), (0, false), "{case}: {refused:?}");
            assert!(
                refused.1.iter().all(|progress| matches!(progress, 0 | 6)),
                "{case}: {refused:?}"
            );
            assert!(
                nth == 1 || refused.1.first() == Some(&0),
                "{case}: {refused:?}"
            );
            let again = rig.request(recipe.request(2, adapter)).await;
            assert_eq!(again["result"]["status"], 1, "{case}: {again}");
            assert_eq!(writes(&rig), recipe.setters(), "{case}");
        }
    }
}

/// Owned Stop's handback of manual fans, which no console user owns: the
/// logoff and power notices of a system shutdown leave it to finish, and a
/// suspend, a source change or a lost custody ends it between its setters.
#[cfg(feature = "service-fan-mutation-v2")]
#[tokio::test]
async fn an_owned_handback_in_flight_passes_a_notice_that_changes_nothing() {
    // The owner's own capture starts Stop's job unless a notice came first;
    // the Service's cleanup capture starts it otherwise.
    for service in [false, true] {
        for adapter in [ON_BATTERY, FULL] {
            for setter in 1..=2 {
                let case = format!("service {service} at {adapter}, setter {setter}");
                let rig = stopping(service, adapter).await;
                at_setter(&rig, setter, move |custody| {
                    notice(custody, kind(adapter), SESSION, SESSION_LOGOFF);
                    notice(custody, kind(adapter), POWER, STATUS);
                });
                rig.origin.stop();
                rig.stop().await;
                let rows = progress(&rig, 1);
                assert_eq!(rows[rows.len() - 6..], [31, 40, 41, 42, 43, 50], "{case}");
                assert_eq!(writes(&rig), 6, "{case}");
                assert!(!rig.storage.outstanding_fan(), "{case}");
            }
            for (name, change) in CHANGES {
                // Stop has already come, and its cleanup needs no session.
                if name == "Stop" {
                    continue;
                }
                let case = format!("service {service} at {adapter}: {name}");
                let rig = stopping(service, adapter).await;
                at_setter(&rig, 1, move |custody| change(custody, adapter));
                rig.origin.stop();
                let drained = rig.drain().await;
                assert!(drained.is_err(), "{case}");
                assert_eq!(writes(&rig), 5, "{case}: {drained:?}");
                assert_eq!(progress(&rig, 1).last(), Some(&40), "{case}");
            }
        }
    }
}
/// A rig with owned Fixed fans, the Service's cleanup admission wired and,
/// for `service`, a notice since that the owner's capture cannot pass.
#[cfg(feature = "service-fan-mutation-v2")]
async fn stopping(service: bool, adapter: u8) -> Rig {
    let rig = Recipe::Fixed.rig(adapter).await;
    let custody = rig.custody.clone();
    rig.runtime
        .read_cleanup(move |passed, scope| CleanupFresh::capture(custody.clone(), passed, scope));
    let entered = run(&rig, Recipe::Fixed, adapter).await;
    assert_eq!(entered.0["status"], 1, "{entered:?}");
    if service {
        notice(&rig.custody, kind(adapter), POWER, STATUS);
    }
    rig
}

/// Owned Stop's exit of owned HyperBoost, under the same admission.
#[cfg(all(
    feature = "service-hyperboost-v1",
    feature = "service-profile-triggers-v1"
))]
#[tokio::test]
async fn an_owned_exit_in_flight_passes_a_notice_that_changes_nothing() {
    let unchanged: Change = ("a logoff and a power status", |custody, adapter| {
        notice(custody, kind(adapter), SESSION, SESSION_LOGOFF);
        notice(custody, kind(adapter), POWER, STATUS);
    });
    // Stop has already come, and its cleanup needs no session.
    let changes = CHANGES.into_iter().filter(|(name, _)| *name != "Stop");
    let cases = std::iter::once((unchanged, 4)).chain(changes.map(|change| (change, 3)));
    for ((name, change), writes_after) in cases {
        let rig = Recipe::HyperBoostEntry.rig(FULL).await;
        let custody = rig.custody.clone();
        rig.runtime.read_cleanup(move |passed, scope| {
            CleanupFresh::capture(custody.clone(), passed, scope)
        });
        let entered = run(&rig, Recipe::HyperBoostEntry, FULL).await;
        assert_eq!(entered.0["status"], 1, "{name}: {entered:?}");
        at_setter(&rig, 1, move |custody| change(custody, FULL));
        rig.origin.stop();
        assert_eq!(rig.drain().await.is_ok(), writes_after == 4, "{name}");
        assert_eq!(writes(&rig), writes_after, "{name}");
        assert_eq!(pending(&rig), writes_after != 4, "{name}");
    }
}
