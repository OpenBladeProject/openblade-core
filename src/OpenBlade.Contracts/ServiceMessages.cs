using System.Text.Json.Serialization;

namespace OpenBlade.Contracts;

public enum ControlOperationStatus
{
    Stored,
    Applied,
    Blocked,
    Failed,
}

public sealed record ControlOperationResult(ControlOperationStatus Status, string Message)
{
    // Optional so an omitted result remains safe: the tray performs the requested
    // performance write when the authoritative HyperBoost restoration is unknown.
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public PerformancePreset? HyperBoostRestoredPerformance { get; init; }

    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public CpuTuningStatus? CpuTuning { get; init; }
}

[JsonPolymorphic(TypeDiscriminatorPropertyName = "operation")]
[JsonDerivedType(typeof(GetStatusRequest), "getStatus")]
[JsonDerivedType(typeof(SetCoolingPadSettingsRequest), "setCoolingPadSettings")]
[JsonDerivedType(typeof(SetCoolingPadDemandLeaseRequest), "setCoolingPadDemandLease")]
[JsonDerivedType(typeof(RemoveCoolingPadDemandLeaseRequest), "removeCoolingPadDemandLease")]
[JsonDerivedType(typeof(ReadCoolingPadStatusRequest), "readCoolingPadStatus")]
[JsonDerivedType(typeof(ReleaseCoolingPadControlRequest), "releaseCoolingPadControl")]
[JsonDerivedType(typeof(ObserveStateRequest), "observeState")]
[JsonDerivedType(typeof(SubscribeStatusRequest), "subscribeStatus")]
[JsonDerivedType(typeof(ExportDiagnosticsRequest), "exportDiagnostics")]
[JsonDerivedType(typeof(UpdateProfilesRequest), "updateProfiles")]
[JsonDerivedType(typeof(SetPerformanceOverrideRequest), "setPerformanceOverride")]
[JsonDerivedType(typeof(SetGpuClockTuningRequest), "setGpuClockTuning")]
[JsonDerivedType(typeof(SetCpuTuningRequest), "setCpuTuning")]
[JsonDerivedType(typeof(ObserveCpuTuningRequest), "observeCpuTuning")]
[JsonDerivedType(typeof(RestoreCpuTuningRequest), "restoreCpuTuning")]
[JsonDerivedType(typeof(SetHyperBoostRequest), "setHyperBoost")]
[JsonDerivedType(typeof(ValidatePadlessHyperBoostLifecycleRequest), "validatePadlessHyperBoostLifecycle")]
[JsonDerivedType(typeof(ValidateThermalExternalDriftRequest), "validateThermalExternalDrift")]
[JsonDerivedType(typeof(CyclePerformanceShortcutRequest), "cyclePerformanceShortcut")]
[JsonDerivedType(typeof(SetPerformanceShortcutPreviewRequest), "setPerformanceShortcutPreview")]
[JsonDerivedType(typeof(SetFanOverrideRequest), "setFanOverride")]
[JsonDerivedType(typeof(SetBatterySaverFanStopRequest), "setBatterySaverFanStop")]
[JsonDerivedType(typeof(SetFanStopModeRequest), "setFanStopMode")]
[JsonDerivedType(typeof(SetFanStopSettingsRequest), "setFanStopSettings")]
[JsonDerivedType(typeof(ResumeAutomaticFanStopRequest), "resumeAutomaticFanStop")]
[JsonDerivedType(typeof(SetLightingOverrideRequest), "setLightingOverride")]
[JsonDerivedType(typeof(SetIndependentLightingOverrideRequest), "setIndependentLightingOverride")]
[JsonDerivedType(typeof(StepKeyboardBrightnessRequest), "stepKeyboardBrightness")]
[JsonDerivedType(typeof(SetDisplayBrightnessHidUsageRequest), "setDisplayBrightnessHidUsage")]
[JsonDerivedType(typeof(SetKeyboardLightingControlModeRequest), "setKeyboardLightingControlMode")]
[JsonDerivedType(typeof(SetExternalLightingOverridePolicyRequest), "setExternalLightingOverridePolicy")]
[JsonDerivedType(typeof(SetLightingRefreshRateRequest), "setLightingRefreshRate")]
[JsonDerivedType(typeof(SetFirmwareCompatibilityOverrideRequest), "setFirmwareCompatibilityOverride")]
[JsonDerivedType(typeof(SetExperimentalFeaturesRequest), "setExperimentalFeatures")]
[JsonDerivedType(typeof(ResumeExperimentalWritesRequest), "resumeExperimentalWrites")]
[JsonDerivedType(typeof(ApplySettingsAfterSetAsideRequest), "applySettingsAfterSetAside")]
[JsonDerivedType(typeof(ReapplyChangedSettingsRequest), "reapplyChangedSettings")]
[JsonDerivedType(typeof(RecoverHyperBoostRestoreRequest), "recoverHyperBoostRestore")]
[JsonDerivedType(typeof(SetThermalControlPolicyRequest), "setThermalControlPolicy")]
[JsonDerivedType(typeof(AcknowledgeThermalPolicyUpgradeDisclosureRequest), "acknowledgeThermalPolicyUpgradeDisclosure")]
[JsonDerivedType(typeof(SetLightingSuppressionRequest), "setLightingSuppression")]
[JsonDerivedType(typeof(PulseReactiveKeyRequest), "pulseReactiveKey")]
[JsonDerivedType(typeof(PushAmbientLightingFrameRequest), "pushAmbientLightingFrame")]
[JsonDerivedType(typeof(PushUniformLightingFrameRequest), "pushUniformLightingFrame")]
[JsonDerivedType(typeof(SetPlaybackMuteIndicatorRequest), "setPlaybackMuteIndicator")]
[JsonDerivedType(typeof(SetBatteryPolicyRequest), "setBatteryPolicy")]
[JsonDerivedType(typeof(SetBatteryProtectionRequest), "setBatteryProtection")]
[JsonDerivedType(typeof(SetFullChargeOverrideRequest), "setFullChargeOverride")]
[JsonDerivedType(typeof(ApplyOneShotLaptopControlRequest), "applyOneShotLaptopControl")]
[JsonDerivedType(typeof(ClearLocalDimmingRequest), "clearLocalDimming")]
[JsonDerivedType(typeof(ShutdownOpenBladeRequest), "shutdownOpenBlade")]
[JsonDerivedType(typeof(ReportSessionPowerTransitionRequest), "reportSessionPowerTransition")]
[JsonDerivedType(typeof(ReportApplicationContextRequest), "reportApplicationContext")]
[JsonDerivedType(typeof(ReportWindowsDynamicLightingAdvisoryRequest), "reportWindowsDynamicLightingAdvisory")]
public abstract record ServiceRequest(int Version, Guid RequestId);

