//! The Custom maximum-fans bit of 07/0F and what it shares with manual fans and
//! preset changes. It overrides fan targets, so a row must see the thermal
//! state, the fan ranges and the confirmed byte together to decide.

use super::{
    ModelContract,
    fans::Ranges,
    power::{BytePlan, MAXIMUM_FANS, plan_power_mode},
    thermal::{Mode, PowerSource, Preset, Reading},
};

/// Why a writer touches the maximum-fans bit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    /// Custom with maximum fans.
    On,
    /// Custom without maximum fans.
    Off,
    /// A change to this preset on a model with maximum fans; on any other model
    /// the change writes no 07/0F byte and needs no plan. The plan comes before
    /// the 0D/02 writes: `Write` is sent and read back first, and `Refused`
    /// stops the whole change.
    BeforePreset(Preset),
}

impl ModelContract {
    /// Plans the maximum-fans bit over the confirmed 0D/82 reading and the
    /// confirmed 07/8F byte `flags`, which `battery::power_flags` decoded.
    ///
    /// It decides the bit only. Whether the model may enter Custom or leave its
    /// current preset at all is a rule of those writers.
    #[must_use]
    pub fn plan_maximum_fans(
        &self,
        request: Request,
        current: Reading,
        flags: u8,
        source: PowerSource,
    ) -> BytePlan {
        if !self.has_maximum_fans() {
            return BytePlan::Refused;
        }
        let custom = current.mode == Mode::Preset(Preset::Custom);
        let hyperboost = current.mode == Mode::HyperBoost;
        // Only one range for every preset proves that manual targets still fit
        // after the preset changes.
        let keeps_targets = matches!(self.fans.ranges, Ranges::Static(_));
        let admitted = match request {
            // Maximum fans would override the manual targets.
            Request::On => source != PowerSource::Battery && !hyperboost && !current.manual_fans,
            Request::Off => {
                source != PowerSource::Battery
                    && !hyperboost
                    && (!current.manual_fans || keeps_targets)
            }
            Request::BeforePreset(target) => {
                if target == Preset::Custom || self.thermal.selector(target, source).is_none() {
                    return BytePlan::Refused;
                }
                if current.mode == Mode::Preset(target) {
                    return BytePlan::InEffect;
                }
                if hyperboost {
                    // An unclassified adapter admits no write out of HyperBoost.
                    !current.manual_fans && source != PowerSource::UnclassifiedExternal
                } else {
                    // Manual targets under a set Custom bit contradict each other.
                    !current.manual_fans || keeps_targets && !(custom && flags & MAXIMUM_FANS != 0)
                }
            }
        };
        if admitted {
            plan_power_mode(flags, MAXIMUM_FANS, request == Request::On)
        } else {
            BytePlan::Refused
        }
    }

    /// Whether a preset takes manual fan targets on a source. A curve needs more
    /// than a Fixed target on battery.
    ///
    /// `flags` is the confirmed 07/8F byte, or none when it could not be read. A
    /// model with maximum fans refuses targets that the set bit would override,
    /// in every preset. The other models do not ask. Automatic fans never do.
    #[must_use]
    pub fn admits_manual_fans(
        &self,
        preset: Preset,
        source: PowerSource,
        curve: bool,
        flags: Option<u8>,
    ) -> bool {
        self.fans.manual(preset, source, curve)
            && (!self.has_maximum_fans() || flags.is_some_and(|flags| flags & MAXIMUM_FANS == 0))
    }

    fn has_maximum_fans(&self) -> bool {
        self.thermal
            .custom
            .is_some_and(|custom| custom.maximum_fans)
    }
}
