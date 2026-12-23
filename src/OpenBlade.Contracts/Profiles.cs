using System.Text.Json;

namespace OpenBlade.Contracts;

public enum PerformancePreset
{
    Silent,
    Balanced,
    Performance,
    BatterySaver,
    BatteryBalanced,
    Custom,
    Turbo,
    MaximumPower,
    Gaming,
    Creator,
}

/// <summary>
/// The Windows 11 user-configured power mode associated with a laptop
/// performance preset. This is separate from legacy Windows power schemes.
/// </summary>
public enum WindowsPowerMode
{
    BestPowerEfficiency,
    Balanced,
    BestPerformance,
}

public sealed record WindowsPowerModeAssociations(
    WindowsPowerMode? Silent,
    WindowsPowerMode? Balanced,
    WindowsPowerMode? Performance,
    WindowsPowerMode? BatterySaver,
    WindowsPowerMode? BatteryBalanced,
    WindowsPowerMode? Custom)
{
    // Optional additive associations preserve the original six-argument constructor.
    public WindowsPowerMode? Turbo { get; init; }

    public WindowsPowerMode? MaximumPower { get; init; }

    public WindowsPowerMode? Gaming { get; init; }

    public WindowsPowerMode? Creator { get; init; }

    public static WindowsPowerModeAssociations LeaveUnchanged { get; } = new(
        null,
        null,
        null,
        null,
        null,
        null);

    public WindowsPowerMode? ForPerformance(PerformancePreset performance) =>
        performance switch
        {
            PerformancePreset.Silent => Silent,
            PerformancePreset.Balanced => Balanced,
            PerformancePreset.Performance => Performance,
            PerformancePreset.Turbo => Turbo,
            PerformancePreset.MaximumPower => MaximumPower,
            PerformancePreset.Gaming => Gaming,
            PerformancePreset.Creator => Creator,
            PerformancePreset.BatterySaver => BatterySaver,
            PerformancePreset.BatteryBalanced => BatteryBalanced,
            PerformancePreset.Custom => Custom,
            _ => throw new ArgumentOutOfRangeException(nameof(performance)),
        };

    public WindowsPowerModeAssociations WithPerformance(
        PerformancePreset performance,
        WindowsPowerMode? windowsPowerMode) => performance switch
        {
            PerformancePreset.Silent => this with { Silent = windowsPowerMode },
            PerformancePreset.Balanced => this with { Balanced = windowsPowerMode },
            PerformancePreset.Performance => this with { Performance = windowsPowerMode },
            PerformancePreset.Turbo => this with { Turbo = windowsPowerMode },
            PerformancePreset.MaximumPower => this with { MaximumPower = windowsPowerMode },
            PerformancePreset.Gaming => this with { Gaming = windowsPowerMode },
            PerformancePreset.Creator => this with { Creator = windowsPowerMode },
            PerformancePreset.BatterySaver => this with { BatterySaver = windowsPowerMode },
            PerformancePreset.BatteryBalanced => this with { BatteryBalanced = windowsPowerMode },
            PerformancePreset.Custom => this with { Custom = windowsPowerMode },
            _ => throw new ArgumentOutOfRangeException(nameof(performance)),
        };
}

public enum CustomPerformanceLevel
{
    Low,
    Medium,
    High,
    Boost,
}

public sealed record GpuClockOffsetSettings
{
    public const int MinimumAbsoluteOffsetMegahertz = -10_000;
    public const int MaximumAbsoluteOffsetMegahertz = 10_000;

    public GpuClockOffsetSettings(
        int coreMegahertz,
        int memoryMegahertz)
    {
        if (!IsWellFormed(coreMegahertz, memoryMegahertz))
        {
            throw new ArgumentOutOfRangeException(
                nameof(coreMegahertz),
                "GPU clock offsets exceed the supported contract bounds.");
        }

        CoreMegahertz = coreMegahertz;
        MemoryMegahertz = memoryMegahertz;
    }

    public int CoreMegahertz { get; }

    public int MemoryMegahertz { get; }

    public static GpuClockOffsetSettings Default { get; } = new(0, 0);

    public static bool IsWellFormed(GpuClockOffsetSettings? value) =>
        value is not null
        && IsWellFormed(value.CoreMegahertz, value.MemoryMegahertz);

