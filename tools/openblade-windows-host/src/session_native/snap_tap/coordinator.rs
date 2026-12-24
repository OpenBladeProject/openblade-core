//! The in-Agent owner of the hook worker (managed `SnapTapProcessCoordinator`
//! as Program wires it for the Windows backend, with
//! `WindowsSnapTapPreferenceSource`).
//!
//! - Turning the Windows-hook selection off is an Off generation, the only
//!   restart authority: it stops the worker, and it clears a latch, which
//!   authorizes the next worker as an explicit retry.
//! - A worker that exits without being asked to, or unsuccessfully, latches:
//!   no new worker starts until the next Off generation. Its terminal status
//!   is republished, or a `TerminalStatusUnavailable` failure carrying the
//!   exit code.
//! - A requested stop waits two seconds. A worker still running then is
//!   reported as `StopTimedOut`, is not replaced, and is observed when it
//!   exits.
//! - A worker exit that may have left A/D input owned (anything but a
//!   successful requested stop or a no-write admission refusal) latches the
//!   ownership recovery barrier, which only a retried worker's confirmed clean
//!   stop clears. The worker and the barrier are published as this
//!   coordinator's `InputOwner` flags, which the driver coordinator reads.
//! - A launch waits, publishing `WaitingForRelease`, while the Razer-driver
//!   coordinator's flags it is `gated_by` hold A/D (managed `canStartChild`).
//! - Status is written only when it differs from the last write but for its
//!   time; a failed write latches.
//!
//! The worker is a thread, not a helper process (see `snap_tap`), so its exit
//! carries its terminal status directly instead of through the status file.
use std::{sync::Arc, time::Duration};

use super::{
    status::{Failure, State, Status},
    time::Ticks,
    worker::{ADMISSION, RECOVERY},
};
use crate::session_native::input_owner::InputOwner;

/// Managed `StopAsync`'s default timeout.
pub(super) const STOP_TIMEOUT: Duration = Duration::from_secs(2);

/// How a worker ended: its exit code and, if its last written status was a
/// terminal failure, that status.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Exit {
    pub(super) code: i32,
    pub(super) terminal: Option<Status>,
}

impl Exit {
    fn may_have_submitted(&self) -> bool {
        self.terminal
            .as_ref()
            .and_then(|status| status.failure.as_ref())
            .is_some_and(|failure| failure.may_have_submitted)
    }

    /// Managed `IsNoWriteAdmission`, over the codes this backend uses.
    fn no_write_admission(&self) -> bool {
        self.code == ADMISSION && !self.may_have_submitted()
    }
}

pub(super) trait Workers {
    type Running: Running;
    fn start(&mut self) -> std::io::Result<Self::Running>;
    /// The last worker did not end within its stop, so how it ends is unknown.
    fn outlived(&mut self);
}

pub(super) trait Running {
    fn request_stop(&mut self);
    /// The exit, if the worker ends within `timeout`.
    fn wait(&mut self, timeout: Duration) -> Option<Exit>;
}

pub(super) struct Coordinator<W: Workers, P> {
    workers: W,
    publish: P,
    clock: fn() -> Ticks,
    process_id: u32,
    stop_timeout: Duration,
    requested: bool,
    off_generation: u64,
    observed_off: u64,
    child: Option<W::Running>,
    stopping: bool,
    latched: bool,
    retry_authorized: bool,
    child_retry: bool,
    /// This coordinator's transfer flags: its worker holds A/D.
    owner: Arc<InputOwner>,
    /// The Razer-driver coordinator's flags, which gate a launch.
    driver: Option<Arc<InputOwner>>,
    last: Option<Status>,
}

impl<W: Workers, P: FnMut(&Status) -> bool> Coordinator<W, P> {
    pub(super) fn new(
        workers: W,
        publish: P,
        clock: fn() -> Ticks,
        process_id: u32,
        stop_timeout: Duration,
    ) -> Self {
        Self {
            workers,
            publish,
            clock,
            process_id,
            stop_timeout,
            requested: false,
            off_generation: 0,
            observed_off: 0,
            child: None,
            stopping: false,
            latched: false,
            retry_authorized: false,
            child_retry: false,
            owner: Arc::default(),
            driver: None,
            last: None,
        }
    }

    /// The Windows-hook selection. Only a change counts, and a change to off
    /// is an Off generation.
    pub(super) fn observe(&mut self, requested: bool) {
        if requested != self.requested {
            if !requested {
                self.off_generation += 1;
            }
            self.requested = requested;
        }
    }

