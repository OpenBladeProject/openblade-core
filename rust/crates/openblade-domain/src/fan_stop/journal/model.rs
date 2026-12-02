//! The managed journal's payload types (`So6120DirectDutyCoordinator.cs`,
//! `So6120HostMailboxTransaction.cs`, `So6120SilentTrial.cs`) with their
//! derived rules. Enumerations keep their wire integers: managed decodes any
//! integer into an enum and checks definition only where it needs to.

use super::super::reservation::OperationId as Guid;
use sha2::{Digest, Sha256};
use std::string::String;
use std::vec::Vec;

/// Managed `PerformancePreset` wire values the journal names.
pub mod profile {
    pub const SILENT: i32 = 0;
    pub const BALANCED: i32 = 1;
    pub const PERFORMANCE: i32 = 2;
    pub const BATTERY_SAVER: i32 = 3;
    pub const BATTERY_BALANCED: i32 = 4;

    /// Managed `So6120DutyWorkflow.TrySelector`: the normal selector byte of
    /// each admitted profile.
    pub const fn selector(profile: i32) -> Option<u8> {
        match profile {
            BALANCED => Some(0),
            PERFORMANCE => Some(2),
            BATTERY_SAVER => Some(3),
            SILENT => Some(5),
            BATTERY_BALANCED => Some(6),
            _ => None,
        }
    }

    /// Managed `So6120SilentTrialPlan.SupportsProfile`.
    pub const fn supports_plan(profile: i32) -> bool {
        matches!(profile, SILENT | BALANCED)
    }
}

/// Managed `So6120MailboxRegister`: a typed bank-zero field, not an address
/// API. Any byte decodes; `is_defined` is managed's `Enum.IsDefined`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Register(pub u8);

impl Register {
    pub const ACTIVE_STATE: Self = Self(0x06);
    pub const TACHOMETER1: Self = Self(0x08);
    pub const TACHOMETER2: Self = Self(0x09);
    pub const POLICY_COMMAND: Self = Self(0x0A);
    pub const POLICY_STATUS: Self = Self(0x0B);
    pub const SELECTOR: Self = Self(0x1A);
    pub const MANUAL: Self = Self(0x36);
    pub const ACTUAL_DUTY1: Self = Self(0xB0);
    pub const ACTUAL_DUTY2: Self = Self(0xB1);
    pub const CYCLE: Self = Self(0xB2);
    pub const STAGED_DUTY1: Self = Self(0xB8);
    pub const STAGED_DUTY2: Self = Self(0xB9);
    pub const BOARD_SSID_LOW: Self = Self(0xE3);
    pub const BOARD_SSID_HIGH: Self = Self(0xE4);
    pub const OVERRIDE: Self = Self(0xF0);
    pub const STAGED_DUTY3: Self = Self(0x9C);

    pub const fn is_defined(self) -> bool {
        matches!(
            self.0,
            0x06 | 0x08
                | 0x09
                | 0x0A
                | 0x0B
                | 0x1A
                | 0x36
                | 0xB0
                | 0xB1
                | 0xB2
                | 0xB8
                | 0xB9
                | 0xE3
                | 0xE4
                | 0xF0
                | 0x9C
        )
    }
}

/// Managed `So6120DutyOwnedFields` flags.
pub mod owned {
    pub const NONE: i32 = 0;
    pub const STAGED1: i32 = 1;
    pub const STAGED2: i32 = 2;
    pub const OVERRIDE: i32 = 4;
    pub const SELECTOR: i32 = 8;
    pub const STAGED3: i32 = 16;
}

/// Managed `So6120DutyFailure`, with its wire value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum DutyFailure {
    None = 0,
    AlreadyUsed = 1,
    InvalidRequest = 2,
    AdmissionRefused = 3,
    BaselineRejected = 4,
    StateChanged = 5,
    ObservationRejected = 6,
    NotSubmitted = 7,
    CommandUnresolved = 8,
    JournalUnresolved = 9,
    Cancelled = 10,
    PwmNotObserved = 11,
    BoundaryUnresolved = 12,
}

