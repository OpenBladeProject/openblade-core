//! Managed's keyboard lighting policy on the wire, and the typed refusal
//! ladders managed runs before a lighting preference or host-rendered input
//! reaches a device (`ServiceControlRuntime.cs`,
//! `ServiceControlRuntime.IndependentLighting.cs` and
//! `ServiceControlRuntime.WindowsDynamicLighting.cs`).
//!
//! Pure: the host reads the published status, the low-power gate and the
//! saved preferences, holds every lock and owns every store. A ladder that
//! returns `None` admits the request to a backend; the ladders never decide
//! what a backend writes.

/// Managed `ControlOperationStatus`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Status {
    Stored = 0,
    Applied = 1,
    Blocked = 2,
    Failed = 3,
}

/// A managed reply: its status and literal message.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reply {
    pub status: Status,
    pub message: &'static str,
}

impl Reply {
    const fn blocked(message: &'static str) -> Self {
        Self {
            status: Status::Blocked,
            message,
        }
    }

    const fn failed(message: &'static str) -> Self {
        Self {
            status: Status::Failed,
            message,
        }
    }

    const fn applied(message: &'static str) -> Self {
        Self {
            status: Status::Applied,
            message,
        }
    }

    const fn stored(message: &'static str) -> Self {
        Self {
            status: Status::Stored,
            message,
        }
    }
}

/// Managed `KeyboardLightingControlMode`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ControlMode {
    #[default]
    OpenBlade,
    WindowsDynamicLighting,
}

impl ControlMode {
    /// The defined wire value, as the codec's `Enum.IsDefined` admits it.
    pub const fn from_wire(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::OpenBlade),
            1 => Some(Self::WindowsDynamicLighting),
            _ => None,
        }
    }

    pub const fn wire(self) -> i32 {
        self as i32
    }
}

/// Managed `LightingSuppressionReason`.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum SuppressionReason {
    DisplayOff,
    UserIdle,
}

impl SuppressionReason {
    pub const fn from_wire(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::DisplayOff),
            1 => Some(Self::UserIdle),
            _ => None,
        }
    }

    pub const fn wire(self) -> i32 {
        self as i32
    }
}

/// Managed `LightingRendererOwnershipState`, by wire value.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(i32)]
pub enum Ownership {
    #[default]
    None = 0,
    Static = 1,
    Spectrum = 2,
    Breathing = 3,
    Reactive = 4,
    Tidal = 5,
    Starlight = 6,
    Wave = 7,
    Wheel = 8,
    Faulted = 9,
    Ripple = 10,
    AmbientAwareness = 11,
    AudioMeter = 12,
    Fire = 13,
    Sequence = 14,
}

impl Ownership {
    /// The defined wire value.
    pub const fn from_wire(value: i32) -> Option<Self> {
        Some(match value {
            0 => Self::None,
            1 => Self::Static,
            2 => Self::Spectrum,
            3 => Self::Breathing,
            4 => Self::Reactive,
            5 => Self::Tidal,
            6 => Self::Starlight,
            7 => Self::Wave,
            8 => Self::Wheel,
            9 => Self::Faulted,
            10 => Self::Ripple,
            11 => Self::AmbientAwareness,
            12 => Self::AudioMeter,
            13 => Self::Fire,
            14 => Self::Sequence,
            _ => return None,
        })
    }

    pub const fn wire(self) -> i32 {
        self as i32
    }

    /// Whether a host-rendered frame (ambient or uniform) may draw: managed
    /// admits a frame only while one of these owns the renderer.
    pub const fn host_rendered(self) -> bool {
        matches!(self, Self::AmbientAwareness | Self::AudioMeter)
    }

    /// Managed `IsKeyTriggeredLightingOwnership`: whether a key pulse may
    /// reach the renderer.
    pub const fn key_triggered(self) -> bool {
        matches!(self, Self::Reactive | Self::Ripple)
    }
}

/// Managed `LightingRefreshRate.ThirtyHz`.
pub const THIRTY_HZ: i32 = 0;

/// Managed `LightingRefreshRate.SixtyHz`.
pub const SIXTY_HZ: i32 = 1;

/// Managed `EffectiveLightingRefreshRate`: the saved rate when the
/// capabilities list it, otherwise 30 Hz.
pub fn effective_refresh_rate(saved: i32, supported: impl IntoIterator<Item = i32>) -> i32 {
    if supported.into_iter().any(|rate| rate == saved) {
        saved
    } else {
        THIRTY_HZ
    }
}

/// Managed `WindowsDynamicLightingAdvisory.Off` and `MayControl`, the only
/// values the codec admits in a report.
pub const fn reportable_advisory(value: i32) -> bool {
    matches!(value, 1 | 2)
}

/// Managed `WindowsDynamicLightingLampArrays.All`: the exact models whose
/// keyboard MCU image declares a HID LampArray. Listing admits only the
/// advisory observation.
pub const LAMP_ARRAY_MODELS: [&str; 5] = [
    "RZ09-0528",
    "RZ09-0529",
    "RZ09-0509",
    "RZ09-0510",
    "RZ09-0530",
];

/// Managed `Find(model)` followed by its ordinal comparison with the found
/// profile: exact membership in `LAMP_ARRAY_MODELS`.
pub fn lamp_array_model(model: &str) -> bool {
    LAMP_ARRAY_MODELS.contains(&model)
}

/// `SetIndependentLightingOverrideAsync` (IndependentLighting.cs:20-24),
/// after the codec admitted the value: the capability refusal, or `None` to
/// proceed. It takes no gate and reads only the published capabilities.
pub const fn independent_override(supported: bool) -> Option<Reply> {
    if supported {
        None
    } else {
        Some(Reply::blocked(
            "The exact model has no independent lighting contract.",
        ))
    }
}

/// What `PushUniformLightingFrameAsync` (ServiceControlRuntime.cs
/// 5497-5534) reads before it looks for a device, each from the live
/// low-power gate, the saved preferences or the cached published status.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UniformAdmission {
    /// `lowPowerGate.IsActive`.
    pub low_power: bool,
    /// `IsKeyboardLightingDelegated`.
    pub delegated: bool,
    /// `!DeviceVerified || WritesBlocked`, or unclassified external power
    /// that fresh evidence does not admit for lighting.
    pub controls_unavailable: bool,
    /// `Capabilities.SupportsUniformLightingFrames`.
    pub supported: bool,
    /// The published `LightingRendererOwnership`.
    pub ownership: Ownership,
}

/// Managed `KeyboardLightingDelegated` refusal
/// (`WindowsDynamicLightingOwnsKeyboard`).
pub const DELEGATED: Reply = Reply::blocked(
    "Keyboard lighting is delegated to Windows Dynamic Lighting. OpenBlade did not write the keyboard.",
);

/// The uniform frame ladder in managed's order: standby, delegation,
/// unavailable controls, the capability, then the host-rendered owner.
/// `None` admits the frame to a uniform backend.
pub const fn uniform_frame(admission: UniformAdmission) -> Option<Reply> {
    if admission.low_power {
        return Some(Reply::blocked("Uniform lighting is paused during standby."));
    }
    if admission.delegated {
        return Some(DELEGATED);
    }
    if admission.controls_unavailable {
        return Some(Reply::blocked(
            "Uniform lighting is blocked while laptop controls are unavailable.",
        ));
    }
    if !admission.supported {
        return Some(Reply::blocked(
            "Uniform host-rendered lighting is unavailable for this laptop.",
        ));
    }
    if !admission.ownership.host_rendered() {
        return Some(Reply::blocked(
            "A host-rendered lighting effect is not currently active.",
        ));
    }
    None
}

