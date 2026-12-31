//! `writesBlocked`: managed's `ServiceStatusSnapshot.WritesBlocked`.
//!
//! Managed folds every owner of a block into one published flag
//! (`PublishStatusUpdateWithPowerBlock`, ServiceControlRuntime.cs 22757) and
//! keeps it between observations, so a healthy laptop whose last reading is a
//! minute old is not blocked. Native derives the flag here and nowhere else,
//! from the facts the status carries and from what only the read source knows
//! ([`WriteBlocks`]). The read source derives it as the last step of every
//! publication, once the device verification is decided
//! (`ReadSource::project_device`). A later step that changes one of those facts
//! (a caller's redacted view, the view of a client while a refresh is late)
//! derives it again, so no step sets or clears it by hand.
//!
//! The flag tells the Tray and the Agents whether to offer or send a change, and
//! it is one of the facts that choose the saved settings a client follows on an
//! unnamed charger (`profile_power_source`), the cooling pad's included. It is
//! never write authority: no native write admission reads it, and each write
//! keeps its own fresh exact-device, reading, lease, power, session, controller
//! and journal checks. A missing fresh reading is therefore no block of its own;
//! the write takes one.
#![cfg_attr(not(feature = "service-thermal-mutation-v1"), allow(dead_code))]
use super::{Snapshot, observation::PowerClass};

/// Managed `PowerSource.ExternalUnknown`.
const EXTERNAL_UNKNOWN: i32 = 3;
/// Managed `SessionControlAccess.Active`.
const ACTIVE: i32 = 0;

/// What blocks writes that only the read source knows
/// (`ReadSource::with_write_blocks`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WriteBlocks {
    /// A write that may have been sent, or its saved record, is not settled
    /// (managed `pendingWriteConfirmations`, `HasWriteUncertaintyOwner`).
    pub(crate) unsettled: bool,
    /// Native started HyperBoost and has not ended it (managed
    /// `ownsHyperBoost`), which blocks only while the charger has no name.
    pub(crate) owns_hyperboost: bool,
    /// The one-shot laptop-control record must be reconciled first (managed
    /// `LaptopControlExecutor.RequiresReconciliation`).
    pub(crate) one_shot_paused: bool,
    /// Fan Stop needs recovery (managed `FanStopController.RequiresRecovery`).
    pub(crate) fan_stop_recovery: bool,
    /// The third reading in a row of the present laptop failed, and none has
    /// succeeded since (managed `PublishVerifiedDeviceObservationFailure`).
    pub(crate) reads_failed: bool,
    /// An adapter round found no class while a missed probe or a failed reading
    /// was being repeated (managed `IsTransientObservationReason` in
    /// `PublishCompletedUnresolvedPowerClassification`), which blocks only
    /// while the charger has no name.
    pub(crate) classless: bool,
    /// `controlsOffReason` names why the controls stay off, a laptop that no
    /// native writer serves included. Managed has no such state.
    pub(crate) controls_off: bool,
}

impl Snapshot {
    /// This status with the flag its own facts and `blocks` give.
    pub(crate) fn with_write_blocks(mut self, blocks: WriteBlocks) -> Self {
        self.write_blocks = Some(blocks);
        self.derive_writes_blocked();
        self
    }

    /// Whether a write that may have been sent is not settled.
    #[cfg(any(test, feature = "service-profile-triggers-v1"))]
    pub(super) fn holds_unsettled_write(&self) -> bool {
        self.write_blocks.is_some_and(|blocks| blocks.unsettled)
    }

    /// Decides the flag again after a fact it follows changed.
    pub(super) fn derive_writes_blocked(&mut self) {
        self.writes_blocked = self.blocks_writes();
    }

    /// The one rule. A status no read source projected knows nothing that
    /// would open writes, so it blocks them.
    fn blocks_writes(&self) -> bool {
        let Some(blocks) = self.write_blocks else {
            return true;
        };
        !self.device_verified
            || blocks.unsettled
            || blocks.one_shot_paused
            || blocks.fan_stop_recovery
            || blocks.reads_failed
            || blocks.controls_off
            || self.hyperboost_journal_blocked
            || self.power_blocks_writes(blocks)
            || self.private_settings_block_writes()
    }

    /// Managed's rule for a charger without a current class (18577, 12982,
    /// `PublishCompletedUnresolvedPowerClassification`): writes stay open only
    /// while Windows confirms external power and nothing else is in doubt there.
    /// Classes that contradict each other always block.
    fn power_blocks_writes(&self, blocks: WriteBlocks) -> bool {
        let unnamed = self.active_power_source == EXTERNAL_UNKNOWN
            || self.power_class != PowerClass::Confirmed;
        self.power_class == PowerClass::Conflicting
            || unnamed
                && (blocks.owns_hyperboost || blocks.classless || !self.external_power_present)
    }

    /// The saved settings this caller's changes would start from are not
    /// theirs, or could not be read. Another session's view keeps the
    /// Service's own answer, as managed's does (`ProjectStatus`): its control
    /// access already says that it cannot change anything.
    fn private_settings_block_writes(&self) -> bool {
        self.diagnostics.caller_denied && self.control_access == ACTIVE
            || self.diagnostics.private_unavailable.contains(&true)
    }
}