impl DutyFailure {
    pub const fn wire(self) -> i32 {
        self as i32
    }

    pub const fn from_wire(value: i32) -> Option<Self> {
        Some(match value {
            0 => Self::None,
            1 => Self::AlreadyUsed,
            2 => Self::InvalidRequest,
            3 => Self::AdmissionRefused,
            4 => Self::BaselineRejected,
            5 => Self::StateChanged,
            6 => Self::ObservationRejected,
            7 => Self::NotSubmitted,
            8 => Self::CommandUnresolved,
            9 => Self::JournalUnresolved,
            10 => Self::Cancelled,
            11 => Self::PwmNotObserved,
            12 => Self::BoundaryUnresolved,
            _ => return None,
        })
    }
}

/// Managed `So6120MailboxFailure` wire values.
pub mod mailbox_failure {
    pub const NONE: i32 = 0;
    pub const ALREADY_USED: i32 = 1;
    pub const INVALID_REQUEST: i32 = 2;
    pub const ADMISSION_REFUSED: i32 = 3;
    pub const BOUNDARY_FAILURE: i32 = 4;
    pub const PORT_FAILURE: i32 = 5;
    pub const BUSY: i32 = 6;
    pub const DESCRIPTOR_CHANGED: i32 = 7;
    pub const STATUS_REJECTED: i32 = 8;
    pub const COMMAND_CHANGED: i32 = 9;
    pub const POLL_LIMIT: i32 = 10;
    pub const DEADLINE: i32 = 11;
    pub const CANCELLED: i32 = 12;
    pub const CONFIRMATION_MISMATCH: i32 = 13;
    /// The last defined value.
    pub const LAST: i32 = CONFIRMATION_MISMATCH;
}

/// Managed `So6120PortOperation` wire values.
pub mod port_operation {
    pub const SELECT_INDEX: i32 = 0;
    pub const READ_DATA: i32 = 1;
    pub const WRITE_DATA: i32 = 2;
}

/// Managed `So6120PortEffect` wire values.
pub mod port_effect {
    pub const NOT_PERFORMED: i32 = 0;
    pub const MAY_HAVE_PERFORMED: i32 = 1;
    pub const PERFORMED: i32 = 2;
}

/// Managed `So6120TrialTargetPolicy` wire values.
pub mod target_policy {
    pub const PLUS_FOUR: i32 = 0;
    pub const HALF_CYCLE: i32 = 1;
    pub const HALF_CYCLE_THEN_STOP: i32 = 2;
}

/// Managed `DirectDutyOwner`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Owner {
    pub operation_id: Guid,
    pub device_identity: String,
    pub firmware_evidence: String,
    pub controller_session: Guid,
}

/// .NET `string.IsNullOrWhiteSpace` over a non-null string: Rust's
/// `char::is_whitespace` is the same Unicode `White_Space` set.
pub(crate) fn blank(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

/// A .NET string length: UTF-16 code units.
pub(crate) fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

impl Owner {
    /// Managed `So6120DutyWorkflow.ValidOwner`.
    pub fn is_valid(&self) -> bool {
        self.operation_id != Guid::EMPTY
            && self.controller_session != Guid::EMPTY
            && !blank(&self.device_identity)
            && !blank(&self.firmware_evidence)
    }
}

/// Managed `So6120JournalIdentity`: what one journal is bound to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Identity {
    pub owner: Owner,
    pub captured_profile: i32,
    pub requested_duty1: Option<u8>,
    pub requested_duty2: Option<u8>,
    pub device_evidence_sha256: String,
    pub firmware_evidence_sha256: String,
    pub consent_id: Guid,
    pub consent_sha256: String,
    pub boot_identity: String,
    pub requested_duty3: Option<u8>,
}