/// What the host lighting input ladders read before they look at the
/// renderer (`PulseReactiveKeyAsync`, `PushAmbientLightingFrameAsync` and
/// `SetPlaybackMuteIndicatorAsync`, ServiceControlRuntime.cs 5325-5664).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct InputAdmission {
    /// `lowPowerGate.IsActive`.
    pub low_power: bool,
    /// `IsKeyboardLightingDelegated`.
    pub delegated: bool,
    /// `!DeviceVerified`, a pending reconciliation, a Fan Stop guardian that
    /// blocks ordinary hardware or a laptop recovery observation.
    pub controls_unavailable: bool,
    /// An owned device that takes the input, or for the mute indicator the
    /// capability that publishes it.
    pub device: bool,
    /// The renderer's ownership now.
    pub ownership: Ownership,
}

/// `PulseReactiveKeyAsync`'s successful reply.
pub const PULSE_APPLIED: Reply = Reply::applied("Key-triggered lighting input was applied.");
/// Its reply for any other failure, which includes a slot past the reviewed
/// keyboard map: managed's `KnownNotApplied` falls into its general catch.
pub const PULSE_FAILED: Reply = Reply::failed("Reactive lighting input could not be applied.");
/// `PushAmbientLightingFrameAsync`'s successful reply.
pub const AMBIENT_APPLIED: Reply = Reply::applied("Ambient Awareness frame was applied.");
/// Its reply for a refused or unconfirmed frame.
pub const AMBIENT_FAILED: Reply = Reply::failed("Ambient Awareness could not update the keyboard.");
/// `SetPlaybackMuteIndicatorAsync`'s failure reply.
pub const MUTE_FAILED: Reply = Reply::failed("The playback mute indicator could not be updated.");
/// Native's reply to a frame that waited a whole frame budget for the
/// operation gate: managed's port waits for its write gate without a bound,
/// so it has no equivalent. The producer skips the frame and sends the next.
pub const INPUT_BUSY: Reply =
    Reply::blocked("Keyboard lighting is busy with another request. The frame was not written.");
/// The same for a mute change: no frame was due, and the indicator is unchanged.
pub const MUTE_BUSY: Reply = Reply::blocked(
    "Keyboard lighting is busy with another request. The playback mute indicator was not changed.",
);

/// The pulse ladder in managed's order: standby, delegation, unavailable
/// controls, a renderer that takes no pulse, then the owned device. `None`
/// admits the pulse to the renderer.
pub const fn pulse_input(admission: InputAdmission) -> Option<Reply> {
    if admission.low_power {
        return Some(Reply::blocked(
            "Key-triggered lighting is paused during standby.",
        ));
    }
    if admission.delegated {
        return Some(DELEGATED);
    }
    if admission.controls_unavailable {
        return Some(Reply::blocked(
            "Key-triggered lighting input is blocked while laptop controls are unavailable.",
        ));
    }
    if !admission.ownership.key_triggered() {
        return Some(Reply::blocked(
            "Key-triggered lighting is not currently active.",
        ));
    }
    if !admission.device {
        return Some(Reply::blocked(
            "Key-triggered lighting input is unavailable for this laptop.",
        ));
    }
    None
}

/// The ambient frame ladder: standby, delegation, a frame the codec would
/// have refused (`AmbientLightingFrame.IsWellFormed`), unavailable controls,
/// a renderer that takes no session frame, then the owned device.
pub const fn ambient_input(admission: InputAdmission, well_formed: bool) -> Option<Reply> {
    if admission.low_power {
        return Some(Reply::blocked("Ambient lighting is paused during standby."));
    }
    if admission.delegated {
        return Some(DELEGATED);
    }
    if !well_formed {
        return Some(Reply::failed("The Ambient Awareness frame is invalid."));
    }
    if admission.controls_unavailable {
        return Some(Reply::blocked(
            "Ambient Awareness is blocked while laptop controls are unavailable.",
        ));
    }
    if !admission.ownership.host_rendered() {
        return Some(Reply::blocked("Ambient Awareness is not currently active."));
    }
    if !admission.device {
        return Some(Reply::blocked(
            "Ambient Awareness is unavailable for this laptop.",
        ));
    }
    None
}

/// The playback mute indicator ladder: standby, delegation, unavailable
/// controls, then the capability and device. `None` admits the change.
pub const fn mute_input(admission: InputAdmission) -> Option<Reply> {
    if admission.low_power {
        return Some(Reply::blocked(
            "Playback lighting is paused during standby.",
        ));
    }
    if admission.delegated {
        return Some(DELEGATED);
    }
    if admission.controls_unavailable {
        return Some(Reply::blocked(
            "Playback mute indication is blocked while laptop controls are unavailable.",
        ));
    }
    if !admission.device {
        return Some(Reply::blocked(
            "Playback mute indication is unavailable for this laptop.",
        ));
    }
    None
}

/// The indicator change's successful reply.
pub const fn mute_applied(muted: bool) -> Reply {
    Reply::applied(if muted {
        "The playback mute indicator was enabled."
    } else {
        "The playback mute indicator was disabled."
    })
}

/// `LightingKeyPulseTiming.MaximumKeyPulsePreAge`: 75 ms in ticks.
pub const PULSE_PRE_AGE: i64 = 750_000;

/// `LightingKeyPulseTiming.ResolveElapsed`, in ticks since the effect
/// started: where a pulse enters the renderer's timeline. `observed` is the
/// pulse's own stamp relative to the start, `None` when the producer gave
/// none or it did not postdate the start. A stamp at or past `fallback`
/// (the drain's own elapsed time) or before the start uses `fallback`; an
/// earlier one counts, but never more than 75 ms before it.
pub const fn pulse_elapsed(observed: Option<i64>, fallback: i64) -> i64 {
    let Some(observed) = observed else {
        return fallback;
    };
    if observed < 0 || observed >= fallback {
        return fallback;
    }
    let earliest = if fallback > PULSE_PRE_AGE {
        fallback - PULSE_PRE_AGE
    } else {
        0
    };
    if observed < earliest {
        earliest
    } else {
        observed
    }
}

/// Managed `MaximumPendingKeyTriggeredPulses`: the queue length at which the
/// next pulse first trims it.
pub const PULSE_QUEUE_LIMIT: usize = 1024;
/// Managed `PendingKeyTriggeredPulseTrimTarget`: the length a full queue
/// trims to, dropping the oldest pulses.
pub const PULSE_QUEUE_TRIM: usize = 256;

/// `SetKeyboardLightingControlModeAsync` (ServiceControlRuntime.cs
/// 3739-3745): Windows Dynamic Lighting needs a LampArray capability, and
/// that check precedes the comparison with the saved mode. `None` proceeds.
pub const fn control_mode_refusal(requested: ControlMode, lamp_array: bool) -> Option<Reply> {
    match requested {
        ControlMode::WindowsDynamicLighting if !lamp_array => Some(Reply::blocked(
            "Windows Dynamic Lighting is not available for this keyboard.",
        )),
        _ => None,
    }
}