public sealed record SetCoolingPadDemandLeaseRequest(int Version, Guid RequestId, Guid LeaseId, int Rpm, int DurationSeconds)
    : ServiceRequest(Version, RequestId);

public sealed record RemoveCoolingPadDemandLeaseRequest(int Version, Guid RequestId, Guid LeaseId)
    : ServiceRequest(Version, RequestId);

public sealed record SetCoolingPadSettingsRequest(int Version, Guid RequestId, CoolingPadSettings Settings)
    : ServiceRequest(Version, RequestId);

public sealed record ReadCoolingPadStatusRequest(int Version, Guid RequestId)
    : ServiceRequest(Version, RequestId);

public sealed record ReleaseCoolingPadControlRequest(int Version, Guid RequestId)
    : ServiceRequest(Version, RequestId);

public sealed record GetStatusRequest(int Version, Guid RequestId)
    : ServiceRequest(Version, RequestId);

[Flags]
public enum LiveReadingSensors
{
    None = 0,
    BatteryPower = 1 << 0,
    FanSpeeds = 1 << 1,
    CpuTemperature = 1 << 2,
    GpuTemperature = 1 << 3,
    All = BatteryPower | FanSpeeds | CpuTemperature | GpuTemperature,
}

public sealed record ObserveStateRequest(
    int Version,
    Guid RequestId,
    bool IncludeLiveReadings)
    : ServiceRequest(Version, RequestId)
{
    // Added as an optional property so older clients continue to request the
    // original all-sensor observation when the property is absent.
    public LiveReadingSensors RequestedLiveReadings { get; init; } = LiveReadingSensors.All;

    public LiveReadingSensors EffectiveLiveReadings => IncludeLiveReadings
        ? RequestedLiveReadings
        : LiveReadingSensors.None;
}

