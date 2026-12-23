//! Which Windows notices a thermal recipe in flight passes.
use super::Lifecycle;
use openblade_domain::low_power_gate::WriteScope;
use std::sync::atomic::{AtomicBool, Ordering};

/// One write capture's recipe: whether it is in flight, and what a notice
/// must have left alone since the capture for it to go on.
///
/// Every Windows power or session notice advances the epoch a capture pins
/// (`Lifecycle::epoch_for`), which refuses a recipe that has submitted
/// nothing: dropping it costs nothing, and the next request or
/// reconciliation takes a fresh capture. A recipe is in flight once its first
/// setter's intent is journaled (`enter`). Refusing it then would leave that
/// row unsettled, which fences every later write, and the fans, the
/// performance pair or the Custom levels half written with no owner, so from
/// there on a notice ends it only if it interrupts
/// (`Lifecycle::interruptions`): a suspend, a resume, a changed Windows power
/// source, or a power event with no known harmless meaning. A battery policy
/// or temporary-charge write is such a recipe of one setter.
///
/// This replaces the epoch comparison alone. Every admission still checks
/// Stop, the console session, its lock and user, the custody, the
/// controllers and the power readings afresh. An owned HyperBoost exit that
/// also outlasts a suspend or Stop is a cleanup scope of its own.
pub(crate) struct InFlight {
    interruptions: u64,
    entered: AtomicBool,
}
impl Lifecycle {
    /// The recipe state of a capture made now. A capture takes it before it
    /// pins its epoch, so a notice between the two can only refuse the
    /// recipe, and samples the power source first (`observe_power_kind`), so
    /// a change Windows has already made does not interrupt a recipe that
    /// reads the new source.
    pub(crate) fn in_flight(&self) -> Option<InFlight> {
        Some(InFlight {
            interruptions: self.state.lock().ok()?.interruptions,
            entered: AtomicBool::new(false),
        })
    }
}
impl InFlight {
    /// A thermal recipe has journaled a setter's intent under this capture.
    pub(crate) fn enter(&self) {
        self.entered.store(true, Ordering::Release);
    }
    /// Whether the recipe is in flight and no notice since the capture
    /// interrupted it. Never while the low-power gate is set or the lifecycle
    /// is exhausted or unreadable.
    pub(crate) fn carries(&self, lifecycle: &Lifecycle) -> bool {
        self.entered.load(Ordering::Acquire)
            && lifecycle.state.lock().is_ok_and(|state| {
                state.epoch != 0
                    && state.gate.admits(WriteScope::Ordinary)
                    && state.interruptions == self.interruptions
            })
    }
}
#[cfg(test)]
mod tests {
    use super::{super::Fence, *};
    use openblade_domain::{low_power_gate::Signal, power_setting::PowerSetting};
    use windows_sys::Win32::System::Services::{
        SERVICE_CONTROL_POWEREVENT as POWER, SERVICE_CONTROL_SESSIONCHANGE as SESSION,
    };
    const SECOND: i64 = 10_000_000;