/// The Stored reply when the saved mode already is `mode` (:3761-3765).
pub const fn control_mode_unchanged(mode: ControlMode) -> Reply {
    Reply::stored(match mode {
        ControlMode::OpenBlade => "OpenBlade already controls keyboard lighting.",
        ControlMode::WindowsDynamicLighting => "Keyboard lighting is already delegated to Windows.",
    })
}

/// The Stored reply once `mode` is saved (:3834-3836).
pub const fn control_mode_saved(mode: ControlMode) -> Reply {
    Reply::stored(match mode {
        ControlMode::OpenBlade => {
            "OpenBlade keyboard lighting control is enabled. No lighting change was applied."
        }
        ControlMode::WindowsDynamicLighting => {
            "Keyboard lighting was delegated to Windows Dynamic Lighting. OpenBlade will not write keyboard lighting."
        }
    })
}

/// `ReportWindowsDynamicLightingAdvisoryAsync` (WindowsDynamicLighting.cs
/// 69-91), after the codec admitted a reportable advisory for a listed
/// model: the caller must still control the active session as the active
/// user, and the report must name the verified laptop. `None` records the
/// observation (`ADVISORY_RECORDED`).
pub fn advisory_report(
    controls_session: bool,
    verified_model: Option<&str>,
    requested: &str,
) -> Option<Reply> {
    if !controls_session {
        return Some(Reply::blocked(
            "Windows Dynamic Lighting reports require the active local Windows session.",
        ));
    }
    match verified_model {
        Some(model) if lamp_array_model(model) && model == requested => None,
        _ => Some(Reply::blocked(
            "The Windows Dynamic Lighting report does not match the verified laptop.",
        )),
    }
}

/// The Stored reply once an advisory observation is recorded.
pub const ADVISORY_RECORDED: Reply = Reply::stored(
    "The Windows Dynamic Lighting observation was recorded. No lighting change was applied.",
);

/// What managed's `LightingPowerPolicy` says about the suppression reasons:
/// the saved lighting power policy of one power source, as the host reads it
/// from its profiles (`TurnOffWhenDisplayTurnsOff` and `IdleTimeoutMinutes`).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PowerPolicy {
    /// `TurnOffWhenDisplayTurnsOff`.
    pub display_off: bool,
    /// `IdleTimeoutMinutes.HasValue`.
    pub idle_timeout: bool,
}

/// Managed `IsLightingSuppressionConfigured`: whether `policy`, the saved
/// lighting power policy of the current power source, enables `reason`.
pub const fn suppression_configured(policy: PowerPolicy, reason: SuppressionReason) -> bool {
    match reason {
        SuppressionReason::DisplayOff => policy.display_off,
        SuppressionReason::UserIdle => policy.idle_timeout,
    }
}

/// Managed's lighting suppression state (`lightingSuppressions`,
/// `lightingSuppressionWritePending` and `displayReportedOff`,
/// ServiceControlRuntime.cs 713-722): the reasons the Session Agent and the
/// console display ask the keyboard to be off for, whether the aggregate
/// change still owes a write, and the console display's own state. Pure: the
/// host decides when each rule runs and owns the lock that orders them.
///
/// The set is never saved. A user activation clears it (managed also clears it
/// at a delegation, which the host does not: a delegated lighting refuses the
/// requests instead), a power change adopts the display-off reason, and a
/// profile change removes the reasons the profile no longer enables.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Suppressions {
    display_off: bool,
    user_idle: bool,
    write_pending: bool,
    display_reported_off: bool,
}

/// Whether the keyboard was suppressed before and after a change, which is
/// what decides whether a write is owed (`Suppressions::change`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Edge {
    pub was: bool,
    pub is: bool,
}

impl Suppressions {
    pub const fn contains(self, reason: SuppressionReason) -> bool {
        match reason {
            SuppressionReason::DisplayOff => self.display_off,
            SuppressionReason::UserIdle => self.user_idle,
        }
    }

    /// Managed `lightingSuppressions.Count > 0`: the keyboard is to be off.
    pub const fn any(self) -> bool {
        self.display_off || self.user_idle
    }

    /// Managed `CurrentLightingSuppressions`: the reasons in wire order.
    pub fn reasons(self) -> impl Iterator<Item = SuppressionReason> {
        [SuppressionReason::DisplayOff, SuppressionReason::UserIdle]
            .into_iter()
            .filter(move |reason| self.contains(*reason))
    }

    /// An aggregate change recorded without a write that the next apply
    /// still owes.
    pub const fn write_pending(self) -> bool {
        self.write_pending
    }

    /// The console display last reported off (`ReportConsoleDisplayState`),
    /// a fact about the laptop that no lighting policy decides.
    pub const fn display_reported_off(self) -> bool {
        self.display_reported_off
    }

    pub fn report_display(&mut self, on: bool) {
        self.display_reported_off = !on;
    }

    fn set(&mut self, reason: SuppressionReason, suppressed: bool) {
        match reason {
            SuppressionReason::DisplayOff => self.display_off = suppressed,
            SuppressionReason::UserIdle => self.user_idle = suppressed,
        }
    }

    /// Managed's first test (5198-5206): the request changes nothing and
    /// nothing is owed.
    pub const fn is_current(self, reason: SuppressionReason, suppressed: bool) -> bool {
        self.contains(reason) == suppressed && !self.write_pending
    }

    /// Records `reason` as `suppressed` and reports the aggregate edge
    /// (`UpdateLightingSuppressionState`). Setting a reason to its current
    /// value changes nothing.
    pub fn change(&mut self, reason: SuppressionReason, suppressed: bool) -> Edge {
        let was = self.any();
        self.set(reason, suppressed);
        Edge {
            was,
            is: self.any(),
        }
    }

    /// Records a change that no write follows, under the low-power gate or
    /// beside an external controller (5217-5224, 5246-5254): an aggregate
    /// edge leaves the write owed.
    pub fn defer(&mut self, reason: SuppressionReason, suppressed: bool) {
        let edge = self.change(reason, suppressed);
        if edge.was != edge.is {
            self.write_pending = true;
        }
    }

    /// A removal whose restore was not attempted (a write in doubt, the
    /// save's deadline, the low-power gate) leaves the aggregate edge owed, as
    /// managed continues a deferred lighting step: the next request that
    /// applies the suppression writes it. Meaningful once no reason is held.
    pub fn owe_removed(&mut self) {
        if !self.any() {
            self.write_pending = true;
        }
    }

    /// The write the change owed was applied (5308).
    pub fn applied(&mut self) {
        self.write_pending = false;
    }

    /// Nothing is owed: the intent has no brightness to switch off (5283).
    pub fn settled(&mut self) {
        self.write_pending = false;
    }

    /// A user activation or a delegation (1710, 3831): nothing is suppressed
    /// and nothing is owed. The console display's own state stays.
    pub fn clear(&mut self) {
        self.display_off = false;
        self.user_idle = false;
        self.write_pending = false;
    }

    /// Managed `AdoptDisplayOffSuppressionForPowerSource` (20449-20466). A
    /// display-off report refused while the previous profile kept the
    /// keyboard lit is adopted once the destination profile enables the
    /// policy, so the transition targets Off. Returns whether it adopted.
    pub fn adopt_display_off(&mut self, policy: PowerPolicy) -> bool {
        if !self.display_reported_off
            || self.display_off
            || !suppression_configured(policy, SuppressionReason::DisplayOff)
        {
            return false;
        }
        self.display_off = true;
        true
    }

