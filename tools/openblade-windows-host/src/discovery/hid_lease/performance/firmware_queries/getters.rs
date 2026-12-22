//! The closed catalog of recorded getters: those this Service sends that
//! managed `FirmwareQueryDiagnostics.CanRecord` accepts, each with the typed
//! decoder that stands for managed's payload validator. Setters, the 00/86
//! layout query and any getter added later are absent until reviewed here.
//!
//! The requests, decoders and rejections are those of RZ09-0581, the only
//! model the Reader admits. Another model needs its own catalog and its own
//! rules, such as which Custom levels (`exchange`) and adapter powers it admits.

use openblade_protocol::{
    ProtocolValidationFailure, RazerReport,
    adapter_power::{AdapterPowerQuery, state},
    battery,
    custom_performance::{CustomPerformanceComponent, CustomPerformanceQuery},
    device_mode::DeviceModeQuery,
    fan_rpm::{FanRpmQuery, FanRpmSelector},
    laptop_control::{LaptopControlQuery, Readable},
    lighting::{BrightnessQuery, LogoEffectQuery, LogoStateQuery},
    mcu_version::McuVersionQuery,
};

use super::super::{Frame, thermal_state, transactions::sent_request};
use super::{Ended, FailureKind, Fault, Outcome, Payload, Phase};

/// Validates a reply report as managed's command specification does: whether
/// its value is recognized, or the fault managed reports.
type Decode = fn(&RazerReport, u8, &[u8]) -> Result<bool, ProtocolValidationFailure>;

pub(super) struct Getter {
    pub(super) class: u8,
    pub(super) command: u8,
    pub(super) request: &'static [u8],
    decode: Decode,
}

const fn getter(class: u8, command: u8, request: &'static [u8], decode: Decode) -> Getter {
    Getter {
        class,
        command,
        request,
        decode,
    }
}

/// In managed's export order: command, then request.
pub(super) static GETTERS: [Getter; 17] = [
    getter(0x00, 0x84, &[0, 0], |_, id, reply| {
        DeviceModeQuery::new(id).decode(reply).map(|_| true)
    }),
    getter(0x00, 0x87, &[0; 4], |_, id, reply| {
        McuVersionQuery::new(id).decode(reply).map(|_| true)
    }),
    getter(0x00, 0x88, &[0; 4], |_, id, reply| {
        laptop_control(id, Readable::GamingMode, reply)
    }),
    getter(0x02, 0x86, &[1, 0], |_, id, reply| {
        laptop_control(id, Readable::FunctionKeyPrimary, reply)
    }),
    getter(0x03, 0x80, &[1, 4, 0], |_, id, reply| {
        LogoStateQuery::new(id).decode(reply).map(|_| true)
    }),
    getter(0x03, 0x82, &[1, 4, 0], |_, id, reply| {
        LogoEffectQuery::new(id).decode(reply).map(|_| true)
    }),
    getter(0x03, 0x83, &[1, 5, 0], |_, id, reply| {
        BrightnessQuery::new(id).decode(reply).map(|_| true)
    }),
    // RZ09-0581 admits every adapter state this classifies, so managed's
    // model rejection of a classified one has no case.
    getter(0x07, 0x8C, &[0, 0], |_, id, reply| {
        AdapterPowerQuery::new(id)
            .decode(reply)
            .map(|power| power != state::UNKNOWN)
    }),
    getter(0x07, 0x8F, &[0], |request, _, reply| {
        battery::power_flags(request, reply).map(|_| true)
    }),
    getter(0x07, 0x92, &[0], |request, _, reply| {
        battery::policy(request, reply).map(|_| true)
    }),
    getter(0x0D, 0x82, &[1, 1, 0, 0], thermal::<1>),
    getter(0x0D, 0x82, &[1, 2, 0, 0], thermal::<2>),
    getter(0x0D, 0x87, &[1, 1, 0], |_, id, reply| {
        custom_level(id, CustomPerformanceComponent::Cpu, reply)
    }),
    getter(0x0D, 0x87, &[1, 2, 0], |_, id, reply| {
        custom_level(id, CustomPerformanceComponent::Gpu, reply)
    }),
    getter(0x0D, 0x88, &[1, 1, 0], |_, id, reply| {
        fan_rpm(id, FanRpmSelector::First, reply)
    }),
    getter(0x0D, 0x88, &[1, 2, 0], |_, id, reply| {
        fan_rpm(id, FanRpmSelector::Second, reply)
    }),
    getter(0x0F, 0x98, &[0], |_, id, reply| {
        laptop_control(id, Readable::StartupAnimation, reply)
    }),
];

