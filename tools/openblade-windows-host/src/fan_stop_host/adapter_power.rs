//! The guardian's one HID command: the 07/8C adapter-power query of the
//! exact model's control collection (managed `FanStopAdapterPowerReader`
//! with `ProductionBatteryPort.QueryAdapterPowerStateAsync`).
//!
//! The query is built only here, from the protocol crate's codec
//! (`openblade_protocol::adapter_power`), and reaches a channel only as a
//! [`QueryReport`], which nothing outside this module can construct: an
//! [`AdapterChannel`] can carry no other report. Each read:
//!
//! - refuses a contract without a reviewed query gate before any I/O
//!   (managed `CreateFactory`, `FanStopAdapterPowerReader.cs` 41-60);
//! - holds the model's process-wide query gate (managed `sharedCommandGate`);
//! - refuses unsent under strict controller exclusivity: a failed controller
//!   read or any competing controller (managed
//!   `ControllerExclusivityPolicy.Strict` at the open), and hands the channel
//!   the same check to repeat immediately before submission;
//! - uses transaction 1 (a fresh `ValidationRunContext` per read) and the
//!   managed 5 s overall deadline;
//! - accepts only a correlated, successful, two-byte reply. The guardian has
//!   no unclassified-response allowance, so a completed FAILED or
//!   NOT_SUPPORTED reply is a failure like any other;
//! - reports a decoded state outside Synapse's classified set as Unknown
//!   (managed `admittedAdapterPowerStates`).
//!
//! Every failure after the gate is unresolved to the owner
//! ([`PowerQueryFailed`]): it cannot tell whether a report reached the
//! device, and treats it so (managed `So6120ServicePowerReadException`).

use super::super::fan_stop_owner::PowerQueryFailed;
use openblade_domain::fan_stop::admission::capture::ControllerSource;
use openblade_domain::fan_stop::contract::Contract;
use openblade_protocol::adapter_power::{AdapterPowerQuery, state::SYNAPSE_ADAPTER_STATES};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Managed `AllocateTransactionForRead` on a fresh run context.
const TRANSACTION: u8 = 1;
/// Managed `ProductionBatteryFactory`'s overall operation deadline.
pub(crate) const DEADLINE: Duration = Duration::from_secs(5);

/// The models with a reviewed guardian adapter query, each with its own
/// process-wide gate (`FanStopAdapterPowerReader.cs` 49-60).
const REVIEWED: [&str; 8] = [
    "RZ09-0581",
    "RZ09-0528",
    "RZ09-0483",
    "RZ09-0510",
    "RZ09-0530",
    "RZ09-0421",
    "RZ09-0427",
    "RZ09-0330",
];
static GATES: [Mutex<()>; REVIEWED.len()] = [const { Mutex::new(()) }; REVIEWED.len()];

mod windows;
pub use windows::WindowsAdapterChannel;
#[cfg(test)]
mod guard_tests;

/// The 90-byte 07/8C query, without the OS report-ID prefix. Only this
/// module builds one.
pub struct QueryReport([u8; openblade_protocol::REPORT_LENGTH]);

impl QueryReport {
    pub fn bytes(&self) -> &[u8; openblade_protocol::REPORT_LENGTH] {
        &self.0
    }
}

/// Why an exchange returned no reply: managed's exception type name and,
/// when the channel has it, what the control collection's open
/// established (managed `BatteryValidationProbeClassification`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ChannelFailure {
    pub error: &'static str,
    pub detail: Option<String>,
}

/// The exact control HID collection of the admitted model (managed
/// `WindowsRazerHidSessionOpener` with `contract.ControlHid`): one feature
/// report out, then its reply.
pub trait AdapterChannel {
    /// Opens `contract`'s control collection, calls `admit` immediately
    /// before submitting `query` and submits nothing when it refuses, then
    /// returns the reply's 90 bytes before `deadline`.
    fn exchange(
        &mut self,
        contract: &'static Contract,
        query: &QueryReport,
        deadline: Instant,
        admit: &mut dyn FnMut() -> bool,
    ) -> Result<[u8; openblade_protocol::REPORT_LENGTH], ChannelFailure>;
}

fn failed(error: &str) -> PowerQueryFailed {
    PowerQueryFailed {
        error: error.to_owned(),
        detail: None,
    }
}

/// Strict exclusivity: the controller read succeeded and found no
/// competing controller.
fn exclusive(controllers: &dyn ControllerSource) -> bool {
    controllers
        .controllers()
        .is_ok_and(|controllers| controllers.detected.is_empty())
}

