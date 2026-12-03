//! Managed `FanStopGuardianTransport` (`OpenBlade.Service/FanStopGuardianTransport.cs`):
//! the private frames between the Service and the guardian owner, and the
//! owner's status (`FanStopGuardianSnapshot`, `FanStopGuardianClient.cs`).
//!
//! Each frame is a little-endian `i32` length, then that many bytes of
//! `System.Text.Json` text, at most [`MAXIMUM_FRAME_BYTES`]. The Service
//! sends [`Command`]s; the owner sends [`Snapshot`]s and records its terminal
//! one as `owner-result.json`; the proxy writes one [`OwnerIdentity`] to its
//! standard output. The protocol has no register, duty, profile or
//! executable member and is not a public endpoint.
//!
//! The encoders write managed's exact bytes (no naming policy, members in
//! declaration order, enums as numbers, the default encoder's escaping);
//! `fan-stop-guardian-shell-vectors.json` pins them against managed.

use super::EndReason;
use super::reservation::OperationId;
use serde::Deserialize;
use std::fmt::Write as _;
use std::string::String;
use std::vec::Vec;

/// Managed `FanStopGuardianTransport.MaximumFrameBytes`.
pub const MAXIMUM_FRAME_BYTES: usize = 8192;
/// The owner's bound on a status text, in UTF-16 code units: managed
/// truncates its failures to it and the Service refuses a longer one.
pub const MAXIMUM_TEXT_UNITS: usize = 1024;

/// Managed `FanStopGuardianPhase`, with its wire value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum Phase {
    Idle = 0,
    Starting = 1,
    Stopped = 2,
    ReturningToAutomatic = 3,
    Completed = 4,
    RecoveryRequired = 5,
    Refused = 6,
}

/// Managed `FanStopObservedState`, with its wire value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum ObservedState {
    Unknown = 0,
    Ordinary = 1,
    Stopped = 2,
    Automatic = 3,
}

/// Managed `FanStopGuardianSnapshot`: one owner status. `observed_power` is
/// managed's `PowerSource` wire value (`eligibility::power`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub operation: OperationId,
    pub revision: i64,
    pub phase: Phase,
    pub confirmed_state: ObservedState,
    pub stop_confirmed: bool,
    pub auto_confirmed: bool,
    pub cleanup_confirmed: bool,
    pub journal_complete: bool,
    pub native_released: bool,
    pub owner_exited: bool,
    pub command_pending: bool,
    pub unresolved: bool,
    pub reason: Option<String>,
    pub failure: Option<String>,
    pub observed_power: Option<i32>,
    pub end_reason: EndReason,
    pub known_not_submitted: bool,
}

impl Snapshot {
    /// Managed's constructor defaults for `phase`.
    pub const fn new(operation: OperationId, revision: i64, phase: Phase) -> Self {
        Self {
            operation,
            revision,
            phase,
            confirmed_state: ObservedState::Unknown,
            stop_confirmed: false,
            auto_confirmed: false,
            cleanup_confirmed: false,
            journal_complete: false,
            native_released: false,
            owner_exited: false,
            command_pending: false,
            unresolved: false,
            reason: None,
            failure: None,
            observed_power: None,
            end_reason: EndReason::None,
            known_not_submitted: false,
        }
    }

    /// Whether the phase ends the owner: only these are recorded
    /// (managed `RecordOwnerResult`).
    pub const fn terminal(&self) -> bool {
        matches!(self.phase, Phase::Completed | Phase::Refused)
    }

    /// Managed `Released`: a confirmed Auto handback or a refusal that never
    /// submitted, after the owner's independently observed exit.
    pub fn released(&self) -> bool {
        self.native_released
            && self.owner_exited
            && !self.command_pending
            && !self.unresolved
            && self.failure.is_none()
            && match self.phase {
                Phase::Completed => {
                    self.auto_confirmed
                        && self.cleanup_confirmed
                        && self.journal_complete
                        && self.confirmed_state == ObservedState::Automatic
                }
                Phase::Refused => {
                    self.known_not_submitted
                        && !self.stop_confirmed
                        && self.confirmed_state == ObservedState::Ordinary
                }
                _ => false,
            }
    }