    /// A lifecycle on AC whose recipe is in flight.
    fn flying() -> (Lifecycle, InFlight) {
        let lifecycle = Lifecycle::default();
        lifecycle.observe_power_kind(Some(2));
        let in_flight = lifecycle.in_flight().unwrap();
        in_flight.enter();
        (lifecycle, in_flight)
    }
    /// Nothing carries a recipe that journaled no setter, at any epoch.
    #[test]
    fn only_an_entered_recipe_is_carried() {
        let lifecycle = Lifecycle::default();
        let in_flight = lifecycle.in_flight().unwrap();
        assert!(!in_flight.carries(&lifecycle));
        lifecycle.ingress(POWER, 10);
        assert!(!in_flight.carries(&lifecycle));
        in_flight.enter();
        assert!(in_flight.carries(&lifecycle));
    }
    #[test]
    fn session_power_status_and_setting_notices_carry() {
        let (lifecycle, in_flight) = flying();
        for (code, event) in [
            (SESSION, 7),
            (SESSION, 8),
            (SESSION, 5),
            // A session event whose number is PBT_APMSUSPEND is no suspend.
            (SESSION, 4),
            (POWER, 10),
            (POWER, 0x8013),
        ] {
            lifecycle.observe_power_kind(Some(2));
            lifecycle.ingress(code, event);
            assert!(in_flight.carries(&lifecycle), "{code}/{event}");
        }
        // A failed sample is no source change.
        lifecycle.observe_power_kind(None);
        assert!(in_flight.carries(&lifecycle));
        // The display coming on moves no boundary of a clear gate.
        for level in [0, 1] {
            lifecycle.notice(POWER, 0x8013, Some(PowerSetting::ConsoleDisplay(level)));
        }
        assert!(in_flight.carries(&lifecycle));
    }
    /// Each of these interrupts, and nothing after it carries the recipe
    /// again: not the matching resume, nor the old source coming back.
    #[test]
    fn a_suspend_a_resume_an_unknown_event_and_a_new_source_interrupt() {
        for (name, event) in [
            ("suspend", 4),
            ("resume automatic", 18),
            ("resume suspend", 7),
            ("battery low", 9),
            ("critical resume", 6),
            ("oem event", 11),
        ] {
            let (lifecycle, in_flight) = flying();
            lifecycle.ingress(POWER, event);
            assert!(!in_flight.carries(&lifecycle), "{name}");
            lifecycle.ingress(POWER, 18);
            assert!(!in_flight.carries(&lifecycle), "{name}");
            assert!(lifecycle.active().is_some(), "{name}");
        }
        let (lifecycle, in_flight) = flying();
        lifecycle.observe_power_kind(Some(1));
        assert!(!in_flight.carries(&lifecycle));
        lifecycle.observe_power_kind(Some(2));
        assert!(!in_flight.carries(&lifecycle));
    }
    /// The notice of the user's return belongs to a resume already delivered,
    /// inside the gate's window and after it. Another resume notice does only
    /// inside it. A stale suspend sets no gate and still interrupts, as it
    /// may be the boundary before one not yet delivered.
    #[test]
    fn a_resume_notice_interrupts_unless_it_belongs_to_a_delivered_resume() {
        for (event, signal, after, carried) in [
            (7, Signal::Resume, SECOND, true),
            (7, Signal::Resume, 3 * SECOND, true),
            (18, Signal::Resume, SECOND, true),
            (18, Signal::Resume, 3 * SECOND, false),
            (4, Signal::Suspend, -1, false),
        ] {
            let lifecycle = Lifecycle::default();
            lifecycle.record(POWER, Some(Signal::Suspend), SECOND);
            lifecycle.record(POWER, Some(Signal::Resume), 2 * SECOND);
            let in_flight = lifecycle.in_flight().unwrap();
            in_flight.enter();
            let at = 2 * SECOND + after;
            let _ = lifecycle.apply(POWER, at, Fence::of(POWER, event), |_| Some(signal));
            assert!(lifecycle.active().is_some());
            assert_eq!(in_flight.carries(&lifecycle), carried, "{event} {after}");
        }
        // The user's return that clears a set gate is the resume itself.
        let lifecycle = Lifecycle::default();
        lifecycle.ingress(POWER, 18);
        lifecycle.ingress(POWER, 4);
        let in_flight = lifecycle.in_flight().unwrap();
        in_flight.enter();
        lifecycle.ingress(POWER, 7);
        assert!(lifecycle.active().is_some());
        assert!(!in_flight.carries(&lifecycle));
    }
    /// A display-on opens the gate's first boundary without counting a
    /// resume, so the first resume after it is not a second notice of one.
    #[test]
    fn a_display_on_does_not_hide_the_first_resume() {
        for event in [7, 18] {
            let (lifecycle, in_flight) = flying();
            for level in [0, 1] {
                lifecycle.notice(POWER, 0x8013, Some(PowerSetting::ConsoleDisplay(level)));
            }
            assert!(in_flight.carries(&lifecycle), "{event}");
            lifecycle.ingress(POWER, event);
            assert!(!in_flight.carries(&lifecycle), "{event}");
        }
    }
    /// Low power, a display-on that recovers a missed resume and an
    /// exhausted lifecycle carry nothing.
    #[test]
    fn low_power_and_an_exhausted_lifecycle_carry_nothing() {
        let lifecycle = Lifecycle::default();
        lifecycle.ingress(POWER, 4);
        let in_flight = lifecycle.in_flight().unwrap();
        in_flight.enter();
        assert!(!in_flight.carries(&lifecycle));
        for level in [0, 1] {
            lifecycle.notice(POWER, 0x8013, Some(PowerSetting::ConsoleDisplay(level)));
        }
        assert!(lifecycle.active().is_some());
        assert!(!in_flight.carries(&lifecycle));
        let (lifecycle, in_flight) = flying();
        lifecycle.state.lock().unwrap().epoch = 0;
        assert!(!in_flight.carries(&lifecycle));
    }
}
