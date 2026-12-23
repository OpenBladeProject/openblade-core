namespace OpenBlade.Contracts;

public enum DeviceSubsystem
{
    Performance,
    Fans,
    Battery,
    Lighting,
}

public sealed record FanSpeedRange(
    int MinimumRpm,
    int MaximumRpm,
    int StepRpm)
{
    public bool IsWellFormed =>
        MinimumRpm >= FanControlSettings.MinimumSpeedRpm
        && MaximumRpm <= FanControlSettings.MaximumSupportedSpeedRpm
        && MinimumRpm <= MaximumRpm
        && StepRpm == FanControlSettings.SpeedStepRpm
        && MinimumRpm % StepRpm == 0
        && MaximumRpm % StepRpm == 0;

    public bool Supports(int speedRpm) =>
        IsWellFormed
        && speedRpm >= MinimumRpm
        && speedRpm <= MaximumRpm
        && speedRpm % StepRpm == 0;

    public int Quantize(int speedRpm) => Math.Clamp(
        (int)Math.Round(
            speedRpm / (double)StepRpm,
            MidpointRounding.AwayFromZero) * StepRpm,
        MinimumRpm,
        MaximumRpm);

    public static FanSpeedRange Standard { get; } = new(
        FanControlSettings.MinimumSpeedRpm,
        FanControlSettings.MaximumSpeedRpm,
        FanControlSettings.SpeedStepRpm);
}

public sealed record CustomPerformanceCombination(
    CustomPerformanceLevel Cpu,
    CustomPerformanceLevel Gpu)
{
    public bool IsWellFormed =>
        Enum.IsDefined(Cpu) && Enum.IsDefined(Gpu);
}

/// <summary>Active Custom levels that this laptop's capabilities do not offer.</summary>
public sealed record UnofferedCustomPerformance(
    CustomPerformanceLevel Cpu,
    CustomPerformanceLevel Gpu,
    bool MaximumFans = false);

public sealed record CustomPerformanceCapabilities(
    IReadOnlySet<CustomPerformanceCombination> AllowedCombinations)
{
    public bool SupportsMaximumFans { get; init; }

    public bool IsWellFormed =>
        AllowedCombinations is { Count: > 0 }
        && AllowedCombinations.All(combination => combination is not null && combination.IsWellFormed);

    public bool Supports(CustomPerformanceSettings? settings) =>
        IsWellFormed
        && CustomPerformanceSettings.IsWellFormed(settings)
        && (!settings!.MaximumFans || SupportsMaximumFans)
        && AllowedCombinations.Contains(new(settings!.Cpu, settings.Gpu));
}

public enum DeviceFeatureAccess
{
    ObservedOnly,
    ReadOnly,
    ReadWrite,
}

[Flags]
public enum SpecialKeySlotSet
{
    None = 0,
    M1 = 1 << 0,
    M2 = 1 << 1,
    M3 = 1 << 2,
    M4 = 1 << 3,
    M5 = 1 << 4,
    All = M1 | M2 | M3 | M4 | M5,
}

public sealed record DeviceNumericRange(
    int Minimum,
    int Maximum,
    int? Step)
{
    public bool IsWellFormed =>
        Minimum <= Maximum
        && (!Step.HasValue
            || Step.Value > 0
            && (Maximum - Minimum) % Step.Value == 0);

    public bool Supports(int value) =>
        IsWellFormed
        && Step.HasValue
        && value >= Minimum
        && value <= Maximum
        && (value - Minimum) % Step.Value == 0;
}

public sealed record CpuPowerLimitCapabilities(
    DeviceNumericRange Watts,
    DeviceFeatureAccess Access)
{
    public bool IsWellFormed =>
        Watts is { IsWellFormed: true }
        && Watts.Minimum > 0
        && Enum.IsDefined(Access);
}

