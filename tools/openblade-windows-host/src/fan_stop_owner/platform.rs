//! Managed `So6120ServiceDutyPlatform` (`OpenBlade.FanStop.Guardian`): the
//! owner's acquisition, its fresh admission before every command, the
//! entry and continuation hooks and the adapter-power reads.
//!
//! Every capture and assessment reads the owner's one [`Clock`]. Until the
//! driver file is pinned, a capture reads the boot SMBIOS table and hashes
//! the driver; once it is pinned, the boot EC version and the held pin are
//! reused and every other stage is read afresh
//! (`admission::capture::Stage::fresh_per_submission`).

use super::kept::Kept;
use super::seams::{
    Clock, Host, PowerQueryFailed, Safety, SafetyBinding, VolatileSources,
    observe_volatile_admission,
};
use openblade_domain::fan_stop::admission::SourceError;
use openblade_domain::fan_stop::admission::capture::{
    self, Controllers, Metadata, Reused, Sources,
};
use openblade_domain::fan_stop::admission::driver::HeldDriver;
use openblade_domain::fan_stop::admission::service::{
    self, ADMISSION_REFUSED, Assessment, Handoff,
};
use openblade_domain::fan_stop::contract::Contract;
use openblade_domain::fan_stop::eligibility::power;
use openblade_domain::fan_stop::journal::Identity;
use openblade_domain::fan_stop::mailbox::{Mailbox, Options};
use openblade_domain::fan_stop::sampler::{self, SafetySnapshot, SessionMetadata};
use openblade_domain::fan_stop::{EndReason, FanStopSettings};

/// Managed `RefuseEntry`'s diagnostic bound, in UTF-16 code units.
const ENTRY_REFUSAL_LIMIT: usize = 640;

/// The owner's mailbox bounds (managed `So6120SessionOptions.Default`).
pub(super) const MAILBOX_OPTIONS: Options = Options::DEFAULT;
/// Managed `RequireSystem` and `RequireSystemSession`, as one refusal.
const SYSTEM_SESSION_REQUIRED: &str =
    "The fan guardian requires the installed LocalSystem service in session zero.";

/// The mailbox over this owner's port: released only explicitly.
pub(super) type OwnedMailbox<H> = Kept<Mailbox<<H as Host>::Port>>;

/// A refusal raised before or during acquisition: managed's exception type
/// name and message, as the owner's terminal result reports them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Failure {
    pub(crate) kind: &'static str,
    pub(crate) message: String,
}

impl Failure {
    pub(crate) fn new(kind: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    fn invalid_operation(message: impl Into<String>) -> Self {
        Self::new("InvalidOperationException", message)
    }

    /// Managed's `stop.ThrowIfCancellationRequested()`.
    pub(crate) fn canceled() -> Self {
        Self::new("OperationCanceledException", "The operation was canceled.")
    }
}

/// `text` cut to at most `units` UTF-16 code units, as managed's
/// `text[..Math.Min(text.Length, units)]` and the Service's validators count
/// them, without splitting a character.
pub(super) fn truncated(text: &str, units: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|character| {
            used += character.len_utf16();
            used <= units
        })
        .collect()
}

/// The run the Service reserved (managed `FanStopGuardianReservation`).
#[derive(Clone, Copy, Debug)]
pub(super) struct Delegation {
    pub(super) service_pid: i32,
    pub(super) service_start_utc_ticks: i64,
    pub(super) settings: FanStopSettings,
}

/// The domain's `Handoff` questions, answered by the host.
struct HandoffFrom<'a, H: Host>(&'a mut H);

impl<H: Host> Handoff for HandoffFrom<'_, H> {
    fn ownership_still_delegated(&mut self) -> bool {
        self.0.ownership_still_delegated()
    }
    fn original_service_running(&mut self) -> bool {
        self.0.original_service_running()
    }
}

pub(super) struct Platform<H: Host, C: Clock> {
    pub(super) host: H,
    pub(super) clock: C,
    pub(super) contract: &'static Contract,
    pub(super) identity: Identity,
    delegation: Delegation,
    /// The console session of the first admitted capture (managed
    /// `Binding.ConsoleSession`).
    console: u32,
    boot_ec_version: Option<(u16, u16)>,
    pin: Option<Kept<H::Pin>>,
    safety: Option<H::Safety>,
    power_unresolved: bool,
    power_timestamp: Option<i64>,
    observed_power: i32,
    /// Managed `EntryAdmissionRefusal`: the latest entry hook's refusal.
    pub(super) entry_refusal: Option<String>,
}

