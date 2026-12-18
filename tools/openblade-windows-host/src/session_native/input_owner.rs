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
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

#[derive(Debug, Default)]
pub(crate) struct InputOwner {
    child: AtomicBool,
    shared_input: AtomicBool,
    function_row_input: AtomicBool,
    shared_recovery: AtomicBool,
    function_row_recovery: AtomicBool,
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