/// <summary>
/// Intel package power limits as Synapse presents them: a long-term limit (PL1),
/// a short-term limit (PL2) that can be switched off, and the PL1 time window
/// (tau). Power values are milliwatts so fractional vendor steps stay integral.
/// A null range or tau list is unknown for that model; its defaults are still
/// reported. A writable limit needs every range.
/// </summary>
public sealed record IntelCpuPowerLimitCapabilities(
    DeviceNumericRange? LongTermPowerMilliwatts,
    DeviceNumericRange? ShortTermPowerMilliwatts,
    IReadOnlyList<int>? TimeWindowSeconds,
    int DefaultLongTermPowerMilliwatts,
    int DefaultShortTermPowerMilliwatts,
    int DefaultTimeWindowSeconds,
    DeviceFeatureAccess Access)
{
    public bool SupportsShortTermPowerEnableDisable { get; init; }

    /// <summary>True when both power ranges and the tau list are known.</summary>
    public bool RangesKnown =>
        LongTermPowerMilliwatts is not null
        && ShortTermPowerMilliwatts is not null
        && TimeWindowSeconds is not null;

    public bool IsWellFormed =>
        DefaultLongTermPowerMilliwatts > 0
        && DefaultShortTermPowerMilliwatts > 0
        && DefaultTimeWindowSeconds > 0
        && IsKnownRangeWellFormed(LongTermPowerMilliwatts, DefaultLongTermPowerMilliwatts)
        && IsKnownRangeWellFormed(ShortTermPowerMilliwatts, DefaultShortTermPowerMilliwatts)
        && (TimeWindowSeconds is null
            || TimeWindowSeconds is { Count: > 0 and <= 64 }
            && TimeWindowSeconds[0] > 0
            && TimeWindowSeconds.Zip(TimeWindowSeconds.Skip(1)).All(pair => pair.First < pair.Second)
            && TimeWindowSeconds.Contains(DefaultTimeWindowSeconds))
        && Enum.IsDefined(Access)
        && (Access != DeviceFeatureAccess.ReadWrite || RangesKnown);

    private static bool IsKnownRangeWellFormed(DeviceNumericRange? range, int defaultValue) =>
        range is null
        || range is { IsWellFormed: true, Step: not null, Minimum: > 0 }
        && range.Supports(defaultValue);

    public bool Equals(IntelCpuPowerLimitCapabilities? other) =>
        other is not null
        && LongTermPowerMilliwatts == other.LongTermPowerMilliwatts
        && ShortTermPowerMilliwatts == other.ShortTermPowerMilliwatts
        && (ReferenceEquals(TimeWindowSeconds, other.TimeWindowSeconds)
            || TimeWindowSeconds is not null && other.TimeWindowSeconds is not null
                && TimeWindowSeconds.SequenceEqual(other.TimeWindowSeconds))
        && DefaultLongTermPowerMilliwatts == other.DefaultLongTermPowerMilliwatts
        && DefaultShortTermPowerMilliwatts == other.DefaultShortTermPowerMilliwatts
        && DefaultTimeWindowSeconds == other.DefaultTimeWindowSeconds
        && Access == other.Access
        && SupportsShortTermPowerEnableDisable == other.SupportsShortTermPowerEnableDisable;

    public override int GetHashCode() => HashCode.Combine(
        LongTermPowerMilliwatts,
        ShortTermPowerMilliwatts,
        TimeWindowSeconds?.Count ?? -1,
        DefaultLongTermPowerMilliwatts,
        DefaultShortTermPowerMilliwatts,
        DefaultTimeWindowSeconds,
        Access,
        SupportsShortTermPowerEnableDisable);
}

/// <summary>
/// The display local dimming bit (0x08) of the shared Power Mode Control mask.
/// ReadOnly with <see cref="SupportsClear"/> admits only the reviewed Clear
/// action, never turning local dimming on.
/// </summary>
public sealed record LocalDimmingCapabilities(
    DeviceFeatureAccess Access,
    bool SupportsClear)
{
    public bool IsWellFormed =>
        Enum.IsDefined(Access)
        && (!SupportsClear || Access == DeviceFeatureAccess.ReadOnly);
}

public sealed record CpuVoltageOptimizerCapabilities(
    DeviceNumericRange Value,
    DeviceFeatureAccess Access)
{
    public bool SupportsEnableDisable { get; init; }

    public bool IsWellFormed =>
        Value is { IsWellFormed: true }
        && Enum.IsDefined(Access);
}

