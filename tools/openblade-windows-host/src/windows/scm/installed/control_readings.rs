//! When the read job asks for the battery and laptop-control getters
//! (`discovery::performance::Control`), and what becomes of their answers.
//!
//! Managed `ReadFullDeviceObservationAsync` reads them with every full
//! observation, at most every `FullObservationInterval`, and its fast
//! observations between keep the values. Here each getter has its own slot.
//! It is due under every new read admission, on whichever job runs first (at
//! start the Service's own verification read, so no client has to ask), and
//! then every `INTERVAL` on an observation a client asked for. The Service's
//! own later reads ask for nothing that was answered. Managed's periodic loop
//! does the same in the steady state, but reads the full state every 15 s
//! while it maintains desired state or a transition is pending.
//!
//! An answer without a value is unknown, as managed publishes null for a
//! getter that failed. A getter whose exchange did not complete spent a
//! transaction ID that is never issued again, so it backs off, and after
//! `FAILURES` in a row it is not asked again until a new admission. Another
//! getter's slot is untouched. The laptop-control step of a reconciliation
//! (`one_shot::step`) asks through the same slots, so a trigger that repeats
//! does not ask a silent getter each time; the user's own save asks at once,
//! and counts the same. A slot moves on only once its reading was
//! accepted, so one that never reached the status is asked for again.
//! A device the presence probe withdraws loses its answers, so the next job
//! reads every one again, as managed's full observation of a returned device
//! does.
use super::{ReadAdmission, ReadSource};
use crate::discovery::performance::{
    Control, ControlQueries, ControlRead, ControlReads, ControlValue,
};
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
use openblade_protocol::laptop_control::{Readable, Setting};
use std::{cell::RefCell, time::Duration};
use tokio::time::Instant;

/// Managed `FullObservationInterval` (ServiceControlRuntime.cs 569).
pub(in super::super) const INTERVAL: Duration = Duration::from_secs(10);
/// How many incomplete exchanges in a row end a getter for its admission.
/// With the doubling back-off it spends six transaction IDs over five
/// minutes, never more.
const FAILURES: u32 = 6;

/// How long a published battery reading holds beside a confirmed state: the
/// interval and the state's own retention, so the value lasts from one
/// reading to the observation that takes the next. The state itself is
/// retired sooner, and the battery with it.
#[cfg(feature = "service-battery-policy-v1")]
pub(in super::super) const BATTERY_WINDOW: Duration =
    Duration::from_secs(INTERVAL.as_secs() + super::RETENTION_WINDOW.as_secs());

/// What the read job learned about one battery member: nothing (`None`), that
/// it is unknown now (`Some(None)`), or its value.
#[cfg(feature = "service-battery-policy-v1")]
pub(in super::super) type Learned<T> = Option<Option<T>>;

/// The runtime's battery observation (`Runtime::retain_battery_readings`),
/// which a request's own readbacks share.
#[cfg(feature = "service-battery-policy-v1")]
pub(in super::super) struct BatterySink {
    /// Records an accepted reading: the raw policy and the temporary charge.
    pub(in super::super) observe: Box<dyn Fn(Learned<u8>, Learned<bool>)>,
    /// What is held for `BATTERY_WINDOW`: the raw policy and the temporary
    /// charge, when both are known.
    pub(in super::super) held: Box<dyn Fn() -> Option<(u8, Option<bool>)>>,
}

/// The getters whose values this composition publishes.
const PUBLISHED: u8 = {
    let mut mask = 0;
    if cfg!(feature = "service-battery-policy-v1") {
        mask |= Control::BatteryPolicy.bit() | Control::TemporaryFullCharge.bit();
    }
    if cfg!(feature = "service-one-shot-laptop-controls-v1") {
        mask |= Control::StartupAnimation.bit()
            | Control::FunctionKeyPrimary.bit()
            | Control::GamingMode.bit();
    }
    mask
};

#[derive(Clone, Copy)]
struct Slot {
    admission: ReadAdmission,
    /// `None` once `FAILURES` ended it for this admission.
    due: Option<Instant>,
    failures: u32,
    /// Answered at least once under this admission.
    answered: bool,
}

/// One job's queries, until its result is settled.
struct Asked {
    admission: ReadAdmission,
    queries: ControlQueries,
}

#[derive(Default)]
pub(super) struct Cadence {
    /// Asks for nothing (`without_control_readings_for_tests`).
    #[cfg(test)]
    silent: std::cell::Cell<bool>,
    slots: RefCell<[Option<Slot>; Control::ALL.len()]>,
    asked: RefCell<Option<Asked>>,
}