    /// Managed `CanTransferOwnership`: the Windows worker always owns A/D
    /// while it runs.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn can_transfer_ownership(&self) -> bool {
        self.owner.can_transfer_ownership()
    }

    /// The flags the Razer-driver coordinator reads before it takes A/D.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn owner(&self) -> Arc<InputOwner> {
        Arc::clone(&self.owner)
    }

    /// Managed `canStartChild`: a launch waits while the Razer-driver
    /// coordinator cannot transfer A/D.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(super) fn gated_by(mut self, driver: Arc<InputOwner>) -> Self {
        self.driver = Some(driver);
        self
    }

    /// One pass of managed `RunAsync`'s loop. `idle_publish` is managed
    /// `canPublishIdleStatus`: the selected backend is the Windows hook.
    pub(super) fn step(&mut self, idle_publish: bool) {
        let off_observed = self.off_generation != self.observed_off;
        self.observed_off = self.off_generation;
        if off_observed {
            // Clearing a latch this way is the user's explicit retry.
            self.retry_authorized |= self.latched;
            self.latched = false;
        }

        let mut exit = None;
        if let Some(child) = self.child.as_mut()
            && (off_observed || !self.requested)
            && !self.stopping
        {
            self.stopping = true;
            child.request_stop();
            exit = child.wait(self.stop_timeout);
            if exit.is_none() {
                self.workers.outlived();
                let published = self.publish(
                    State::Failed,
                    0,
                    Some(Failure::coordinator(
                        "StopChild",
                        "WaitForExit",
                        "StopTimedOut",
                    )),
                );
                self.latched |= !published;
            }
        }
        if exit.is_none()
            && let Some(child) = self.child.as_mut()
        {
            exit = child.wait(Duration::ZERO);
        }
        if let Some(exit) = exit {
            self.child = None;
            self.observe_exit(exit);
        }

        if self.child.is_none() && self.requested && !self.latched {
            self.launch();
        } else if self.child.is_none() && !self.requested && !self.latched && idle_publish {
            self.latched = !self.publish(State::Off, 0, None);
        }
    }

    fn observe_exit(&mut self, exit: Exit) {
        let successful = exit.code == 0;
        let submitted = exit.may_have_submitted();
        if !exit.no_write_admission() && (!successful || !self.stopping || submitted) {
            self.owner.latch_recovery();
        }
        if !successful || !self.stopping {
            self.latched = true;
            let published = match exit.terminal {
                Some(terminal) => {
                    let now = (self.clock)();
                    self.publish_status(Status {
                        updated_at: now,
                        ..terminal
                    })
                }
                None => self.publish(
                    match exit.code {
                        RECOVERY => State::RecoveryRequired,
                        ADMISSION => State::Unavailable,
                        _ => State::Failed,
                    },
                    0,
                    Some(
                        Failure::coordinator(
                            "ObserveChild",
                            "ProcessExit",
                            "TerminalStatusUnavailable",
                        )
                        .with_exit_code(exit.code),
                    ),
                ),
            };
            self.latched |= !published;
        } else {
            self.latched |= !self.publish(State::Off, 0, None);
        }
        if successful && self.stopping && !submitted && self.child_retry {
            // A retried owner has proved its own cleanup.
            self.owner.clear_recovery();
        }
        self.child_retry = false;
        self.stopping = false;
        // Only after the exit's status, so no other owner takes A/D first.
        self.owner.retired();
    }

    fn launch(&mut self) {
        if self
            .driver
            .as_ref()
            .is_some_and(|driver| !driver.can_transfer_ownership())
        {
            // The driver owner still holds A/D or left them in recovery:
            // wait, polling each step, as managed polls while it drains.
            self.latched |= !self.publish(State::WaitingForRelease, 0, None);
            return;
        }
        // The worker publishes its own state once it runs.
        if !self.publish(State::Starting, self.process_id, None) {
            self.latched = true;
            return;
        }
        self.child_retry = self.retry_authorized;
        self.retry_authorized = false;
        self.owner.launching(true, false);
        match self.workers.start() {
            Ok(child) => {
                self.child = Some(child);
                self.owner.started();
            }
            Err(_) => {
                self.latched = true;
                self.publish(
                    State::Failed,
                    0,
                    Some(Failure::coordinator(
                        "StartChild",
                        "ProcessStart",
                        "HelperStartFailed",
                    )),
                );
            }
        }
    }

    /// Managed `finally`: stop the worker and publish how it ended. `failure`
    /// is a supervision failure already published. False when the worker did
    /// not end within the stop timeout.
    pub(super) fn shutdown(&mut self, failure: Option<Failure>) -> bool {
        let Some(mut child) = self.child.take() else {
            return true;
        };
        child.request_stop();
        match child.wait(self.stop_timeout) {
            Some(exit) => {
                let success = exit.code == 0;
                if success {
                    match failure {
                        None => self.publish(State::Off, 0, None),
                        Some(failure) => self.publish(State::Failed, 0, Some(failure)),
                    };
                } else if let Some(failure) = failure {
                    self.publish(
                        State::Failed,
                        0,
                        Some(
                            Failure::coordinator("StopChild", "ProcessExit", "StopFailed")
                                .with_cause(failure)
                                .with_exit_code(exit.code),
                        ),
                    );
                } else if let Some(terminal) = exit.terminal.clone() {
                    let now = (self.clock)();
                    self.publish_status(Status {
                        updated_at: now,
                        ..terminal
                    });
                } else {
                    self.publish(
                        State::Failed,
                        0,
                        Some(
                            Failure::coordinator("StopChild", "ProcessExit", "StopFailed")
                                .with_exit_code(exit.code),
                        ),
                    );
                }
                if !success && !exit.no_write_admission() {
                    self.owner.latch_recovery();
                }
                self.owner.retired();
                true
            }
            None => {
                self.workers.outlived();
                self.owner.latch_recovery();
                let timed_out = Failure::coordinator("StopChild", "WaitForExit", "StopTimedOut");
                self.publish(
                    State::Failed,
                    0,
                    Some(match failure {
                        Some(failure) => timed_out.with_cause(failure),
                        None => timed_out,
                    }),
                );
                false
            }
        }
    }

    /// Managed `SupervisionFailed`, before `shutdown`.
    pub(super) fn supervision_failed(&mut self) -> Failure {
        let failure = Failure::coordinator("Run", "Supervision", "SupervisionFailed");
        self.publish(State::Failed, 0, Some(failure.clone()));
        failure
    }

    fn publish(&mut self, state: State, process_id: u32, failure: Option<Failure>) -> bool {
        let now = (self.clock)();
        self.publish_status(Status {
            state,
            updated_at: now,
            process_id,
            failure,
            driver: None,
        })
    }

    fn publish_status(&mut self, status: Status) -> bool {
        if self.last.as_ref().is_some_and(|last| last.same(&status)) {
            return true;
        }
        if (self.publish)(&status) {
            self.last = Some(status);
            true
        } else {
            false
        }
    }
}
