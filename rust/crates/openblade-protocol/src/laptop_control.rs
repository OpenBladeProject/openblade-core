//! Exact RZ09-0581 one-shot laptop controls, C# `ProductionBatteryPort`'s
//! `ApplyOneShotLaptopControlAsync` and its three readback getters: the eight
//! `oneShotOnly` setters of the reviewed managed fixture
//! `Rz09_0581_02e0_3_01_BatteryProduction.json` (startup animation 0F/18,
//! function-key primary 02/06, Gaming Mode 00/08, microphone mute indicator
//! 18/04), and the 0F/98, 02/86 and 00/88 queries of
//! `StartupAnimationProtocol`, `FunctionKeyPrimaryProtocol` and
//! `GamingModeProtocol`. The microphone indicator has no getter. This codec
//! grants no I/O authority.
//!
//! The queries are always built. The setters exist only with the
//! `laptop-control-setters` feature, which only the host's
//! `service-one-shot-laptop-controls-v1` composition enables, and in this
//! module's tests, which pin all eight against the fixture. `RazerReport::create`
//! stays a public encoder, so this module cannot stop other code building
//! these commands; the host's guard tests fail when a new setter user or a
//! new report construction appears.
use crate::RazerReport;
pub use openblade_types::ProtocolValidationFailure;

/// Managed `FunctionKeyPrimaryMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FunctionKeyMode {
    FunctionKeys,
    MultimediaKeys,
}

/// One requested or read setting: managed `ApplyOneShotLaptopControl` once
/// `IsWellFormed`, or a getter's decoded value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    StartupAnimation(bool),
    FunctionKeyPrimary(FunctionKeyMode),
    GamingMode(bool),
    MicrophoneMuteIndicator(bool),
}

/// The three controls with a reviewed getter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readable {
    StartupAnimation,
    FunctionKeyPrimary,
    GamingMode,
}

impl Setting {
    /// The getter that reads this control back; `None` for the write-only
    /// microphone indicator.
    pub fn readable(self) -> Option<Readable> {
        match self {
            Self::StartupAnimation(_) => Some(Readable::StartupAnimation),
            Self::FunctionKeyPrimary(_) => Some(Readable::FunctionKeyPrimary),
            Self::GamingMode(_) => Some(Readable::GamingMode),
            Self::MicrophoneMuteIndicator(_) => None,
        }
    }
}

impl Readable {
    /// (class, command, query arguments, reply payload length).
    const fn query(self) -> (u8, u8, &'static [u8], i32) {
        match self {
            Self::StartupAnimation => (0x0F, 0x98, &[0x00], 1),
            Self::FunctionKeyPrimary => (0x02, 0x86, &[0x01, 0x00], 2),
            Self::GamingMode => (0x00, 0x88, &[0x00, 0x00, 0x00, 0x00], 4),
        }
    }

    /// The managed `TryDecodeQuery` of each getter. Any other payload is
    /// refused, never mapped to a value.
    fn decode(self, payload: &[u8]) -> Option<Setting> {
        match (self, payload) {
            (Self::StartupAnimation, [0x00]) => Some(Setting::StartupAnimation(true)),
            (Self::StartupAnimation, [0x01]) => Some(Setting::StartupAnimation(false)),
            (Self::FunctionKeyPrimary, [0x01, 0x00]) => {
                Some(Setting::FunctionKeyPrimary(FunctionKeyMode::FunctionKeys))
            }
            (Self::FunctionKeyPrimary, [0x01, 0x01]) => {
                Some(Setting::FunctionKeyPrimary(FunctionKeyMode::MultimediaKeys))
            }
            (Self::GamingMode, [0x00, 0x00, 0x00, 0x00]) => Some(Setting::GamingMode(false)),
            (Self::GamingMode, [0x01, 0x00, 0x00, 0x00]) => Some(Setting::GamingMode(true)),
            _ => None,
        }
    }
}

/// One getter with its caller-selected transaction ID.
pub struct LaptopControlQuery {
    request: RazerReport,
    readable: Readable,
}

impl LaptopControlQuery {
    pub fn new(transaction: u8, readable: Readable) -> Self {
        let (class, command, arguments, _) = readable.query();
        Self {
            request: RazerReport::create(transaction, class, command, arguments)
                .expect("fixed laptop-control query"),
            readable,
        }
    }

    pub fn request(&self) -> &RazerReport {
        &self.request
    }

    /// Envelope faults keep the shared managed precedence. A correlated
    /// success must carry exactly the getter's payload length and a value
    /// its managed decoder accepts.
    pub fn decode(&self, response: &[u8]) -> Result<Setting, ProtocolValidationFailure> {
        let payload = self
            .request
            .validate_response(response, Some(self.readable.query().3))?;
        self.readable
            .decode(payload.as_slice())
            .ok_or(ProtocolValidationFailure::PayloadValidator)
    }
}

/// The reviewed setter for one setting, with its caller-selected transaction
/// ID, and the fixture's exact `expectedResponsePayload`.
#[cfg(any(test, feature = "laptop-control-setters"))]
pub struct LaptopControlSet {
    request: RazerReport,
    expected: &'static [u8],
}

#[cfg(any(test, feature = "laptop-control-setters"))]
impl LaptopControlSet {
    /// (class, command, payload, expected response payload), as the fixture
    /// names them.
    const fn command(setting: Setting) -> (u8, u8, &'static [u8], &'static [u8]) {
        const GAMING_ACK: &[u8] = &[0x32, 0x0A, 0x00, 0x00];
        match setting {
            Setting::StartupAnimation(true) => (0x0F, 0x18, &[0x00, 0x00], &[0x00, 0x00]),
            Setting::StartupAnimation(false) => (0x0F, 0x18, &[0x00, 0x01], &[0x00, 0x01]),
            Setting::FunctionKeyPrimary(FunctionKeyMode::FunctionKeys) => {
                (0x02, 0x06, &[0x01, 0x00], &[0x01, 0x00])
            }
            Setting::FunctionKeyPrimary(FunctionKeyMode::MultimediaKeys) => {
                (0x02, 0x06, &[0x01, 0x01], &[0x01, 0x01])
            }
            Setting::GamingMode(true) => (0x00, 0x08, &[0x01, 0x00, 0x00, 0x00], GAMING_ACK),
            Setting::GamingMode(false) => (0x00, 0x08, &[0x00, 0x00, 0x00, 0x00], GAMING_ACK),
            Setting::MicrophoneMuteIndicator(true) => {
                (0x18, 0x04, &[0x00, 0x02, 0x01], &[0x00, 0x02, 0x01])
            }
            Setting::MicrophoneMuteIndicator(false) => {
                (0x18, 0x04, &[0x00, 0x02, 0x00], &[0x00, 0x02, 0x00])
            }
        }
    }

    pub fn new(transaction: u8, setting: Setting) -> Self {
        let (class, command, payload, expected) = Self::command(setting);
        Self {
            request: RazerReport::create(transaction, class, command, payload)
                .expect("fixed laptop-control setter"),
            expected,
        }
    }

    pub fn request(&self) -> &RazerReport {
        &self.request
    }

    /// Managed `ExecuteSetterAsync`: a correlated success whose payload is
    /// exactly the fixture's expected response, length included. It is
    /// never a readback.
    pub fn acknowledge(&self, response: &[u8]) -> Result<(), ProtocolValidationFailure> {
        let payload = self
            .request
            .validate_response(response, Some(self.expected.len() as i32))?;
        if payload.as_slice() == self.expected {
            Ok(())
        } else {
            Err(ProtocolValidationFailure::PayloadValidator)
        }
    }
}

#[cfg(test)]
mod tests;