impl Cadence {
    /// The getters a job started at `now` under `admission` sends, or `None`.
    /// Without `observing`, a client's ObserveState, only those never answered
    /// under this admission.
    pub(super) fn query(
        &self,
        admission: ReadAdmission,
        now: Instant,
        observing: bool,
    ) -> Option<ControlQueries> {
        self.dropped(now);
        #[cfg(test)]
        if self.silent.get() {
            return None;
        }
        let slots = self.slots.borrow();
        let wanted = Control::ALL
            .into_iter()
            .filter(|control| PUBLISHED & control.bit() != 0)
            .filter(|control| {
                slots[*control as usize]
                    .filter(|slot| slot.admission == admission)
                    .is_none_or(|slot| {
                        (observing || !slot.answered) && slot.due.is_some_and(|due| due <= now)
                    })
            })
            .fold(0, |mask, control| mask | control.bit());
        if wanted == 0 {
            return None;
        }
        let queries = ControlQueries::new(wanted);
        *self.asked.borrow_mut() = Some(Asked {
            admission,
            queries: queries.clone(),
        });
        Some(queries)
    }

    /// Ends every answered slot, so the next job asks for it again. A getter
    /// that is backing off keeps doing so.
    fn forget_answers(&self) {
        for slot in self.slots.borrow_mut().iter_mut() {
            slot.take_if(|slot| slot.answered);
        }
    }

    /// A job whose observation was dropped never settled: what it sent is not
    /// asked again before the interval ends. Whether it was answered is not
    /// known, so it is no failure.
    fn dropped(&self, now: Instant) {
        let Some(asked) = self.asked.borrow_mut().take() else {
            return;
        };
        let mut slots = self.slots.borrow_mut();
        for control in Control::ALL {
            if asked.queries.sent(control) {
                let slot = slot(&mut slots[control as usize], asked.admission, now);
                slot.due = slot.due.map(|_| now + INTERVAL);
            }
        }
    }

    /// Settles the job `query` was asked for, before any admission check of
    /// its result, so an incomplete exchange backs off even when the job
    /// publishes nothing. `reads` is `None` when the job brought back nothing.
    pub(super) fn settle(&self, reads: Option<&ControlReads>, now: Instant) {
        let Some(asked) = self.asked.borrow_mut().take() else {
            return;
        };
        let mut slots = self.slots.borrow_mut();
        for control in Control::ALL {
            let incomplete = reads.is_none_or(|reads| {
                matches!(
                    reads.of(control),
                    ControlRead::NotSent | ControlRead::Unconfirmed
                )
            });
            if incomplete && asked.queries.sent(control) {
                slot(&mut slots[control as usize], asked.admission, now).unanswered(now);
            }
        }
    }

    /// Dates the answers of a reading that was accepted at `now`.
    fn accept(&self, admission: ReadAdmission, reads: &ControlReads, now: Instant) {
        let mut slots = self.slots.borrow_mut();
        for control in Control::ALL {
            if matches!(
                reads.of(control),
                ControlRead::Refused | ControlRead::Confirmed(_)
            ) {
                slots[control as usize] = Some(Slot {
                    admission,
                    due: Some(now + INTERVAL),
                    failures: 0,
                    answered: true,
                });
            }
        }
    }
}

impl Slot {
    /// Its exchange did not complete at `now`.
    fn unanswered(&mut self, now: Instant) {
        self.failures += 1;
        self.due = (self.failures < FAILURES).then(|| now + INTERVAL * 2u32.pow(self.failures - 1));
    }
}

/// What the laptop-control requests ask and learn beside the read job.
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
impl Cadence {
    /// A request read `setting` back: its getter answers again.
    pub(super) fn answered(&self, setting: Setting) {
        if let Some(readable) = setting.readable()
            && let Some(slot) = &mut self.slots.borrow_mut()[of(readable) as usize]
            && slot.failures > 0
        {
            slot.failures = 0;
            slot.due = Some(Instant::now());
        }
    }
}

/// The slot of `admission`, fresh when it holds another's.
fn slot(held: &mut Option<Slot>, admission: ReadAdmission, now: Instant) -> &mut Slot {
    if held.is_some_and(|slot| slot.admission != admission) {
        *held = None;
    }
    held.get_or_insert(Slot {
        admission,
        due: Some(now),
        failures: 0,
        answered: false,
    })
}

/// The getter of a laptop control a request reads.
#[cfg(feature = "service-one-shot-laptop-controls-v1")]
fn of(readable: Readable) -> Control {
    match readable {
        Readable::StartupAnimation => Control::StartupAnimation,
        Readable::FunctionKeyPrimary => Control::FunctionKeyPrimary,
        Readable::GamingMode => Control::GamingMode,
    }
}

/// What one accepted read says of `control`: nothing when it was not sent.
fn learned(reads: &ControlReads, control: Control) -> Option<Option<ControlValue>> {
    match reads.of(control) {
        ControlRead::NotSent => None,
        ControlRead::Unconfirmed | ControlRead::Refused => Some(None),
        ControlRead::Confirmed(value) => Some(Some(value)),
    }
}

impl ReadSource {
    /// This source with no control getter on its jobs, for a rig whose port
    /// admits only the queries its own tests are about.
    #[cfg(test)]
    pub(super) fn without_control_readings_for_tests(self) -> Self {
        self.controls.silent.set(true);
        self
    }