public sealed record SubscribeStatusRequest(int Version, Guid RequestId)
    : ServiceRequest(Version, RequestId);

public sealed record ExportDiagnosticsRequest(
    int Version,
    Guid RequestId,
    bool LiveReadingsEnabled)
    : ServiceRequest(Version, RequestId);

public sealed record UpdateProfilesRequest(int Version, Guid RequestId, ProfileSet Profiles)
    : ServiceRequest(Version, RequestId);

public sealed record ReportApplicationContextRequest(
    int Version,
    Guid RequestId,
    Guid InstanceId,
    long Sequence,
    string? ExecutablePath)
    : ServiceRequest(Version, RequestId);

/// <summary>
/// Advisory Windows Dynamic Lighting observation from the active session's
/// Session Agent. It names the exact model it observed so the service can
/// reject a report for another laptop. Only Off and MayControl are
/// reportable; the service binds the report to the reporting user's session.
/// </summary>
public sealed record ReportWindowsDynamicLightingAdvisoryRequest(
    int Version,
    Guid RequestId,
    string ModelNumber,
    WindowsDynamicLightingAdvisory Advisory)
    : ServiceRequest(Version, RequestId);

public sealed record SetPerformanceOverrideRequest(
    int Version,
    Guid RequestId,
    PerformanceOverride? Value)
    : ServiceRequest(Version, RequestId);

public sealed record SetHyperBoostRequest(
    int Version,
    Guid RequestId,
    bool Enabled)
    : ServiceRequest(Version, RequestId);

public sealed record SetGpuClockTuningRequest(
    int Version,
    Guid RequestId,
    GpuClockTuningSettings Value,
    OverrideLifetime Lifetime)
    : ServiceRequest(Version, RequestId);

public sealed record SetCpuTuningRequest(
    int Version,
    Guid RequestId,
    CpuTuningTarget Target,
    CpuTuningSettings Settings)
    : ServiceRequest(Version, RequestId);

public sealed record ObserveCpuTuningRequest(
    int Version,
    Guid RequestId,
    bool UseInstalledBackend)
    : ServiceRequest(Version, RequestId);

public sealed record RestoreCpuTuningRequest(
    int Version,
    Guid RequestId,
    CpuTuningTarget Target)
    : ServiceRequest(Version, RequestId);

public enum PadlessHyperBoostLifecycleScenario
{
    LowPower,
    UnexpectedExit,
}

public sealed record ValidatePadlessHyperBoostLifecycleRequest(
    int Version,
    Guid RequestId,
    PadlessHyperBoostLifecycleScenario Scenario,
    Guid ValidationRunId,
    string ExpectedSourceRevision,
    string ExpectedServiceAssemblySha256,
    string ExpectedAdmissionManifestSha256)
    : ServiceRequest(Version, RequestId);

public sealed record ValidateThermalExternalDriftRequest(
    int Version,
    Guid RequestId,
    Guid ValidationRunId,
    string ExpectedSourceRevision,
    string ExpectedServiceAssemblySha256,
    string ExpectedProtocolAssemblySha256,
    string ExpectedProductionFixtureSha256)
    : ServiceRequest(Version, RequestId);

public enum PadlessHyperBoostEligibilityState
{
    Unknown,
    CoolingPadAbsent,
    CoolingPadPresent,
}

public sealed record CyclePerformanceShortcutRequest(
    int Version,
    Guid RequestId,
    PerformanceShortcutSource Source)
    : ServiceRequest(Version, RequestId);

