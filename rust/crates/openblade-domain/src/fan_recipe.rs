//! Pure exact-backend selection. A desired target is never firmware readback.
use crate::automation::{BATTERY, UNCLASSIFIED_EXTERNAL};
use crate::thermal_mutation::{CUSTOM_SELECTOR, Destination, confirms};
use crate::thermal_observation::ObservedPerformance as O;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    feature = "thermal-history",
    derive(serde::Serialize, serde::Deserialize)
)]
#[cfg_attr(feature = "thermal-history", serde(deny_unknown_fields))]
pub struct FanIntent {
    pub mode: u8,
    pub rpm: u16,
}
impl FanIntent {
    /// ManualCurve (mode 2), journaled only by the v4 fan contract
    /// (`fan_history::CURVE_CONTRACT`). Like Maximum it names the range
    /// maximum: managed enters a curve with both fans there
    /// (`ProductionBatteryPort.SetFanControlAsync`). Each step's per-channel
    /// targets live in the plan and the record, never in this intent, and
    /// `checked` keeps refusing mode 2, so no Fixed or Maximum path reaches it.
    pub const CURVE: Self = Self { mode: 2, rpm: 5400 };
    pub fn curve(self) -> bool {
        self.mode == 2
    }
    /// The intent a saved or requested fan `mode` names: `checked` for
    /// Automatic, Fixed and Maximum, [`Self::CURVE`] for ManualCurve.
    pub fn requested(mode: u8, rpm: u16) -> Option<Self> {
        if mode == 2 {
            Some(Self::CURVE)
        } else {
            Self::checked(mode, rpm)
        }
    }
    pub fn checked(mode: u8, rpm: u16) -> Option<Self> {
        if !matches!(mode, 0 | 1 | 3) || !(2000..=5400).contains(&rpm) || !rpm.is_multiple_of(100) {
            return None;
        }
        Some(Self {
            mode,
            rpm: if mode == 3 { 5400 } else { rpm },
        })
    }
    pub fn manual(self) -> bool {
        self.mode != 0
    }
}
/// Fans firmware reports as Automatic: firmware's own handback state, whatever
/// the selector, the power source and whether a native recipe exists for it.
/// Managed releases fan ownership on any confirmed Automatic fan mode
/// (`ExactFanControlOwnership.ObserveTopology`), which includes Custom with
/// Automatic fans and the HyperBoost pair (mode 7 with Automatic fans; see
/// `ServiceControlRuntime.ClassifyObservedFanTopology`). Mode 7 with manual
/// fans is not decoded, so it never reaches this predicate.
pub fn automatic_handback(o: O) -> bool {
    matches!(
        o,
        O::BalancedAutomatic
            | O::PerformanceAutomatic
            | O::SilentAutomatic
            | O::BatterySaverAutomatic
            | O::BatteryBalancedAutomatic
            | O::HyperBoostObserved
            | O::Custom { manual: false, .. }
    )
}
/// Managed's refusal of a manual fan entry on battery under Silent,
/// Performance or Custom (`ExecuteDynamicFanCommandsAsync`).
pub const ORDINARY_ENTRY_ON_BATTERY: &str =
    "An AC performance selector cannot enter manual fans on battery.";
/// Managed's refusal of a manual fan entry or new targets under a battery
/// selector on unclassified external power.
pub const BATTERY_SELECTOR_MANUAL_UNCLASSIFIED: &str =
    "Unclassified external power does not admit manual fans in a battery performance preset.";
