//! The status clients see, apart from the one the Service decides from.
//!
//! A `Snapshot` holds the current refresh only: when a refresh brings no
//! evidence, its power source, external power, potential controllers and the
//! other observed members are unknown, and every decision inside the Service
//! reads them there. Managed keeps its published status while an observation
//! is late, so its Tray and Agent still see the last completed one. `Retained`
//! carries that observation beside the current one, and only `ClientStatus`,
//! the form a status takes on the wire, joins the two.
//!
//! Neither type has an accessor, a conversion back to `Snapshot` or `Debug`,
//! so a retained value reaches no admission: the Service can attach one, hand
//! it display values and serialize it, and nothing else.
#[cfg(any(
    all(test, feature = "installed-service-candidate"),
    feature = "service-mailbox-observation-v1"
))]
use std::io;

use serde::Serialize;

#[cfg(feature = "installed-service-candidate")]
use super::FeatureRecord;
use super::Snapshot;
#[cfg(feature = "service-thermal-mutation-v1")]
use super::observation::{BATTERY_POLICY_OVERRIDE, BATTERY_PROTECTION_OVERRIDE};

/// Managed `PowerSource.Battery`.
#[cfg(feature = "installed-service-candidate")]
const BATTERY: i32 = 1;
/// Managed `PowerSource.Unknown`.
#[cfg(feature = "installed-service-candidate")]
const UNKNOWN: i32 = 3;

/// A status as the wire carries it. Only `of` builds one, and it only
/// serializes.
#[derive(Serialize)]
#[serde(transparent)]
pub(crate) struct ClientStatus(Snapshot);

#[cfg(not(feature = "installed-service-candidate"))]
impl ClientStatus {
    /// The status as it is: only the installed Service retains anything.
    pub(crate) fn of(status: Snapshot) -> Self {
        Self(status)
    }
}

/// What a missed refresh keeps showing (`status_source::HOST_RETENTION`), and
/// what the Service computes for display beside it.
#[cfg(feature = "installed-service-candidate")]
#[derive(Clone)]
pub(super) struct Retained {
    /// The last completed observation, projected as its own status was.
    observed: Snapshot,
    /// That observation is reviewed Fan Stop evidence.
    fan_stop_evident: bool,
    /// The Service's own Windows power capture for this status: `None` when
    /// it took none, `Some(None)` when it failed, else whether the laptop is
    /// on battery.
    power: Option<Option<bool>>,
    /// The user's intent on battery, while the observation and the capture
    /// both say battery. The current status resolves intent at no class then.
    battery: Option<Snapshot>,
}

#[cfg(feature = "installed-service-candidate")]
impl Retained {
    /// Whether clients are shown battery power: the observation said so, and
    /// the Service's own capture does not say AC. A failed capture keeps the
    /// class, as managed's does.
    fn on_battery(&self) -> bool {
        self.observed.active_power_source == BATTERY && self.power != Some(Some(false))
    }
}

#[cfg(feature = "installed-service-candidate")]
impl ClientStatus {
    /// `status` as a client is shown it: the current status, with each
    /// observed member the current refresh left unknown as the retained
    /// observation showed it. The write block, the device facts and every
    /// other member stay current.
    pub(crate) fn of(mut status: Snapshot) -> Self {
        if let Some(retained) = status.retained.take() {
            status.show(*retained);
        }
        Self(status)
    }
}

#[cfg(feature = "installed-service-candidate")]
impl Snapshot {
    /// This status, whose own refresh brought no evidence, showing clients
    /// what the last completed one `observed`.
    pub(crate) fn with_retained_observation(
        mut self,
        observed: Snapshot,
        fan_stop_evident: bool,
    ) -> Self {
        self.retained = Some(Box::new(Retained {
            observed,
            fan_stop_evident,
            power: None,
            battery: None,
        }));
        self
    }

    /// Whether `other` is the same publication: the same current status and
    /// the same one for clients. A retained observation that ends changes the
    /// second alone.
    #[cfg(any(test, feature = "service-mailbox-observation-v1"))]
    pub(crate) fn publishes_as(&self, other: &Self) -> io::Result<bool> {
        let client = |status: &Self| serde_json::to_vec(&ClientStatus::of(status.clone()));
        Ok(serde_json::to_vec(self)? == serde_json::to_vec(other)?
            && (self.retained.is_none() && other.retained.is_none()
                || client(self)? == client(other)?))
    }

    fn show(&mut self, retained: Retained) {
        const OBSERVED: [&str; 4] = [
            "unsupportedLaptop",
            "displayBrightnessHidAvailability",
            "padlessHyperBoostEligibility",
            "hyperBoostBlockingControllers",
        ];
        let on_battery = retained.on_battery();
        let Retained {
            observed,
            fan_stop_evident,
            power,
            battery,
        } = retained;
        if on_battery && self.active_power_source == UNKNOWN {
            self.active_power_source = BATTERY;
            self.show_battery_intent(&observed, battery);
        }
        // Managed clears the presence when its own capture fails or finds
        // battery power, whatever its observation showed.
        if observed.external_power_present && matches!(power, None | Some(Some(false))) {
            self.show_external_power();
        }
        for member in OBSERVED {
            if let Some(value) = observed.feature_fields.get(member) {
                self.feature_fields.insert(member.into(), value.clone());
            }
        }
        #[cfg(feature = "service-fan-stop-v1")]
        if fan_stop_evident {
            self.show_fan_stop(&observed);
        }
        #[cfg(not(feature = "service-fan-stop-v1"))]
        let _ = fan_stop_evident;
        #[cfg(feature = "service-profile-triggers-v1")]
        if !observed.potential_controllers.is_empty() {
            self.pause_convergence();
        }
        self.potential_controllers = observed.potential_controllers;
        self.controller_detection_warning = observed.controller_detection_warning;
    }