    private static bool IsWellFormed(int coreMegahertz, int memoryMegahertz) =>
        coreMegahertz is
            >= MinimumAbsoluteOffsetMegahertz and <= MaximumAbsoluteOffsetMegahertz
        && memoryMegahertz is
            >= MinimumAbsoluteOffsetMegahertz and <= MaximumAbsoluteOffsetMegahertz;
}

public sealed record GpuClockTuningSettings(
    bool Enabled,
    GpuClockOffsetSettings Offsets)
{
    public GpuClockOffsetSettings EffectiveOffsets => Enabled
        ? Offsets
        : GpuClockOffsetSettings.Default;

    public static GpuClockTuningSettings Disabled { get; } = new(
        Enabled: false,
        GpuClockOffsetSettings.Default);

    public static bool IsWellFormed(GpuClockTuningSettings? value) =>
        value is not null
        && GpuClockOffsetSettings.IsWellFormed(value.Offsets);
}

public sealed record CustomPerformanceSettings
{
    public CustomPerformanceSettings(
        CustomPerformanceLevel cpu,
        CustomPerformanceLevel gpu)
    {
        if (!IsWellFormed(cpu, gpu))
        {
            throw new ArgumentException(
                "Custom performance levels are invalid.");
        }

        Cpu = cpu;
        Gpu = gpu;
    }

    public CustomPerformanceLevel Cpu { get; }

    public CustomPerformanceLevel Gpu { get; }

    // Separate Custom-mode fan flag, admitted only by an exact model capability.
    // Legacy profiles and IPC frames deserialize to false.
    public bool MaximumFans { get; init; }

    public static CustomPerformanceSettings Default { get; } = new(
        CustomPerformanceLevel.Medium,
        CustomPerformanceLevel.High);

    // Retained for backward-compatible profile and IPC migration. New code
    // stores GPU tuning beside the power preset on PowerProfile.
    public GpuClockOffsetSettings? GpuClockOffsets { get; init; }

    public static bool IsWellFormed(CustomPerformanceSettings? value) =>
        value is not null
        && IsWellFormed(value.Cpu, value.Gpu)
        && (value.GpuClockOffsets is null
            || GpuClockOffsetSettings.IsWellFormed(value.GpuClockOffsets));

    private static bool IsWellFormed(
        CustomPerformanceLevel cpu,
        CustomPerformanceLevel gpu) =>
        Enum.IsDefined(cpu) && Enum.IsDefined(gpu);

    /// <summary>Whether a saved document holds GPU Boost, which profile schema 29, override schema 11 and export schema 20 add.</summary>
    public static bool ContainsGpuBoost(JsonElement element)
    {
        try
        {
            return FindsGpuBoost(element);
        }
        catch (InvalidOperationException exception)
        {
            // JsonElement reports undecodable text, such as an unpaired surrogate, only when it
            // is read. Callers recover from JsonException, as for any other malformed document.
            throw new JsonException("The document contains undecodable text.", exception);
        }
    }

    private static bool FindsGpuBoost(JsonElement element) => element.ValueKind switch
    {
        JsonValueKind.Object => element.EnumerateObject().Any(property =>
            string.Equals(property.Name, "customPerformance", StringComparison.OrdinalIgnoreCase)
                && property.Value.ValueKind == JsonValueKind.Object
                && property.Value.EnumerateObject().Any(level =>
                    string.Equals(level.Name, "gpu", StringComparison.OrdinalIgnoreCase) && IsBoost(level.Value))
            || FindsGpuBoost(property.Value)),
        JsonValueKind.Array => element.EnumerateArray().Any(FindsGpuBoost),
        _ => false,
    };

    private static bool IsBoost(JsonElement value) => value.ValueKind switch
    {
        JsonValueKind.Number => value.TryGetInt32(out int number) && number == (int)CustomPerformanceLevel.Boost,
        JsonValueKind.String => string.Equals(value.GetString(), nameof(CustomPerformanceLevel.Boost), StringComparison.OrdinalIgnoreCase),
        _ => false,
    };
}

public enum FanMode
{
    Automatic,
    Fixed,
    ManualCurve,

    // Kept for profiles written before adjustable fixed speed was added.
    // It is equivalent to Fixed at 5,400 RPM.
    Maximum,

    // Operational state only; selected through the Battery Saver preference.
    Stop,
}

