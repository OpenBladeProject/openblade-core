//! One keyboard input owner's transfer flags (managed
//! `SnapTapProcessCoordinator.CanTransferOwnership`,
//! `CanTransferFunctionRowOwnership` and `FunctionRowRecoveryRequired`): the
//! owner publishes which keys its worker holds and whether an uncertain exit
//! left them in recovery, and the other roles read the flags before they
//! take the same keys.
//!
//! The Windows-hook SnapTap coordinator publishes its own; the Razer-driver
//! coordinator, which holds A/D, the function row or both, is the reader's
//! other side. A recovery barrier is raised only for the keys the worker
//! held, and only that owner's retried worker clears it.
//!
//! The owner also counts its ownership changes (managed `OwnershipChanged`),
//! which the function row reads to refresh its guard, and `RowHooks` is the
//! Windows hook's side of the function row: the runs that may still own it.
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::SeqCst};

#[derive(Debug, Default)]
pub(crate) struct InputOwner {
    child: AtomicBool,
    shared_input: AtomicBool,
    function_row_input: AtomicBool,
    shared_recovery: AtomicBool,
    function_row_recovery: AtomicBool,
    /// Every ownership change in the low half and the confirmed ones also
    /// in the high half: one word, so a reader sees a change together with
    /// whether it confirmed.
    changes: AtomicU64,
}

/// How many ownership changes an owner announced, and how many of them
/// confirmed the cleanup of the keys its worker held.
///
/// The low half would carry into the high one only after 2^32 changes, and
/// each change is a helper launch or exit.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Changes {
    pub(crate) any: u32,
    pub(crate) confirmed: u32,
}

impl Changes {
    const CONFIRMED: u64 = 1 << u32::BITS;

    const fn unpack(word: u64) -> Self {
        Self {
            any: word as u32,
            confirmed: (word >> u32::BITS) as u32,
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl InputOwner {
    /// A worker that holds A/D (`shared`), the function row, or both, is
    /// about to start: the keys are recorded first, so no reader sees the
    /// worker without them.
    pub(crate) fn launching(&self, shared: bool, function_row: bool) {
        self.shared_input.store(shared, SeqCst);
        self.function_row_input.store(function_row, SeqCst);
    }

    /// The worker started.
    pub(crate) fn started(&self) {
        self.child.store(true, SeqCst);
    }

    /// The worker's exit was observed and its status published.
    pub(crate) fn retired(&self) {
        self.child.store(false, SeqCst);
    }

    /// Managed `LatchOwnedRecovery`: an exit that may have left the worker's
    /// keys owned.
    pub(crate) fn latch_recovery(&self) {
        if self.shared_input.load(SeqCst) {
            self.shared_recovery.store(true, SeqCst);
        }
        if self.function_row_input.load(SeqCst) {
            self.function_row_recovery.store(true, SeqCst);
        }
    }

    /// Managed `ClearOwnedRecovery`: a retried worker proved its cleanup.
    pub(crate) fn clear_recovery(&self) {
        if self.shared_input.load(SeqCst) {
            self.shared_recovery.store(false, SeqCst);
        }
        if self.function_row_input.load(SeqCst) {
            self.function_row_recovery.store(false, SeqCst);
        }
    }

    pub(crate) fn has_child(&self) -> bool {
        self.child.load(SeqCst)
    }

    /// Managed `CanTransferOwnership`: A/D are free of this owner.
    pub(crate) fn can_transfer_ownership(&self) -> bool {
        (!self.has_child() || !self.shared_input.load(SeqCst)) && !self.shared_recovery.load(SeqCst)
    }

    /// Managed `CanTransferFunctionRowOwnership`.
    pub(crate) fn can_transfer_function_row_ownership(&self) -> bool {
        (!self.has_child() || !self.function_row_input.load(SeqCst))
            && !self.function_row_recovery.load(SeqCst)
    }

    /// Managed `FunctionRowRecoveryRequired`.
    pub(crate) fn function_row_recovery_required(&self) -> bool {
        self.function_row_recovery.load(SeqCst)
    }

    /// Managed `OwnershipChanged`: a worker started (`false`) or its exit
    /// was observed, with its cleanup confirmed or not.
    pub(crate) fn ownership_changed(&self, cleanup_confirmed: bool) {
        let change = if cleanup_confirmed {
            Changes::CONFIRMED + 1
        } else {
            1
        };
        self.changes.fetch_add(change, SeqCst);
    }

    pub(crate) fn changes(&self) -> Changes {
        Changes::unpack(self.changes.load(SeqCst))
    }
}

/// The Windows hook's function-row runs that may still own the row
/// (managed `WindowsFunctionRowOwnershipTracker`), which the Razer-driver
/// coordinator reads before its worker takes the row.
///
/// A run registers before it reads whether it may own the row, and the
/// coordinator records its claim before it reads this, so one of the two
/// always sees the other. Only a run whose cleanup was confirmed with no key
/// held stops counting; a dropped or uncertain one keeps the row owned.
#[derive(Debug, Default)]
pub(crate) struct RowHooks {
    outstanding: AtomicU32,
}

/// The Agent's one Windows function-row hook, as managed keeps one
/// process-wide tracker. Without the function row nothing registers, so its
/// row is always free of the hook.
#[cfg(any(
    feature = "agent-function-row-v1",
    feature = "agent-snap-tap-driver-v1"
))]
#[cfg_attr(test, allow(dead_code))]
pub(crate) static WINDOWS_ROW_HOOKS: RowHooks = RowHooks::new();

