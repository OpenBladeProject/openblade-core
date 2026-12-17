//! Managed `ThxAudioHelperProcessClient`: one helper at a time, started on
//! demand, bounded by the read timeout, retired after any non-success, and
//! blocking every later request while an earlier helper's exit is
//! unconfirmed.
//!
//! Stage 1 admits no write. A mutation is answered here, as the managed
//! helper answers it for a read-only stack: a fresh admission refuses it, and
//! the helper is retired as managed retires it after a non-success. No
//! mutation reaches a helper.
use super::super::{
    Cancel,
    admission::AdmissionSource,
    dispatcher::Worker,
    wire::{Availability, Status},
};
use super::{HelperRequest, ReadLine, ResponseLine, VERSION, WorkerResult};
use std::{future::Future, io, sync::Arc, time::Duration};

/// Managed `readTimeout`.
pub(super) const READ_TIMEOUT: Duration = Duration::from_secs(8);
/// Managed's graceful exit confirmation after the connection closes.
pub(super) const GRACEFUL_EXIT: Duration = Duration::from_secs(2);

const WRITE_VALIDATION: &str = "This THX stack requires model-specific write validation.";
const BLOCKED: &str = "A previous THX helper has not exited. THX audio remains blocked.";
const UNCONFIRMED_EXIT: &str =
    "The THX helper exit could not be confirmed. THX audio remains blocked.";

/// Managed `IThxAudioHelperChild`: one started helper process.
pub(crate) trait Child {
    fn has_exited(&self) -> bool;
    fn exit_code(&self) -> Option<u32>;
    /// Assign the child to the kill-on-close lifetime owner.
    fn assign_to_lifetime_owner(&mut self) -> bool;
    /// Write one request line and read one bounded response line. Dropping
    /// the future abandons the exchange; the caller then retires the child.
    fn exchange(&mut self, line: Vec<u8>) -> impl Future<Output = io::Result<Vec<u8>>>;
    /// Close the private connection so the helper sees EOF.
    fn close_connection(&mut self);
    fn confirm_exit(&mut self, within: Duration) -> impl Future<Output = bool>;
    /// Terminate and confirm the exit within managed's 2 s.
    fn terminate_and_confirm_exit(&mut self) -> impl Future<Output = bool>;
}

/// Managed `IThxAudioHelperChildFactory`.
pub(crate) trait Factory {
    type Child: Child;
    /// Start a helper, or the managed exception type name of the failure.
    fn start(&mut self) -> Result<Self::Child, &'static str>;
}

pub(crate) struct Client<F: Factory, A> {
    factory: F,
    admission: Arc<A>,
    active: Option<F::Child>,
    unresolved: Option<F::Child>,
    read_timeout: Duration,
}

impl<F: Factory, A: AdmissionSource> Client<F, A> {
    pub(crate) fn new(factory: F, admission: Arc<A>) -> Self {
        Self {
            factory,
            admission,
            active: None,
            unresolved: None,
            read_timeout: READ_TIMEOUT,
        }
    }

    #[cfg(test)]
    pub(super) fn with_read_timeout(mut self, timeout: Duration) -> Self {
        self.read_timeout = timeout;
        self
    }

    #[cfg(test)]
    pub(super) fn factory(&mut self) -> &mut F {
        &mut self.factory
    }

    /// Managed `DisposeAsync`: close the helper gracefully, then terminate
    /// any unresolved one.
    pub(crate) async fn shutdown(&mut self) {
        let _ = self.retire(true).await;
        if let Some(mut child) = self.unresolved.take() {
            let _ = child.terminate_and_confirm_exit().await;
        }
    }

