//! The read-only 0D/82 thermal selector getter of the source-reviewed models,
//! C# `ExperimentalBladePort.ReadPerformanceSelectorsAsync`. Its profile byte
//! and echo rule come from the exact model's contract row. This codec grants no
//! I/O authority and builds no setter.
use crate::RazerReport;
use openblade_types::ProtocolValidationFailure;

const CLASS: u8 = 0x0d;
const QUERY: u8 = 0x82;
/// The request and its reply both carry exactly four payload bytes.
const PAYLOAD_LENGTH: i32 = 4;

/// The two thermal channels, in the order managed asks them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThermalChannel {
    First = 0x01,
    Second = 0x02,
}

/// The `[profile, channel, mode, fan]` payload of one valid reply. A valid
/// envelope alone does not make it an answer: see
/// [`ThermalSelectorQuery::accepts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThermalSelectorReply([u8; 4]);

/// One 0D/82 getter with its caller-selected transaction ID.
pub struct ThermalSelectorQuery {
    request: RazerReport,
    profile: u8,
    channel: ThermalChannel,
    profile_echo: bool,
}

impl ThermalSelectorQuery {
    /// `profile_echo`: the model's reply must repeat `profile`.
    pub fn new(transaction: u8, profile: u8, profile_echo: bool, channel: ThermalChannel) -> Self {
        Self {
            request: RazerReport::create(
                transaction,
                CLASS,
                QUERY,
                &[profile, channel as u8, 0, 0],
            )
            .expect("fixed four-byte thermal selector query"),
            profile,
            channel,
            profile_echo,
        }
    }

    pub fn request(&self) -> &RazerReport {
        &self.request
    }

    /// Envelope faults keep the shared managed precedence. The payload is not
    /// judged, because managed sends both channel getters before it is.
    pub fn decode(
        &self,
        response: &[u8],
    ) -> Result<ThermalSelectorReply, ProtocolValidationFailure> {
        let payload = self
            .request
            .validate_response(response, Some(PAYLOAD_LENGTH))?;
        payload
            .as_slice()
            .try_into()
            .map(ThermalSelectorReply)
            .map_err(|_| ProtocolValidationFailure::PayloadLength)
    }

    /// Whether `reply` answers this getter: its own channel and, where the
    /// model requires it, its own profile. The mode and fan bytes are not
    /// judged. The laptop may run a mode this release does not know.
    pub fn accepts(&self, reply: ThermalSelectorReply) -> bool {
        let [profile, channel, _, _] = reply.0;
        channel == self.channel as u8 && (!self.profile_echo || profile == self.profile)
    }
}

#[cfg(test)]
mod tests;