impl<H: Host, C: Clock> Platform<H, C> {
    /// Managed `Acquire`, after `ExecuteOwner` selected the contract and
    /// built the journal identity, and before its power read: the caller's
    /// stop first, then the identity, then command-free admission, the pin
    /// and the mailbox. A refusal releases the pin, if any; nothing else
    /// was opened.
    pub(super) fn acquire(
        host: H,
        clock: C,
        contract: &'static Contract,
        identity: Identity,
        delegation: Delegation,
    ) -> Result<(Self, OwnedMailbox<H>), Failure> {
        if host.stop_requested() {
            return Err(Failure::canceled());
        }
        if identity.owner.operation_id
            == openblade_domain::fan_stop::reservation::OperationId::EMPTY
            || delegation.service_pid <= 0
            || delegation.service_start_utc_ticks <= 0
            || !identity.matches_service(
                &contract.evidence(),
                delegation.service_pid,
                delegation.service_start_utc_ticks,
            )
        {
            return Err(Failure::invalid_operation(
                "The service owner requires a fresh explicit Balanced Stop identity.",
            ));
        }
        let mut platform = Self {
            host,
            clock,
            contract,
            identity,
            delegation,
            console: 0,
            boot_ec_version: None,
            pin: None,
            safety: None,
            power_unresolved: false,
            power_timestamp: None,
            observed_power: power::EXTERNAL_UNKNOWN,
            entry_refusal: None,
        };
        if let Some(refusal) = platform.host.developer_attempt_refusal() {
            return Err(Failure::new("IOException", refusal));
        }
        match platform.acquire_admitted() {
            Ok(mailbox) => Ok((platform, Kept::new(mailbox))),
            Err(failure) => {
                // Managed's catch disposes the platform: the sampler stops
                // and the pin, if any, is released. No port was opened.
                platform.stop_monitoring();
                platform.release_pin();
                Err(failure)
            }
        }
    }

    fn acquire_admitted(&mut self) -> Result<Mailbox<H::Port>, Failure> {
        let metadata = self.read_metadata()?;
        // The run binds the first admitted capture's console session.
        self.console = metadata.stamp.console_session;
        self.require_admission(&metadata)?;
        self.boot_ec_version = metadata.reported_ec_version;
        // Expected session refusals resolve before any native device or HID
        // command is opened (managed `Acquire`).
        if let Some(refusal) = service::acquire_refusal(&metadata, self.delegation.service_pid) {
            return Err(Failure::invalid_operation(refusal));
        }
        // A new sensor worker is prepared and live before the fan interface
        // opens; cold readiness never substitutes for a fresh sample.
        let binding = self.binding();
        let safety = self
            .host
            .start_safety(self.delegation.settings, binding)
            .map_err(|outcome| {
                Failure::invalid_operation(service::initial_refusal(
                    "CpuReaderPreparation",
                    &format!("outcome={outcome}"),
                ))
            })?;
        let initial = self.safety.insert(safety).wait_initial();
        if !initial.admitted {
            return Err(Failure::invalid_operation(describe_safety_refusal(
                &initial,
            )));
        }
        if self.host.stop_requested() {
            return Err(Failure::canceled());
        }
        // The caller contract of the pin (slice 4 review): read the Windows
        // directory afresh for each pin, as managed `PinDriverFile` does,
        // rather than reuse the one this capture compared.
        let windows_directory = self
            .host
            .driver_source()
            .windows_directory()
            .map_err(|error| {
                Failure::new("IOException", format!("hresult=0x{:08X}", error.code))
            })?;
        let pin = self
            .host
            .pin_driver(&windows_directory, metadata.driver.file_path.as_deref())
            .map_err(Failure::invalid_operation)?;
        self.pin = Some(Kept::new(pin));
        let metadata = self.read_metadata()?;
        self.require_admission(&metadata)?;
        let pin = self
            .pin
            .as_deref()
            .filter(|pin| pin.is_held())
            .ok_or_else(|| Failure::invalid_operation(ADMISSION_REFUSED))?;
        self.host
            .open_mailbox(pin, self.contract, MAILBOX_OPTIONS)
            .map_err(|refused| Failure::new(refused.kind, refused.message))
    }

