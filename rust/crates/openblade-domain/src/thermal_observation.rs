//! Complete portable thermal observations; no I/O or write authority.
pub use openblade_types::{CustomPerformanceLevel, StoredCustomLevel};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObservedPerformance {
    BalancedAutomatic,
    PerformanceAutomatic,
    SilentAutomatic,
    SilentManual,
    PerformanceManual,
    BatterySaverAutomatic,
    BatteryBalancedAutomatic,
    BatterySaverManual,
    BatteryBalancedManual,
    FixedMaximum,
    HyperBoostObserved,
    Custom {
        manual: bool,
        levels: ReadCustomLevels,
    },
}

impl ObservedPerformance {
    pub fn projection(self) -> (Option<i32>, i32, Option<bool>) {
        match self {
            Self::BalancedAutomatic => (Some(1), 0, Some(false)),
            Self::PerformanceAutomatic => (Some(2), 0, Some(false)),
            Self::SilentAutomatic => (Some(0), 0, Some(false)),
            Self::SilentManual => (Some(0), 3, Some(false)),
            Self::PerformanceManual => (Some(2), 3, Some(false)),
            Self::BatterySaverAutomatic => (Some(3), 0, Some(false)),
            Self::BatteryBalancedAutomatic => (Some(4), 0, Some(false)),
            Self::BatterySaverManual => (Some(3), 3, Some(false)),
            Self::BatteryBalancedManual => (Some(4), 3, Some(false)),
            Self::FixedMaximum => (None, 3, Some(false)),
            Self::HyperBoostObserved => (None, 0, Some(true)),
            Self::Custom { manual, .. } => (Some(5), if manual { 3 } else { 0 }, Some(false)),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CustomPerformanceLevels {
    pub cpu: CustomPerformanceLevel,
    pub gpu: CustomPerformanceLevel,
}
/// What a reading knows of the levels under a Custom selector.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ReadCustomLevels {
    /// Not read, so no evidence of them.
    #[default]
    Unread,
    /// A pair the model offers.
    Offered(CustomPerformanceLevels),
    /// Managed `UnofferedCustomPerformance`: a confirmed pair the model does
    /// not offer, which Synapse can leave behind. It only tells one such pair
    /// from another; it is never sent over IPC, offered or written.
    Unoffered {
        cpu: StoredCustomLevel,
        gpu: StoredCustomLevel,
    },
}

impl ReadCustomLevels {
    /// RZ09-0581's getter admission, independent of the saved-schema and write
    /// policy: Low to High for both, except High with High.
    pub fn rz09_0581(cpu: StoredCustomLevel, gpu: StoredCustomLevel) -> Self {
        use CustomPerformanceLevel::High;
        match (cpu.offered(), gpu.offered()) {
            (Some(High), Some(High)) | (None, _) | (_, None) => Self::Unoffered { cpu, gpu },
            (Some(cpu), Some(gpu)) => Self::Offered(CustomPerformanceLevels { cpu, gpu }),
        }
    }

    pub fn offered(self) -> Option<CustomPerformanceLevels> {
        match self {
            Self::Offered(levels) => Some(levels),
            Self::Unread | Self::Unoffered { .. } => None,
        }
    }

    /// Managed `CustomLevelsDiffer`: two readings of the levels disagree.
    /// Levels that one of them did not read prove nothing.
    pub fn differ(self, other: Self) -> bool {
        self != Self::Unread && other != Self::Unread && self != other
    }
}

impl ObservedPerformance {
    /// The pair under Custom that the model offers.
    pub fn custom_levels(self) -> Option<CustomPerformanceLevels> {
        match self {
            Self::Custom { levels, .. } => levels.offered(),
            _ => None,
        }
    }
    /// Custom at a confirmed pair the model does not offer.
    pub fn holds_unoffered_custom(self) -> bool {
        matches!(
            self,
            Self::Custom {
                levels: ReadCustomLevels::Unoffered { .. },
                ..
            }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use StoredCustomLevel as S;

    #[test]
    fn a_pair_the_model_does_not_offer_is_read_apart_from_the_offered_ones() {
        let gpus = [S::Low, S::Medium, S::High];
        for cpu in [S::Low, S::Medium, S::High, S::Boost, S::SynapseCpuOverclock] {
            for gpu in gpus {
                let levels = ReadCustomLevels::rz09_0581(cpu, gpu);
                let offered = cpu as u8 <= 2 && (cpu, gpu) != (S::High, S::High);
                assert_eq!(levels.offered().is_some(), offered, "{cpu:?} {gpu:?}");
                assert_eq!(
                    levels == ReadCustomLevels::Unoffered { cpu, gpu },
                    !offered,
                    "{cpu:?} {gpu:?}"
                );
                let read = ObservedPerformance::Custom {
                    manual: false,
                    levels,
                };
                assert_eq!(read.projection(), (Some(5), 0, Some(false)));
                assert_eq!(read.custom_levels(), levels.offered());
                assert_eq!(read.holds_unoffered_custom(), !offered);
            }
        }
    }

    #[test]
    fn unread_levels_differ_from_nothing() {
        let medium = ReadCustomLevels::rz09_0581(S::Medium, S::Low);
        let high = ReadCustomLevels::rz09_0581(S::High, S::High);
        let boost = ReadCustomLevels::rz09_0581(S::Boost, S::High);
        assert!(medium.differ(high) && high.differ(boost));
        for levels in [medium, high, boost] {
            assert!(!levels.differ(levels));
            assert!(!levels.differ(ReadCustomLevels::Unread));
            assert!(!ReadCustomLevels::Unread.differ(levels));
        }
    }
}