fn is_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl Identity {
    /// Managed `ValidateIdentity`.
    pub fn is_valid(&self) -> bool {
        self.owner.is_valid()
            && utf16_len(&self.owner.device_identity) <= 256
            && utf16_len(&self.owner.firmware_evidence) <= 256
            && profile::selector(self.captured_profile).is_some()
            && self.consent_id != Guid::EMPTY
            && self.requested_duty1.is_some() == self.requested_duty2.is_some()
            && (self.requested_duty3.is_none() || self.requested_duty1.is_some())
            && (self.requested_duty1.is_some() || profile::supports_plan(self.captured_profile))
            && !blank(&self.boot_identity)
            && utf16_len(&self.boot_identity) <= 256
            && is_digest(&self.device_evidence_sha256)
            && is_digest(&self.firmware_evidence_sha256)
            && is_digest(&self.consent_sha256)
    }

    /// Managed `FormatForIdentity`: 2 for a planned trial, 3 for three fans,
    /// otherwise 1.
    pub fn format(&self) -> i32 {
        if self.requested_duty1.is_none() {
            2
        } else if self.requested_duty3.is_some() {
            3
        } else {
            1
        }
    }
}

/// Managed `So6120DutyControls`: the owned direct-duty fields and the
/// mapped fields entry checks.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Controls {
    pub selector: u8,
    pub manual: u8,
    pub override_flags: u8,
    pub staged1: u8,
    pub staged2: u8,
    pub cycle: u8,
    pub policy_command: u8,
    pub staged3: Option<u8>,
}

/// Raised where managed throws `InvalidDataException("Not a direct-duty
/// control field.")`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NotControl;

const ENTRY_TWO: [Register; 4] = [
    Register::STAGED_DUTY1,
    Register::STAGED_DUTY2,
    Register::OVERRIDE,
    Register::SELECTOR,
];
const ENTRY_THREE: [Register; 5] = [
    Register::STAGED_DUTY1,
    Register::STAGED_DUTY2,
    Register::STAGED_DUTY3,
    Register::OVERRIDE,
    Register::SELECTOR,
];
const HANDBACK_TWO: [Register; 4] = [
    Register::SELECTOR,
    Register::OVERRIDE,
    Register::STAGED_DUTY1,
    Register::STAGED_DUTY2,
];
const HANDBACK_THREE: [Register; 5] = [
    Register::SELECTOR,
    Register::OVERRIDE,
    Register::STAGED_DUTY1,
    Register::STAGED_DUTY2,
    Register::STAGED_DUTY3,
];

impl Controls {
    /// Entry stages every owned duty before FE can apply it.
    pub fn entry_order(three_channels: bool) -> &'static [Register] {
        if three_channels {
            &ENTRY_THREE
        } else {
            &ENTRY_TWO
        }
    }

    /// Handback restores the normal selector before the inactive staging.
    pub fn handback_order(three_channels: bool) -> &'static [Register] {
        if three_channels {
            &HANDBACK_THREE
        } else {
            &HANDBACK_TWO
        }
    }

    /// Managed `DirectTarget`: the staged duties, permission bit 6 and FE.
    pub fn direct_target(&self, duty1: u8, duty2: u8, duty3: Option<u8>) -> Self {
        Self {
            staged1: duty1,
            staged2: duty2,
            staged3: duty3,
            override_flags: self.override_flags | 0x40,
            selector: 0xFE,
            ..*self
        }
    }

    /// Managed `OwnedField`.
    pub fn owned_field(register: Register) -> Result<i32, NotControl> {
        Ok(match register {
            Register::STAGED_DUTY1 => owned::STAGED1,
            Register::STAGED_DUTY2 => owned::STAGED2,
            Register::STAGED_DUTY3 => owned::STAGED3,
            Register::OVERRIDE => owned::OVERRIDE,
            Register::SELECTOR => owned::SELECTOR,
            _ => return Err(NotControl),
        })
    }

    /// Managed `Read`.
    pub fn read(&self, register: Register) -> Result<u8, NotControl> {
        match register {
            Register::STAGED_DUTY1 => Ok(self.staged1),
            Register::STAGED_DUTY2 => Ok(self.staged2),
            Register::STAGED_DUTY3 => self.staged3.ok_or(NotControl),
            Register::OVERRIDE => Ok(self.override_flags),
            Register::SELECTOR => Ok(self.selector),
            _ => Err(NotControl),
        }
    }

    /// Managed `With`.
    pub fn with(&self, register: Register, value: u8) -> Result<Self, NotControl> {
        let mut next = *self;
        match register {
            Register::STAGED_DUTY1 => next.staged1 = value,
            Register::STAGED_DUTY2 => next.staged2 = value,
            Register::STAGED_DUTY3 if self.staged3.is_some() => next.staged3 = Some(value),
            Register::OVERRIDE => next.override_flags = value,
            Register::SELECTOR => next.selector = value,
            _ => return Err(NotControl),
        }
        Ok(next)
    }
}