// Each side is built with its own role: the function row registers runs and
// the driver coordinator reads them.
impl RowHooks {
    #[cfg_attr(
        not(any(
            test,
            feature = "agent-function-row-v1",
            feature = "agent-snap-tap-driver-v1"
        )),
        allow(dead_code)
    )]
    pub(crate) const fn new() -> Self {
        Self {
            outstanding: AtomicU32::new(0),
        }
    }

    /// Managed `Begin`.
    #[cfg_attr(not(any(test, feature = "agent-function-row-v1")), allow(dead_code))]
    pub(crate) fn begin(&self) -> RowRun<'_> {
        self.outstanding.fetch_add(1, SeqCst);
        RowRun {
            hooks: self,
            state: AtomicU8::new(RowRun::STARTING),
        }
    }

    /// Managed `HasNoOutstandingSources`: no run may own the row.
    #[cfg_attr(not(any(test, feature = "agent-snap-tap-driver-v1")), allow(dead_code))]
    pub(crate) fn none_outstanding(&self) -> bool {
        self.outstanding.load(SeqCst) == 0
    }
}

/// One registered run (managed `Registration`).
#[derive(Debug)]
#[cfg_attr(not(any(test, feature = "agent-function-row-v1")), allow(dead_code))]
pub(crate) struct RowRun<'a> {
    hooks: &'a RowHooks,
    state: AtomicU8,
}