    /// Managed `RemoveDisabledLightingSuppressions` (20485-20492): drops the
    /// reasons `policy` does not enable, and nothing is owed once none is
    /// left. Returns whether it removed any.
    pub fn remove_disabled(&mut self, policy: PowerPolicy) -> bool {
        let mut removed = false;
        for reason in [SuppressionReason::DisplayOff, SuppressionReason::UserIdle] {
            if self.contains(reason) && !suppression_configured(policy, reason) {
                self.set(reason, false);
                removed = true;
            }
        }
        if removed && !self.any() {
            self.write_pending = false;
        }
        removed
    }
}

/// Managed `SetLightingSuppressionAsync`'s replies, in the order it reaches
/// them (ServiceControlRuntime.cs 5186-5317).
pub const SUPPRESSION_CURRENT: Reply =
    Reply::stored("Lighting power policy state is already current.");
pub const SUPPRESSION_NOT_ENABLED: Reply =
    Reply::blocked("The requested lighting power policy is not enabled.");
pub const SUPPRESSION_DEFERRED_LOW_POWER: Reply = Reply::stored(
    "Lighting power policy state was recorded without a firmware write while the low-power gate is active.",
);
pub const SUPPRESSION_DEFERRED_EXTERNAL: Reply = Reply::stored(
    "Lighting power policy state was recorded without changing externally controlled lighting.",
);
/// A change recorded and owed because the console session is locked: native's
/// own reply, where managed admits the write. The next request that names a
/// reason the policy enables writes it after the unlock; one that names a
/// reason it does not enable is refused first and applies nothing.
pub const SUPPRESSION_DEFERRED_ADMISSION: Reply = Reply::stored(
    "Lighting power policy state was recorded; the next policy request writes it once the console session is unlocked.",
);
pub const SUPPRESSION_UNMANAGED: Reply = Reply::stored(
    "Keyboard brightness is not managed by this profile; its lighting power policy was recorded.",
);
pub const SUPPRESSION_UPDATED: Reply = Reply::stored("Lighting power policy state was updated.");
/// 5202-5213: a request that changes nothing, or asks for a policy the
/// current profile does not enable. `None` proceeds.
pub const fn suppression_refusal(
    state: Suppressions,
    reason: SuppressionReason,
    suppressed: bool,
    configured: bool,
) -> Option<Reply> {
    if state.is_current(reason, suppressed) {
        return Some(SUPPRESSION_CURRENT);
    }
    if suppressed && !configured {
        return Some(SUPPRESSION_NOT_ENABLED);
    }
    None
}

/// What a suppression request does once its change is recorded and nothing
/// defers it (5283-5301).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Next {
    /// An independent-lighting intent without a brightness: recorded only.
    Unmanaged,
    /// Neither a change in the aggregate nor an owed write: nothing to apply.
    Updated,
    /// Apply the desired lighting, writing it even where it already reads
    /// back as the target (`forceWrite`).
    Apply,
}

/// The edge decides: `force` applies only when the aggregate changed or an
/// earlier change still owes its write.
pub const fn suppression_next(state: Suppressions, edge: Edge, unmanaged: bool) -> Next {
    if unmanaged {
        Next::Unmanaged
    } else if edge.was == edge.is && !state.write_pending {
        Next::Updated
    } else {
        Next::Apply
    }
}

/// The Applied reply of a suppression request (5311-5314).
pub const fn suppression_applied(suppressed: bool) -> Reply {
    Reply {
        status: Status::Applied,
        message: if suppressed {
            "Keyboard lighting was switched off by the lighting power policy."
        } else {
            "Keyboard lighting was restored from the current OpenBlade settings."
        },
    }
}

/// `SetExternalLightingOverridePolicyAsync` (4686-4691): enabling the policy
/// while Windows owns the keyboard is refused.
pub const fn override_policy_refusal(enabled: bool, delegated: bool) -> Option<Reply> {
    if enabled && delegated {
        Some(Reply::blocked(
            "OpenBlade cannot override external keyboard lighting while control is delegated to Windows.",
        ))
    } else {
        None
    }
}

/// The status message the saved policy publishes (4707-4709).
pub const fn override_policy_message(enabled: bool) -> &'static str {
    if enabled {
        "OpenBlade will reapply its last lighting effect after external changes."
    } else {
        "OpenBlade will preserve confirmed external lighting changes."
    }
}

/// The reply to disabling the policy (4720).
pub const OVERRIDE_POLICY_DISABLED: Reply =
    Reply::stored("External lighting changes will be preserved.");

/// A failed reapply after the policy was saved (4741-4743).
pub const REAPPLY_FAILED: &str =
    "The preference was saved, but the last lighting effect could not be reapplied. ";

/// What managed's automatic lighting reads before it writes or keeps a
/// renderer (`ShouldYieldAutomaticLighting` and its two companions,
/// ServiceControlRuntime.cs 16312-16331). Managed's
/// `experimentalLightingResumeAwaitingRequest` belongs to models this slice
/// does not serve and is never set on the exact RZ09-0581, so it is not an
/// input.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Yield {
    /// The saved `AlwaysOverrideExternalLightingChanges` preference.
    pub always_override: bool,
    /// `ExternalChanges` contains `Lighting`: a confirmed external change.
    pub latched: bool,
    /// `HasCompetingLightingController`: a named competing controller.
    pub controller: bool,
    /// `ControllerDetectionWarning` is set: detection is incomplete.
    pub warning: bool,
    /// `explicitLightingOwnershipActive`: the user's last applied lit
    /// override or step owns the renderer.
    pub explicit: bool,
}

impl Yield {
    /// `ShouldYieldAutomaticLighting`: whether automatic lighting stands
    /// aside. The user's override policy is the only thing that overrides a
    /// competing controller or a confirmed external change.
    pub const fn yields(self) -> bool {
        !self.always_override && (self.latched || self.controller || self.warning)
    }

    /// `ShouldDiscardRememberedLighting`: whether what OpenBlade remembers
    /// owning (the renderer, the restore candidate, the explicit ownership)
    /// is forgotten. It does not read the policy.
    pub const fn discards(self) -> bool {
        self.latched || (self.controller && !self.explicit)
    }

    /// `ShouldRelinquishLightingOwnership`: yield and discard.
    pub const fn relinquishes(self) -> bool {
        self.yields() && self.discards()
    }

    /// Managed's pause (`PublishLightingRecoveryPaused`): yield, but keep
    /// what is remembered until the controller or warning goes.
    pub const fn pauses(self) -> bool {
        self.yields() && !self.discards()
    }

    /// `PublishLightingYield`'s message (16346-16357): `released` when a
    /// renderer was released, otherwise a restore that did not happen.
    pub const fn yield_message(self, released: bool) -> &'static str {
        match (self.latched, self.controller, released) {
            (true, _, true) => {
                "OpenBlade released keyboard lighting control after a confirmed external lighting change."
            }
            (true, _, false) => {
                "OpenBlade did not restore keyboard lighting after a confirmed external lighting change."
            }
            (false, true, true) => {
                "Razer Synapse is active; OpenBlade released keyboard lighting control."
            }
            (false, true, false) => {
                "Razer Synapse is active; OpenBlade did not restore keyboard lighting."
            }
            (false, false, true) => {
                "OpenBlade released keyboard lighting control because other-controller detection is incomplete."
            }
            (false, false, false) => {
                "OpenBlade did not restore keyboard lighting because other-controller detection is incomplete."
            }
        }
    }

    /// `PublishLightingRecoveryPaused`'s message (16360-16364).
    pub const fn pause_message(self) -> &'static str {
        if self.warning && !self.controller {
            "OpenBlade paused automatic keyboard lighting recovery until other-controller detection succeeds."
        } else {
            "Razer Synapse is active; OpenBlade paused automatic keyboard lighting recovery."
        }
    }
}