fn laptop_control(
    id: u8,
    readable: Readable,
    reply: &[u8],
) -> Result<bool, ProtocolValidationFailure> {
    LaptopControlQuery::new(id, readable)
        .decode(reply)
        .map(|_| true)
}

fn custom_level(
    id: u8,
    component: CustomPerformanceComponent,
    reply: &[u8],
) -> Result<bool, ProtocolValidationFailure> {
    CustomPerformanceQuery::new(id, component)
        .decode(reply)
        .map(|_| true)
}

fn fan_rpm(
    id: u8,
    selector: FanRpmSelector,
    reply: &[u8],
) -> Result<bool, ProtocolValidationFailure> {
    FanRpmQuery::new(id, selector).decode(reply).map(|_| true)
}

/// The Reader checks `thermal_state` only once both channels are read and
/// agree, so the record checks it on each channel's own reply, as managed does.
fn thermal<const CHANNEL: u8>(
    request: &RazerReport,
    _: u8,
    reply: &[u8],
) -> Result<bool, ProtocolValidationFailure> {
    match request.validate_response(reply, Some(4))?.as_slice() {
        [1, channel, mode, fan] if *channel == CHANNEL && thermal_state(*mode, *fan).is_some() => {
            Ok(true)
        }
        _ => Err(ProtocolValidationFailure::PayloadValidator),
    }
}

/// The cataloged getter `frame` sends, if it is one.
pub(super) fn find(frame: &Frame) -> Option<usize> {
    let (length, class, command) = (usize::from(frame[6]), frame[7], frame[8]);
    let request = frame.get(9..9 + length)?;
    GETTERS.iter().position(|getter| {
        getter.class == class && getter.command == command && getter.request == request
    })
}

impl Getter {
    /// Managed's result of the complete `reply` to `sent`, which transferred
    /// `transferred` bytes.
    pub(super) fn judge(&self, sent: &Frame, transferred: usize, reply: &Frame) -> Ended {
        let report = &reply[1..];
        let judged = if reply[0] != 0 {
            Err(ProtocolValidationFailure::ReportId)
        } else {
            sent_request(sent)
                .ok_or(ProtocolValidationFailure::PayloadLength)
                .and_then(|request| (self.decode)(&request, sent[2], report))
        };
        // Every reply is exactly as long as its request (`CanRecord`).
        let payload = || Payload::new(&report[8..8 + self.request.len()]);
        match judged {
            Ok(recognized) => Ended {
                outcome: if recognized {
                    Outcome::Succeeded
                } else {
                    Outcome::UnrecognizedValue
                },
                fault: None,
                payload: payload(),
            },
            Err(validation) => Ended {
                outcome: Outcome::ExchangeFailed,
                fault: Some(Fault {
                    kind: FailureKind::ProtocolFailure,
                    phase: Some(Phase::ProtocolValidation),
                    validation: Some(validation),
                    win32_error: Some(0),
                    transferred: Some(transferred),
                    // Only a correlated reply reaches the status check, so an
                    // earlier fault identifies no reply to quote.
                    status: (validation == ProtocolValidationFailure::Status).then(|| report[0]),
                }),
                payload: (validation == ProtocolValidationFailure::PayloadValidator)
                    .then(payload)
                    .flatten(),
            },
        }
    }
}