/// Managed `So6120DutySnapshot`: one ordered set of fresh reads, never an
/// atomic snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Snapshot {
    pub controls: Controls,
    pub actual1: u8,
    pub actual2: u8,
    pub tach1: u8,
    pub tach2: u8,
    pub policy_status: u8,
    pub active_state: u8,
    pub actual3: Option<u8>,
    pub tach3: Option<u8>,
}

impl Snapshot {
    /// Managed `HasValidReadback`.
    pub fn has_valid_readback(&self, three_channels: bool) -> bool {
        if !three_channels {
            return self.controls.staged3.is_none()
                && self.actual3.is_none()
                && self.tach3.is_none();
        }
        let cycle = self.controls.cycle;
        self.controls.staged3.is_some()
            && self.tach3.is_some()
            && self.actual3.is_some_and(|duty3| {
                cycle > 0
                    && cycle < 0xFF
                    && self.actual1 <= cycle
                    && self.actual2 <= cycle
                    && duty3 <= cycle
            })
    }

    /// Managed `MatchesActualDuty`.
    pub fn matches_actual_duty(&self, first: u8, second: u8, third: Option<u8>) -> bool {
        self.actual1 == first && self.actual2 == second && self.actual3 == third
    }

    /// Managed `AllTachStopped`.
    pub fn all_tach_stopped(&self, three_channels: bool) -> bool {
        self.tach1 == 0
            && self.tach2 == 0
            && if three_channels {
                self.tach3 == Some(0)
            } else {
                self.tach3.is_none()
            }
    }

    /// Bit 0 of the active-state byte gates FE.
    pub fn active(&self) -> bool {
        self.active_state & 1 != 0
    }
}

/// Managed `So6120DutyObservation`: its sequence and timestamps are
/// provenance on one monotonic clock.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Observation {
    pub owner: Owner,
    pub sequence: i64,
    pub started_timestamp: i64,
    pub completed_timestamp: i64,
    pub snapshot: Snapshot,
}

/// Managed `So6120DutyMutation`: one owned field's change from `expected`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Mutation {
    pub register: Register,
    pub value: u8,
    pub expected: Controls,
}

/// Managed `So6120DutyCheckpoint`: confirmed controls, their saved baseline
/// and the fields this owner changed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Checkpoint {
    pub owner: Owner,
    pub generation: i64,
    pub profile: i32,
    pub baseline: Controls,
    pub expected: Controls,
    pub owned: i32,
    pub observation: Observation,
}

/// Managed `So6120JournalTransfer`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Transfer {
    pub id: Guid,
    pub register: Register,
    pub write_value: Option<u8>,
}

/// Managed `So6120MailboxRequest`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MailboxRequest {
    pub id: Guid,
    pub register: Register,
    pub write_value: Option<u8>,
}

impl MailboxRequest {
    /// Managed `Command`: A1 for a write, A0 for a read.
    pub const fn command(&self) -> u8 {
        if self.write_value.is_some() {
            0xA1
        } else {
            0xA0
        }
    }
}

/// Managed `So6120PortResult`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PortResult {
    pub succeeded: bool,
    pub bytes_returned: u32,
    pub value: u8,
    pub native_error: i32,
    pub effect: i32,
}

/// Managed `So6120MailboxPortObservation`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PortObservation {
    pub request_id: Guid,
    pub phase: String,
    pub operation: i32,
    pub argument: Option<u8>,
    pub result: Option<PortResult>,
    pub exception_type: Option<String>,
}