    /// Managed `ReadMetadata`: `RequireSystemSession`, then one capture,
    /// reusing the pin and the boot EC version once both exist.
    fn read_metadata(&self) -> Result<Metadata, Failure> {
        if !self.host.system_session() {
            return Err(Failure::new(
                "UnauthorizedAccessException",
                SYSTEM_SESSION_REQUIRED,
            ));
        }
        let clock = || self.clock.now();
        let sources = Sources {
            windows: self.host.process_windows(),
            process_x64: self.host.process_x64(),
            clock: &clock,
            host: self.host.host_source(),
            smbios: self.host.smbios_source(),
            hid: self.host.hid_source(),
            session: self.host.session_source(),
            driver: self.host.driver_source(),
            controllers: self.host.controller_source(),
        };
        let reused = match (self.pin.as_deref(), self.boot_ec_version) {
            (Some(pin), Some(boot_ec_version)) => Some(Reused {
                pin,
                boot_ec_version,
            }),
            _ => None,
        };
        capture::capture(
            self.identity.owner.operation_id,
            self.contract,
            &sources,
            reused,
        )
        .map_err(|failure| Failure::invalid_operation(failure.message()))
    }

    /// Managed `So6120ServiceDutyPlatform.Assess`, now on the owner's clock.
    fn assess(&mut self, metadata: &Metadata) -> Assessment {
        let now = self.clock.now();
        let owner = service::Owner {
            contract: self.contract,
            identity: &self.identity,
            service_pid: self.delegation.service_pid,
            service_start_utc_ticks: self.delegation.service_start_utc_ticks,
        };
        service::assess(
            &owner,
            now,
            self.power_unresolved,
            metadata,
            &mut HandoffFrom(&mut self.host),
        )
    }

    fn require_admission(&mut self, metadata: &Metadata) -> Result<(), Failure> {
        if self.assess(metadata) == Assessment::InputsMatched {
            Ok(())
        } else {
            Err(Failure::invalid_operation(ADMISSION_REFUSED))
        }
    }

    /// Managed `Capture` (`ISo6120SessionEvidenceSource`): a fresh capture
    /// stamped with the run's console session, admitted once.
    fn capture_admitted(&mut self) -> Result<Metadata, Failure> {
        let mut metadata = self.read_metadata()?;
        metadata.stamp.console_session = self.console;
        self.require_admission(&metadata)?;
        Ok(metadata)
    }

    /// Managed `FreshAdmission` past its session checks: a capture started
    /// inside this call, then the session's own reassessment.
    pub(super) fn fresh_admission(&mut self) -> Result<Metadata, Failure> {
        let started = self.clock.now();
        let metadata = self.capture_admitted()?;
        if metadata.started < started {
            return Err(Failure::invalid_operation(
                "Session evidence binding changed.",
            ));
        }
        self.reassess(&metadata)?;
        Ok(metadata)
    }

    /// Managed `Reassess`: durable I/O may have consumed the metadata age.
    pub(super) fn reassess(&mut self, metadata: &Metadata) -> Result<(), Failure> {
        if self.assess(metadata) == Assessment::InputsMatched {
            Ok(())
        } else {
            Err(Failure::invalid_operation(
                "Fresh supervised admission refused.",
            ))
        }
    }

    // ------------------------------------------------------------- power

    /// Managed `ReadPowerSource` with `So6120ServicePowerReadPolicy`: fresh
    /// admission first; a refused admission sends no query, ends Stop
    /// admission and reads as unknown. A query that does not return a typed
    /// reply leaves the power path unresolved and is never retried.
    pub(super) fn read_power_source(&mut self) -> Result<i32, PowerQueryFailed> {
        // Managed names the exception `RequireAdmission(ReadMetadata())`
        // threw: the SYSTEM-session check's `UnauthorizedAccessException`,
        // or `InvalidOperationException` for unavailable metadata or a
        // refused assessment.
        let refusal = match self.read_metadata() {
            Ok(metadata) if self.assess(&metadata) == Assessment::InputsMatched => None,
            Ok(_) => Some("InvalidOperationException"),
            Err(failure) => Some(failure.kind),
        };
        if let Some(exception) = refusal {
            self.power_timestamp = None;
            self.observed_power = power::EXTERNAL_UNKNOWN;
            if let Some(safety) = &mut self.safety {
                safety.end(
                    EndReason::SafetyCondition,
                    &format!(
                        "Adapter-query admission refused before native submission ({exception})."
                    ),
                );
            }
            return Ok(power::EXTERNAL_UNKNOWN);
        }
        let started = self.clock.now();
        match self.host.query_adapter_power(self.contract) {
            Ok(state) => {
                self.observed_power = sampler::classify(state);
                self.power_timestamp = Some(started);
                Ok(self.observed_power)
            }
            Err(failure) => {
                self.power_unresolved = true;
                self.observed_power = power::EXTERNAL_UNKNOWN;
                Err(failure)
            }
        }
    }