    /// The bytes managed's `JsonSerializer` writes for this status,
    /// computed `Released` included.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = String::new();
        let _ = write!(
            out,
            "{{\"OperationId\":\"{}\",\"Revision\":{},\"Phase\":{},\"ConfirmedState\":{},\
             \"StopConfirmed\":{},\"AutoConfirmed\":{},\"CleanupConfirmed\":{},\
             \"JournalComplete\":{},\"NativeReleased\":{},\"OwnerExited\":{},\
             \"CommandPending\":{},\"Unresolved\":{},\"Reason\":",
            self.operation.hyphenated(),
            self.revision,
            self.phase as i32,
            self.confirmed_state as i32,
            self.stop_confirmed,
            self.auto_confirmed,
            self.cleanup_confirmed,
            self.journal_complete,
            self.native_released,
            self.owner_exited,
            self.command_pending,
            self.unresolved,
        );
        optional_string(&mut out, self.reason.as_deref());
        out.push_str(",\"Failure\":");
        optional_string(&mut out, self.failure.as_deref());
        out.push_str(",\"ObservedPowerSource\":");
        match self.observed_power {
            Some(power) => {
                let _ = write!(out, "{power}");
            }
            None => out.push_str("null"),
        }
        let _ = write!(
            out,
            ",\"EndReason\":{},\"KnownNotSubmitted\":{},\"Released\":{}}}",
            self.end_reason.wire(),
            self.known_not_submitted,
            self.released()
        );
        out.into_bytes()
    }
}

/// The statuses managed `Program.cs` publishes, each with its own
/// expression there (`Status(phase, reason) with { ... }`, 193-194).
pub mod status {
    use super::{EndReason, ObservedState, OperationId, Phase, Snapshot};
    use std::string::String;

    fn base(
        operation: OperationId,
        revision: i64,
        phase: Phase,
        stop_confirmed: bool,
        end_reason: EndReason,
        reason: Option<String>,
    ) -> Snapshot {
        Snapshot {
            stop_confirmed,
            end_reason,
            reason,
            ..Snapshot::new(operation, revision, phase)
        }
    }

    /// 205: before acquisition, with a command pending.
    pub fn starting(operation: OperationId, revision: i64) -> Snapshot {
        Snapshot {
            command_pending: true,
            ..base(
                operation,
                revision,
                Phase::Starting,
                false,
                EndReason::None,
                None,
            )
        }
    }

    /// 265-269 and 284-288: Stop held with stopped fans confirmed, which a
    /// held owner always has, and no end reason, which it never has yet.
    pub fn stopped(operation: OperationId, revision: i64, power: i32) -> Snapshot {
        Snapshot {
            confirmed_state: ObservedState::Stopped,
            observed_power: Some(power),
            ..base(
                operation,
                revision,
                Phase::Stopped,
                true,
                EndReason::None,
                None,
            )
        }
    }

    /// 299-301: before the Auto handback sends anything.
    pub fn returning(
        operation: OperationId,
        revision: i64,
        stop_confirmed: bool,
        stopped_observed: bool,
        end_reason: EndReason,
        reason: String,
    ) -> Snapshot {
        Snapshot {
            command_pending: true,
            confirmed_state: if stopped_observed {
                ObservedState::Stopped
            } else {
                ObservedState::Unknown
            },
            ..base(
                operation,
                revision,
                Phase::ReturningToAutomatic,
                stop_confirmed,
                end_reason,
                Some(reason),
            )
        }
    }

    /// 314-321: Auto confirmed, released and journaled complete.
    pub fn completed(
        operation: OperationId,
        revision: i64,
        stop_confirmed: bool,
        end_reason: EndReason,
        reason: Option<String>,
    ) -> Snapshot {
        Snapshot {
            confirmed_state: ObservedState::Automatic,
            auto_confirmed: true,
            cleanup_confirmed: true,
            journal_complete: true,
            native_released: true,
            ..base(
                operation,
                revision,
                Phase::Completed,
                stop_confirmed,
                end_reason,
                reason,
            )
        }
    }

    /// 340-345: nothing mutated, nothing pending, released. A refusal never
    /// follows a confirmed Stop, so its progress has none.
    pub fn refused(
        operation: OperationId,
        revision: i64,
        end_reason: EndReason,
        detail: String,
    ) -> Snapshot {
        Snapshot {
            known_not_submitted: true,
            confirmed_state: ObservedState::Ordinary,
            native_released: true,
            ..base(
                operation,
                revision,
                Phase::Refused,
                false,
                end_reason,
                Some(detail),
            )
        }
    }

    /// 352-356: read-only reconciliation is required.
    pub fn recovery(
        operation: OperationId,
        revision: i64,
        stop_confirmed: bool,
        end_reason: EndReason,
        reason: Option<String>,
        failure: String,
    ) -> Snapshot {
        Snapshot {
            unresolved: true,
            failure: Some(failure),
            ..base(
                operation,
                revision,
                Phase::RecoveryRequired,
                stop_confirmed,
                end_reason,
                reason,
            )
        }
    }

    /// 111-114: `RunOwnerAsync`'s refusal when the Service channel did not
    /// start, named by the failure's type.
    pub fn startup_refused(operation: OperationId, error: &str) -> Snapshot {
        Snapshot {
            known_not_submitted: true,
            confirmed_state: ObservedState::Ordinary,
            native_released: true,
            reason: Some(std::format!(
                "Guardian startup refused before acquisition ({error})."
            )),
            ..Snapshot::new(operation, 1, Phase::Refused)
        }
    }
}