/// Managed `So6120MailboxResult`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MailboxResult {
    pub failure: i32,
    pub value: Option<u8>,
    pub commands_possibly_submitted: i32,
    pub commands_completed: i32,
    pub write_handler_completed: bool,
    pub operations: Vec<PortObservation>,
}

impl MailboxResult {
    pub const fn success(&self) -> bool {
        self.failure == mailbox_failure::NONE
    }

    /// Managed `WriteConfirmed`: handler return plus a byte match only.
    pub const fn write_confirmed(&self) -> bool {
        self.success() && self.write_handler_completed
    }

    /// A transaction known to have sent nothing.
    pub fn unsubmitted(failure: i32) -> Self {
        Self {
            failure,
            value: None,
            commands_possibly_submitted: 0,
            commands_completed: 0,
            write_handler_completed: false,
            operations: Vec::new(),
        }
    }
}

/// Managed `So6120SilentTrialPlan`: a format-2 attended trial's approved
/// targets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Plan {
    pub plan_id: Guid,
    pub baseline: Observation,
    pub requested_duty1: u8,
    pub requested_duty2: u8,
    pub prepared_timestamp: i64,
    pub allow_bounded_pwm_drift: bool,
    pub target_policy: i32,
}

impl Plan {
    /// Managed `PlanSha256`: uppercase hex SHA-256 of the plan's JSON.
    pub fn sha256(&self) -> String {
        let digest = Sha256::digest(super::json::plan(self).as_bytes());
        digest
            .iter()
            .map(|byte| std::format!("{byte:02X}"))
            .collect()
    }

    pub const fn includes_stop(&self) -> bool {
        self.target_policy == target_policy::HALF_CYCLE_THEN_STOP
    }

    pub const fn requires_post_intent_observation(&self) -> bool {
        self.allow_bounded_pwm_drift || self.target_policy != target_policy::PLUS_FOUR
    }

    /// Managed `AdmitsLivePwm`.
    pub fn admits_live_pwm(&self, snapshot: &Snapshot) -> bool {
        let (r1, r2) = (
            i32::from(self.requested_duty1),
            i32::from(self.requested_duty2),
        );
        let (a1, a2) = (i32::from(snapshot.actual1), i32::from(snapshot.actual2));
        match self.target_policy {
            target_policy::PLUS_FOUR if self.allow_bounded_pwm_drift => {
                (1..=8).contains(&(r1 - a1)) && (1..=8).contains(&(r2 - a2))
            }
            target_policy::PLUS_FOUR => {
                snapshot.actual1 == self.baseline.snapshot.actual1
                    && snapshot.actual2 == self.baseline.snapshot.actual2
            }
            target_policy::HALF_CYCLE | target_policy::HALF_CYCLE_THEN_STOP
                if !self.allow_bounded_pwm_drift =>
            {
                r1 > a1 && r2 > a2
            }
            _ => false,
        }
    }

    /// Managed `DeriveTargets` for the defined policies.
    fn derive_targets(snapshot: &Snapshot, policy: i32) -> Option<(i32, i32)> {
        match policy {
            target_policy::PLUS_FOUR => Some((
                i32::from(snapshot.actual1) + 4,
                i32::from(snapshot.actual2) + 4,
            )),
            target_policy::HALF_CYCLE | target_policy::HALF_CYCLE_THEN_STOP => {
                let half = i32::from(snapshot.controls.cycle / 2);
                Some((half, half))
            }
            _ => None,
        }
    }

