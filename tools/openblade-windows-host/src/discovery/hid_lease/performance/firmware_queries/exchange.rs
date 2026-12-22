//! One Reader's getters, followed from their SET to their reply. The Reader's
//! shared transfer reports each step it takes (`Attempt::transfer`) and its
//! seal ends an exchange that was given up, so no caller records anything.

use std::{io, time::SystemTime};
use tokio::time::Instant;

use openblade_protocol::custom_performance::CustomPerformanceLevel;

use super::super::{FRAME_LENGTH, Frame, Transfer};
use super::{
    Ended, FailureKind, Fault, Outcome, PROCESS, Phase, Record,
    getters::{GETTERS, find},
};

/// How far an exchange came, with the bytes each completion transferred.
#[derive(Clone, Copy)]
enum Stage {
    Unsent,
    Sending,
    Sent(usize),
    Receiving,
    Received(usize),
}

struct Exchange {
    getter: usize,
    sent: Frame,
    deadline: Instant,
    stage: Stage,
}

pub(in super::super) struct QueryLog {
    pub(super) record: &'static Record,
    exchange: Option<Exchange>,
    /// This Reader's latest observation of each getter.
    observed: [Option<u64>; GETTERS.len()],
}

impl QueryLog {
    pub(in super::super) fn new() -> Self {
        Self::on(&PROCESS)
    }

    pub(in super::super) fn on(record: &'static Record) -> Self {
        Self {
            record,
            exchange: None,
            observed: [None; GETTERS.len()],
        }
    }

    /// A transfer is about to start. Only a cataloged getter opens an
    /// exchange; its reply's transfer continues it.
    pub(in super::super) fn begin(&mut self, transfer: &Transfer, deadline: Instant) {
        self.exchange = match transfer {
            Transfer::ReceiveReply => return,
            Transfer::SendGetter(frame) => find(frame).map(|getter| Exchange {
                getter,
                sent: *frame,
                deadline,
                stage: Stage::Unsent,
            }),
            #[cfg(feature = "service-thermal-mutation-v1")]
            Transfer::SendMutation(_) => None,
        };
    }

    /// The port accepted or refused the transfer.
    pub(in super::super) fn submitted(&mut self, result: &io::Result<()>) {
        let Some(exchange) = &mut self.exchange else {
            return;
        };
        let (stage, refused, failed) = match exchange.stage {
            Stage::Unsent => (Stage::Sending, Phase::SetSubmit, Phase::SetCompletion),
            _ => (Stage::Receiving, Phase::GetSubmit, Phase::GetCompletion),
        };
        match result {
            Ok(()) => exchange.stage = stage,
            // The port checks the limit itself; `abandoned` tells which one.
            Err(error) if limited(error) => {}
            // Managed counts a request the driver failed at once as a
            // completed one (`RecordImmediateFailure`).
            Err(error) if error.raw_os_error().is_some() => self.failed(failed, error),
            Err(error) => self.failed(refused, error),
        }
    }

    /// The driver completed the transfer. Managed judges a failed or short
    /// completion before cancellation, and any other after it (`replied`).
    pub(in super::super) fn completed(&mut self, completion: &io::Result<(usize, Frame)>) {
        let Some(exchange) = &mut self.exchange else {
            return;
        };
        let receiving = matches!(exchange.stage, Stage::Receiving);
        match completion {
            Ok((length, _)) if !receiving => exchange.stage = Stage::Sent(*length),
            // Windows may omit a zero report ID from the count.
            Ok((length, reply))
                if *length == FRAME_LENGTH || (*length == FRAME_LENGTH - 1 && reply[0] == 0) =>
            {
                exchange.stage = Stage::Received(*length);
            }
            Ok((length, _)) => self.end(fault(
                FailureKind::NativeIoFailure,
                Some(Phase::GetCompletion),
                Some(0),
                Some(*length),
            )),
            Err(error) if receiving => self.failed(Phase::GetCompletion, error),
            Err(error) => self.failed(Phase::SetCompletion, error),
        }
    }