#[cfg_attr(not(any(test, feature = "agent-function-row-v1")), allow(dead_code))]
impl RowRun<'_> {
    const STARTING: u8 = 0;
    const ACTIVE: u8 = 1;
    const CONFIRMED: u8 = 2;
    const UNCERTAIN: u8 = 3;

    /// The run started.
    pub(crate) fn confirm_active(&self) {
        let _ = self
            .state
            .compare_exchange(Self::STARTING, Self::ACTIVE, SeqCst, SeqCst);
    }

    /// The run ended: only a confirmed cleanup with no key held releases
    /// the row, and only the first completion counts.
    pub(crate) fn complete(&self, cleanup_confirmed: bool, active_keys: bool) {
        let next = if cleanup_confirmed && !active_keys {
            Self::CONFIRMED
        } else {
            Self::UNCERTAIN
        };
        let ended = self
            .state
            .try_update(SeqCst, SeqCst, |state| {
                (state != Self::CONFIRMED && state != Self::UNCERTAIN).then_some(next)
            })
            .is_ok();
        if ended && next == Self::CONFIRMED {
            self.hooks.outstanding.fetch_sub(1, SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_worker_holds_only_its_own_keys() {
        let owner = InputOwner::default();
        assert!(owner.can_transfer_ownership());
        assert!(owner.can_transfer_function_row_ownership());
        owner.launching(false, true);
        // Recorded keys without a worker transfer.
        assert!(owner.can_transfer_function_row_ownership());
        owner.started();
        assert!(owner.can_transfer_ownership());
        assert!(!owner.can_transfer_function_row_ownership());
        owner.retired();
        assert!(owner.can_transfer_function_row_ownership());
        owner.launching(true, true);
        owner.started();
        assert!(!owner.can_transfer_ownership());
        assert!(!owner.can_transfer_function_row_ownership());
        owner.retired();
        assert!(owner.can_transfer_ownership());
        assert!(owner.can_transfer_function_row_ownership());
    }

    #[test]
    fn recovery_covers_the_keys_the_worker_held_until_its_retry_clears_them() {
        let owner = InputOwner::default();
        // A row-only worker's recovery leaves A/D transferable.
        owner.launching(false, true);
        owner.started();
        owner.latch_recovery();
        owner.retired();
        assert!(owner.can_transfer_ownership());
        assert!(owner.function_row_recovery_required());
        owner.clear_recovery();
        assert!(owner.can_transfer_function_row_ownership());
        owner.launching(true, false);
        owner.started();
        owner.latch_recovery();
        owner.retired();
        assert!(!owner.can_transfer_ownership());
        assert!(owner.can_transfer_function_row_ownership());
        assert!(!owner.function_row_recovery_required());
        // A row-only retry neither raises nor clears the A/D barrier.
        owner.launching(false, true);
        owner.started();
        owner.latch_recovery();
        assert!(owner.function_row_recovery_required());
        owner.clear_recovery();
        owner.retired();
        assert!(!owner.can_transfer_ownership());
        assert!(owner.can_transfer_function_row_ownership());
        owner.launching(true, false);
        owner.clear_recovery();
        assert!(owner.can_transfer_ownership());
    }
}

#[cfg(test)]
mod row_tests {
    use std::collections::HashMap;

    use super::*;

    /// Replays the `tracker` rows of `function-row-driver-context-vectors.txt`,
    /// recorded from managed `WindowsFunctionRowOwnershipTracker`.
    #[test]
    fn row_hooks_count_outstanding_runs_as_managed() {
        let mut count = 0;
        for line in include_str!("../../tests/data/function-row-driver-context-vectors.txt")
            .lines()
            .filter(|line| line.starts_with("tracker "))
        {
            let fields: Vec<&str> = line.split(' ').collect();
            let hooks = RowHooks::new();
            let mut runs = HashMap::new();
            let mut trace = String::from(if hooks.none_outstanding() { "1" } else { "0" });
            for op in fields[1].split(',').filter(|op| !op.is_empty()) {
                let op = op.as_bytes();
                match op[0] {
                    b'b' => {
                        runs.insert(op[1], hooks.begin());
                    }
                    b'a' => runs[&op[1]].confirm_active(),
                    _ => runs[&op[1]].complete(op[2] == b'1', op[3] == b'1'),
                }
                trace.push(if hooks.none_outstanding() { '1' } else { '0' });
            }
            assert_eq!(trace, fields[2], "{line}");
            count += 1;
        }
        assert_eq!(count, 370);
    }

    #[test]
    fn a_dropped_run_keeps_the_row_owned() {
        let hooks = RowHooks::new();
        let _ = hooks.begin();
        assert!(!hooks.none_outstanding());
    }

    #[test]
    fn ownership_changes_count_confirmed_cleanups_apart() {
        let owner = InputOwner::default();
        assert_eq!(owner.changes(), Changes::default());
        owner.ownership_changed(false);
        owner.ownership_changed(true);
        assert_eq!(
            owner.changes(),
            Changes {
                any: 2,
                confirmed: 1
            }
        );
    }
}