/// Managed `DeferLightingRestore` (14730-14737): a restore refused before
/// anything was submitted keeps its candidate.
pub const RESTORE_DEFERRED: &str =
    "OpenBlade is waiting for access to the laptop before restoring lighting.";
/// Managed `RestoreLightingRendererCoreAsync`'s success (14721).
pub const RESTORE_APPLIED: &str =
    "OpenBlade lighting was restored after the system lifecycle change.";
/// Managed `PublishLightingRestoreFailure`'s text (14605, 14667, 14709): a
/// restore that failed or may have been submitted is consumed.
pub const RESTORE_FAILED: &str = "OpenBlade lighting could not be restored after the system lifecycle change; it will not retry automatically.";

/// Managed `DeferLightingIntentForLowPower` (20221-20231): a lighting
/// request while the low-power gate is set is stored, and its desired
/// lighting is restored after standby.
pub const STANDBY_DEFERRED: Reply =
    Reply::stored("Lighting intent was stored and will be applied after standby.");

/// Managed `TurnOffLightingForLowPowerAsync`'s replies (13571-13678): the
/// keyboard's Off before a suspend.
pub mod standby {
    use super::Reply;

    /// The suspend generation is no longer current or was already prepared.
    pub const STALE: Reply =
        Reply::stored("Keyboard standby preparation is stale or was already attempted.");
    /// The keyboard is delegated, or a lighting write is in doubt.
    pub const UNAUTHORIZED: Reply = Reply::stored(
        "Keyboard standby Off was skipped because lighting authority is unavailable.",
    );
    /// No mailbox reader holds the keyboard.
    pub const NO_PORT: Reply =
        Reply::stored("No retained keyboard lighting port was available for standby Off.");
    /// The fresh device or controller admission refused it.
    pub const BLOCKED: Reply =
        Reply::blocked("Keyboard standby Off was blocked by device or controller admission.");
    /// The keyboard read Off, already or after its setter.
    pub const CONFIRMED: Reply = Reply::applied("Keyboard lighting Off was confirmed for standby.");
    /// The budget ended before the Off started.
    pub const EXHAUSTED: Reply = Reply::blocked(
        "Keyboard standby Off exhausted its preparation budget before confirmation.",
    );