public sealed record GpuOverclockCapabilities(
    DeviceNumericRange CoreOffsetMegahertz,
    DeviceNumericRange MemoryOffsetMegahertz,
    DeviceFeatureAccess Access)
{
    public bool SupportsEnableDisable { get; init; }

    public bool IsWellFormed =>
        CoreOffsetMegahertz is { IsWellFormed: true }
        && MemoryOffsetMegahertz is { IsWellFormed: true }
        && Enum.IsDefined(Access);
}

public sealed record PowerSourceBehaviorObservation(
    PowerSource Source,
    PerformancePreset SelectedPerformance,
    FanMode SelectedFans,
    bool? FixedFanControlAvailable,
    bool? PerformanceModeAvailable,
    bool? CustomModeAvailable,
    bool? InadequatePowerWarningVisible)
{
    public bool IsWellFormed =>
        Enum.IsDefined(Source)
        && Enum.IsDefined(SelectedPerformance)
        && Enum.IsDefined(SelectedFans);
}

public enum LightingRefreshRate
{
    ThirtyHz,
    SixtyHz,
}

public enum CoolingPadConnectionState
{
    Unavailable,
    Absent,
    PresentExact,
    Ambiguous,
    ObservationFailed,
}

// Why an exact model declines a new HyperBoost entry while exit and restoration
// stay admitted. It never limits turning HyperBoost off.
public enum HyperBoostEntryRestriction
{
    // The exact model's vendor source does not offer HyperBoost for this
    // system SKU (Synapse shouldDisableHyperboost).
    VendorSystemSku,
}

