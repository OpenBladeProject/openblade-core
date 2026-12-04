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
    pub const fn wire(self) -> i32 {
        self as i32
    }

    /// Whether a host-rendered frame (ambient or uniform) may draw: managed
    /// admits a frame only while one of these owns the renderer.
    pub const fn host_rendered(self) -> bool {
        matches!(self, Self::AmbientAwareness | Self::AudioMeter)
    }
}

/// Managed `LightingRefreshRate.ThirtyHz`.
pub const THIRTY_HZ: i32 = 0;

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

/// Managed `ConfigurationQuarantineBlockedMessage`.
pub const CONFIGURATION_QUARANTINED: &str = "OpenBlade preserved an unsupported or invalid configuration. Thermal settings are read-only until the service restarts with a valid configuration.";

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

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked(reply: Option<Reply>) -> &'static str {
        let reply = reply.expect("a refusal");
        assert_eq!(reply.status, Status::Blocked);
        reply.message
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
}