/// Managed `FanStopGuardianCommandKind`.
pub mod command_kind {
    pub const HEARTBEAT: i32 = 1;
    pub const AUTOMATIC: i32 = 2;
}

/// Managed `FanStopGuardianCommand`, as the strict codec reads it. `kind`
/// keeps its wire value: an undefined one decodes and is refused after.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Command {
    pub operation: OperationId,
    pub kind: i32,
    pub observed_power: Option<i32>,
    pub continue_stop: bool,
}

/// A frame payload the strict codec refuses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Malformed;

impl Command {
    /// The codec's strict read: exact member names, no unknown or repeated
    /// member, `OperationId` and `Kind` required, integers only.
    pub fn decode(bytes: &[u8]) -> Result<Self, Malformed> {
        let wire: CommandWire = serde_json::from_slice(bytes).map_err(|_| Malformed)?;
        Ok(Self {
            operation: OperationId::parse(&wire.operation_id).ok_or(Malformed)?,
            kind: wire.kind,
            observed_power: wire.observed_power,
            continue_stop: wire.continue_stop,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandWire {
    #[serde(rename = "OperationId")]
    operation_id: String,
    #[serde(rename = "Kind")]
    kind: i32,
    #[serde(rename = "ObservedPowerSource", default)]
    observed_power: Option<i32>,
    #[serde(rename = "ContinueStop", default = "continue_by_default")]
    continue_stop: bool,
}

const fn continue_by_default() -> bool {
    true
}

/// Managed `RunOwnerAsync`'s Service reader (`Program.cs` 141-144) for one
/// frame of `operation`: the byte it feeds the Service signals (1 to renew
/// the lease, 2 for Auto), or `None` where the reader disconnects.
pub fn service_signal(payload: &[u8], operation: OperationId) -> Option<u8> {
    let command = Command::decode(payload).ok()?;
    if command.operation != operation {
        return None;
    }
    match command.kind {
        command_kind::HEARTBEAT if command.continue_stop => Some(1),
        command_kind::HEARTBEAT | command_kind::AUTOMATIC => Some(2),
        _ => None,
    }
}

/// Managed `FanStopGuardianOwnerIdentity`: the owner the proxy launched,
/// its PID and start time in UTC .NET ticks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OwnerIdentity {
    pub pid: i32,
    pub start_utc_ticks: i64,
}

impl OwnerIdentity {
    pub fn encode(&self) -> Vec<u8> {
        std::format!(
            "{{\"Pid\":{},\"StartUtcTicks\":{}}}",
            self.pid,
            self.start_utc_ticks
        )
        .into_bytes()
    }
}

/// Managed `WriteAsync`'s frame: the length, then `payload`. `None` for an
/// empty or oversized payload, which managed refuses to send.
pub fn frame(payload: &[u8]) -> Option<Vec<u8>> {
    if payload.is_empty() || payload.len() > MAXIMUM_FRAME_BYTES {
        return None;
    }
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend((payload.len() as i32).to_le_bytes());
    out.extend_from_slice(payload);
    Some(out)
}

/// Managed `ReadAsync`'s length check: the payload length a frame header
/// announces, or `None` when it is not positive or exceeds the bound.
pub fn frame_length(header: [u8; 4]) -> Option<usize> {
    usize::try_from(i32::from_le_bytes(header))
        .ok()
        .filter(|&length| (1..=MAXIMUM_FRAME_BYTES).contains(&length))
}

/// `text` cut to `MAXIMUM_TEXT_UNITS` UTF-16 code units, as managed's
/// `text[..Math.Min(text.Length, 1024)]` cuts it. A surrogate pair the cut
/// would split is dropped whole, where managed keeps its lone high half.
pub fn truncated(text: &str) -> String {
    let mut units = 0;
    let mut end = 0;
    for (index, character) in text.char_indices() {
        units += character.len_utf16();
        if units > MAXIMUM_TEXT_UNITS {
            break;
        }
        end = index + character.len_utf8();
    }
    text[..end].into()
}

fn optional_string(out: &mut String, text: Option<&str>) {
    match text {
        Some(text) => string(out, text),
        None => out.push_str("null"),
    }
}

/// `JavaScriptEncoder.Default`, as the journal writes it.
fn string(out: &mut String, text: &str) {
    out.push('"');
    for unit in text.encode_utf16() {
        match unit {
            0x08 => out.push_str("\\b"),
            0x09 => out.push_str("\\t"),
            0x0A => out.push_str("\\n"),
            0x0C => out.push_str("\\f"),
            0x0D => out.push_str("\\r"),
            0x5C => out.push_str("\\\\"),
            0x20..=0x7E if !matches!(unit, 0x22 | 0x26 | 0x27 | 0x2B | 0x3C | 0x3E | 0x60) => {
                out.push(char::from(unit as u8));
            }
            _ => {
                let _ = write!(out, "\\u{unit:04X}");
            }
        }
    }
    out.push('"');
}