    /// The members that follow the power class, beside a battery source:
    /// `intent`, or for a view without the user's own the public default.
    fn show_battery_intent(&mut self, observed: &Self, intent: Option<Self>) {
        let Some(intent) = intent else {
            if self.private_user_sid.is_none() {
                self.desired_state.performance = observed.desired_state.performance.clone();
            }
            return;
        };
        self.performance_override = intent.performance_override;
        self.fan_override = intent.fan_override;
        self.lighting_override = intent.lighting_override;
        self.desired_state.performance = intent.desired_state.performance;
        self.desired_state.fans = intent.desired_state.fans;
        self.desired_state.lighting = intent.desired_state.lighting;
        let copy = |members: &mut FeatureRecord, source: &FeatureRecord, name: &str| {
            match source.get(name) {
                Some(value) => members.insert(name.into(), value.clone()),
                None => members.remove(name),
            };
        };
        let desired = &intent.desired_state.feature_fields;
        for name in ["customPerformance", "fanControl"] {
            copy(&mut self.desired_state.feature_fields, desired, name);
        }
        for name in ["fanControlOverride", "effectiveLaptopBehavior"] {
            copy(&mut self.feature_fields, &intent.feature_fields, name);
        }
        // An intent without the battery settings leaves the current ones.
        #[cfg(feature = "service-thermal-mutation-v1")]
        if intent
            .feature_fields
            .contains_key(BATTERY_PROTECTION_OVERRIDE)
        {
            self.desired_state.battery = intent.desired_state.battery;
            self.full_charge_override = intent.full_charge_override;
            for name in [BATTERY_POLICY_OVERRIDE, BATTERY_PROTECTION_OVERRIDE] {
                copy(&mut self.feature_fields, &intent.feature_fields, name);
            }
        }
        // The saved values are shown here too, so the line that says the laptop
        // does not run them follows, unless a submission was open.
        #[cfg(feature = "service-profile-triggers-v1")]
        if !intent.write_pending {
            self.name_unapplied_battery_settings();
        }
    }

    /// Drops what the overlay holds of one user: the intent on battery and
    /// the Stop offered to their pair.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn drop_retained_private(&mut self) {
        if let Some(retained) = &mut self.retained {
            retained.battery = None;
            #[cfg(feature = "service-fan-stop-guardian-client-v1")]
            retained.observed.set_fan_stop_can_stop(false);
        }
    }

    /// Carries the display intent of `from`, whose private members this
    /// status takes over (`rebase_thermal_mutation`).
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(super) fn carry_retained_private(&mut self, from: &Self) {
        if let (Some(retained), Some(from)) = (&mut self.retained, &from.retained) {
            retained.power = from.power;
            retained.battery = from.battery.clone();
        }
    }

    /// Applies a Fan Stop projection to the retained status, which its
    /// observation makes evident. The projection reads the guardian's current
    /// state, so only the evidence is retained.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    pub(super) fn project_retained_fan_stop(&mut self, project: impl FnOnce(Self) -> Self) {
        if let Some(retained) = &mut self.retained
            && retained.fan_stop_evident
        {
            retained.observed = project(retained.observed.clone());
        }
    }

    /// Offers clients the Stop this pair could run were the retained
    /// evidence current, which `would_stop` decides from everything else this
    /// status says. The request itself still needs current evidence.
    #[cfg(feature = "service-fan-stop-guardian-client-v1")]
    pub(crate) fn with_retained_fan_stop_offer(
        mut self,
        would_stop: impl FnOnce(&Self) -> bool,
    ) -> Self {
        if self
            .retained
            .as_ref()
            .is_some_and(|retained| retained.fan_stop_evident)
        {
            let offered = would_stop(&self);
            self.project_retained_fan_stop(|observed| observed.with_fan_stop_can_stop(offered));
        }
        self
    }

    /// Records the Service's own Windows power capture for this status, and,
    /// when it agrees with a retained battery source, the user's intent on
    /// battery. `intent` projects it onto a blank battery status from the
    /// saved store; `resolved` is whether this status already shows it.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(crate) fn with_retained_power(
        mut self,
        capture: impl FnOnce() -> Option<bool>,
        resolved: bool,
        intent: impl FnOnce(Self) -> io::Result<Self>,
    ) -> io::Result<Self> {
        if let Some(retained) = &mut self.retained {
            let captured = capture();
            retained.power = Some(captured);
            retained.battery = if captured == Some(true) && !resolved && retained.on_battery() {
                Some(intent(Self::blank_on_battery())?)
            } else {
                None
            };
        }
        Ok(self)
    }

    /// Records the user's intent on battery wherever clients are shown the
    /// retained battery source, for a view of the saved settings: it admits
    /// nothing, so no capture of its own has to agree with that source.
    #[cfg(feature = "service-thermal-mutation-v1")]
    pub(crate) fn with_shown_battery_intent(
        mut self,
        intent: impl FnOnce(Self) -> io::Result<Self>,
    ) -> io::Result<Self> {
        let unknown = self.active_power_source == UNKNOWN;
        if let Some(retained) = &mut self.retained
            && unknown
            && retained.on_battery()
        {
            retained.battery = Some(intent(Self::blank_on_battery())?);
        }
        Ok(self)
    }

    #[cfg(feature = "service-thermal-mutation-v1")]
    fn blank_on_battery() -> Self {
        Self::observed_read_only(0, 0, true, false, Vec::new(), None, String::new())
    }
}