public sealed record FanCurvePoint
{
    public FanCurvePoint(int temperatureCelsius, int speedRpm)
    {
        if (temperatureCelsius is < 20 or > 100)
        {
            throw new ArgumentOutOfRangeException(
                nameof(temperatureCelsius),
                temperatureCelsius,
                "Fan-curve temperature must be from 20 to 100 degrees Celsius.");
        }

        FanControlSettings.ValidateSpeed(speedRpm, nameof(speedRpm));
        TemperatureCelsius = temperatureCelsius;
        SpeedRpm = speedRpm;
    }

    public int TemperatureCelsius { get; }

    public int SpeedRpm { get; }
}

public sealed class ManualFanCurve : IEquatable<ManualFanCurve>
{
    public ManualFanCurve(
        IReadOnlyList<FanCurvePoint> cpu,
        IReadOnlyList<FanCurvePoint> gpu,
        bool useHigherTemperatureForBoth)
    {
        Cpu = ValidateCurve(cpu, nameof(cpu));
        Gpu = ValidateCurve(gpu, nameof(gpu));
        UseHigherTemperatureForBoth = useHigherTemperatureForBoth;
    }

    public IReadOnlyList<FanCurvePoint> Cpu { get; }

    public IReadOnlyList<FanCurvePoint> Gpu { get; }

    public bool UseHigherTemperatureForBoth { get; }

    public static ManualFanCurve Default { get; } = new(
        [
            new(40, 2000),
            new(50, 2100),
            new(60, 2600),
            new(70, 3400),
            new(80, 4400),
            new(90, 5400),
        ],
        [
            new(35, 2000),
            new(45, 2100),
            new(55, 2700),
            new(65, 3600),
            new(75, 4500),
            new(85, 5400),
        ],
        useHigherTemperatureForBoth: true);

    public int InterpolateCpu(int temperatureCelsius) =>
        Interpolate(Cpu, temperatureCelsius);

    public int InterpolateGpu(int temperatureCelsius) =>
        Interpolate(Gpu, temperatureCelsius);

    public bool Equals(ManualFanCurve? other) =>
        other is not null
        && UseHigherTemperatureForBoth == other.UseHigherTemperatureForBoth
        && Cpu.SequenceEqual(other.Cpu)
        && Gpu.SequenceEqual(other.Gpu);

    public override bool Equals(object? obj) => Equals(obj as ManualFanCurve);

    public override int GetHashCode()
    {
        var hash = new HashCode();
        hash.Add(UseHigherTemperatureForBoth);
        foreach (FanCurvePoint point in Cpu)
        {
            hash.Add(point);
        }
        foreach (FanCurvePoint point in Gpu)
        {
            hash.Add(point);
        }
        return hash.ToHashCode();
    }

    private static IReadOnlyList<FanCurvePoint> ValidateCurve(
        IReadOnlyList<FanCurvePoint>? points,
        string parameterName)
    {
        if (points is null || points.Count is < 2 or > 10)
        {
            throw new ArgumentException(
                "A fan curve must contain from 2 to 10 points.",
                parameterName);
        }

        var copy = points.ToArray();
        for (int index = 0; index < copy.Length; index++)
        {
            ArgumentNullException.ThrowIfNull(copy[index]);
            if (index > 0
                && (copy[index].TemperatureCelsius <= copy[index - 1].TemperatureCelsius
                    || copy[index].SpeedRpm < copy[index - 1].SpeedRpm))
            {
                throw new ArgumentException(
                    "Fan-curve temperatures must increase and speed must not decrease.",
                    parameterName);
            }
        }

        return copy;
    }

    private static int Interpolate(
        IReadOnlyList<FanCurvePoint> points,
        int temperatureCelsius)
    {
        if (temperatureCelsius <= points[0].TemperatureCelsius)
        {
            return points[0].SpeedRpm;
        }

        for (int index = 1; index < points.Count; index++)
        {
            FanCurvePoint upper = points[index];
            if (temperatureCelsius <= upper.TemperatureCelsius)
            {
                FanCurvePoint lower = points[index - 1];
                double position = (double)(temperatureCelsius - lower.TemperatureCelsius)
                    / (upper.TemperatureCelsius - lower.TemperatureCelsius);
                int interpolated = lower.SpeedRpm
                    + (int)Math.Round((upper.SpeedRpm - lower.SpeedRpm) * position);
                return FanControlSettings.QuantizeSpeed(interpolated);
            }
        }

        return points[^1].SpeedRpm;
    }
}