public sealed record SetPerformanceShortcutPreviewRequest(
    int Version,
    Guid RequestId,
    Guid SessionId,
    long Generation,
    PerformancePreset? Preset)
    : ServiceRequest(Version, RequestId);

public sealed record PerformanceShortcutPreview(
    Guid SessionId,
    long Generation,
    PerformancePreset Preset);

public sealed record SetBatterySaverFanStopRequest(
    int Version, Guid RequestId, bool Enabled) : ServiceRequest(Version, RequestId);

public sealed record BatterySaverFanStopStatus(
    bool Requested = false, bool Applied = false, bool ThermallySuspended = false,
    FanControlSettings? NormalFanControl = null);

public sealed record SetFanOverrideRequest(
    int Version,
    Guid RequestId,
    ManualOverride<FanMode>? Value)
    : ServiceRequest(Version, RequestId)
{
    public FanControlSettings? Settings { get; init; }
}

public sealed record SetLightingOverrideRequest(
    int Version,
    Guid RequestId,
    ManualOverride<LightingSettings>? Value)
    : ServiceRequest(Version, RequestId);

public sealed record SetIndependentLightingOverrideRequest(
    int Version,
    Guid RequestId,
    ManualOverride<IndependentLightingSettings>? Value)
    : ServiceRequest(Version, RequestId);

public sealed record StepKeyboardBrightnessRequest(
    int Version,
    Guid RequestId,
    KeyboardBrightnessDirection Direction,
    OverrideLifetime Lifetime)
    : ServiceRequest(Version, RequestId);

public enum DisplayBrightnessHidUsage : ushort
{
    Released = 0x0000,
    Increment = 0x006F,
    Decrement = 0x0070,
}

public sealed record SetDisplayBrightnessHidUsageRequest(
    int Version,
    Guid RequestId,
    DisplayBrightnessHidUsage Usage)
    : ServiceRequest(Version, RequestId);

public enum KeyboardLightingControlMode
{
    OpenBlade,
    WindowsDynamicLighting,
}

public sealed record SetKeyboardLightingControlModeRequest(
    int Version,
    Guid RequestId,
    KeyboardLightingControlMode Mode)
    : ServiceRequest(Version, RequestId);

public sealed record SetExternalLightingOverridePolicyRequest(
    int Version,
    Guid RequestId,
    bool Enabled)
    : ServiceRequest(Version, RequestId);

public sealed record SetLightingRefreshRateRequest(
    int Version,
    Guid RequestId,
    LightingRefreshRate RefreshRate)
    : ServiceRequest(Version, RequestId);

public sealed record SetFirmwareCompatibilityOverrideRequest(
    int Version,
    Guid RequestId,
    bool Enabled)
    : ServiceRequest(Version, RequestId);

public sealed record SetExperimentalFeaturesRequest(
    int Version,
    Guid RequestId,
    bool Enabled)
    : ServiceRequest(Version, RequestId);

public sealed record ResumeExperimentalWritesRequest(int Version, Guid RequestId)
    : ServiceRequest(Version, RequestId);

// The user's "Apply my settings" while ControlsOffReason is RecordsSetAside. It ends
// that state for good and applies the saved settings once. The service checks again
// that it may, so what the app shows is never the permission.
public sealed record ApplySettingsAfterSetAsideRequest(int Version, Guid RequestId)
    : ServiceRequest(Version, RequestId);

public sealed record ReapplyChangedSettingsRequest(int Version, Guid RequestId)
    : ServiceRequest(Version, RequestId);

public sealed record RecoverHyperBoostRestoreRequest(int Version, Guid RequestId)
    : ServiceRequest(Version, RequestId);

public enum ThermalControlPolicy
{
    MaintainDesiredState,
    Strict,
}

public enum ThermalPolicyUpgradeDisclosureState
{
    NotRequired,
    UpgradeDisclosurePending,
    Acknowledged,
}

public sealed record SetThermalControlPolicyRequest(
    int Version,
    Guid RequestId,
    ThermalControlPolicy Policy)
    : ServiceRequest(Version, RequestId);