public sealed record HyperBoostBaseModeCapabilities(
    DeviceFeatureAccess Silent,
    DeviceFeatureAccess Balanced,
    DeviceFeatureAccess Performance)
{
    // Direct entry from and restoration to Custom; null where it has not been admitted.
    public DeviceFeatureAccess? Custom { get; init; }

    // Direct entry from and restoration to Turbo (raw 1) on models whose ordinary
    // modes include Turbo, such as RZ09-0510; null where it has not been admitted.
    public DeviceFeatureAccess? Turbo { get; init; }

    // Explicit cooling-pad entry baseline for models whose vendor path does not use Performance.
    // Omitted capabilities retain the legacy inferred Performance baseline.
    [System.Text.Json.Serialization.JsonIgnore(
        Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public PerformancePreset? CoolingPadEntryBaseMode { get; init; }

    public DeviceFeatureAccess? AccessFor(PerformancePreset preset) => preset switch
    {
        PerformancePreset.Silent => Silent,
        PerformancePreset.Balanced => Balanced,
        PerformancePreset.Performance => Performance,
        PerformancePreset.Custom => Custom,
        PerformancePreset.Turbo => Turbo,
        _ => null,
    };

    internal bool IsWellFormed =>
        Enum.IsDefined(Silent)
        && Enum.IsDefined(Balanced)
        && Enum.IsDefined(Performance)
        && (Custom is null || Enum.IsDefined(Custom.Value))
        && (Turbo is null || Enum.IsDefined(Turbo.Value))
        && (CoolingPadEntryBaseMode is null
            || CoolingPadEntryBaseMode is PerformancePreset.Silent
                or PerformancePreset.Balanced
                or PerformancePreset.Performance
                or PerformancePreset.Custom
                or PerformancePreset.Turbo
                && AccessFor(CoolingPadEntryBaseMode.Value) == DeviceFeatureAccess.ReadWrite);
}

public sealed record DeviceCapabilities(
    IReadOnlySet<PerformancePreset> PerformancePresets,
    IReadOnlySet<FanMode> FanModes,
    IReadOnlySet<LightingEffect> LightingEffects,
    IReadOnlySet<int> ChargeLimits,
    bool SupportsBatteryProtectionOff,
    bool SupportsTemporaryFullCharge)
{
    /// <summary>
    /// Indicates that the exact admitted manual-fan backend can transition directly
    /// between automatic performance states and manual fan control. Older IPC frames
    /// that omit this member deserialize to the safe default of <see langword="false"/>.
    /// </summary>
    public bool SupportsDirectManualFanTransitions { get; init; }

    /// <summary>
    /// The exact backend reads and writes its charge limiter without the
    /// temporary full charge flag. An unknown flag then blocks only the flag's
    /// own enable and cancel; a confirmed active flag still blocks the limiter.
    /// This is service-side admission metadata and is never sent over IPC.
    /// </summary>
    [System.Text.Json.Serialization.JsonIgnore]
    public bool ChargePolicyIndependentOfTemporaryFullCharge { get; init; }

    public bool SupportsBatterySaverFanStop { get; init; }

    /// <summary>Attended exact-model evidence exists. This is display metadata,
    /// not runtime command admission or crash-recovery evidence.</summary>
    public bool HasFanStopTrialEvidence { get; init; }

    /// <summary>Exact-model firmware and host-transport review exists. This does
    /// not claim physical validation or replace the guardian's live admission.</summary>
    public bool HasFanStopSourceEvidence { get; init; }

    [System.Text.Json.Serialization.JsonIgnore]
    public bool HasFanStopEvidence => HasFanStopTrialEvidence || HasFanStopSourceEvidence;

    public bool SupportsFanStop { get; init; }

    /// <summary>Exact backend reports the real performance mode and Custom levels
    /// while manual fans are active, rather than a shared manual selector.</summary>
    public bool ReportsPerformanceWithManualFans { get; init; }

    /// <summary>Exact backend admits manual fans on confirmed limited external power.
    /// Omitted capabilities retain Automatic-only admission on that source.</summary>
    public bool SupportsManualFansOnLimitedPower { get; init; }

    /// <summary>Exact-model source admits ordinary thermal commands on fresh
    /// Windows external presence when adapter wattage cannot be classified.
    /// This does not admit HyperBoost, voltage, native overclocking, or FullPower.</summary>
    public bool SupportsOrdinaryThermalControlOnUnclassifiedExternalPower { get; init; }

    public bool SupportsKeyboardBrightness { get; init; }

    // Independent fields have their own typed path and do not imply that an
    // effect or RGB restoration baseline can be read. Older frames default off.
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingDefault)]
    public bool SupportsIndependentLightingControls { get; init; }

    // The keyboard effect setter has no corresponding getter (RZ09-0370). A
    // submitted effect stays OpenBlade intent; it is never a confirmed readback.
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingDefault)]
    public bool KeyboardEffectReadbackUnavailable { get; init; }
    public bool SupportsVaporChamberLighting { get; init; }
    public bool SupportsTouchpadStatusIndicator { get; init; }

    // Older/full implementations support the complete parameter pickers by default.
    public bool SupportsBreathingColorSelection { get; init; } = true;

    public IReadOnlySet<BreathingColorMode>? SupportedBreathingColorModes { get; init; }

    public bool SupportsUniformLightingFrames { get; init; }

    public bool SupportsBreathingMode(BreathingColorMode mode) =>
        Enum.IsDefined(mode)
        && (SupportedBreathingColorModes?.Contains(mode)
            ?? (SupportsBreathingColorSelection || mode == BreathingColorMode.Random));


    public bool SupportsWaveDirectionSelection { get; init; } = true;

    public bool SupportsPlaybackMuteIndicator { get; init; }

    public FanSpeedRange? FanSpeedRange { get; init; }

    /// <summary>Exact fixed-fan ranges that differ by performance preset.</summary>
    public IReadOnlyDictionary<PerformancePreset, FanSpeedRange> FanSpeedRangesByPerformancePreset
    {
        get;
        init;
    } = new Dictionary<PerformancePreset, FanSpeedRange>();

    /// <summary>Latest independently confirmed firmware limits, bounded by reviewed intent.</summary>
    public IReadOnlyDictionary<PerformancePreset, FanSpeedRange> ObservedFanSpeedRangesByPerformancePreset
    {
        get;
        init;
    } = new Dictionary<PerformancePreset, FanSpeedRange>();

    public FanSpeedRange? GetFanSpeedRange(PerformancePreset performance)
    {
        FanSpeedRange? intent = GetFanIntentSpeedRange(performance);
        return intent is not null
            && ObservedFanSpeedRangesByPerformancePreset.TryGetValue(performance, out FanSpeedRange? observed)
            && observed is { IsWellFormed: true }
            && intent.Supports(observed.MinimumRpm) && intent.Supports(observed.MaximumRpm)
                ? observed : intent;
    }

    /// <summary>Reviewed envelope for saved settings, independent of transient firmware observations.</summary>
    public FanSpeedRange? GetFanIntentSpeedRange(PerformancePreset performance) =>
        FanSpeedRangesByPerformancePreset.Count == 0
            ? FanSpeedRange
            : FanSpeedRangesByPerformancePreset.TryGetValue(performance, out FanSpeedRange? range)
                ? range
                : null;

    public bool SupportsFanSpeedInAnyPerformancePreset(int speedRpm) =>
        FanSpeedRange?.Supports(speedRpm) == true
        || FanSpeedRangesByPerformancePreset.Values.Any(range => range.Supports(speedRpm));

    public CustomPerformanceCapabilities? CustomPerformance { get; init; }

    public CpuPowerLimitCapabilities? CpuPowerLimit { get; init; }

    /// <summary>Intel PL1/PL2/tau limits, separate from the AMD package-power shape.</summary>
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public IntelCpuPowerLimitCapabilities? IntelCpuPowerLimit { get; init; }

    public CpuVoltageOptimizerCapabilities? CpuVoltageOptimizer { get; init; }

    public GpuOverclockCapabilities? GpuOverclock { get; init; }

    /// <summary>Firmware-stored GPU core/memory offsets that the vendor applies in Gaming mode.</summary>
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public DeviceFeatureAccess? FirmwareGamingGpuOverclockAccess { get; init; }

    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public LocalDimmingCapabilities? LocalDimming { get; init; }

    /// <summary>Firmware GPU mode readout. OpenBlade has no setter, so only null and ReadOnly are valid.</summary>
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public DeviceFeatureAccess? GpuModeAccess { get; init; }

    /// <summary>Firmware native panel mode readout. OpenBlade has no setter, so only null and ReadOnly are valid.</summary>
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public DeviceFeatureAccess? NativePanelModeAccess { get; init; }

    public DeviceFeatureAccess? HyperBoostAccess { get; init; }

    public DeviceFeatureAccess? HyperBoostWithoutCoolingPadAccess { get; init; }

    public HyperBoostBaseModeCapabilities? HyperBoostBaseModes { get; init; }

    // Set when entry is declined for this laptop; exit and restoration keep
    // HyperBoostAccess and HyperBoostBaseModes.
    public HyperBoostEntryRestriction? HyperBoostEntryRestriction { get; init; }

    public DeviceFeatureAccess? SpecialKeyBindingsAccess { get; init; }

    public SpecialKeySlotSet WritableSpecialKeySlots { get; init; }

    public DeviceFeatureAccess? LampArrayLightingAccess { get; init; }

    public ThxAudioCapabilities? ThxAudio { get; init; }

    public string? KeyboardLightingLayoutId { get; init; }

    /// <summary>Physical product-672 region from its edition getter; independent of input language.</summary>
    public byte? Blade18KeyboardLayoutId { get; init; }

    /// <summary>
    /// Raw RZ09-0530 keyboard-MCU edition byte from its read-only 00/86 getter.
    /// Null means unread or unavailable: consumers use the common 74-slot map.
    /// </summary>
    public byte? Blade14KeyboardEdition { get; init; }

    public IReadOnlySet<LightingRefreshRate> SupportedLightingRefreshRates { get; init; } =
        new HashSet<LightingRefreshRate>();

    public IReadOnlySet<LightingEffect> ObservedLightingEffects { get; init; } =
        new HashSet<LightingEffect>();

    /// <summary>Owner-reported regions with no admitted lighting read/write contract.</summary>
    public IReadOnlySet<ObservedLightingZone> ObservedLightingZones { get; init; } =
        new HashSet<ObservedLightingZone>();

    public IReadOnlyList<PowerSourceBehaviorObservation> ObservedPowerSourceBehaviors
    {
        get;
        init;
    } = [];

    public IReadOnlySet<LogoLightingMode> LogoLightingModes { get; init; } =
        new HashSet<LogoLightingMode>();

    /// <summary>Controls applied to saved host mappings, without firmware setters or readback.</summary>
    public IReadOnlySet<OneShotLaptopControl> HostManagedLaptopControls { get; init; } =
        new HashSet<OneShotLaptopControl>();

    public IReadOnlySet<OneShotLaptopControl> OneShotLaptopControls { get; init; } =
        new HashSet<OneShotLaptopControl>();

    internal bool IsWellFormed =>
        IsValidEnumSet(PerformancePresets)
        && IsValidEnumSet(FanModes)
        && IsValidEnumSet(LightingEffects)
        && AreChargeLimitsWellFormed(ChargeLimits)
        && (SupportedBreathingColorModes is null || IsValidEnumSet(SupportedBreathingColorModes))
        && (FanSpeedRange is null || FanSpeedRange.IsWellFormed)
        && FanSpeedRangesByPerformancePreset is not null
        && FanSpeedRangesByPerformancePreset.Count <= Enum.GetValues<PerformancePreset>().Length
        && FanSpeedRangesByPerformancePreset.All(entry =>
            Enum.IsDefined(entry.Key)
            && PerformancePresets.Contains(entry.Key)
            && entry.Value is { IsWellFormed: true })
        && ObservedFanSpeedRangesByPerformancePreset is not null
        && ObservedFanSpeedRangesByPerformancePreset.Count <= PerformancePresets.Count
        && ObservedFanSpeedRangesByPerformancePreset.All(entry =>
            PerformancePresets.Contains(entry.Key)
            && entry.Value is { IsWellFormed: true }
            && GetFanIntentSpeedRange(entry.Key) is { } intent
            && intent.Supports(entry.Value.MinimumRpm) && intent.Supports(entry.Value.MaximumRpm))
        && (!FanModes.Any(IsManualFanMode) || FanSpeedRange is not null)
        && (CustomPerformance is null || CustomPerformance.IsWellFormed)
        && (CpuPowerLimit is null || CpuPowerLimit.IsWellFormed)
        && (IntelCpuPowerLimit is null || IntelCpuPowerLimit.IsWellFormed)
        && (CpuVoltageOptimizer is null || CpuVoltageOptimizer.IsWellFormed)
        && (GpuOverclock is null || GpuOverclock.IsWellFormed)
        && (FirmwareGamingGpuOverclockAccess is null || Enum.IsDefined(FirmwareGamingGpuOverclockAccess.Value))
        && (LocalDimming is null || LocalDimming.IsWellFormed)
        && GpuModeAccess is null or DeviceFeatureAccess.ReadOnly
        && NativePanelModeAccess is null or DeviceFeatureAccess.ReadOnly
        && (HyperBoostAccess is null || Enum.IsDefined(HyperBoostAccess.Value))
        && (HyperBoostWithoutCoolingPadAccess is null
            || HyperBoostAccess is not null
                && Enum.IsDefined(HyperBoostWithoutCoolingPadAccess.Value)
                && HyperBoostWithoutCoolingPadAccess.Value <= HyperBoostAccess.Value)
        && (HyperBoostBaseModes is null
            || HyperBoostAccess is not null
                && HyperBoostBaseModes.IsWellFormed
                && HyperBoostBaseModes.Silent <= HyperBoostAccess.Value
                && HyperBoostBaseModes.Balanced <= HyperBoostAccess.Value
                && HyperBoostBaseModes.Performance <= HyperBoostAccess.Value
                && (HyperBoostBaseModes.Custom is null
                    || HyperBoostBaseModes.Custom <= HyperBoostAccess.Value)
                && (HyperBoostBaseModes.Turbo is null
                    || HyperBoostBaseModes.Turbo <= HyperBoostAccess.Value))
        && (HyperBoostEntryRestriction is null
            || HyperBoostAccess is not null
                && Enum.IsDefined(HyperBoostEntryRestriction.Value))
        && (SpecialKeyBindingsAccess is null
            || Enum.IsDefined(SpecialKeyBindingsAccess.Value))
        && HasValidSpecialKeySlots()
        && (LampArrayLightingAccess is null
            || Enum.IsDefined(LampArrayLightingAccess.Value))
        && (ThxAudio is null || ThxAudio.IsWellFormed)
        && (Blade18KeyboardLayoutId is null
            || Blade18KeyboardLightingLayout.IsKnownLayout(Blade18KeyboardLayoutId.Value))
        && (Blade14KeyboardEdition is null
            || string.Equals(KeyboardLightingLayoutId, KeyboardLightingLayoutIds.Rz09_0530, StringComparison.Ordinal))
        && (KeyboardLightingLayoutId is null || KeyboardLightingLayoutIds.IsKnown(KeyboardLightingLayoutId))
        && (!LightingEffects.Contains(LightingEffect.Sequence)
            || KeyboardLightingLayoutId is not null)
        && (!ChargeLimits.Contains(100) || SupportsBatteryProtectionOff)
        && IsValidEnumSet(SupportedLightingRefreshRates)
        && IsValidEnumSet(ObservedLightingEffects)
        && IsValidEnumSet(ObservedLightingZones)
        && IsValidEnumSet(LogoLightingModes)
        && IsValidEnumSet(HostManagedLaptopControls)
        && HostManagedLaptopControls.All(control => control is
            OneShotLaptopControl.FunctionKeyPrimary or OneShotLaptopControl.GamingMode)
        // Check the set before Overlaps, which throws on a null set from the wire.
        && IsValidEnumSet(OneShotLaptopControls)
        && !HostManagedLaptopControls.Overlaps(OneShotLaptopControls)
        && ObservedPowerSourceBehaviors is not null
        && ObservedPowerSourceBehaviors.All(
            observation => observation is not null && observation.IsWellFormed)
        && ObservedPowerSourceBehaviors
            .Select(observation => observation.Source)
            .Distinct()
            .Count() == ObservedPowerSourceBehaviors.Count;

    internal static bool AreChargeLimitsWellFormed(IEnumerable<int>? limits)
    {
        if (limits is null)
        {
            return false;
        }

        int[] values = limits.ToArray();
        return values.Length <= 51
            && values.Distinct().Count() == values.Length
            && values.All(value => value is >= 50 and <= 100);
    }

    public static DeviceCapabilities Unavailable() => new(
        new HashSet<PerformancePreset>(),
        new HashSet<FanMode>(),
        new HashSet<LightingEffect>(),
        new HashSet<int>(),
        SupportsBatteryProtectionOff: false,
        SupportsTemporaryFullCharge: false);

    public static DeviceCapabilities SafeTargetDefaults() => new(
        new HashSet<PerformancePreset>(Enum.GetValues<PerformancePreset>()),
        new HashSet<FanMode>(Enum.GetValues<FanMode>().Where(mode => mode != FanMode.Stop)),
        new HashSet<LightingEffect> { LightingEffect.Off },
        new HashSet<int>(),
        SupportsBatteryProtectionOff: false,
        SupportsTemporaryFullCharge: false)
    {
        SupportsKeyboardBrightness = true,
        SupportsManualFansOnLimitedPower = true,
        FanSpeedRange = FanSpeedRange.Standard,
        CustomPerformance = new CustomPerformanceCapabilities(
            (from cpu in new[] { CustomPerformanceLevel.Low, CustomPerformanceLevel.Medium, CustomPerformanceLevel.High }
             from gpu in new[] { CustomPerformanceLevel.Low, CustomPerformanceLevel.Medium, CustomPerformanceLevel.High }
             where (cpu, gpu) is not (CustomPerformanceLevel.High, CustomPerformanceLevel.High)
             select new CustomPerformanceCombination(cpu, gpu)).ToHashSet()),
    };

    private bool HasValidSpecialKeySlots()
    {
        bool onlyKnownSlots =
            (WritableSpecialKeySlots & ~SpecialKeySlotSet.All) == 0;
        return onlyKnownSlots
            && (SpecialKeyBindingsAccess == DeviceFeatureAccess.ReadWrite
                ? WritableSpecialKeySlots != SpecialKeySlotSet.None
                : WritableSpecialKeySlots == SpecialKeySlotSet.None);
    }

    private static bool IsManualFanMode(FanMode mode) =>
        mode is FanMode.Fixed or FanMode.ManualCurve or FanMode.Maximum or FanMode.Stop;

    private static bool IsValidEnumSet<TEnum>(IReadOnlySet<TEnum>? values)
        where TEnum : struct, Enum =>
        values is not null
        && values.All(Enum.IsDefined);
}