    /// Managed `PowerObservationDue`.
    pub(super) fn power_observation_due(&self) -> bool {
        !sampler::power_observation_fresh(self.clock.now(), self.power_timestamp)
    }

    /// Managed `NativeOperationUnresolved`.
    pub(super) fn power_unresolved(&self) -> bool {
        self.power_unresolved
    }

    // ------------------------------------------------------- entry hooks

    /// Managed `ObserveVolatileAdmission` on the owner's worker.
    fn volatile_admission(&mut self) -> Result<sampler::VolatileAdmission, String> {
        let binding = self.binding();
        observe_volatile_admission(&self.clock, &mut HostVolatile(&mut self.host), binding)
            .map_err(|error| format!("hresult=0x{:08X}", error.code))
    }

    /// The run's volatile-admission binding.
    fn binding(&self) -> SafetyBinding {
        SafetyBinding {
            console: self.console,
            service_pid: self.delegation.service_pid,
        }
    }

    /// Managed `RefreshEntryAdmission`: volatile admission, the session,
    /// a typed power read unless a fresh one is reusable on AC, the USB-C
    /// entry rule, then a fresh thermal proof.
    pub(super) fn refresh_entry_admission(&mut self) -> bool {
        self.entry_refusal = None;
        match self.volatile_admission() {
            Ok(admission) if admission.admitted => {}
            Ok(admission) => {
                return self.refuse_entry(
                    admission
                        .detail
                        .as_deref()
                        .unwrap_or("Entry volatile admission failed."),
                );
            }
            Err(outcome) => return self.refuse_entry(&format!("stage=EntryVolatile; {outcome}")),
        }
        let session = match self.host.session_source().session() {
            Ok(session) => session,
            Err(error) => {
                return self
                    .refuse_entry(&format!("stage=EntrySession; hresult=0x{:08X}", error.code));
            }
        };
        let fresh = sampler::power_observation_fresh(self.clock.now(), self.power_timestamp);
        if sampler::entry_needs_power_read(fresh, session.ac_line_status)
            && self.read_power_source().is_err()
        {
            return self
                .refuse_entry("stage=EntryPowerRead; outcome=So6120ServicePowerReadException");
        }
        // The USB-C entry rule is evidence scope, not a firmware command
        // contract: the attended trials covered RZ09-0581 at USB-C Balanced
        // only (`sampler::entry_power_admitted`). Kept for managed parity.
        if !sampler::entry_power_admitted(self.observed_power) {
            let detail = format!(
                "stage=EntryPower; observedPower={}; acLine={}; thermalSample=not-attempted",
                self.observed_power, session.ac_line_status
            );
            return self.refuse_entry(&detail);
        }
        let sample = self.read_fresh_safety();
        if sample.admitted {
            return true;
        }
        let detail = format!("stage=EntryThermal; {}", describe_safety_refusal(&sample));
        self.refuse_entry(&detail)
    }

    /// Managed `CachedEntryAdmission`: the publication-time check over
    /// existing observations, with no new power or thermal read.
    pub(super) fn cached_entry_admission(&mut self) -> bool {
        let session = match self.host.session_source().session() {
            Ok(session) => session,
            Err(error) => {
                return self
                    .refuse_entry(&format!("stage=EntryCached; hresult=0x{:08X}", error.code));
            }
        };
        let sample = self.read_fresh_safety();
        let fresh = sampler::power_observation_fresh(self.clock.now(), self.power_timestamp);
        if sampler::cached_entry_admitted(
            &session,
            self.console,
            self.power_unresolved,
            fresh,
            sample.admitted,
            self.observed_power,
        ) {
            return true;
        }
        let detail = format!(
            "stage=EntryCached; acLine={}; observedPower={}; powerUnresolved={}; safetyAdmitted={}",
            session.ac_line_status, self.observed_power, self.power_unresolved, sample.admitted
        );
        self.refuse_entry(&detail)
    }