public sealed record AcknowledgeThermalPolicyUpgradeDisclosureRequest(
    int Version,
    Guid RequestId)
    : ServiceRequest(Version, RequestId);

public enum ThermalConvergenceState
{
    Matched,
    AwaitingObservation,
    Converging,
    Paused,
    Suppressed,
    External,
    RestorePending,
    ReconciliationUnavailable,
}

public enum ThermalComponent
{
    Performance,
    Fans,
}

public enum ThermalConvergenceReason
{
    None,
    StrictPolicy,
    UpgradeDisclosurePending,
    ConfigurationUnavailable,
    ConfigurationQuarantined,
    InactiveSession,
    ProtocolCompatibilityClient,
    AwaitingFreshObservation,
    DeviceUnavailable,
    DeviceIdentityBlocked,
    PowerUnsettled,
    LowPower,
    CompetingControllerPresent,
    CompetingControllerUncertain,
    HyperBoostActive,
    HyperBoostPending,
    ManualFanReadbackAmbiguous,
    PendingReconciliation,
    BudgetExhausted,
    Tombstoned,
    Shutdown,
    InternalStateUnavailable,
}

public sealed record ThermalConvergenceStatus(
    ThermalControlPolicy Policy,
    ThermalPolicyUpgradeDisclosureState Disclosure,
    ThermalConvergenceState State,
    IReadOnlyList<ThermalComponent> AffectedComponents,
    ThermalConvergenceReason Reason,
    bool ExplicitReapplyRequired);

public sealed record SetLightingSuppressionRequest(
    int Version,
    Guid RequestId,
    LightingSuppressionReason Reason,
    bool Suppressed)
    : ServiceRequest(Version, RequestId);

public sealed record PulseReactiveKeyRequest(
    int Version,
    Guid RequestId,
    ReactiveKeyPulse Pulse)
    : ServiceRequest(Version, RequestId);

public sealed record PushAmbientLightingFrameRequest(
    int Version,
    Guid RequestId,
    byte[] RgbBytes)
    : ServiceRequest(Version, RequestId);

public sealed record PushUniformLightingFrameRequest(
    int Version,
    Guid RequestId,
    UniformLightingFrame Frame)
    : ServiceRequest(Version, RequestId);

public sealed record SetPlaybackMuteIndicatorRequest(
    int Version,
    Guid RequestId,
    bool Muted)
    : ServiceRequest(Version, RequestId);

public sealed record SetBatteryPolicyRequest(
    int Version,
    Guid RequestId,
    BatteryPolicy Value)
    : ServiceRequest(Version, RequestId);

public sealed record SetBatteryProtectionRequest(int Version, Guid RequestId, bool Enabled)
    : ServiceRequest(Version, RequestId);

public sealed record SetFullChargeOverrideRequest(int Version, Guid RequestId, bool Enabled)
    : ServiceRequest(Version, RequestId);

public sealed record ApplyOneShotLaptopControlRequest(
    int Version,
    Guid RequestId,
    ApplyOneShotLaptopControl Value)
    : ServiceRequest(Version, RequestId);

/// <summary>Turns off display local dimming once. There is no request to turn it on.</summary>
public sealed record ClearLocalDimmingRequest(int Version, Guid RequestId)
    : ServiceRequest(Version, RequestId);

public sealed record ShutdownOpenBladeRequest(int Version, Guid RequestId)
    : ServiceRequest(Version, RequestId);

public enum SessionControlAccess
{
    Active,
    InactiveSession,
    NotInteractive,
}

public enum FirmwareCompatibilityStatus
{
    Unknown,
    Tested,
    UntestedBlocked,
    UntestedAllowed,
    ModelScoped,
}

public enum DisplayBrightnessHidAvailability
{
    Unknown,
    Available,
    Unavailable,
}

// Describes retained observation evidence, never authority to submit a write.
public enum DeviceObservationReason
{
    None = 0,
    CheckingConnection = 1,
    RefreshingControls = 2,
    RetainedPowerSource = 3,
}