/// The Performance (2) and Silent (5) selectors, managed's `acPreset` without
/// Custom: an entry under one reads the pair back before its targets, and
/// battery admits no entry under one.
pub(crate) fn is_ac_preset(selector: u8) -> bool {
    matches!(selector, 2 | 5)
}
/// Managed `RequireOwnedStopReleaseStageAsync`: whether `channels`, the
/// (selector, manual flag) pairs read before the next setter of a return to
/// Automatic, still stand where the return left them after `completed`
/// acknowledged setters. Both keep `selector`; a written channel reads
/// Automatic, and an unwritten one manual. Firmware can keep one manual flag
/// for both channels, so after the first setter an unwritten one may read
/// Automatic too. Its setter is still sent.
pub fn return_stage_holds(selector: u8, completed: usize, channels: [(u8, u8); 2]) -> bool {
    channels
        .into_iter()
        .enumerate()
        .all(|(channel, (observed, manual))| {
            observed == selector
                && match manual {
                    0 => completed > 0,
                    1 => channel >= completed,
                    _ => false,
                }
        })
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub intent: FanIntent,
    pub selector: u8,
    pub entry: bool,
    pub intermediate: bool,
    pub source: i32,
    pub unchanged: bool,
    /// The saved destination a return to Automatic writes, if any.
    pub destination: Option<Destination>,
    /// A curve's per-channel targets, fan 1 (CPU) then fan 2 (GPU); `None`
    /// for Fixed and Maximum, which write `intent.rpm` on both channels.
    pub targets: Option<[u16; 2]>,
}
impl Plan {
    /// The recipe managed `ProductionBatteryPort.ExecuteDynamicFanCommandsAsync`
    /// runs from `baseline` at power class `source`: the state pair with the
    /// manual flag and then both targets over Automatic fans, the target pair
    /// alone over manual fans, or the state pair without the flag to return to
    /// Automatic. The selector each writes is `selector`'s.
    pub fn select(baseline: O, intent: FanIntent, source: i32) -> Option<Self> {
        if FanIntent::checked(intent.mode, intent.rpm) != Some(intent) {
            return None;
        }
        let (observed, manual) = match baseline {
            O::BalancedAutomatic => (0, false),
            O::PerformanceAutomatic => (2, false),
            O::SilentAutomatic => (5, false),
            O::BatterySaverAutomatic => (3, false),
            O::BatteryBalancedAutomatic => (6, false),
            O::FixedMaximum => (0, true),
            O::PerformanceManual => (2, true),
            O::SilentManual => (5, true),
            O::BatterySaverManual => (3, true),
            O::BatteryBalancedManual => (6, true),
            O::Custom { manual: true, .. } => (CUSTOM_SELECTOR, true),
            _ => return None,
        };
        let selector = Self::selector(observed, manual, intent.manual(), source)?;
        Some(Self {
            intent,
            selector,
            entry: intent.manual() && !manual,
            intermediate: intent.manual() && !manual && is_ac_preset(selector),
            source,
            unchanged: !intent.manual() && !manual,
            destination: None,
            targets: None,
        })
    }
    /// The 0D/02 selector a fan recipe writes, or keeps for a target pair,
    /// from the `observed` one, after managed
    /// `ExecuteDynamicFanCommandsAsync`; `None` where it has no recipe or
    /// native has no reviewed pair.
    /// - External power keeps Balanced (0), Performance (2) and Silent (5),
    ///   unclassified power included; the host admits that class (3) only with
    ///   fresh Windows AC presence. The battery selectors (3 and 6) are kept
    ///   for every operation on classified external power. On unclassified
    ///   power managed only returns their manual fans to Automatic: it repeats
    ///   the selector firmware reports and rereads it before each setter
    ///   (`rereads`), and refuses an entry and new targets. Automatic fans
    ///   there have nothing to return, so they have no plan.
    /// - Battery keeps Balanced and the battery selectors for every operation.
    ///   Manual fans under Performance or Silent accept new targets there,
    ///   while an entry under an ordinary selector other than Balanced is
    ///   refused ("An AC performance selector cannot enter manual fans on
    ///   battery."), and manual fans under any of those return to Automatic
    ///   through Balanced (0).
    fn selector(observed: u8, manual: bool, wanted: bool, source: i32) -> Option<u8> {
        match (source, observed) {
            (0 | 2, 0 | 2 | 3 | 5 | 6)
            | (UNCLASSIFIED_EXTERNAL, 0 | 2 | 5)
            | (BATTERY, 0 | 3 | 6) => Some(observed),
            (UNCLASSIFIED_EXTERNAL, 3 | 6) if manual && !wanted => Some(observed),
            (BATTERY, _) if is_ac_preset(observed) && manual == wanted => Some(observed),
            (BATTERY, _) if manual && !wanted => Some(0),
            _ => None,
        }
    }
    /// Managed's reason where it refuses a fan request as `select` does; None
    /// for a refusal only native makes. It refuses no return to Automatic.
    pub fn refusal(baseline: O, intent: FanIntent, source: i32) -> Option<&'static str> {
        if !intent.manual() {
            return None;
        }
        match (source, baseline) {
            (
                BATTERY,
                O::PerformanceAutomatic | O::SilentAutomatic | O::Custom { manual: false, .. },
            ) => Some(ORDINARY_ENTRY_ON_BATTERY),
            (
                UNCLASSIFIED_EXTERNAL,
                O::BatterySaverAutomatic
                | O::BatterySaverManual
                | O::BatteryBalancedAutomatic
                | O::BatteryBalancedManual,
            ) => Some(BATTERY_SELECTOR_MANUAL_UNCLASSIFIED),
            _ => None,
        }
    }
    /// Whether Automatic fans under `selector` can enter manual mode on power
    /// class `source` (`select`), a curve only on external power
    /// (`Plan::curve`).
    pub fn enters(selector: u8, source: i32, curve: bool) -> bool {
        !(curve && source == BATTERY) && Self::selector(selector, false, true, source).is_some()
    }
    /// A return to Automatic that also applies the saved destination. Managed
    /// (`ApplyDirectAutomaticFanTransitionOutcomeAsync`) leaves manual fans
    /// through that destination's own recipe: a preset's 0D/02 pair, which
    /// carries the Automatic fan mode, or Custom's selector-4 pair and its CPU
    /// and GPU 0D/07 setters. There is no fan pair first. Manual intents and
    /// `None` take `select`'s selector. Unclassified external power admits no
    /// battery preset and battery only a battery preset
    /// (`thermal_mutation::admits_class`).
    ///
    /// Manual fans under any selector leave the same way: managed reads them as
    /// `FanMode.Maximum`, and `ProductionBatteryPort.CanApplyAutomaticPerformanceFrom`
    /// and the Custom setter admit every destination from it. The destination's
    /// own pairs carry Automatic fans under its selector. Without a destination
    /// managed still hands the fans back on external power:
    /// `ProductionBatteryPort`'s direct transition rewrites the fan state pair
    /// under the observed selector with fan value 0. Native has no such pair for
    /// Custom (4) (`FanPair::state`), so that baseline has no native plan
    /// without a destination.
    ///
    /// Automatic fans under Custom have no fan pair either, but the
    /// destination's own pairs are one: on battery a reconciliation leaves the
    /// battery preset there for this return, which managed writes from every
    /// selector. External power keeps the no-op: its preset is written first,
    /// so none waits.
    pub fn select_toward(
        baseline: O,
        intent: FanIntent,
        source: i32,
        performance: Option<Destination>,
    ) -> Option<Self> {
        let carried = performance.filter(|_| !intent.manual());
        let mut plan = match Self::select(baseline, intent, source) {
            Some(plan) => plan,
            None if carried.is_some()
                && (matches!(
                    baseline,
                    O::BatterySaverManual
                        | O::BatteryBalancedManual
                        | O::Custom { manual: true, .. }
                ) || source == BATTERY
                    && matches!(baseline, O::Custom { manual: false, .. })) =>
            {
                let auto = Self::select(O::FixedMaximum, intent, source)?;
                Self {
                    unchanged: false,
                    ..auto
                }
            }
            None => return None,
        };
        if let Some(destination) = carried {
            match source {
                UNCLASSIFIED_EXTERNAL if destination.is_battery() => return None,
                BATTERY if !destination.is_battery() => return None,
                _ => {}
            }
            plan.unchanged &= confirms(baseline, destination);
            plan.selector = destination.selector();
            plan.destination = Some(destination);
        }
        Some(plan)
    }
    /// A ManualCurve plan over `baseline`, on `select`'s selectors and
    /// external sources: managed has no curve on battery
    /// (`FanControlPowerPolicy.IsAvailable`), neither entry nor step. Without
    /// `step` it is managed's curve entry: both fans at the range maximum, the
    /// state pair first over Automatic fans. A `step` writes its per-channel
    /// targets as one target pair, over manual fans only: a curve step never
    /// enters manual mode.
    pub fn curve(baseline: O, step: Option<[u16; 2]>, source: i32) -> Option<Self> {
        if source == BATTERY {
            return None;
        }
        Self::running_curve(baseline, step, source)
    }
    fn running_curve(baseline: O, step: Option<[u16; 2]>, source: i32) -> Option<Self> {
        let maximum = Self::select(baseline, FanIntent::checked(3, 5400)?, source)?;
        let targets = match step {
            None => [5400, 5400],
            Some(_) if maximum.entry => return None,
            Some(targets) => {
                for rpm in targets {
                    FanIntent::checked(1, rpm)?;
                }
                targets
            }
        };
        Some(Self {
            intent: FanIntent::CURVE,
            targets: Some(targets),
            ..maximum
        })
    }
    /// The recorded owner's plan over `baseline`, for its handback: a
    /// curve's at its recorded targets, or `select`'s. A curve owner keeps its
    /// plan on battery, where it runs no more but still hands its fans back.
    pub fn owned(
        baseline: O,
        intent: FanIntent,
        targets: Option<[u16; 2]>,
        source: i32,
    ) -> Option<Self> {
        if intent.curve() {
            Self::running_curve(baseline, targets, source)
        } else {
            Self::select(baseline, intent, source)
        }
    }
    /// Whether every setter needs the exact power class the recipe started
    /// on, after managed `EnsureThermalWritePowerAsync`: a battery selector's
    /// recipes, target pairs included, and an entry or a return under
    /// Performance or Silent. A carried destination has its own admission
    /// (`thermal_mutation::admits_class`).
    pub fn pins_class(self) -> bool {
        self.destination.is_none()
            && (matches!(self.selector, 3 | 6)
                || is_ac_preset(self.selector) && (self.entry || !self.intent.manual()))
    }
    /// Whether both channels are read again before each setter
    /// (`return_stage_holds`): a return to Automatic that repeats a battery
    /// selector on unclassified external power, where nothing may select one.
    /// Managed rereads there for the exact RZ09-0581 and nowhere else for an
    /// ordinary fan command (`unclassifiedBatteryHandback`).
    pub fn rereads(self) -> bool {
        self.source == UNCLASSIFIED_EXTERNAL
            && matches!(self.selector, 3 | 6)
            && !self.intent.manual()
            && self.destination.is_none()
            && !self.unchanged
    }
    /// The target pair's channel values.
    pub fn target_pair(self) -> [u16; 2] {
        self.targets.unwrap_or([self.intent.rpm; 2])
    }
    /// Custom's two level setters follow its pair.
    pub fn setters(self) -> usize {
        if self.unchanged {
            0
        } else if self.entry || self.custom_levels().is_some() {
            4
        } else {
            2
        }
    }
    /// Setter pairs, power readings and final reads, Custom's 0D/87 pair included.
    pub fn pairs(self) -> usize {
        self.setters()
            + 1
            + usize::from(self.intermediate)
            + usize::from(self.custom_levels().is_some())
    }
    pub fn custom_levels(self) -> Option<crate::thermal_observation::CustomPerformanceLevels> {
        self.destination.and_then(Destination::custom_levels)
    }
    /// A carried destination settles only as the performance writer's own
    /// read does (`thermal_mutation::confirms`).
    pub fn confirms(self, o: O) -> bool {
        if let Some(destination) = self.destination {
            return confirms(o, destination);
        }
        matches!(
            (self.selector, self.intent.manual(), o),
            (0, true, O::FixedMaximum)
                | (2, true, O::PerformanceManual)
                | (5, true, O::SilentManual)
                | (3, true, O::BatterySaverManual)
                | (6, true, O::BatteryBalancedManual)
                | (0, false, O::BalancedAutomatic)
                | (2, false, O::PerformanceAutomatic)
                | (5, false, O::SilentAutomatic)
                | (3, false, O::BatterySaverAutomatic)
                | (6, false, O::BatteryBalancedAutomatic)
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::thermal_observation::ReadCustomLevels;
    extern crate std;
    #[test]
    fn automatic_handback_needs_automatic_fans_not_a_plan() {
        use crate::thermal_observation::{CustomPerformanceLevel as L, CustomPerformanceLevels};
        let auto = FanIntent::checked(0, 3700).unwrap();
        let levels = ReadCustomLevels::Offered(CustomPerformanceLevels {
            cpu: L::Medium,
            gpu: L::High,
        });
        for o in [
            O::BalancedAutomatic,
            O::PerformanceAutomatic,
            O::SilentAutomatic,
            O::BatterySaverAutomatic,
            O::BatteryBalancedAutomatic,
            // Managed maps both to FanMode.Automatic (ProductionBatteryPort
            // MapThermalState), which ObserveTopology releases.
            O::HyperBoostObserved,
            O::Custom {
                manual: false,
                levels: ReadCustomLevels::Unread,
            },
            O::Custom {
                manual: false,
                levels,
            },
        ] {
            assert!(automatic_handback(o), "{o:?}");
            // Nothing is left to write, with a native plan or without one.
            for source in 0..=3 {
                assert!(Plan::select(o, auto, source).is_none_or(|p| p.unchanged));
            }
        }
        for o in [
            O::SilentManual,
            O::PerformanceManual,
            O::BatterySaverManual,
            O::BatteryBalancedManual,
            O::FixedMaximum,
            O::Custom {
                manual: true,
                levels: ReadCustomLevels::Unread,
            },
            O::Custom {
                manual: true,
                levels,
            },
        ] {
            assert!(!automatic_handback(o), "{o:?}");
        }
    }
    #[test]
    fn checked_direct_recipes_keep_unknown_fields_unknown() {
        for rpm in [2000, 2100, 3700, 4000, 5400] {
            let v = FanIntent::checked(1, rpm).unwrap();
            let p = Plan::select(O::FixedMaximum, v, 0).unwrap();
            assert_eq!(p.setters(), 2);
            assert_eq!(p.pairs(), 3);
            assert!(!p.entry);
        }
        for rpm in [1999, 2001, 5500] {
            assert!(FanIntent::checked(1, rpm).is_none());
        }
        let maximum = FanIntent::checked(3, 3700).unwrap();
        assert_eq!(maximum.rpm, 5400);
        assert_ne!(maximum, FanIntent::checked(1, 5400).unwrap());
        let p = Plan::select(O::PerformanceAutomatic, maximum, 0).unwrap();
        assert_eq!(p.pairs(), 6);
        assert!(p.intermediate);
        assert!(!p.confirms(O::FixedMaximum));
        assert_eq!(
            Plan::select(O::BalancedAutomatic, maximum, 2)
                .unwrap()
                .pairs(),
            5
        );
        let limited = Plan::select(O::PerformanceAutomatic, maximum, 2).unwrap();
        assert_eq!((limited.selector, limited.pairs()), (2, 6));
        // "An AC performance selector cannot enter manual fans on battery."
        assert!(Plan::select(O::PerformanceAutomatic, maximum, 1).is_none());
        let unclassified = Plan::select(O::PerformanceAutomatic, maximum, 3).unwrap();
        assert_eq!((unclassified.selector, unclassified.pairs()), (2, 6));
        for source in [-1, 4, i32::MAX] {
            assert!(Plan::select(O::PerformanceAutomatic, maximum, source).is_none());
        }
        assert!(Plan::select(O::HyperBoostObserved, maximum, 0).is_none());
        assert!(
            Plan::select(
                O::BalancedAutomatic,
                FanIntent::checked(0, 3700).unwrap(),
                0
            )
            .unwrap()
            .unchanged
        );
    }
    /// Every decoded manual-fan baseline.
    const MANUAL: [O; 6] = [
        O::FixedMaximum,
        O::PerformanceManual,
        O::SilentManual,
        O::BatterySaverManual,
        O::BatteryBalancedManual,
        O::Custom {
            manual: true,
            levels: ReadCustomLevels::Unread,
        },
    ];
    #[test]
    fn manual_fans_under_custom_leave_only_through_a_destination() {
        use crate::thermal_mutation::Preset;
        let auto = FanIntent::checked(0, 3700).unwrap();
        let fixed = FanIntent::checked(1, 3700).unwrap();
        for baseline in &MANUAL[2..] {
            for source in [0, 2, 3] {
                // Custom has no native fan state pair. Unclassified power
                // returns manual fans under a battery selector and takes no
                // new targets there.
                let returns = !matches!(baseline, O::Custom { .. });
                let targets = match baseline {
                    O::Custom { .. } => false,
                    O::SilentManual => true,
                    _ => source != 3,
                };
                assert_eq!(Plan::select(*baseline, auto, source).is_some(), returns);
                assert_eq!(
                    Plan::select_toward(*baseline, auto, source, None).is_some(),
                    returns
                );
                // A manual intent takes no destination.
                assert_eq!(
                    Plan::select_toward(*baseline, fixed, source, Some(Preset::Balanced.into())),
                    Plan::select(*baseline, fixed, source)
                );
                assert_eq!(Plan::select(*baseline, fixed, source).is_some(), targets);
                let p = Plan::select_toward(*baseline, auto, source, Some(Preset::Balanced.into()))
                    .unwrap();
                assert_eq!((p.selector, p.setters(), p.pairs()), (0, 2, 3));
                assert!(!p.entry && !p.intermediate && !p.unchanged);
                assert_eq!((p.intent, p.source), (auto, source));
            }
        }
    }
    /// Silent runs Performance's recipe under selector 5: a readback before
    /// the targets, the class held for the state pairs only, and its own
    /// readback, never another selector's.
    #[test]
    fn silent_recipes_differ_from_performance_only_in_the_selector() {
        let settled = |plan: Plan| {
            [
                O::FixedMaximum,
                O::PerformanceManual,
                O::SilentManual,
                O::BalancedAutomatic,
                O::PerformanceAutomatic,
                O::SilentAutomatic,
            ]
            .map(|o| plan.confirms(o))
        };
        for mode in [0, 1, 3] {
            let intent = FanIntent::checked(mode, 3700).unwrap();
            for source in 0..=3 {
                for (silent, performance) in [
                    (O::SilentAutomatic, O::PerformanceAutomatic),
                    (O::SilentManual, O::PerformanceManual),
                ] {
                    let plan = Plan::select(silent, intent, source);
                    let twin = Plan::select(performance, intent, source);
                    assert_eq!(
                        plan,
                        twin.map(|twin| Plan {
                            selector: if twin.selector == 2 { 5 } else { 0 },
                            ..twin
                        })
                    );
                    let (Some(plan), Some(twin)) = (plan, twin) else {
                        assert!(silent == O::SilentAutomatic && source == BATTERY && mode != 0);
                        continue;
                    };
                    assert_eq!(plan.pins_class(), twin.pins_class());
                    let returned = usize::from(mode == 0) * 3;
                    let own = if plan.selector == 5 { 2 } else { 0 };
                    assert_eq!(
                        settled(plan),
                        core::array::from_fn(|i| i == returned + own),
                        "{plan:?}"
                    );
                }
            }
        }
    }
    /// Automatic fans under Silent still take another saved preset, in its own
    /// pair, and write nothing for Silent itself.
    #[test]
    fn automatic_fans_under_silent_write_only_another_saved_preset() {
        use crate::thermal_mutation::Preset;
        let auto = FanIntent::checked(0, 3700).unwrap();
        for source in [0, 2, 3] {
            for (preset, selector, setters) in [
                (Preset::Silent, 5, 0),
                (Preset::Performance, 2, 2),
                (Preset::Balanced, 0, 2),
            ] {
                let plan =
                    Plan::select_toward(O::SilentAutomatic, auto, source, Some(preset.into()))
                        .unwrap();
                assert_eq!((plan.selector, plan.setters()), (selector, setters));
            }
        }
    }
    #[test]
    fn a_return_on_battery_takes_only_a_battery_preset() {
        use crate::thermal_mutation::Preset;
        let auto = FanIntent::checked(0, 3700).unwrap();
        for baseline in MANUAL {
            for (preset, selector) in [(Preset::BatterySaver, 3), (Preset::BatteryBalanced, 6)] {
                let p = Plan::select_toward(baseline, auto, 1, Some(preset.into())).unwrap();
                assert_eq!((p.selector, p.setters(), p.pairs()), (selector, 2, 3));
                assert!(!p.entry && !p.intermediate && !p.unchanged && !p.pins_class());
            }
            for ordinary in [
                Preset::Balanced.into(),
                Preset::Performance.into(),
                Preset::Silent.into(),
                Destination::custom(1, 1, false).unwrap(),
            ] {
                assert!(Plan::select_toward(baseline, auto, 1, Some(ordinary)).is_none());
            }
        }
    }
    /// A battery preset left waiting under Automatic fans of an AC selector is
    /// written by the return that carries it, and only by the return. Custom,
    /// which has no fan pair, has no plan without it or off battery.
    #[test]
    fn a_return_on_battery_writes_the_preset_waiting_under_automatic_fans() {
        use crate::thermal_mutation::Preset;
        let auto = FanIntent::checked(0, 3700).unwrap();
        let fixed = FanIntent::checked(1, 3700).unwrap();
        let waiting = Some(Preset::BatterySaver.into());
        for baseline in [
            O::SilentAutomatic,
            O::PerformanceAutomatic,
            O::Custom {
                manual: false,
                levels: ReadCustomLevels::Unread,
            },
        ] {
            let p = Plan::select_toward(baseline, auto, BATTERY, waiting).unwrap();
            assert_eq!((p.selector, p.setters(), p.pairs()), (3, 2, 3));
            assert!(!p.entry && !p.intermediate && !p.unchanged);
            assert!(p.confirms(O::BatterySaverAutomatic) && !p.confirms(baseline));
            assert!(Plan::select_toward(baseline, fixed, BATTERY, waiting).is_none());
            if !matches!(baseline, O::Custom { .. }) {
                assert!(
                    Plan::select_toward(baseline, auto, BATTERY, None)
                        .unwrap()
                        .unchanged
                );
                continue;
            }
            assert!(Plan::select_toward(baseline, auto, BATTERY, None).is_none());
            for source in [0, 2, 3] {
                let ordinary = Some(Preset::Balanced.into());
                assert!(Plan::select_toward(baseline, auto, source, ordinary).is_none());
                assert!(Plan::select_toward(baseline, auto, source, waiting).is_none());
            }
        }
        assert!(Plan::select_toward(O::HyperBoostObserved, auto, BATTERY, waiting).is_none());
    }
    /// The setters `plan` writes, as the shared vector lists them.
    fn writes(plan: Plan) -> std::vec::Vec<std::string::String> {
        use std::format;
        let state = |flag: u8| {
            let selector = plan.selector;
            (1..=2).map(move |channel| format!("0D0201{channel:02X}{selector:02X}{flag:02X}"))
        };
        let targets = (1..=2u8)
            .zip(plan.target_pair())
            .map(|(channel, rpm)| format!("0D0101{channel:02X}{:02X}", rpm / 100));
        if plan.unchanged {
            std::vec::Vec::new()
        } else if plan.entry {
            state(1).chain(targets).collect()
        } else if plan.intent.manual() {
            targets.collect()
        } else {
            state(0).collect()
        }
    }
    fn observed(row: &serde_json::Value) -> O {
        let levels =
            ReadCustomLevels::Offered(crate::thermal_observation::CustomPerformanceLevels {
                cpu: crate::thermal_observation::CustomPerformanceLevel::Medium,
                gpu: crate::thermal_observation::CustomPerformanceLevel::Medium,
            });
        match (row["selector"].as_u64(), row["manual"].as_u64()) {
            (Some(0), Some(0)) => O::BalancedAutomatic,
            (Some(0), Some(1)) => O::FixedMaximum,
            (Some(2), Some(0)) => O::PerformanceAutomatic,
            (Some(2), Some(1)) => O::PerformanceManual,
            (Some(3), Some(0)) => O::BatterySaverAutomatic,
            (Some(3), Some(1)) => O::BatterySaverManual,
            (Some(4), Some(manual)) => O::Custom {
                manual: manual == 1,
                levels,
            },
            (Some(5), Some(0)) => O::SilentAutomatic,
            (Some(5), Some(1)) => O::SilentManual,
            (Some(6), Some(0)) => O::BatteryBalancedAutomatic,
            (Some(6), Some(1)) => O::BatteryBalancedManual,
            other => panic!("{other:?}"),
        }
    }
    fn row_plan(row: &serde_json::Value, source: &str) -> Option<Plan> {
        let intent = FanIntent::checked(row["mode"].as_u64().unwrap() as u8, 3700).unwrap();
        Plan::select(observed(row), intent, row[source].as_i64().unwrap() as i32)
    }
    /// Whether native has no fan state pair for a recorded row: Custom (4),
    /// except its manual fans' return through Balanced on battery.
    fn unlisted(row: &serde_json::Value, source: &str) -> bool {
        row["selector"] == 4 && !(row[source] == 1 && row["mode"] == 0)
    }
    /// Managed's own setters for every ordinary state, power source and
    /// Automatic, Fixed or Maximum request
    /// (`ProductionBatteryPortTests.NativeFanRecipeVectors`): each native
    /// recipe writes exactly them, and native refuses wherever managed does.
    /// Native refuses more only for the rows `unlisted` names.
    #[test]
    fn recipes_write_the_managed_setters_and_refuse_no_less() {
        let v: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/fan-recipe-vectors.json"
        ))
        .unwrap();
        let rows = v["recipes"].as_array().unwrap();
        assert_eq!(rows.len(), 6 * 2 * 3 * 4);
        for row in rows {
            let managed: std::vec::Vec<_> = row["writes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|write| write.as_str().unwrap())
                .collect();
            let plan = row_plan(row, "source");
            let intent = FanIntent::checked(row["mode"].as_u64().unwrap() as u8, 3700).unwrap();
            let source = row["source"].as_i64().unwrap() as i32;
            assert_eq!(
                Plan::refusal(observed(row), intent, source),
                row["refused"].as_str(),
                "{row}"
            );
            if !row["refused"].is_null() {
                assert!(plan.is_none(), "{row}");
                continue;
            }
            if row["manual"] == 0 && intent.manual() {
                let selector = row["selector"].as_u64().unwrap() as u8;
                assert_eq!(Plan::enters(selector, source, false), plan.is_some());
                assert_eq!(
                    Plan::enters(selector, source, true),
                    plan.is_some() && source != BATTERY
                );
            }
            let unlisted = unlisted(row, "source");
            match plan {
                Some(plan) => {
                    assert!(!unlisted, "{row}");
                    assert_eq!(writes(plan), managed, "{row}");
                }
                // Already Automatic: the host settles it without a plan.
                None => assert!(unlisted || managed.is_empty(), "{row}"),
            }
        }
        // A class change after the first setter: native goes on only where
        // managed does. It also stops at every change to or from battery,
        // where managed lets a Balanced recipe and Performance targets go on.
        // Managed records one only for a recipe it runs.
        let changes = v["changes"].as_array().unwrap();
        assert!(changes.len() > 100);
        for row in changes {
            let Some(plan) = row_plan(row, "from") else {
                assert!(unlisted(row, "from"), "{row}");
                continue;
            };
            let to = row["to"].as_i64().unwrap() as i32;
            let battery = (plan.source == BATTERY) != (to == BATTERY);
            let continues = !battery && !plan.pins_class();
            assert!(!continues || row["continued"] == true, "{row}");
            assert_eq!(!battery && row["continued"] == true, continues, "{row}");
        }
    }
    /// Managed's return to Automatic under a battery selector on unclassified
    /// power, with the state another program leaves between its adapter query
    /// and the reread before one setter. Native sends that setter exactly
    /// where managed does.
    #[test]
    fn a_reread_stage_stops_where_managed_stops() {
        let v: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tools/openblade-windows-host/tests/data/fan-recipe-vectors.json"
        ))
        .unwrap();
        let number = |row: &serde_json::Value, name: &str| row[name].as_u64().unwrap() as u8;
        let rows = v["rereads"].as_array().unwrap();
        assert_eq!(rows.len(), 2 * 2 * (1 + 2 * 4 * 2));
        let (mut stopped, mut continued) = (0, 0);
        for row in rows {
            let selector = number(row, "selector");
            let shared = row["shared"].as_bool().unwrap();
            let baseline = if selector == 3 {
                O::BatterySaverManual
            } else {
                O::BatteryBalancedManual
            };
            let auto = FanIntent::checked(0, 3700).unwrap();
            let plan = Plan::select(baseline, auto, UNCLASSIFIED_EXTERNAL).unwrap();
            assert!(plan.rereads(), "{row}");
            let mut channels = [(selector, 1); 2];
            let mut sent = 0;
            while sent < plan.setters() {
                if row["before"].as_u64() == Some(sent as u64) {
                    channels = [(number(row, "toSelector"), number(row, "toManual")); 2];
                }
                if !return_stage_holds(plan.selector, sent, channels) {
                    break;
                }
                channels[sent] = (selector, 0);
                if shared {
                    channels = channels.map(|(observed, _)| (observed, 0));
                }
                sent += 1;
            }
            assert_eq!(row["writes"].as_u64(), Some(sent as u64), "{row}");
            let state = ["KnownNotApplied", "Indeterminate"][sent.min(1)];
            let expected = (sent < plan.setters()).then_some(state);
            assert_eq!(row["stopped"].as_str(), expected, "{row}");
            if expected.is_some() {
                stopped += 1;
            } else {
                continued += 1;
            }
        }
        assert!(stopped > 0 && continued > 0);
    }
    #[test]
    fn a_return_stage_holds_only_as_the_return_left_it() {
        for selector in [3, 6] {
            let (manual, automatic) = ((selector, 1), (selector, 0));
            for (completed, channels, holds) in [
                (0, [manual, manual], true),
                (0, [automatic, manual], false),
                (0, [manual, automatic], false),
                (0, [automatic, automatic], false),
                (1, [automatic, manual], true),
                // One manual flag for both channels.
                (1, [automatic, automatic], true),
                (1, [manual, manual], false),
                (1, [manual, automatic], false),
                (0, [(selector, 2), manual], false),
                (1, [automatic, (selector, 2)], false),
            ] {
                assert_eq!(
                    return_stage_holds(selector, completed, channels),
                    holds,
                    "{selector} {completed} {channels:?}"
                );
                for (channel, other) in [(0, 0), (1, 0), (0, 9 - selector), (1, 9 - selector)] {
                    let mut moved = channels;
                    moved[channel].0 = other;
                    assert!(!return_stage_holds(selector, completed, moved));
                }
            }
        }
    }
    #[test]
    fn only_a_battery_selector_return_on_unclassified_power_rereads() {
        use crate::thermal_mutation::Preset;
        let intents = [(0, 3700), (1, 3700), (3, 5400)];
        for baseline in [
            O::FixedMaximum,
            O::PerformanceManual,
            O::BatterySaverManual,
            O::BatteryBalancedManual,
            O::BatterySaverAutomatic,
            O::BatteryBalancedAutomatic,
        ] {
            for (mode, rpm) in intents {
                let intent = FanIntent::checked(mode, rpm).unwrap();
                for source in [0, BATTERY, 2, UNCLASSIFIED_EXTERNAL] {
                    let battery = !matches!(baseline, O::FixedMaximum | O::PerformanceManual);
                    let plan = Plan::select(baseline, intent, source);
                    if battery && source == UNCLASSIFIED_EXTERNAL {
                        let returns = mode == 0 && baseline.projection().1 != 0;
                        assert_eq!(plan.is_some(), returns, "{baseline:?} {mode}");
                    }
                    assert_eq!(
                        plan.is_some_and(Plan::rereads),
                        battery && source == UNCLASSIFIED_EXTERNAL && plan.is_some(),
                        "{baseline:?} {mode} {source}"
                    );
                }
            }
        }
        // A carried destination selects its own mode, so nothing is repeated.
        let auto = FanIntent::checked(0, 3700).unwrap();
        for preset in [Preset::Balanced, Preset::Performance] {
            let destination = Destination::Preset(preset);
            let carried = Plan::select_toward(
                O::BatterySaverManual,
                auto,
                UNCLASSIFIED_EXTERNAL,
                Some(destination),
            )
            .unwrap();
            assert!(!carried.rereads());
        }
    }
    #[test]
    fn automatic_return_takes_every_saved_destination_directly() {
        use crate::thermal_mutation::Preset;
        use crate::thermal_observation::{CustomPerformanceLevel as L, CustomPerformanceLevels};
        let auto = FanIntent::checked(0, 3700).unwrap();
        let custom = Destination::custom(2, 1, false).unwrap();
        let levels = CustomPerformanceLevels {
            cpu: L::High,
            gpu: L::Medium,
        };
        for source in [0, 2, 3] {
            for baseline in MANUAL {
                for (destination, selector, settled) in [
                    (Preset::Silent.into(), 5, O::SilentAutomatic),
                    (Preset::BatterySaver.into(), 3, O::BatterySaverAutomatic),
                    (
                        Preset::BatteryBalanced.into(),
                        6,
                        O::BatteryBalancedAutomatic,
                    ),
                    (
                        custom,
                        4,
                        O::Custom {
                            manual: false,
                            levels: ReadCustomLevels::Offered(levels),
                        },
                    ),
                ] {
                    let p = Plan::select_toward(baseline, auto, source, Some(destination));
                    if source == 3 && destination.is_battery() {
                        assert!(p.is_none(), "{destination:?}");
                        continue;
                    }
                    let p = p.unwrap();
                    let setters = if destination == custom { 4 } else { 2 };
                    assert_eq!(
                        (p.selector, p.setters(), p.pairs()),
                        (
                            selector,
                            setters,
                            setters + 1 + usize::from(destination == custom)
                        )
                    );
                    assert!(!p.entry && !p.intermediate && !p.unchanged);
                    assert!(p.confirms(settled), "{destination:?}");
                    assert!(!p.confirms(baseline));
                    if destination == custom {
                        // Other levels, unread levels or manual fans confirm nothing.
                        for o in [
                            O::Custom {
                                manual: false,
                                levels: ReadCustomLevels::Offered(CustomPerformanceLevels {
                                    cpu: L::High,
                                    gpu: L::High,
                                }),
                            },
                            O::Custom {
                                manual: false,
                                levels: ReadCustomLevels::Unread,
                            },
                            O::Custom {
                                manual: true,
                                levels: ReadCustomLevels::Offered(levels),
                            },
                        ] {
                            assert!(!p.confirms(o), "{o:?}");
                        }
                    }
                }
            }
        }
        // Custom already confirmed with other levels is written in full.
        let p = Plan::select_toward(O::BalancedAutomatic, auto, 0, Some(custom)).unwrap();
        assert_eq!((p.setters(), p.unchanged), (4, false));
    }
    #[test]
    fn automatic_return_takes_the_saved_preset_in_one_pair() {
        use crate::thermal_mutation::Preset;
        let auto = FanIntent::checked(0, 3700).unwrap();
        // Unclassified external power (3) uses the same commands and selector.
        for source in [0, 2, 3] {
            // Manual fans under every selector leave through the saved preset.
            for baseline in MANUAL {
                for (preset, selector, settled) in [
                    (Preset::Balanced, 0, O::BalancedAutomatic),
                    (Preset::Performance, 2, O::PerformanceAutomatic),
                ] {
                    let p =
                        Plan::select_toward(baseline, auto, source, Some(preset.into())).unwrap();
                    assert_eq!((p.selector, p.setters(), p.pairs()), (selector, 2, 3));
                    assert!(!p.entry && !p.intermediate && !p.unchanged);
                    assert!(p.confirms(settled));
                    assert!(!p.confirms(baseline));
                }
            }
            // Automatic under another preset is a preset pair; the same preset is a no-op.
            let p = Plan::select_toward(
                O::BalancedAutomatic,
                auto,
                source,
                Some(Preset::Performance.into()),
            )
            .unwrap();
            assert_eq!((p.selector, p.setters(), p.unchanged), (2, 2, false));
            let p = Plan::select_toward(
                O::PerformanceAutomatic,
                auto,
                source,
                Some(Preset::Performance.into()),
            )
            .unwrap();
            assert!(p.unchanged);
            // Without a saved preset the observed selector is kept.
            let p = Plan::select_toward(O::PerformanceManual, auto, source, None).unwrap();
            assert_eq!(p, Plan::select(O::PerformanceManual, auto, source).unwrap());
            assert_eq!(p.selector, 2);
        }
        // A manual intent never takes a preset, and battery refuses an ordinary one.
        let fixed = FanIntent::checked(1, 3700).unwrap();
        assert_eq!(
            Plan::select_toward(
                O::PerformanceAutomatic,
                fixed,
                0,
                Some(Preset::Balanced.into())
            ),
            Plan::select(O::PerformanceAutomatic, fixed, 0)
        );
        assert!(
            Plan::select_toward(O::FixedMaximum, auto, 1, Some(Preset::Balanced.into())).is_none()
        );
    }
    #[test]
    fn a_curve_enters_at_maximum_and_steps_only_over_manual_fans() {
        assert_eq!(FanIntent::requested(2, 2000), Some(FanIntent::CURVE));
        assert_eq!(FanIntent::checked(2, 5400), None);
        assert!(FanIntent::CURVE.manual() && FanIntent::CURVE.curve());
        assert!(!FanIntent::checked(3, 5400).unwrap().curve());
        assert_eq!(FanIntent::requested(1, 3100), FanIntent::checked(1, 3100));
        for source in [0, 2, 3] {
            // Entry from Automatic: the state pair, then both fans at maximum,
            // whatever step was asked for.
            for (baseline, selector, pairs) in [
                (O::BalancedAutomatic, 0, 5),
                (O::PerformanceAutomatic, 2, 6),
                (O::SilentAutomatic, 5, 6),
            ] {
                let p = Plan::curve(baseline, None, source).unwrap();
                assert_eq!((p.selector, p.entry, p.pairs()), (selector, true, pairs));
                assert_eq!(
                    (p.intent, p.target_pair()),
                    (FanIntent::CURVE, [5400, 5400])
                );
                // A step never enters manual mode.
                assert!(Plan::curve(baseline, Some([2300, 3100]), source).is_none());
            }
            for (baseline, selector) in [
                (O::FixedMaximum, 0),
                (O::PerformanceManual, 2),
                (O::SilentManual, 5),
            ] {
                let p = Plan::curve(baseline, Some([2300, 3100]), source).unwrap();
                assert_eq!(
                    (p.selector, p.entry, p.setters(), p.pairs()),
                    (selector, false, 2, 3)
                );
                assert_eq!(p.target_pair(), [2300, 3100]);
                assert!(p.confirms(baseline));
                for bad in [[1900, 3000], [3000, 5500], [3050, 3000]] {
                    assert!(
                        Plan::curve(baseline, Some(bad), source).is_none(),
                        "{bad:?}"
                    );
                }
                assert_eq!(
                    Plan::owned(baseline, FanIntent::CURVE, Some([2300, 3100]), source),
                    Some(p)
                );
            }
        }
        // Battery admits no curve entry or step under any selector, but its
        // running owner keeps the plan its handback needs.
        for baseline in [
            O::BalancedAutomatic,
            O::BatterySaverAutomatic,
            O::FixedMaximum,
            O::PerformanceManual,
            O::SilentAutomatic,
            O::SilentManual,
            O::BatterySaverManual,
        ] {
            for step in [None, Some([3000, 3000])] {
                assert!(Plan::curve(baseline, step, 1).is_none());
            }
        }
        for (baseline, selector) in [
            (O::FixedMaximum, 0),
            (O::PerformanceManual, 2),
            (O::SilentManual, 5),
            (O::BatterySaverManual, 3),
        ] {
            let p = Plan::owned(baseline, FanIntent::CURVE, Some([2300, 3100]), 1).unwrap();
            assert_eq!((p.selector, p.entry), (selector, false));
            assert!(p.confirms(baseline));
        }
        // Custom has no native pair and so no curve plan.
        let custom = O::Custom {
            manual: true,
            levels: ReadCustomLevels::Unread,
        };
        assert!(Plan::curve(custom, Some([3000, 3000]), 0).is_none());
        // Fixed and Maximum write equal targets.
        let fixed = Plan::select(O::FixedMaximum, FanIntent::checked(1, 3100).unwrap(), 0).unwrap();
        assert_eq!((fixed.targets, fixed.target_pair()), (None, [3100, 3100]));
        assert_eq!(
            Plan::owned(O::FixedMaximum, fixed.intent, None, 0),
            Some(fixed)
        );
    }
}