    fn refuse_entry(&mut self, detail: &str) -> bool {
        self.entry_refusal = Some(truncated(detail, ENTRY_REFUSAL_LIMIT));
        false
    }

    /// Managed `ContinueStopAdmission`: the owned proof and the power rule,
    /// reading no sensor.
    pub(super) fn continue_stop_admission(&mut self) -> bool {
        let sample = self.read_fresh_safety();
        if !sample.admitted || !sample.owned {
            return false;
        }
        if !sampler::continuation_power_admitted(self.power_unresolved, self.observed_power) {
            if let Some(safety) = &mut self.safety {
                safety.end(EndReason::PowerChanged, sampler::detail::POWER_ENDED);
            }
            return false;
        }
        true
    }

    // ----------------------------------------------------------- sampler

    fn read_fresh_safety(&mut self) -> SafetySnapshot {
        match &mut self.safety {
            Some(safety) => safety.read_fresh(),
            None => stopped_snapshot(),
        }
    }

    /// Managed `BeginOwnedStop`.
    pub(super) fn begin_owned_stop(&mut self) {
        if let Some(safety) = &mut self.safety {
            safety.begin_owned_stop();
        }
    }

    /// The sampler's current end reason and thermal decision rule name.
    pub(super) fn safety_end(&self) -> (EndReason, Option<&'static str>) {
        match &self.safety {
            Some(safety) => {
                let current = safety.current();
                let rule = (current.end_reason == EndReason::ThermalThreshold)
                    .then(|| {
                        current
                            .thermal_decision
                            .map(|decision| decision.rule.name())
                    })
                    .flatten();
                (current.end_reason, rule)
            }
            None => (EndReason::None, None),
        }
    }

    /// Managed `StopMonitoring`.
    pub(super) fn stop_monitoring(&mut self) {
        if let Some(safety) = &mut self.safety {
            safety.stop();
        }
    }

    /// Releases the driver pin explicitly: only once no port is open, or
    /// after the mailbox closed with `Release::Closed`.
    pub(super) fn release_pin(&mut self) {
        if let Some(pin) = self.pin.take() {
            drop(pin.into_inner());
        }
    }
}

/// A proof from no sampler: never admitted.
fn stopped_snapshot() -> SafetySnapshot {
    SafetySnapshot {
        revision: 0,
        admission_started: 0,
        temperature_started: 0,
        completed: 0,
        owned: false,
        admitted: false,
        reading: sampler::Reading::default(),
        sample_age: 0,
        canceled: false,
        end_reason: EndReason::SafetyCondition,
        thermal_decision: None,
        detail: Some(sampler::detail::PROOF_EXPIRED.into()),
    }
}

/// Managed `DescribeSafetyRefusal`, reduced to the proof's own evidence.
fn describe_safety_refusal(sample: &SafetySnapshot) -> String {
    let value = |reading: Option<i32>| {
        reading.map_or_else(|| "unavailable".into(), |value| value.to_string())
    };
    let detail = service::initial_refusal(
        "ThermalEntry",
        &format!(
            "{}cpuC={}; gpuC={}; gpuInactive={}; gpuPoweredDown={}; sampleAgeTicks={}; sampleCanceled={}",
            sample
                .thermal_decision
                .map(|decision| format!("rule={}; ", decision.rule.name()))
                .unwrap_or_default(),
            value(sample.reading.cpu),
            value(sample.reading.gpu),
            sample.reading.gpu_inactive,
            sample.reading.gpu_powered_down,
            sample.sample_age,
            sample.canceled
        ),
    );
    match &sample.detail {
        Some(own) => format!("{own} {detail}"),
        None => detail,
    }
}

/// The owner's volatile-admission reads, answered by its host.
struct HostVolatile<'a, H: Host>(&'a mut H);

impl<H: Host> VolatileSources for HostVolatile<'_, H> {
    fn session(&self) -> Result<SessionMetadata, SourceError> {
        self.0.session_source().session()
    }
    fn controllers(&self) -> Result<Controllers, SourceError> {
        self.0.controller_source().controllers()
    }
    fn original_service_running(&mut self) -> bool {
        self.0.original_service_running()
    }
}