    /// The Reader accepted the completed reply within its limit.
    pub(in super::super) fn replied(&mut self, reply: &Frame) {
        if let Some(exchange) = &self.exchange
            && let Stage::Received(length) = exchange.stage
        {
            self.end(GETTERS[exchange.getter].judge(&exchange.sent, length, reply));
        }
    }

    /// The Reader gave up. Managed's phase is the last completion it awaited;
    /// before a submission there is none.
    pub(in super::super) fn abandoned(&mut self) {
        let Some(exchange) = &self.exchange else {
            return;
        };
        let kind = if Instant::now() >= exchange.deadline {
            FailureKind::Timeout
        } else {
            FailureKind::Canceled
        };
        let (phase, transferred) = match exchange.stage {
            Stage::Unsent => (None, None),
            Stage::Sending => (Some(Phase::SetCompletion), None),
            Stage::Sent(length) => (Some(Phase::SetCompletion), Some(length)),
            Stage::Receiving => (Some(Phase::GetCompletion), None),
            Stage::Received(length) => (Some(Phase::GetCompletion), Some(length)),
        };
        self.end(fault(kind, phase, transferred.map(|_| 0), transferred));
    }

    /// The two 0D/82 channels were each valid and disagreed.
    pub(in super::super) fn reject_thermal_pair(&mut self) {
        self.reject(&[(0x0D, 0x82)], Outcome::ContentRejected);
    }

    /// RZ09-0581 admits every 0D/87 pair but High and High.
    pub(in super::super) fn check_custom_levels(
        &mut self,
        cpu: CustomPerformanceLevel,
        gpu: CustomPerformanceLevel,
    ) {
        if (cpu, gpu) == (CustomPerformanceLevel::High, CustomPerformanceLevel::High) {
            self.reject(&[(0x0D, 0x87)], Outcome::ModelAdmissionRejected);
        }
    }

    /// The 03/80 state and 03/82 effect were each valid and name no mode.
    #[cfg(any(test, feature = "service-lighting-v1"))]
    pub(in super::super) fn reject_logo(&mut self) {
        self.reject(&[(0x03, 0x80), (0x03, 0x82)], Outcome::ContentRejected);
    }

    /// Managed `RetainQueryFailure` of `commands`, for every selector.
    fn reject(&mut self, commands: &[(u8, u8)], outcome: Outcome) {
        let replies: Vec<_> = GETTERS
            .iter()
            .enumerate()
            .filter(|(_, getter)| commands.contains(&(getter.class, getter.command)))
            .map(|(getter, _)| (getter, self.observed[getter]))
            .collect();
        self.record.reject(&replies, outcome);
    }

    /// The port refused the transfer, or the driver failed it.
    fn failed(&mut self, phase: Phase, error: &io::Error) {
        let code = error.raw_os_error();
        self.end(fault(
            FailureKind::NativeIoFailure,
            Some(phase),
            code,
            code.map(|_| 0),
        ));
    }

    fn end(&mut self, ended: Ended) {
        if let Some(exchange) = self.exchange.take() {
            self.observed[exchange.getter] =
                self.record.add(exchange.getter, ended, SystemTime::now());
        }
    }
}

/// A canceled or expired limit, not the driver's own error of that kind.
fn limited(error: &io::Error) -> bool {
    error.raw_os_error().is_none()
        && matches!(
            error.kind(),
            io::ErrorKind::Interrupted | io::ErrorKind::TimedOut
        )
}

fn fault(
    kind: FailureKind,
    phase: Option<Phase>,
    win32_error: Option<i32>,
    transferred: Option<usize>,
) -> Ended {
    Ended {
        outcome: Outcome::ExchangeFailed,
        fault: Some(Fault {
            kind,
            phase,
            validation: None,
            win32_error,
            transferred,
            status: None,
        }),
        payload: None,
    }
}