    /// Managed's `Keyboard standby Off was not confirmed: {message}`: Failed
    /// when the setter may have been submitted (`Indeterminate`), Blocked
    /// when nothing was. Managed's suffix is its exception's message; these
    /// are native's own.
    pub const fn unconfirmed(indeterminate: bool) -> Reply {
        if indeterminate {
            Reply::failed(
                "Keyboard standby Off was not confirmed: the brightness setter or its readback was not confirmed.",
            )
        } else {
            Reply::blocked("Keyboard standby Off was not confirmed: no setter was submitted.")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked(reply: Option<Reply>) -> &'static str {
        let reply = reply.expect("a refusal");
        assert_eq!(reply.status, Status::Blocked);
        reply.message
    }

    #[test]
    fn every_defined_ownership_round_trips_and_nothing_else_is_defined() {
        for value in 0..=14 {
            assert_eq!(
                Ownership::from_wire(value).map(Ownership::wire),
                Some(value)
            );
        }
        assert_eq!(Ownership::from_wire(-1), None);
        assert_eq!(Ownership::from_wire(15), None);
        assert_eq!(Ownership::from_wire(11), Some(Ownership::AmbientAwareness));
        assert_eq!(Ownership::from_wire(12), Some(Ownership::AudioMeter));
        assert_eq!((THIRTY_HZ, SIXTY_HZ), (0, 1));
    }

    #[test]
    fn wire_values_are_managed_enums() {
        assert_eq!(ControlMode::from_wire(0), Some(ControlMode::OpenBlade));
        assert_eq!(
            ControlMode::from_wire(1),
            Some(ControlMode::WindowsDynamicLighting)
        );
        assert_eq!(ControlMode::from_wire(2), None);
        assert_eq!(ControlMode::from_wire(-1), None);
        assert_eq!(ControlMode::WindowsDynamicLighting.wire(), 1);
        assert_eq!(
            SuppressionReason::from_wire(1),
            Some(SuppressionReason::UserIdle)
        );
        assert_eq!(SuppressionReason::from_wire(2), None);
        assert_eq!(SuppressionReason::DisplayOff.wire(), 0);
        assert_eq!(Ownership::Faulted.wire(), 9);
        assert_eq!(Ownership::Ripple.wire(), 10);
        assert_eq!(Ownership::Sequence.wire(), 14);
        assert_eq!(Status::Failed as u8, 3);
        assert!(!reportable_advisory(0));
        assert!(reportable_advisory(1) && reportable_advisory(2));
        assert!(!reportable_advisory(3));
    }

    #[test]
    fn the_effective_rate_needs_a_listed_saved_rate() {
        assert_eq!(effective_refresh_rate(1, [0, 1]), 1);
        assert_eq!(effective_refresh_rate(1, []), THIRTY_HZ);
        assert_eq!(effective_refresh_rate(0, [1]), THIRTY_HZ);
        assert_eq!(effective_refresh_rate(7, [0, 1]), THIRTY_HZ);
    }

    #[test]
    fn lamp_array_membership_is_exact() {
        for model in LAMP_ARRAY_MODELS {
            assert!(lamp_array_model(model));
        }
        for model in ["RZ09-0581", "rz09-0528", "RZ09-0528 ", "RZ09-052", ""] {
            assert!(!lamp_array_model(model), "{model}");
        }
    }

    #[test]
    fn independent_lighting_needs_its_contract() {
        assert_eq!(
            blocked(independent_override(false)),
            "The exact model has no independent lighting contract."
        );
        assert_eq!(independent_override(true), None);
    }

    #[test]
    fn the_uniform_ladder_keeps_managed_order() {
        let open = UniformAdmission {
            supported: true,
            ownership: Ownership::AmbientAwareness,
            ..UniformAdmission::default()
        };
        assert_eq!(uniform_frame(open), None);
        assert_eq!(
            uniform_frame(UniformAdmission {
                ownership: Ownership::AudioMeter,
                ..open
            }),
            None
        );
        let every = UniformAdmission {
            low_power: true,
            delegated: true,
            controls_unavailable: true,
            supported: false,
            ownership: Ownership::Static,
        };
        // Each refusal wins over every later one.
        assert_eq!(
            blocked(uniform_frame(every)),
            "Uniform lighting is paused during standby."
        );
        let every = UniformAdmission {
            low_power: false,
            ..every
        };
        assert_eq!(blocked(uniform_frame(every)), DELEGATED.message);
        let every = UniformAdmission {
            delegated: false,
            ..every
        };
        assert_eq!(
            blocked(uniform_frame(every)),
            "Uniform lighting is blocked while laptop controls are unavailable."
        );
        let every = UniformAdmission {
            controls_unavailable: false,
            ..every
        };
        assert_eq!(
            blocked(uniform_frame(every)),
            "Uniform host-rendered lighting is unavailable for this laptop."
        );
        let every = UniformAdmission {
            supported: true,
            ..every
        };
        assert_eq!(
            blocked(uniform_frame(every)),
            "A host-rendered lighting effect is not currently active."
        );
    }

    #[test]
    fn delegation_needs_a_lamp_array_before_any_comparison() {
        assert_eq!(
            blocked(control_mode_refusal(
                ControlMode::WindowsDynamicLighting,
                false
            )),
            "Windows Dynamic Lighting is not available for this keyboard."
        );
        assert_eq!(
            control_mode_refusal(ControlMode::WindowsDynamicLighting, true),
            None
        );
        assert_eq!(control_mode_refusal(ControlMode::OpenBlade, false), None);
        assert_eq!(
            control_mode_unchanged(ControlMode::OpenBlade),
            Reply::stored("OpenBlade already controls keyboard lighting.")
        );
        assert_eq!(
            control_mode_saved(ControlMode::OpenBlade),
            Reply::stored(
                "OpenBlade keyboard lighting control is enabled. No lighting change was applied."
            )
        );
        assert_eq!(
            control_mode_unchanged(ControlMode::WindowsDynamicLighting).status,
            Status::Stored
        );
    }

    #[test]
    fn an_advisory_needs_the_session_then_the_verified_listed_model() {
        let session = "Windows Dynamic Lighting reports require the active local Windows session.";
        let mismatch = "The Windows Dynamic Lighting report does not match the verified laptop.";
        assert_eq!(
            blocked(advisory_report(false, Some("RZ09-0528"), "RZ09-0528")),
            session
        );
        assert_eq!(blocked(advisory_report(true, None, "RZ09-0528")), mismatch);
        assert_eq!(
            blocked(advisory_report(true, Some("RZ09-0581"), "RZ09-0581")),
            mismatch
        );
        assert_eq!(
            blocked(advisory_report(true, Some("RZ09-0529"), "RZ09-0528")),
            mismatch
        );
        assert_eq!(advisory_report(true, Some("RZ09-0528"), "RZ09-0528"), None);
        assert_eq!(ADVISORY_RECORDED.status, Status::Stored);
    }

    fn policy(display: bool, idle: Option<i32>) -> PowerPolicy {
        PowerPolicy {
            display_off: display,
            idle_timeout: idle.is_some(),
        }
    }

    fn assert_reasons(state: Suppressions, expected: &[SuppressionReason]) {
        assert!(state.reasons().eq(expected.iter().copied()), "{state:?}");
    }

    const DISPLAY: SuppressionReason = SuppressionReason::DisplayOff;
    const IDLE: SuppressionReason = SuppressionReason::UserIdle;

    #[test]
    fn a_reason_is_configured_by_its_own_policy_member() {
        assert!(!suppression_configured(policy(false, None), DISPLAY));
        assert!(suppression_configured(policy(true, None), DISPLAY));
        assert!(!suppression_configured(policy(true, None), IDLE));
        assert!(suppression_configured(policy(false, Some(5)), IDLE));
        assert!(!suppression_configured(policy(false, Some(5)), DISPLAY));
    }

    #[test]
    fn the_aggregate_is_the_union_in_wire_order() {
        let mut state = Suppressions::default();
        assert!(!state.any());
        assert_eq!(
            state.change(IDLE, true),
            Edge {
                was: false,
                is: true
            }
        );
        assert_eq!(
            state.change(DISPLAY, true),
            Edge {
                was: true,
                is: true
            }
        );
        assert_reasons(state, &[DISPLAY, IDLE]);
        assert_eq!(
            state.change(DISPLAY, false),
            Edge {
                was: true,
                is: true
            }
        );
        assert_reasons(state, &[IDLE]);
        assert_eq!(
            state.change(IDLE, false),
            Edge {
                was: true,
                is: false
            }
        );
        assert_reasons(state, &[]);
        // A reason set to its value is no edge.
        assert_eq!(
            state.change(IDLE, false),
            Edge {
                was: false,
                is: false
            }
        );
    }

    #[test]
    fn a_deferred_change_owes_a_write_only_on_an_aggregate_edge() {
        let mut state = Suppressions::default();
        state.defer(DISPLAY, true);
        assert!(state.contains(DISPLAY) && state.write_pending());
        state.applied();
        assert!(!state.write_pending());
        // A second reason beside the first is no edge.
        state.defer(IDLE, true);
        assert!(!state.write_pending());
        state.defer(DISPLAY, false);
        assert!(!state.write_pending());
        // The last one leaving is.
        state.defer(IDLE, false);
        assert!(state.write_pending() && !state.any());
        // A request that sets nothing new owes nothing.
        let mut state = Suppressions::default();
        state.defer(DISPLAY, false);
        assert!(!state.write_pending());
    }

    #[test]
    fn a_request_is_current_only_while_nothing_is_owed() {
        let mut state = Suppressions::default();
        assert!(state.is_current(DISPLAY, false));
        assert!(!state.is_current(DISPLAY, true));
        state.defer(DISPLAY, true);
        // The reason is set, but its write is owed: the same request retries.
        assert!(!state.is_current(DISPLAY, true));
        state.applied();
        assert!(state.is_current(DISPLAY, true));
    }

    #[test]
    fn the_refusals_keep_managed_order() {
        let mut state = Suppressions::default();
        // Current before not enabled: an unset reason asked unset is current
        // whatever the policy says.
        assert_eq!(
            suppression_refusal(state, DISPLAY, false, false),
            Some(SUPPRESSION_CURRENT)
        );
        assert_eq!(
            suppression_refusal(state, DISPLAY, true, false),
            Some(SUPPRESSION_NOT_ENABLED)
        );
        assert_eq!(suppression_refusal(state, DISPLAY, true, true), None);
        // Releasing a reason whose policy was disabled in the meantime is
        // admitted.
        state.change(DISPLAY, true);
        assert_eq!(suppression_refusal(state, DISPLAY, false, false), None);
        assert_eq!(
            suppression_refusal(state, DISPLAY, true, false),
            Some(SUPPRESSION_CURRENT)
        );
        assert_eq!(SUPPRESSION_NOT_ENABLED.status, Status::Blocked);
        assert_eq!(SUPPRESSION_CURRENT.status, Status::Stored);
    }

    #[test]
    fn force_applies_only_on_the_edge_or_when_a_write_is_owed() {
        let flat = Edge {
            was: false,
            is: false,
        };
        let edge = Edge {
            was: false,
            is: true,
        };
        let mut state = Suppressions::default();
        assert_eq!(suppression_next(state, flat, false), Next::Updated);
        assert_eq!(suppression_next(state, edge, false), Next::Apply);
        assert_eq!(
            suppression_next(
                state,
                Edge {
                    was: true,
                    is: false
                },
                false
            ),
            Next::Apply
        );
        state.defer(DISPLAY, true);
        state.defer(DISPLAY, false);
        assert!(state.write_pending());
        assert_eq!(suppression_next(state, flat, false), Next::Apply);
        // The independent-intent message wins over both.
        assert_eq!(suppression_next(state, edge, true), Next::Unmanaged);
        assert_eq!(
            suppression_next(Suppressions::default(), flat, true),
            Next::Unmanaged
        );
        state.settled();
        assert_eq!(suppression_next(state, flat, false), Next::Updated);
        assert_eq!(SUPPRESSION_UNMANAGED.status, Status::Stored);
        assert_eq!(
            SUPPRESSION_UNMANAGED.message,
            "Keyboard brightness is not managed by this profile; its lighting power policy was recorded."
        );
    }

    #[test]
    fn the_applied_reply_names_the_direction() {
        let off = suppression_applied(true);
        assert_eq!(off.status, Status::Applied);
        assert_eq!(
            off.message,
            "Keyboard lighting was switched off by the lighting power policy."
        );
        assert_eq!(
            suppression_applied(false).message,
            "Keyboard lighting was restored from the current OpenBlade settings."
        );
    }

    #[test]
    fn an_activation_clears_the_reasons_and_what_they_owe() {
        let mut state = Suppressions::default();
        state.report_display(false);
        state.defer(DISPLAY, true);
        state.change(IDLE, true);
        state.clear();
        assert!(!state.any() && !state.write_pending());
        // The console display is a fact about the laptop, not a policy.
        assert!(state.display_reported_off());
    }

    #[test]
    fn a_power_change_adopts_a_display_off_the_new_profile_enables() {
        let enabled = policy(true, None);
        // The display has not reported off: nothing to adopt.
        let mut state = Suppressions::default();
        assert!(!state.adopt_display_off(enabled));
        state.report_display(false);
        // The destination profile does not enable it.
        assert!(!state.adopt_display_off(policy(false, Some(3))));
        assert!(!state.any());
        assert!(state.adopt_display_off(enabled));
        assert_reasons(state, &[DISPLAY]);
        // Adopting owes no write itself, and adopting twice adopts once.
        assert!(!state.write_pending());
        assert!(!state.adopt_display_off(enabled));
        // The display coming back on ends the report, not the reason.
        state.report_display(true);
        assert!(state.contains(DISPLAY) && !state.display_reported_off());
    }

    #[test]
    fn a_profile_change_removes_the_reasons_it_no_longer_enables() {
        let mut state = Suppressions::default();
        state.defer(DISPLAY, true);
        state.change(IDLE, true);
        // Still enabled: nothing leaves.
        assert!(!state.remove_disabled(policy(true, Some(2))));
        assert_reasons(state, &[DISPLAY, IDLE]);
        // One leaves, one stays, and the write stays owed.
        assert!(state.remove_disabled(policy(true, None)));
        assert_reasons(state, &[DISPLAY]);
        assert!(state.write_pending());
        // The last one leaving settles what it owed.
        assert!(state.remove_disabled(policy(false, None)));
        assert!(!state.any() && !state.write_pending());
        assert!(!state.remove_disabled(policy(false, None)));
    }

    #[test]
    fn a_removal_without_a_restore_leaves_the_edge_owed() {
        let mut state = Suppressions::default();
        state.change(DISPLAY, true);
        assert!(state.remove_disabled(policy(false, None)));
        assert!(!state.write_pending());
        state.owe_removed();
        assert!(!state.any() && state.write_pending());
        // A later release request applies it, and nothing is owed after.
        assert!(suppression_refusal(state, DISPLAY, false, false).is_none());
        state.applied();
        assert!(!state.write_pending());
        // A reason still held is never owed by this rule.
        let mut held = Suppressions::default();
        held.change(IDLE, true);
        held.owe_removed();
        assert!(!held.write_pending());
    }

    #[test]
    fn a_pending_write_outlives_a_removal_that_leaves_a_reason() {
        let mut state = Suppressions::default();
        state.defer(DISPLAY, true);
        state.change(IDLE, true);
        state.remove_disabled(policy(false, Some(5)));
        assert!(state.contains(IDLE) && !state.contains(DISPLAY));
        assert!(state.write_pending());
    }

    #[test]
    fn the_override_policy_replies_are_managed_literals() {
        let refused = override_policy_refusal(true, true).unwrap();
        assert_eq!(refused.status, Status::Blocked);
        assert_eq!(
            refused.message,
            "OpenBlade cannot override external keyboard lighting while control is delegated to Windows."
        );
        // Only an enable is refused while delegated.
        assert_eq!(override_policy_refusal(false, true), None);
        assert_eq!(override_policy_refusal(true, false), None);
        assert_eq!(
            override_policy_message(true),
            "OpenBlade will reapply its last lighting effect after external changes."
        );
        assert_eq!(
            override_policy_message(false),
            "OpenBlade will preserve confirmed external lighting changes."
        );
        assert_eq!(OVERRIDE_POLICY_DISABLED.status, Status::Stored);
        assert_eq!(
            OVERRIDE_POLICY_DISABLED.message,
            "External lighting changes will be preserved."
        );
        assert!(REAPPLY_FAILED.ends_with(". "));
    }

    fn input_open(ownership: Ownership) -> InputAdmission {
        InputAdmission {
            device: true,
            ownership,
            ..InputAdmission::default()
        }
    }

    #[test]
    fn the_pulse_ladder_keeps_managed_order() {
        assert_eq!(pulse_input(input_open(Ownership::Reactive)), None);
        assert_eq!(pulse_input(input_open(Ownership::Ripple)), None);
        for other in [
            Ownership::None,
            Ownership::Static,
            Ownership::Faulted,
            Ownership::AmbientAwareness,
            Ownership::Sequence,
        ] {
            assert_eq!(
                blocked(pulse_input(input_open(other))),
                "Key-triggered lighting is not currently active.",
                "{other:?}"
            );
        }
        let every = InputAdmission {
            low_power: true,
            delegated: true,
            controls_unavailable: true,
            device: false,
            ownership: Ownership::Static,
        };
        assert_eq!(
            blocked(pulse_input(every)),
            "Key-triggered lighting is paused during standby."
        );
        let every = InputAdmission {
            low_power: false,
            ..every
        };
        assert_eq!(blocked(pulse_input(every)), DELEGATED.message);
        let every = InputAdmission {
            delegated: false,
            ..every
        };
        assert_eq!(
            blocked(pulse_input(every)),
            "Key-triggered lighting input is blocked while laptop controls are unavailable."
        );
        let every = InputAdmission {
            controls_unavailable: false,
            ..every
        };
        assert_eq!(
            blocked(pulse_input(every)),
            "Key-triggered lighting is not currently active."
        );
        assert_eq!(
            blocked(pulse_input(InputAdmission {
                ownership: Ownership::Reactive,
                ..every
            })),
            "Key-triggered lighting input is unavailable for this laptop."
        );
    }

    #[test]
    fn the_ambient_ladder_keeps_managed_order() {
        for owner in [Ownership::AmbientAwareness, Ownership::AudioMeter] {
            assert_eq!(ambient_input(input_open(owner), true), None);
        }
        let invalid = ambient_input(input_open(Ownership::AmbientAwareness), false).unwrap();
        assert_eq!(invalid.status, Status::Failed);
        assert_eq!(invalid.message, "The Ambient Awareness frame is invalid.");
        let every = InputAdmission {
            low_power: true,
            delegated: true,
            controls_unavailable: true,
            device: false,
            ownership: Ownership::Reactive,
        };
        assert_eq!(
            blocked(ambient_input(every, false)),
            "Ambient lighting is paused during standby."
        );
        let every = InputAdmission {
            low_power: false,
            ..every
        };
        assert_eq!(blocked(ambient_input(every, false)), DELEGATED.message);
        let every = InputAdmission {
            delegated: false,
            ..every
        };
        // An ill-formed frame is refused before the controls are read.
        assert_eq!(
            ambient_input(every, false).unwrap().message,
            "The Ambient Awareness frame is invalid."
        );
        assert_eq!(
            blocked(ambient_input(every, true)),
            "Ambient Awareness is blocked while laptop controls are unavailable."
        );
        let every = InputAdmission {
            controls_unavailable: false,
            ..every
        };
        assert_eq!(
            blocked(ambient_input(every, true)),
            "Ambient Awareness is not currently active."
        );
        assert_eq!(
            blocked(ambient_input(
                InputAdmission {
                    ownership: Ownership::AudioMeter,
                    ..every
                },
                true
            )),
            "Ambient Awareness is unavailable for this laptop."
        );
    }

    #[test]
    fn the_mute_ladder_keeps_managed_order() {
        assert_eq!(mute_input(input_open(Ownership::None)), None);
        let every = InputAdmission {
            low_power: true,
            delegated: true,
            controls_unavailable: true,
            device: false,
            ownership: Ownership::None,
        };
        assert_eq!(
            blocked(mute_input(every)),
            "Playback lighting is paused during standby."
        );
        let every = InputAdmission {
            low_power: false,
            ..every
        };
        assert_eq!(blocked(mute_input(every)), DELEGATED.message);
        let every = InputAdmission {
            delegated: false,
            ..every
        };
        assert_eq!(
            blocked(mute_input(every)),
            "Playback mute indication is blocked while laptop controls are unavailable."
        );
        let every = InputAdmission {
            controls_unavailable: false,
            ..every
        };
        assert_eq!(
            blocked(mute_input(every)),
            "Playback mute indication is unavailable for this laptop."
        );
        assert_eq!(
            mute_applied(true).message,
            "The playback mute indicator was enabled."
        );
        assert_eq!(
            mute_applied(false).message,
            "The playback mute indicator was disabled."
        );
        assert!(Ownership::Reactive.key_triggered());
        assert!(!Ownership::AmbientAwareness.key_triggered());
    }

    #[test]
    fn a_pulse_stamp_counts_unless_it_is_missing_early_or_future() {
        const FALLBACK: i64 = 10_000_000;
        assert_eq!(pulse_elapsed(None, FALLBACK), FALLBACK);
        assert_eq!(pulse_elapsed(Some(-1), FALLBACK), FALLBACK);
        assert_eq!(pulse_elapsed(Some(FALLBACK), FALLBACK), FALLBACK);
        assert_eq!(pulse_elapsed(Some(FALLBACK + 1), FALLBACK), FALLBACK);
        assert_eq!(pulse_elapsed(Some(FALLBACK - 1), FALLBACK), FALLBACK - 1);
        // Never more than 75 ms before the drain.
        assert_eq!(pulse_elapsed(Some(1), FALLBACK), FALLBACK - PULSE_PRE_AGE);
        assert_eq!(
            pulse_elapsed(Some(FALLBACK - PULSE_PRE_AGE), FALLBACK),
            FALLBACK - PULSE_PRE_AGE
        );
        // A drain within 75 ms of the start has no earlier floor than zero.
        assert_eq!(pulse_elapsed(Some(10), 100), 10);
        assert_eq!(PULSE_QUEUE_LIMIT, 1024);
        assert_eq!(PULSE_QUEUE_TRIM, 256);
    }
}

#[cfg(test)]
mod yield_tests {
    use super::*;