// Why every laptop control is off for as long as this service runs. Only a cause
// that no refresh or retry can end is one; a write that pauses for a while is not.
// Two causes are in one user's open files, saved settings and an unstored record, and
// can end when another user uses the laptop. RecordsSetAside is the exception: the user
// ends it in the app. Of these the managed service sends None, TakeoverRefused,
// TakeoverRecordsUnavailable and RecordsSetAside.
public enum ControlsOffReason
{
    None = 0,
    // An earlier session of the service ended while it could still write.
    SessionInterrupted = 1,
    // The record of earlier sessions or changes cannot be read or is unfinished.
    SessionRecordUnreadable = 2,
    // The record of earlier sessions has no room for another one.
    SessionRecordFull = 3,
    // A change may have been submitted and was never confirmed, in this session of
    // the service or an earlier one.
    ChangeUnconfirmed = 4,
    // An earlier session never gave the fans back to firmware Automatic.
    FansNotReturned = 5,
    // The service has no working reader for this laptop.
    LaptopReadUnavailable = 6,
    // Saved settings were not stored, could not be read after a change, or changed
    // outside the service.
    SavedSettingsUnreadable = 7,
    // The installed files of the running service no longer verify.
    InstallationUnverified = 8,
    // The record that goes with a change was not stored, and nothing known was
    // left behind.
    ChangeNotRecorded = 9,
    // This service can read this laptop but has no writer for it.
    ChangesNotSupported = 10,
    // The records that the native service left could not be confirmed, so the managed
    // service did not take over the laptop. It reads nothing from it either.
    TakeoverRefused = 11,
    // The same, but Windows did not let the managed service read those records, or
    // their folders have other permissions than they need. Whether there are any that
    // stand in the way is not known.
    TakeoverRecordsUnavailable = 12,
    // Setup set damaged records aside, so how the laptop was left is not known. The
    // service reads it and changes nothing until the user acts: SetFanOverrideRequest
    // with Automatic passes, and ApplySettingsAfterSetAsideRequest ends the state.
    RecordsSetAside = 13,
}

