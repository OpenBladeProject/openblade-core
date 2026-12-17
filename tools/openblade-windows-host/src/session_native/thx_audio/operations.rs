//! Managed `SessionAudioRequestDispatcher.DispatchAsync` and
//! `RunAutomationAsync`: the one dispatcher shared by explicit Tray requests
//! and automatic profile applications, which hold it in turn (managed
//! `operationGate`).
//!
//! An explicit Read or write first pauses automation and cancels its running
//! application (managed `ManualOperationStarting`), then waits for the
//! dispatcher. A successful explicit Read or write lets automation resume
//! without replaying its destination (`ExplicitReadSucceeded` and
//! `ManualOperationSucceeded`), and every explicit response with a state
//! carries whether automation is paused.
use super::{
    Cancel,
    admission::AdmissionSource,
    automation::{self, Coordinator, Environment, Port, Target},
    dispatcher::{Dispatcher, Worker},
    wire::{Operation, Request, Response, Status},
};
use std::sync::Arc;
use tokio::sync::{Mutex, MutexGuard};

pub(super) struct Operations<A, W> {
    dispatcher: Mutex<Dispatcher<A, W>>,
    coordinator: Arc<Coordinator>,
}

impl<A: AdmissionSource, W: Worker> Operations<A, W> {
    pub(super) fn new(dispatcher: Dispatcher<A, W>, coordinator: Arc<Coordinator>) -> Self {
        Self {
            dispatcher: Mutex::new(dispatcher),
            coordinator,
        }
    }

    /// Managed `DispatchAsync`. `None` when the request was canceled while it
    /// waited for the dispatcher, as managed's gate wait throws.
    pub(super) async fn dispatch(&self, request: &Request, cancel: &Cancel) -> Option<Response> {
        let manual = matches!(
            request.operation,
            Operation::Read(_) | Operation::Mutation(_)
        );
        if manual {
            self.coordinator.pause_for_manual_operation();
        }
        let mut dispatcher = self.lock(cancel).await?;
        let mut response = dispatcher.dispatch(request, cancel).await;
        // Managed `ManualOperationSucceeded` follows any succeeded write, and
        // `ExplicitReadSucceeded` only a Read that confirmed its output's state.
        let confirmed = match request.operation {
            Operation::Mutation(_) => response.status == Status::Succeeded,
            Operation::Read(_) => response.status == Status::Succeeded && response.state.is_some(),
            Operation::Discover | Operation::Connect(_) => false,
        };
        if confirmed {
            self.coordinator.reset_after_explicit_read().await;
        }
        if let Some(state) = &mut response.state {
            state.application_automation_paused = self.coordinator.is_paused();
        }
        Some(response)
    }

    /// Managed `RunAutomationAsync` around `ApplyCoreAsync`: the dispatcher
    /// is held for the whole application. Cancellation while waiting for it
    /// is Indeterminate, as managed's coordinator reads the gate wait's
    /// cancellation exception.
    pub(super) async fn automate(
        &self,
        target: &Target,
        environment: &impl Environment,
        cancel: &Cancel,
    ) -> Status {
        let Some(dispatcher) = self.lock(cancel).await else {
            return Status::Indeterminate;
        };
        automation::apply(target, &mut Held(dispatcher), environment, cancel).await
    }

    async fn lock(&self, cancel: &Cancel) -> Option<MutexGuard<'_, Dispatcher<A, W>>> {
        tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            dispatcher = self.dispatcher.lock() => Some(dispatcher),
        }
    }

    /// One automatic request through the held dispatcher, keeping its ID.
    #[cfg(test)]
    pub(super) async fn dispatch_automatic(&self, request: &Request, cancel: &Cancel) -> Response {
        let mut dispatcher = self.dispatcher.lock().await;
        dispatcher
            .dispatch_automatic(&request.request_id, &request.operation, cancel)
            .await
    }

    pub(super) fn coordinator(&self) -> &Coordinator {
        &self.coordinator
    }

    #[cfg(test)]
    pub(super) fn worker(&mut self) -> &mut W {
        self.dispatcher.get_mut().worker()
    }

    pub(super) fn into_dispatcher(self) -> Dispatcher<A, W> {
        self.dispatcher.into_inner()
    }
}

/// The dispatcher as one application holds it.
struct Held<'a, A, W>(MutexGuard<'a, Dispatcher<A, W>>);

impl<A: AdmissionSource, W: Worker> Port for Held<'_, A, W> {
    async fn dispatch(&mut self, operation: Operation, cancel: &Cancel) -> Option<Response> {
        if cancel.is_cancelled() {
            return None;
        }
        let id = crate::service_status::request_id().ok()?;
        Some(self.0.dispatch_automatic(&id, &operation, cancel).await)
    }
}