    /// Managed's three predicates, transcribed from their C# text
    /// (ServiceControlRuntime.cs 16312-16331) with
    /// `experimentalLightingResumeAwaitingRequest` false, as on RZ09-0581:
    /// `ControllerMayOwnLighting` is `warning || controller`.
    fn managed(input: Yield) -> (bool, bool, bool) {
        let Yield {
            always_override,
            latched,
            controller,
            warning,
            explicit,
        } = input;
        let should_yield = !always_override && (latched || (warning || controller));
        let should_relinquish = should_yield && (latched || controller && !explicit);
        let should_discard = latched || (controller && !explicit);
        (should_yield, should_relinquish, should_discard)
    }

    fn every() -> impl Iterator<Item = Yield> {
        (0u8..32).map(|bits| Yield {
            always_override: bits & 1 != 0,
            latched: bits & 2 != 0,
            controller: bits & 4 != 0,
            warning: bits & 8 != 0,
            explicit: bits & 16 != 0,
        })
    }

    #[test]
    fn the_yield_predicates_match_managed_over_the_whole_truth_table() {
        for input in every() {
            let (yields, relinquishes, discards) = managed(input);
            assert_eq!(input.yields(), yields, "{input:?}");
            assert_eq!(input.relinquishes(), relinquishes, "{input:?}");
            assert_eq!(input.discards(), discards, "{input:?}");
            // Managed pauses where it yields and does not discard
            // (`RecoverFaultedLightingRendererCoreAsync`, 22690-22720).
            assert_eq!(input.pauses(), yields && !discards, "{input:?}");
            // Every yield either relinquishes or pauses, never both.
            assert_eq!(input.yields(), input.relinquishes() ^ input.pauses());
        }
        assert_eq!(every().filter(|input| input.yields()).count(), 14);
        assert_eq!(every().filter(|input| input.relinquishes()).count(), 10);
    }