    /// Managed `Valid`.
    pub fn is_valid(&self, captured_profile: i32) -> bool {
        let snapshot = &self.baseline.snapshot;
        let controls = &snapshot.controls;
        profile::supports_plan(captured_profile)
            && profile::selector(captured_profile).is_some_and(|selector| {
                self.plan_id != Guid::EMPTY
                    && controls.manual == 0
                    && controls.policy_command == 0
                    && controls.cycle > 0
                    && controls.selector == selector
            })
            && controls.override_flags & 0x60 == 0
            && snapshot.active()
            && self.requested_duty1 <= controls.cycle
            && self.requested_duty2 <= controls.cycle
            && (self.target_policy == target_policy::PLUS_FOUR
                || matches!(
                    self.target_policy,
                    target_policy::HALF_CYCLE | target_policy::HALF_CYCLE_THEN_STOP
                ) && captured_profile == profile::BALANCED
                    && !self.allow_bounded_pwm_drift)
            && Self::derive_targets(snapshot, self.target_policy)
                == Some((
                    i32::from(self.requested_duty1),
                    i32::from(self.requested_duty2),
                ))
            && self.admits_live_pwm(snapshot)
            && self.prepared_timestamp == self.baseline.completed_timestamp
    }

    /// Managed `HalfCycleControls`.
    pub fn half_cycle_controls(&self) -> Controls {
        let base = self.baseline.snapshot.controls;
        Controls {
            selector: 0xFE,
            override_flags: base.override_flags | 0x40,
            staged1: self.requested_duty1,
            staged2: self.requested_duty2,
            ..base
        }
    }

    /// Managed `AdmitsStopWrite`.
    pub fn admits_stop_write(&self, register: Register, snapshot: &Snapshot) -> bool {
        self.includes_stop()
            && snapshot.actual2 == self.requested_duty2
            && snapshot.tach2 > 0
            && match register {
                Register::STAGED_DUTY1 => {
                    snapshot.actual1 == self.requested_duty1 && snapshot.tach1 > 0
                }
                Register::STAGED_DUTY2 => snapshot.actual1 <= self.requested_duty1,
                _ => false,
            }
    }
}

/// Managed `So6120SilentTrialApproval`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Approval {
    pub plan_id: Guid,
    pub plan_sha256: String,
    pub consent_id: Guid,
    pub consent_sha256: String,
}

impl Approval {
    /// Managed `Matches`.
    pub fn matches(&self, plan: &Plan) -> bool {
        self.plan_id == plan.plan_id
            && self.consent_id != Guid::EMPTY
            && is_digest(&self.consent_sha256)
            && self.plan_sha256.eq_ignore_ascii_case(&plan.sha256())
    }
}

/// One journal record's payload, by managed's private `Kind`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Entry {
    Binding(Identity),
    EntryClaim {
        owner: Owner,
        profile: i32,
    },
    ExitClaim(Checkpoint),
    Observation(Observation),
    Intent {
        owner: Owner,
        mutation: Mutation,
        observation: Observation,
    },
    TransferBegin(Transfer),
    RequestPrepared(MailboxRequest),
    Publication(Guid),
    TransferResult(MailboxResult),
    TransferNotSubmitted(MailboxResult),
    IntentNotSubmitted {
        owner: Owner,
        mutation: Mutation,
        reason: i32,
    },
    Checkpoint(Checkpoint),
    Fence {
        owner: Owner,
        reason: i32,
    },
    Complete {
        owner: Owner,
        generation: i64,
        observation_sequence: i64,
    },
    PreparationClaim(Owner),
    ApprovedPlan {
        plan: Plan,
        approval: Approval,
    },
    StopClaim {
        checkpoint: Checkpoint,
        observation: Observation,
    },
}

impl Entry {
    /// Managed `Kind`'s wire value.
    pub const fn kind(&self) -> i32 {
        match self {
            Self::Binding(_) => 0,
            Self::EntryClaim { .. } => 1,
            Self::ExitClaim(_) => 2,
            Self::Observation(_) => 3,
            Self::Intent { .. } => 4,
            Self::TransferBegin(_) => 5,
            Self::RequestPrepared(_) => 6,
            Self::Publication(_) => 7,
            Self::TransferResult(_) => 8,
            Self::TransferNotSubmitted(_) => 9,
            Self::IntentNotSubmitted { .. } => 10,
            Self::Checkpoint(_) => 11,
            Self::Fence { .. } => 12,
            Self::Complete { .. } => 13,
            Self::PreparationClaim(_) => 14,
            Self::ApprovedPlan { .. } => 15,
            Self::StopClaim { .. } => 16,
        }
    }
}