    async fn read(&mut self, line: ReadLine, cancel: &Cancel) -> WorkerResult {
        if self.active.as_ref().is_some_and(Child::has_exited) {
            self.active = None;
        }
        if self.active.is_none() {
            let mut started = match self.factory.start() {
                Ok(child) => child,
                Err(name) => {
                    return WorkerResult::refused(
                        Status::Failed,
                        Availability::ComponentsUnavailable,
                        &format!("The THX helper could not be started: {name}."),
                    );
                }
            };
            if !started.assign_to_lifetime_owner() {
                let stopped = started.terminate_and_confirm_exit().await;
                let stopped = self.retain_or_drop(started, stopped);
                return WorkerResult::refused(
                    Status::Failed,
                    Availability::ComponentsUnavailable,
                    if stopped {
                        "The THX helper could not be assigned to its lifetime owner."
                    } else {
                        "The THX helper lifetime could not be contained or confirmed."
                    },
                );
            }
            self.active = Some(started);
        }
        let Some(child) = self.active.as_mut() else {
            unreachable!("a helper was just started");
        };
        let request = serde_json::to_vec(&line).expect("a read line serializes");
        let exchanged = tokio::select! {
            biased;
            _ = cancel.cancelled() => None,
            _ = tokio::time::sleep(self.read_timeout) => None,
            reply = child.exchange(request) => Some(reply),
        };
        let response = match exchanged {
            None => {
                let stopped = self.retire(false).await;
                return WorkerResult::refused(
                    Status::Failed,
                    available_if(stopped),
                    "The THX helper timed out while reading state.",
                );
            }
            Some(reply) => reply.and_then(|bytes| {
                if child.has_exited() && child.exit_code() != Some(0) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "The THX helper exited abnormally.",
                    ));
                }
                let response: ResponseLine = serde_json::from_slice(&bytes)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                response.validate()?;
                Ok(response)
            }),
        };
        match response {
            Ok(response) => {
                if response.status != Status::Succeeded && !self.retire(true).await {
                    return WorkerResult::refused(
                        Status::Failed,
                        Availability::ComponentsUnavailable,
                        UNCONFIRMED_EXIT,
                    );
                }
                WorkerResult {
                    status: response.status,
                    availability: response.availability,
                    error: response.error,
                    state: response.state,
                }
            }
            Err(error) => {
                let stopped = self.retire(false).await;
                WorkerResult::refused(
                    Status::Failed,
                    available_if(stopped),
                    &format!("The THX helper read failed: {}.", exception_name(&error)),
                )
            }
        }
    }

    /// The managed helper's answer to a mutation on a read-only stack, then
    /// managed's retirement after a non-success.
    async fn refuse_mutation(&mut self) -> WorkerResult {
        let admission = self.admission.clone();
        let result = match tokio::task::spawn_blocking(move || admission.check()).await {
            Ok(current) if !current.is_available() => WorkerResult::refused(
                Status::Unavailable,
                current.availability,
                current
                    .error
                    .as_deref()
                    .unwrap_or("THX audio is unavailable."),
            ),
            Ok(_) => WorkerResult::refused(
                Status::Unavailable,
                Availability::AvailableReadOnly,
                WRITE_VALIDATION,
            ),
            Err(_) => WorkerResult::refused(
                Status::Failed,
                Availability::ComponentsUnavailable,
                "THX helper failed: TaskCanceledException.",
            ),
        };
        if !self.retire(true).await {
            return WorkerResult::refused(
                Status::Indeterminate,
                Availability::ComponentsUnavailable,
                UNCONFIRMED_EXIT,
            );
        }
        result
    }

    /// Managed `RetireActiveChildAsync`.
    async fn retire(&mut self, graceful: bool) -> bool {
        let Some(mut child) = self.active.take() else {
            return self.unresolved.is_none();
        };
        let mut exited = child.has_exited();
        if !exited && graceful {
            // Closing the private connection delivers EOF; the helper
            // unregisters its devices without changing audio settings.
            child.close_connection();
            exited = child.confirm_exit(GRACEFUL_EXIT).await;
        }
        if !exited {
            exited = child.terminate_and_confirm_exit().await;
        }
        self.retain_or_drop(child, exited)
    }

    /// Managed `RetainOrDisposeAsync`: a child whose exit is unconfirmed
    /// blocks every later request until it is seen to have exited.
    fn retain_or_drop(&mut self, child: F::Child, exited: bool) -> bool {
        let exited = exited || child.has_exited();
        if !exited {
            self.unresolved = Some(child);
        }
        exited
    }

    /// Managed `ReconcileUnresolvedChildAsync`.
    fn reconcile_unresolved(&mut self) -> bool {
        match &self.unresolved {
            None => true,
            Some(child) if child.has_exited() => {
                self.unresolved = None;
                true
            }
            Some(_) => false,
        }
    }
}

fn available_if(stopped: bool) -> Availability {
    if stopped {
        Availability::Available
    } else {
        Availability::ComponentsUnavailable
    }
}

/// The managed exception a failed exchange surfaces as.
fn exception_name(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => "InvalidDataException",
        _ => "IOException",
    }
}

impl<F: Factory, A: AdmissionSource> Worker for Client<F, A> {
    async fn execute(&mut self, request: HelperRequest, cancel: &Cancel) -> WorkerResult {
        if !self.reconcile_unresolved() {
            return WorkerResult::refused(
                Status::Unavailable,
                Availability::ComponentsUnavailable,
                BLOCKED,
            );
        }
        match request {
            HelperRequest::Read(endpoint) => {
                self.read(
                    ReadLine {
                        version: VERSION,
                        endpoint,
                    },
                    cancel,
                )
                .await
            }
            HelperRequest::Mutation(_) => self.refuse_mutation().await,
        }
    }
}

#[cfg(test)]
mod tests;