    #[test]
    fn the_named_rows_are_the_ones_the_runtime_relies_on() {
        let off = Yield::default();
        // Nothing present and nothing latched: automatic lighting proceeds.
        assert!(!off.yields());
        // A controller relinquishes a renderer the user did not set explicitly.
        let controller = Yield {
            controller: true,
            ..off
        };
        assert!(controller.relinquishes());
        // An explicit renderer beside a controller only pauses.
        assert!(
            Yield {
                explicit: true,
                ..controller
            }
            .pauses()
        );
        // A warning alone pauses, explicit or not.
        let warning = Yield {
            warning: true,
            ..off
        };
        assert!(warning.pauses());
        // A latch relinquishes even an explicit renderer.
        assert!(
            Yield {
                latched: true,
                explicit: true,
                ..off
            }
            .relinquishes()
        );
        // The policy overrides all of them, but still discards on a latch.
        let policy = Yield {
            always_override: true,
            latched: true,
            controller: true,
            warning: true,
            ..off
        };
        assert!(!policy.yields() && !policy.pauses() && policy.discards());
    }

    #[test]
    fn the_yield_and_pause_messages_are_managed_text() {
        let controller = Yield {
            controller: true,
            ..Yield::default()
        };
        assert_eq!(
            controller.yield_message(true),
            "Razer Synapse is active; OpenBlade released keyboard lighting control."
        );
        assert_eq!(
            controller.yield_message(false),
            "Razer Synapse is active; OpenBlade did not restore keyboard lighting."
        );
        let latched = Yield {
            latched: true,
            controller: true,
            ..Yield::default()
        };
        assert_eq!(
            latched.yield_message(true),
            "OpenBlade released keyboard lighting control after a confirmed external lighting change."
        );
        let warning = Yield {
            warning: true,
            ..Yield::default()
        };
        assert_eq!(
            warning.yield_message(false),
            "OpenBlade did not restore keyboard lighting because other-controller detection is incomplete."
        );
        assert_eq!(
            warning.pause_message(),
            "OpenBlade paused automatic keyboard lighting recovery until other-controller detection succeeds."
        );
        assert_eq!(
            Yield {
                warning: true,
                ..controller
            }
            .pause_message(),
            "Razer Synapse is active; OpenBlade paused automatic keyboard lighting recovery."
        );
    }
}