    /// Takes the control values of a reading this source accepted, for every
    /// later status. They settle nothing: a pending battery row and a pending
    /// laptop-control record keep their pause until their own reconciliation
    /// reads them.
    pub(super) fn accept_controls(&self, admission: ReadAdmission, reads: &ControlReads) {
        self.controls.accept(admission, reads, Instant::now());
        #[cfg(feature = "service-battery-policy-v1")]
        if let Some(sink) = self.battery_sink.get() {
            let policy = learned(reads, Control::BatteryPolicy).map(|value| match value {
                Some(ControlValue::BatteryPolicy(raw)) => Some(raw),
                _ => None,
            });
            let temporary = learned(reads, Control::TemporaryFullCharge).map(|value| match value {
                Some(ControlValue::TemporaryFullCharge(on)) => Some(on),
                _ => None,
            });
            if policy.is_some() || temporary.is_some() {
                (sink.observe)(policy, temporary);
            }
        }
        #[cfg(feature = "service-one-shot-laptop-controls-v1")]
        {
            let mut status = self.one_shot.borrow_mut();
            for readable in [
                Readable::StartupAnimation,
                Readable::FunctionKeyPrimary,
                Readable::GamingMode,
            ] {
                match learned(reads, of(readable)) {
                    None => {}
                    Some(Some(ControlValue::Setting(setting))) => status.confirm(setting),
                    Some(_) => status.forget(readable),
                }
            }
        }
    }

    /// How many mutation jobs so far ended with a request unanswered
    /// (`ThermalPause::unanswered_jobs`).
    #[cfg(all(
        feature = "service-profile-triggers-v1",
        feature = "service-one-shot-laptop-controls-v1"
    ))]
    pub(in super::super) fn unanswered_jobs(&self) -> u64 {
        self.thermal_pause.unanswered_jobs()
    }

    /// Whether the getter of `readable` still waits after exchanges that did
    /// not complete under the current admission.
    #[cfg(all(
        feature = "service-profile-triggers-v1",
        feature = "service-one-shot-laptop-controls-v1"
    ))]
    pub(in super::super) fn control_waits(&self, readable: Readable) -> bool {
        let now = Instant::now();
        self.controls.slots.borrow()[of(readable) as usize].is_some_and(|slot| {
            slot.failures > 0
                && Some(slot.admission) == self.lease.authorize()
                && slot.due.is_none_or(|due| now < due)
        })
    }

    /// The laptop-control step sent the getter of `readable` and it was not
    /// answered.
    #[cfg(all(
        feature = "service-profile-triggers-v1",
        feature = "service-one-shot-laptop-controls-v1"
    ))]
    pub(in super::super) fn control_unanswered(&self, readable: Readable) {
        if let Some(admission) = self.lease.authorize() {
            let now = Instant::now();
            let mut slots = self.controls.slots.borrow_mut();
            slot(&mut slots[of(readable) as usize], admission, now).unanswered(now);
        }
    }

    /// After a presence probe that missed: once it withdrew the device, what
    /// was read before is no longer this device's, whichever reading verifies
    /// it again, as managed publishes null for the laptop controls of an
    /// unverified device. The battery ages out alone.
    pub(super) fn forget_withdrawn_controls(&self) {
        if self.retained_verified() {
            return;
        }
        self.controls.forget_answers();
        #[cfg(feature = "service-one-shot-laptop-controls-v1")]
        self.one_shot.replace(Default::default());
    }

    /// `value` with the laptop-control readings held now, for a verified
    /// device only (managed `StartupAnimationEnabled = deviceVerified ? ... :
    /// null` and its siblings, ServiceControlRuntime.cs 20076-20084).
    #[cfg(feature = "service-one-shot-laptop-controls-v1")]
    pub(super) fn with_laptop_controls(
        &self,
        value: crate::service_status::Snapshot,
    ) -> crate::service_status::Snapshot {
        let held = self.retained_verified().then(|| *self.one_shot.borrow());
        value.with_one_shot(held.unwrap_or_default())
    }

    /// The runtime's battery observation, installed once as it is composed,
    /// like the write fence.
    #[cfg(feature = "service-battery-policy-v1")]
    pub(in super::super) fn retain_battery_readings(&self, sink: BatterySink) {
        assert!(
            self.battery_sink.set(sink).is_ok(),
            "the battery observation is installed once"
        );
    }

    /// `value` with the battery reading held now in its confirmed state, if it
    /// has one. A status without one gets none here: the battery is retired
    /// with the state it was confirmed beside.
    #[cfg(feature = "service-battery-policy-v1")]
    pub(super) fn with_battery_reading(
        &self,
        value: crate::service_status::Snapshot,
    ) -> crate::service_status::Snapshot {
        match self.battery_sink.get() {
            Some(sink) => value.with_battery_reading((sink.held)()),
            None => value,
        }
    }
}

/// `ReadSource::battery_sink`.
#[cfg(feature = "service-battery-policy-v1")]
pub(super) type SinkCell = std::rc::Rc<std::cell::OnceCell<BatterySink>>;

#[cfg(test)]
#[path = "control_readings_tests.rs"]
mod tests;