public sealed record ServiceStatusSnapshot(
    long Revision,
    bool DeviceVerified,
    bool WritesBlocked,
    IReadOnlyList<string> PotentialControllers,
    string? ControllerDetectionWarning,
    IReadOnlyList<DeviceSubsystem> ExternalChanges,
    string Message,
    DeviceCapabilities? Capabilities,
    ConfirmedDeviceState? ConfirmedState,
    ProfileSet Profiles,
    DesiredDeviceState DesiredState,
    PowerSource ActivePowerSource,
    LiveReadings? LiveReadings,
    PerformanceOverride? PerformanceOverride,
    ManualOverride<FanMode>? FanOverride,
    ManualOverride<LightingSettings>? LightingOverride,
    bool FullChargeOverride,
    FirmwareVersions? Firmware = null,
    string? ServiceVersion = null,
    LightingRendererOwnershipState LightingRendererOwnership =
        LightingRendererOwnershipState.None,
    IReadOnlyList<LightingSuppressionReason>? LightingSuppressions = null,
    bool? StartupAnimationEnabled = null,
    FunctionKeyPrimaryMode? FunctionKeyPrimary = null,
    bool? GamingModeEnabled = null,
    bool AlwaysOverrideExternalLightingChanges = false,
    bool? KeyboardDriverModeActive = null,
    BatteryHealthStatus? BatteryHealth = null,
    KeyboardLightingControlMode KeyboardLightingControlMode =
        KeyboardLightingControlMode.OpenBlade,
    SessionControlAccess ControlAccess = SessionControlAccess.Active,
    bool AllowUntestedFirmware = false,
    FirmwareCompatibilityStatus FirmwareCompatibility =
        FirmwareCompatibilityStatus.Unknown,
    DisplayBrightnessHidAvailability DisplayBrightnessHidAvailability =
        DisplayBrightnessHidAvailability.Unknown,
    LightingRefreshRate LightingRefreshRate = LightingRefreshRate.ThirtyHz)
{
    // Missing values mean no transient-observation exception. Diagnostic text
    // must never be interpreted as a substitute for this typed state.
    public CoolingPadStatusSnapshot CoolingPad { get; init; } = new();

    public DeviceObservationReason ObservationReason { get; init; }

    /// <summary>Positive current Windows AC-online evidence only. False also
    /// means unavailable/unobserved; this never asserts wattage or a connector
    /// and never substitutes for fresh per-command power admission.</summary>
    public bool ExternalPowerPresent { get; init; }

    public IReadOnlyList<DeviceSubsystem> UnconfirmedWrites { get; init; } = [];

    // Presentation only: WritesBlocked alone decides whether a control is offered.
    public ControlsOffReason ControlsOffReason { get; init; }

    public FanControlSettings? FanControlOverride { get; init; }

    public BatterySaverFanStopStatus? BatterySaverFanStopStatus { get; init; }

    public FanStopStatus FanStopStatus { get; init; } = new();

    public PerformanceShortcutPreview? PerformanceShortcutPreview { get; init; }

    public BatteryPolicy? BatteryPolicyOverride { get; init; }

    public bool? BatteryProtectionOverride { get; init; }

    public PadlessHyperBoostEligibilityState PadlessHyperBoostEligibility { get; init; }

    public bool HyperBoostRestorePending { get; init; }

    // Null means the sender did not provide source-aware classification.
    // Consumers then use the conservative name-based policy.
    public IReadOnlyList<string>? HyperBoostBlockingControllers { get; init; }

    public ThermalConvergenceStatus? ThermalConvergence { get; init; }

    // Legacy wire member: recognized source-reviewed models are enabled automatically.
    public bool AllowExperimentalFeatures { get; init; }

    public bool ExperimentalWritesPaused { get; init; }

    public Guid? ActiveApplicationProfileId { get; init; }

    public LaptopBehaviorProfileSettings EffectiveLaptopBehavior { get; init; } =
        LaptopBehaviorProfileSettings.Unconfigured();

    // Legacy backend-routing flag; model support and physical evidence are recorded
    // separately by RazerBladeModelCatalog. This flag does not mean unsupported.
    public bool IsExperimentalDevice { get; init; }

    public string? ExperimentalSupportSource { get; init; }
    // True only when the latest device check read this laptop's manufacturer
    // or product name and it matches no admitted model. Read failures and
    // other identity blocks leave it false. It never grants hardware access.
    public bool UnsupportedLaptop { get; init; }
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public CpuTuningStatus? CpuTuning { get; init; }

    // Advisory only: the active user's Windows Dynamic Lighting switch and the
    // exact model's LampArray presence. It never gates OpenBlade lighting.
    public WindowsDynamicLightingAdvisory WindowsDynamicLightingAdvisory { get; init; }

    // Read once after admission and once after resume. Null means the value is
    // unknown, never a default. These are possibly stored modes, not running ones,
    // so they stay out of ConfirmedState and take no part in drift or recovery.
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public GpuModeReadout? GpuMode { get; init; }

    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public NativePanelModeReadout? NativePanelMode { get; init; }
}

[JsonPolymorphic(TypeDiscriminatorPropertyName = "frame")]
[JsonDerivedType(typeof(ServiceResponse), "response")]
[JsonDerivedType(typeof(ServiceStatusEvent), "statusEvent")]
public abstract record ServiceServerFrame(int Version);

public sealed record DiagnosticArchive(string SuggestedFileName, byte[] ZipBytes);

public enum ServiceResponseErrorCode
{
    CapacityUnavailable,
}

public sealed record ServiceResponse(
    int Version,
    Guid RequestId,
    bool Success,
    string? Error,
    ServiceStatusSnapshot? Status,
    ControlOperationResult? Result,
    DiagnosticArchive? Archive = null)
    : ServiceServerFrame(Version)
{
    // Optional because most failures have no machine-actionable category.
    // Adding this member advanced the closed IPC protocol to version 41.
    public ServiceResponseErrorCode? ErrorCode { get; init; }
}

public sealed record ServiceStatusEvent(int Version, ServiceStatusSnapshot Status)
    : ServiceServerFrame(Version);