public sealed record FanControlSettings
{
    public const int MinimumSpeedRpm = 2000;
    // Preserve the standard range and legacy Maximum target independently of
    // the largest value representable by an exact-model capability.
    public const int MaximumSpeedRpm = 5400;
    public const int MaximumSupportedSpeedRpm = 5500;
    public const int SpeedStepRpm = 100;

    public FanControlSettings(
        FanMode mode,
        int fixedSpeedRpm,
        ManualFanCurve manualCurve)
    {
        if (!Enum.IsDefined(mode))
        {
            throw new ArgumentOutOfRangeException(nameof(mode));
        }

        ValidateSpeed(fixedSpeedRpm, nameof(fixedSpeedRpm));
        ManualCurve = manualCurve ?? throw new ArgumentNullException(nameof(manualCurve));
        Mode = mode;
        FixedSpeedRpm = mode == FanMode.Maximum ? MaximumSpeedRpm : fixedSpeedRpm;
    }

    public FanMode Mode { get; }

    public int FixedSpeedRpm { get; }

    public ManualFanCurve ManualCurve { get; }

    public static FanControlSettings Default { get; } = new(
        FanMode.Automatic,
        3700,
        ManualFanCurve.Default);

    public static FanControlSettings FromLegacy(FanMode mode) => new(
        mode,
        mode == FanMode.Maximum ? MaximumSpeedRpm : Default.FixedSpeedRpm,
        Default.ManualCurve);

    public static int QuantizeSpeed(int speedRpm) => Math.Clamp(
        (int)Math.Round(
            speedRpm / (double)SpeedStepRpm,
            MidpointRounding.AwayFromZero) * SpeedStepRpm,
        MinimumSpeedRpm,
        MaximumSupportedSpeedRpm);

    internal static void ValidateSpeed(int speedRpm, string parameterName)
    {
        if (speedRpm is < MinimumSpeedRpm or > MaximumSupportedSpeedRpm
            || speedRpm % SpeedStepRpm != 0)
        {
            throw new ArgumentOutOfRangeException(
                parameterName,
                speedRpm,
                $"Fan speed must be from {MinimumSpeedRpm} to {MaximumSupportedSpeedRpm} RPM in {SpeedStepRpm} RPM steps.");
        }
    }
}

public enum LightingEffect
{
    Off,
    Static,
    Spectrum,
    Breathing,
    Reactive,
    Tidal,
    Starlight,
    Wave,
    Wheel,
    Ripple,
    AmbientAwareness,
    AudioMeter,
    Fire,
    Sequence,
}

public enum AmbientAwarenessRegion
{
    Full,
    Left,
    Top,
    Right,
    Bottom,
}

public enum LightingDirection
{
    Leftward,
    Rightward,
}

public enum LightingRotationDirection
{
    Clockwise,
    Counterclockwise,
}

public enum LogoLightingMode
{
    Static,
    Breathing,
    Off,
}

/// <summary>
/// The host-rendered lighting effect currently owned by the running OpenBlade
/// service. This is separate from desired profile state because PID 02E0 cannot
/// report its active matrix effect.
/// </summary>
public enum LightingRendererOwnershipState
{
    None,
    Static,
    Spectrum,
    Breathing,
    Reactive,
    Tidal,
    Starlight,
    Wave,
    Wheel,
    Faulted,
    Ripple,
    AmbientAwareness,
    AudioMeter,
    Fire,
    Sequence,
}

public enum KeyboardBrightnessDirection
{
    Decrease,
    Increase,
}

public readonly record struct RgbColor(byte Red, byte Green, byte Blue);

/// <summary>Only the requested independent fields are changed; null leaves a field alone.</summary>
public sealed record IndependentLightingSettings(byte? Brightness = null, LogoLightingMode? LogoMode = null,
    bool? VaporChamberLightingEnabled = null, bool? TouchpadStatusIndicatorEnabled = null)
{
    [System.Text.Json.Serialization.JsonIgnore]
    public bool IsWellFormed => (Brightness.HasValue || LogoMode.HasValue
            || VaporChamberLightingEnabled.HasValue || TouchpadStatusIndicatorEnabled.HasValue)
        && Brightness is not > 100
        && (LogoMode is null || Enum.IsDefined(LogoMode.Value));
}