/// One 07/8C read: the `AdapterPowerState` wire value of a typed reply.
pub fn read(
    contract: &'static Contract,
    channel: &mut dyn AdapterChannel,
    controllers: &dyn ControllerSource,
) -> Result<i32, PowerQueryFailed> {
    let Some(gate) = REVIEWED
        .iter()
        .position(|model| *model == contract.model())
        .map(|index| &GATES[index])
    else {
        return Err(failed("UnvalidatedCommandException"));
    };
    let _gate = gate.lock().unwrap_or_else(PoisonError::into_inner);
    let deadline = Instant::now() + DEADLINE;
    if !exclusive(controllers) {
        // Managed: the strict opener refuses, "Independent adapter power
        // open failed."
        return Err(failed("IOException"));
    }
    let query = AdapterPowerQuery::new(TRANSACTION);
    let report = QueryReport(query.encode());
    let reply = channel
        .exchange(contract, &report, deadline, &mut || exclusive(controllers))
        .map_err(|failure| PowerQueryFailed {
            error: failure.error.to_owned(),
            detail: failure.detail,
        })?;
    let state = query
        .decode(&reply)
        .map_err(|_| failed("RazerProtocolException"))?;
    Ok(if SYNAPSE_ADAPTER_STATES.contains(&state) {
        state
    } else {
        openblade_protocol::adapter_power::state::UNKNOWN
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use openblade_domain::fan_stop::admission::{SourceError, capture::Controllers};
    use openblade_protocol::adapter_power::state;
    use std::cell::{Cell, RefCell};

    type Answer = Box<dyn Fn(&[u8; 90]) -> Result<[u8; 90], ChannelFailure>>;

    struct Competitors(RefCell<Vec<Result<Vec<String>, SourceError>>>);

    impl Competitors {
        fn none() -> Self {
            Self(RefCell::new(Vec::new()))
        }

        fn script(reads: Vec<Result<Vec<String>, SourceError>>) -> Self {
            Self(RefCell::new(reads))
        }
    }

    impl ControllerSource for Competitors {
        fn controllers(&self) -> Result<Controllers, SourceError> {
            let mut reads = self.0.borrow_mut();
            let detected = if reads.is_empty() {
                Ok(Vec::new())
            } else {
                reads.remove(0)
            }?;
            Ok(Controllers {
                detected,
                open_blade_status: None,
                writer_pids: Vec::new(),
            })
        }
    }

    /// Records each submitted report; replies with `reply(query)`.
    struct Channel {
        sent: Vec<[u8; 90]>,
        refused: Cell<usize>,
        reply: Answer,
    }

    impl Channel {
        fn replying(
            reply: impl Fn(&[u8; 90]) -> Result<[u8; 90], ChannelFailure> + 'static,
        ) -> Self {
            Self {
                sent: Vec::new(),
                refused: Cell::new(0),
                reply: Box::new(reply),
            }
        }
    }

    impl AdapterChannel for Channel {
        fn exchange(
            &mut self,
            _: &'static Contract,
            query: &QueryReport,
            deadline: Instant,
            admit: &mut dyn FnMut() -> bool,
        ) -> Result<[u8; 90], ChannelFailure> {
            assert!(deadline > Instant::now());
            if !admit() {
                self.refused.set(self.refused.get() + 1);
                return Err(ChannelFailure {
                    error: "NativeDeviceReadException",
                    detail: None,
                });
            }
            self.sent.push(*query.bytes());
            (self.reply)(query.bytes())
        }
    }

    fn reply(query: &[u8; 90], status: u8, payload: &[u8]) -> [u8; 90] {
        let mut response = *query;
        response[0] = status;
        response[5] = payload.len() as u8;
        response[8..8 + payload.len()].copy_from_slice(payload);
        response[88] = openblade_protocol::calculate_checksum(&response).unwrap();
        response
    }

    fn contract(model: &str) -> &'static Contract {
        Contract::ALL
            .iter()
            .find(|contract| contract.model() == model)
            .unwrap()
    }

    #[test]
    fn sends_only_the_07_8c_query_with_transaction_one() {
        let mut channel = Channel::replying(|query| Ok(reply(query, 2, &[0x11, 0x11])));
        let read = read(contract("RZ09-0581"), &mut channel, &Competitors::none());
        assert_eq!(read, Ok(state::FULL_280W));
        assert_eq!(channel.sent.len(), 1);
        let sent = channel.sent[0];
        assert_eq!(sent, AdapterPowerQuery::new(1).encode());
        assert_eq!((sent[1], sent[5], sent[6], sent[7]), (1, 2, 0x07, 0x8C));
        assert!(sent[8..88].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn every_contract_model_has_a_reviewed_gate_and_nothing_else_does() {
        for contract in Contract::ALL {
            let mut channel = Channel::replying(|query| Ok(reply(query, 2, &[0x00, 0x11])));
            assert_eq!(
                read(contract, &mut channel, &Competitors::none()),
                Ok(state::BATTERY),
                "{}",
                contract.model()
            );
        }
        for model in REVIEWED {
            assert!(
                Contract::ALL
                    .iter()
                    .any(|contract| contract.model() == model)
            );
        }
    }

    #[test]
    fn a_competing_or_unreadable_controller_refuses_unsent() {
        for reads in [
            vec![Ok(vec!["Razer Synapse".to_owned()])],
            vec![Err(SourceError::IO)],
        ] {
            let mut channel = Channel::replying(|_| panic!("nothing is sent"));
            let read = read(
                contract("RZ09-0528"),
                &mut channel,
                &Competitors::script(reads),
            );
            assert_eq!(read, Err(failed("IOException")));
            assert!(channel.sent.is_empty());
            assert_eq!(channel.refused.get(), 0);
        }
    }

    #[test]
    fn a_competitor_appearing_before_submission_refuses_unsent() {
        let mut channel = Channel::replying(|_| panic!("nothing is sent"));
        let read = read(
            contract("RZ09-0510"),
            &mut channel,
            &Competitors::script(vec![Ok(Vec::new()), Ok(vec!["RzSdkService".to_owned()])]),
        );
        assert_eq!(read, Err(failed("NativeDeviceReadException")));
        assert!(channel.sent.is_empty());
        assert_eq!(channel.refused.get(), 1);
    }

    #[test]
    fn rejections_and_invalid_replies_are_unresolved() {
        let cases: [(Answer, &str); 6] = [
            // FAILED and NOT_SUPPORTED: no unclassified allowance here.
            (
                Box::new(|query| Ok(reply(query, 3, &[0x00, 0x11]))),
                "RazerProtocolException",
            ),
            (
                Box::new(|query| Ok(reply(query, 5, &[0x00, 0x11]))),
                "RazerProtocolException",
            ),
            // Wrong transaction and short payload.
            (
                Box::new(|query| {
                    let mut response = reply(query, 2, &[0x00, 0x11]);
                    response[1] = 2;
                    response[88] = openblade_protocol::calculate_checksum(&response).unwrap();
                    Ok(response)
                }),
                "RazerProtocolException",
            ),
            (
                Box::new(|query| Ok(reply(query, 2, &[0x00]))),
                "RazerProtocolException",
            ),
            (
                Box::new(|query| {
                    let mut response = reply(query, 2, &[0x00, 0x11]);
                    response[88] ^= 1;
                    Ok(response)
                }),
                "RazerProtocolException",
            ),
            (
                Box::new(|_| {
                    Err(ChannelFailure {
                        error: "NativeDeviceReadTimeoutException",
                        detail: None,
                    })
                }),
                "NativeDeviceReadTimeoutException",
            ),
        ];
        for (answer, error) in cases {
            let mut channel = Channel::replying(answer);
            assert_eq!(
                read(contract("RZ09-0330"), &mut channel, &Competitors::none()),
                Err(failed(error))
            );
            assert_eq!(channel.sent.len(), 1);
        }
    }

    #[test]
    fn a_channel_failure_keeps_its_detail() {
        let mut channel = Channel::replying(|_| {
            Err(ChannelFailure {
                error: "NativeDeviceReadException",
                detail: Some("control HID opened as ReadyWithAccessFallback".into()),
            })
        });
        let failure = read(contract("RZ09-0330"), &mut channel, &Competitors::none()).unwrap_err();
        assert_eq!(
            failure.describe(),
            "NativeDeviceReadException: control HID opened as ReadyWithAccessFallback"
        );
        assert_eq!(failed("IOException").describe(), "IOException");
    }

    #[test]
    fn unclassified_levels_read_as_unknown() {
        for payload in [[0x10, 0x11], [0x11, 0x00], [0x14, 0x11]] {
            let mut channel = Channel::replying(move |query| Ok(reply(query, 2, &payload)));
            assert_eq!(
                read(contract("RZ09-0421"), &mut channel, &Competitors::none()),
                Ok(state::UNKNOWN)
            );
        }
    }
}