public sealed record ConfirmedDeviceState(
    PerformancePreset? Performance,
    FanMode? Fans,
    ConfirmedBatteryState? Battery,
    LightingSettings? Lighting)
{
    // Null means the thermal getter that reports HyperBoost was content
    // rejected, so HyperBoost activity is unknown rather than off.
    public bool? HyperBoostActive { get; init; } = false;

    public CustomPerformanceSettings? CustomPerformance { get; init; }

    // The levels read while Custom is active at a pair OpenBlade does not offer, so
    // CustomPerformance is null. It tells one such pair from another inside the
    // service. It is not sent over IPC, offered or written.
    [System.Text.Json.Serialization.JsonIgnore]
    public UnofferedCustomPerformance? UnofferedCustomPerformance { get; init; }

    public GpuClockOffsetCapabilities? GpuClockOffsets { get; init; }

    public LogoLightingMode? LogoLighting { get; init; }

    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public IndependentLightingSettings? IndependentLighting { get; init; }

    // The local dimming bit (0x08) of a freshly decoded Power Mode Control read.
    // Null means it was not read, never off.
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public bool? LocalDimmingActive { get; init; }
}

public sealed record GpuClockOffsetRange(
    int MinimumMegahertz,
    int MaximumMegahertz,
    int CurrentMegahertz)
{
    public bool IsWellFormed =>
        MinimumMegahertz >= GpuClockOffsetSettings.MinimumAbsoluteOffsetMegahertz
        && MaximumMegahertz <= GpuClockOffsetSettings.MaximumAbsoluteOffsetMegahertz
        && MinimumMegahertz <= MaximumMegahertz
        && CurrentMegahertz >= MinimumMegahertz
        && CurrentMegahertz <= MaximumMegahertz;
}