public sealed record LightingSettings(
    LightingEffect Effect,
    RgbColor Color,
    byte Brightness)
{
    // Optional so profiles and IPC messages written before effect-specific
    // parameters were introduced remain readable without migration.
    public LightingEffectParameters? Parameters { get; init; }

    // Null keeps profiles written before logo control support non-destructive:
    // OpenBlade leaves the firmware-persistent lid logo setting unchanged until
    // the user explicitly chooses a mode.
    public LogoLightingMode? LogoMode { get; init; }

    // Null preserves old profiles without opting in to independent mutations.
    // Effect remains saved intent; it is never synthesized as confirmed state.
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public IndependentLightingSettings? IndependentControls { get; init; }

    // Explicit full-effect intent on a backend that also supports independent
    // fields. Missing keeps older unmanaged wrappers non-destructive. This is
    // user intent, never a value reported or confirmed by firmware.
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingDefault)]
    public bool ControlsKeyboardEffect { get; init; }
}

public sealed record PowerProfile(
    PerformancePreset Performance,
    FanMode Fans,
    LightingSettings Lighting,
    DisplayProfileSettings? Display = null)
{
    // Base battery preference; ordinary and application fan intent stays intact.
    public bool StopFansInBatterySaver { get; init; }

    // Retained while another preset is selected so switching back to Custom
    // restores the user's last valid CPU/GPU pair.
    public CustomPerformanceSettings? CustomPerformance { get; init; }

    // Null leaves NVIDIA clock state unmanaged. A non-null setting opts this
    // profile into independent GPU tuning for any admitted power preset.
    public GpuClockTuningSettings? GpuClockTuning { get; init; }

    // Optional for JSON compatibility with profiles written before adjustable
    // fixed speed and manual curves were introduced.
    public FanControlSettings? FanControl { get; init; }

    // Optional so schema 4 profiles remain readable. Profile normalization
    // fills this from the former ProfileSet-wide policy during migration.
    public LightingPowerPolicy? LightingPowerPolicy { get; init; }

    // Optional so profiles written before laptop-behavior synchronization
    // remain non-destructive. Null fields are deliberately left unchanged
    // until the user saves a value for that power source.
    public LaptopBehaviorProfileSettings? LaptopBehavior { get; init; }

    // Nullable only while reading profiles written before per-power-source
    // battery protection was introduced. Persisted current-schema profiles are
    // normalized and validated with an explicit value.
    public bool? BatteryProtectionEnabled { get; init; }

    // Null leaves THX audio unmanaged. Configured profiles persist semantic
    // presets and gain vectors only; native profile identifiers are resolved
    // by the exact-model Session Agent backend.
    public ThxAudioProfileSettings? ThxAudio { get; init; }

    // Null uses the settings saved on the cooling pad page. A profile changes a
    // pad only while the user has OpenBlade controlling it.
    [System.Text.Json.Serialization.JsonIgnore(Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public CoolingPadSettings? CoolingPad { get; init; }

    // Retained only to deserialize profile schemas that stored Windows power
    // mode by power source. Current schemas clear this after migrating the
    // value into ProfileSet.WindowsPowerModes.
    [System.Text.Json.Serialization.JsonIgnore(
        Condition = System.Text.Json.Serialization.JsonIgnoreCondition.WhenWritingNull)]
    public WindowsPowerMode? WindowsPowerMode { get; init; }

    [System.Text.Json.Serialization.JsonIgnore]
    public LightingPowerPolicy EffectiveLightingPowerPolicy =>
        LightingPowerPolicy ?? OpenBlade.Contracts.LightingPowerPolicy.Disabled;

    [System.Text.Json.Serialization.JsonIgnore]
    public LaptopBehaviorProfileSettings EffectiveLaptopBehavior =>
        LaptopBehavior ?? LaptopBehaviorProfileSettings.Unconfigured();

    [System.Text.Json.Serialization.JsonIgnore]
    public bool EffectiveBatteryProtectionEnabled =>
        BatteryProtectionEnabled ?? true;
}

public sealed record LaptopBehaviorProfileSettings(
    bool? StartupAnimationEnabled,
    FunctionKeyPrimaryMode? FunctionKeyPrimary,
    bool? GamingModeEnabled)
{
    // Optional for compatibility with profiles written before host-side Gaming
    // mode key blocking was configurable.
    public GamingModeKeyPolicy? GamingModeKeyPolicy { get; init; }

    [System.Text.Json.Serialization.JsonIgnore]
    public GamingModeKeyPolicy EffectiveGamingModeKeyPolicy =>
        GamingModeKeyPolicy ?? OpenBlade.Contracts.GamingModeKeyPolicy.Disabled;

    public bool IsConfigured =>
        StartupAnimationEnabled.HasValue
        || FunctionKeyPrimary.HasValue
        || GamingModeEnabled.HasValue
        || GamingModeKeyPolicy is not null;

    public static LaptopBehaviorProfileSettings Unconfigured() =>
        new(null, null, null);
}

public sealed record GamingModeKeyPolicy(bool BlockWindowsKey, bool BlockAltTab)
{
    public static GamingModeKeyPolicy Disabled { get; } = new(false, false);
}

public sealed record LightingPowerPolicy
{
    public LightingPowerPolicy(
        bool turnOffWhenDisplayTurnsOff,
        int? idleTimeoutMinutes)
    {
        if (idleTimeoutMinutes is < 1 or > 60)
        {
            throw new ArgumentOutOfRangeException(
                nameof(idleTimeoutMinutes),
                idleTimeoutMinutes,
                "Lighting idle timeout must be from 1 to 60 minutes.");
        }

        TurnOffWhenDisplayTurnsOff = turnOffWhenDisplayTurnsOff;
        IdleTimeoutMinutes = idleTimeoutMinutes;
    }

    public bool TurnOffWhenDisplayTurnsOff { get; }

    public int? IdleTimeoutMinutes { get; }

    public static LightingPowerPolicy Disabled { get; } = new(false, null);
}

public enum LightingSuppressionReason
{
    DisplayOff,
    UserIdle,
}

public sealed record DisplayProfileSettings(
    string? RefreshRateKey,
    bool? HdrEnabled,
    string? ColorProfileKey)
{
    public byte? BrightnessPercent { get; init; }

    public bool IsConfigured =>
        RefreshRateKey is not null || HdrEnabled.HasValue || ColorProfileKey is not null
        || BrightnessPercent.HasValue;

    public static DisplayProfileSettings Unconfigured() => new(null, null, null);
}

public sealed record BatteryPolicy
{
    public BatteryPolicy(int chargeLimitPercent)
    {
        if (chargeLimitPercent is < 50 or > 99)
        {
            throw new ArgumentOutOfRangeException(
                nameof(chargeLimitPercent),
                chargeLimitPercent,
                "Enabled charge limits must be from 50 to 99 percent. No limit is represented by protection off.");
        }

        ChargeLimitPercent = chargeLimitPercent;
    }

    public int ChargeLimitPercent { get; }

    public static BatteryPolicy Create(int chargeLimitPercent) => new(chargeLimitPercent);
}

public sealed record DesiredBatteryState
{
    public DesiredBatteryState(
        BatteryPolicy configuredPolicy,
        bool protectionEnabled,
        bool temporaryFullCharge)
    {
        ConfiguredPolicy = configuredPolicy
            ?? throw new ArgumentNullException(nameof(configuredPolicy));
        if (!protectionEnabled && temporaryFullCharge)
        {
            throw new ArgumentException(
                "Protection off and temporary full charge cannot both be active.");
        }

        ProtectionEnabled = protectionEnabled;
        TemporaryFullCharge = temporaryFullCharge;
    }

    public BatteryPolicy ConfiguredPolicy { get; }

    public bool ProtectionEnabled { get; }

    public bool TemporaryFullCharge { get; }
}

public sealed record ConfirmedBatteryState
{
    public ConfirmedBatteryState(
        bool protectionEnabled,
        int? chargeLimitPercent,
        bool? temporaryFullCharge)
    {
        if (protectionEnabled != chargeLimitPercent.HasValue)
        {
            throw new ArgumentException(
                "Enabled protection requires one exact limit; disabled protection requires none.");
        }

        if (chargeLimitPercent.HasValue)
        {
            _ = BatteryPolicy.Create(chargeLimitPercent.Value);
        }

        if (!protectionEnabled && temporaryFullCharge is true)
        {
            throw new ArgumentException(
                "Protection off is distinct from temporary full charge.");
        }

        ProtectionEnabled = protectionEnabled;
        ChargeLimitPercent = chargeLimitPercent;
        TemporaryFullCharge = temporaryFullCharge;
    }

    public bool ProtectionEnabled { get; }

    public int? ChargeLimitPercent { get; }

    public bool? TemporaryFullCharge { get; }
}

public sealed record ProfileSet(
    PowerProfile PluggedIn,
    PowerProfile Battery,
    PowerProfile UsbC,
    BatteryPolicy BatteryPolicy,
    LightingPowerPolicy? LightingPowerPolicy = null)
{
    public IReadOnlyList<ApplicationProfileDefinition> ApplicationProfiles { get; init; } = [];

    public bool Equals(ProfileSet? other) => ReferenceEquals(this, other)
        || other is not null
            && PluggedIn == other.PluggedIn
            && Battery == other.Battery
            && UsbC == other.UsbC
            && BatteryPolicy == other.BatteryPolicy
            && LightingPowerPolicy == other.LightingPowerPolicy
            && WindowsPowerModes == other.WindowsPowerModes
            && ApplicationProfiles.SequenceEqual(other.ApplicationProfiles);

    public override int GetHashCode()
    {
        var hash = new HashCode();
        hash.Add(PluggedIn);
        hash.Add(Battery);
        hash.Add(UsbC);
        hash.Add(BatteryPolicy);
        hash.Add(LightingPowerPolicy);
        hash.Add(WindowsPowerModes);
        foreach (ApplicationProfileDefinition profile in ApplicationProfiles)
        {
            hash.Add(profile);
        }

        return hash.ToHashCode();
    }

    // The Session Agent applies the configured association because Windows
    // power mode is scoped to the interactive user rather than LocalSystem.
    public WindowsPowerModeAssociations WindowsPowerModes { get; init; } =
        WindowsPowerModeAssociations.LeaveUnchanged;

    // Retained only as the schema 4 migration source. New documents store the
    // policy on each PowerProfile and normalize this property to null.
    [System.Text.Json.Serialization.JsonIgnore]
    public LightingPowerPolicy LegacyLightingPowerPolicy =>
        LightingPowerPolicy ?? OpenBlade.Contracts.LightingPowerPolicy.Disabled;

    public PowerProfile ForPowerSource(PowerSource source) => source switch
    {
        PowerSource.PluggedIn => PluggedIn,
        PowerSource.Battery => Battery,
        PowerSource.UsbC => UsbC,
        _ => throw new ArgumentOutOfRangeException(nameof(source)),
    };

    public LightingPowerPolicy LightingPowerPolicyFor(PowerSource source) => source switch
    {
        PowerSource.PluggedIn => PluggedIn.EffectiveLightingPowerPolicy,
        PowerSource.Battery => Battery.EffectiveLightingPowerPolicy,
        PowerSource.UsbC => UsbC.EffectiveLightingPowerPolicy,
        PowerSource.ExternalUnknown => OpenBlade.Contracts.LightingPowerPolicy.Disabled,
        _ => OpenBlade.Contracts.LightingPowerPolicy.Disabled,
    };
}

public static class ProfileDefaults
{
    private static readonly LightingSettings LightingOff = LightingSettingsFactory.Off();

    public static ProfileSet CreateSafeDefaults() => new(
        new PowerProfile(
            PerformancePreset.Balanced,
            FanMode.Automatic,
            LightingOff,
            DisplayProfileSettings.Unconfigured())
        {
            CustomPerformance = CustomPerformanceSettings.Default,
            LightingPowerPolicy = OpenBlade.Contracts.LightingPowerPolicy.Disabled,
            BatteryProtectionEnabled = true,
        },
        new PowerProfile(
            PerformancePreset.BatterySaver,
            FanMode.Automatic,
            LightingOff,
            DisplayProfileSettings.Unconfigured())
        {
            LightingPowerPolicy = OpenBlade.Contracts.LightingPowerPolicy.Disabled,
            BatteryProtectionEnabled = true,
        },
        new PowerProfile(
            PerformancePreset.Balanced,
            FanMode.Automatic,
            LightingOff,
            DisplayProfileSettings.Unconfigured())
        {
            LightingPowerPolicy = OpenBlade.Contracts.LightingPowerPolicy.Disabled,
            BatteryProtectionEnabled = true,
        },
        BatteryPolicy.Create(80));
}