public sealed record GpuClockOffsetCapabilities(
    string DeviceName,
    GpuClockOffsetRange Core,
    GpuClockOffsetRange Memory)
{
    public GpuClockOffsetSettings Current => new(
        Core.CurrentMegahertz,
        Memory.CurrentMegahertz);

    public bool IsWellFormed =>
        !string.IsNullOrWhiteSpace(DeviceName)
        && DeviceName.Length <= 128
        && Core is not null
        && Core.IsWellFormed
        && Memory is not null
        && Memory.IsWellFormed;

    public bool Supports(GpuClockOffsetSettings settings) =>
        GpuClockOffsetSettings.IsWellFormed(settings)
        && settings.CoreMegahertz >= Core.MinimumMegahertz
        && settings.CoreMegahertz <= Core.MaximumMegahertz
        && settings.MemoryMegahertz >= Memory.MinimumMegahertz
        && settings.MemoryMegahertz <= Memory.MaximumMegahertz;
}

public sealed record FirmwareVersions(
    string BiosVersion,
    string EcVersion,
    string McuVersion,
    string VbiosVersion,
    string ModelNumber = "Unavailable",
    string VbiosGpuName = "Unavailable",
    string ThunderboltFirmwareVersion = "Unavailable",
    string TouchpadFirmwareVersion = "Unavailable",
    DeviceFeatureAccess? ThunderboltFirmwareAccess = null,
    DeviceFeatureAccess? TouchpadFirmwareAccess = null)
{
    public static FirmwareVersions Unavailable() => new(
        "Unavailable",
        "Unavailable",
        "Unavailable",
        "Unavailable",
        "Unavailable",
        "Unavailable",
        "Unavailable",
        "Unavailable",
        null,
        null);
}

public sealed record Rz090581CapabilityDiagnostics(
    byte SkuHardwareConfigurationRaw,
    byte MiniLedPanelResolutionRaw,
    IReadOnlyList<byte> ThermalFanIds);

public sealed record BatteryHealthStatus(
    int DesignCapacityMilliwattHours,
    int FullChargeCapacityMilliwattHours);

public enum ControlResultStatus
{
    Applied,
    Unchanged,
    Blocked,
    Failed,
}

public sealed record ControlResult(ControlResultStatus Status, string Message);

public sealed record SubsystemApplyResults(
    ControlResult Performance,
    ControlResult Fans,
    ControlResult Battery,
    ControlResult Lighting);
