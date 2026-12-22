using OpenBlade.Contracts;

namespace OpenBlade.Service;

public readonly record struct PerformanceFanCombination(
    PerformancePreset Performance,
    FanMode Fans);

public sealed class ProfileValidationPolicy
{
    public ProfileValidationPolicy(
        IReadOnlySet<PerformanceFanCombination> supportedPerformanceFanCombinations,
        IReadOnlySet<LightingEffect> supportedLightingEffects,
        CustomPerformanceCapabilities? customPerformance = null,
        FanSpeedRange? fanSpeedRange = null,
        string? keyboardLightingLayoutId = null,
        bool supportsBreathingColorSelection = true,
        bool supportsWaveDirectionSelection = true,
        IReadOnlySet<BreathingColorMode>? supportedBreathingColorModes = null,
        IReadOnlyDictionary<PerformancePreset, FanSpeedRange>?
            fanSpeedRangesByPerformancePreset = null)
    {
        ArgumentNullException.ThrowIfNull(supportedPerformanceFanCombinations);
        ArgumentNullException.ThrowIfNull(supportedLightingEffects);
        SupportedPerformanceFanCombinations =
            new HashSet<PerformanceFanCombination>(supportedPerformanceFanCombinations);
        SupportedFanModes = SupportedPerformanceFanCombinations.Select(pair => pair.Fans).ToHashSet();
        SupportedLightingEffects = new HashSet<LightingEffect>(supportedLightingEffects);
        CustomPerformance = customPerformance is null
            ? null
            : new CustomPerformanceCapabilities(
                new HashSet<CustomPerformanceCombination>(
                    customPerformance.AllowedCombinations))
            {
                SupportsMaximumFans = customPerformance.SupportsMaximumFans,
            };
        FanSpeedRange = fanSpeedRange;
        FanSpeedRangesByPerformancePreset = fanSpeedRangesByPerformancePreset is null
            ? new Dictionary<PerformancePreset, FanSpeedRange>()
            : new Dictionary<PerformancePreset, FanSpeedRange>(
                fanSpeedRangesByPerformancePreset);
        KeyboardLightingLayoutId = keyboardLightingLayoutId;
        SupportsBreathingColorSelection = supportsBreathingColorSelection;
        SupportedBreathingColorModes = supportedBreathingColorModes is null
            ? supportsBreathingColorSelection
                ? Enum.GetValues<BreathingColorMode>().ToHashSet()
                : new HashSet<BreathingColorMode> { BreathingColorMode.Random }
            : new HashSet<BreathingColorMode>(supportedBreathingColorModes);
        SupportsWaveDirectionSelection = supportsWaveDirectionSelection;
    }

    public IReadOnlySet<PerformanceFanCombination> SupportedPerformanceFanCombinations { get; }

    public IReadOnlySet<FanMode> SupportedFanModes { get; init; }

    public bool ManualFanCurveRequiresFullPower { get; init; }

    internal bool SupportsManualFansOnLimitedPower { get; init; } = true;

    internal IReadOnlySet<PerformancePreset>? SupportedPerformancePresets { get; init; }

    public IReadOnlySet<LightingEffect> SupportedLightingEffects { get; }

    public bool SupportsIndependentLightingControls { get; init; }
    public bool SupportsVaporChamberLighting { get; init; }
    public bool SupportsTouchpadStatusIndicator { get; init; }

    public CustomPerformanceCapabilities? CustomPerformance { get; }

    public FanSpeedRange? FanSpeedRange { get; }

    public IReadOnlyDictionary<PerformancePreset, FanSpeedRange>
        FanSpeedRangesByPerformancePreset
    { get; }

    public FanSpeedRange? GetFanSpeedRange(PerformancePreset performance) =>
        FanSpeedRangesByPerformancePreset.Count == 0
            ? FanSpeedRange
            : FanSpeedRangesByPerformancePreset.TryGetValue(
                performance,
                out FanSpeedRange? range)
                ? range
                : null;

    public string? KeyboardLightingLayoutId { get; }

    public bool SupportsBreathingColorSelection { get; }

    public IReadOnlySet<BreathingColorMode> SupportedBreathingColorModes { get; }

    public bool SupportsWaveDirectionSelection { get; }

    public static ProfileValidationPolicy CreateUnverifiedSafeDefaults() => new(
        new HashSet<PerformanceFanCombination>
        {
            new(PerformancePreset.Balanced, FanMode.Automatic),
            new(PerformancePreset.Silent, FanMode.Automatic),
            new(PerformancePreset.Performance, FanMode.Automatic),
            new(PerformancePreset.Turbo, FanMode.Automatic),
            new(PerformancePreset.MaximumPower, FanMode.Automatic),
            new(PerformancePreset.Gaming, FanMode.Automatic),
            new(PerformancePreset.Creator, FanMode.Automatic),
            new(PerformancePreset.Custom, FanMode.Automatic),
            new(PerformancePreset.Balanced, FanMode.Maximum),
            new(PerformancePreset.Balanced, FanMode.Fixed),
            new(PerformancePreset.Balanced, FanMode.ManualCurve),
            new(PerformancePreset.Silent, FanMode.Maximum),
            new(PerformancePreset.Silent, FanMode.Fixed),
            new(PerformancePreset.Silent, FanMode.ManualCurve),
            new(PerformancePreset.Performance, FanMode.Maximum),
            new(PerformancePreset.Performance, FanMode.Fixed),
            new(PerformancePreset.Performance, FanMode.ManualCurve),
            new(PerformancePreset.Custom, FanMode.Maximum),
            new(PerformancePreset.Custom, FanMode.Fixed),
            new(PerformancePreset.Custom, FanMode.ManualCurve),
            new(PerformancePreset.BatterySaver, FanMode.Automatic),
            new(PerformancePreset.BatterySaver, FanMode.Maximum),
            new(PerformancePreset.BatterySaver, FanMode.Fixed),
            new(PerformancePreset.BatteryBalanced, FanMode.Automatic),
            new(PerformancePreset.BatteryBalanced, FanMode.Maximum),
            new(PerformancePreset.BatteryBalanced, FanMode.Fixed),
        },
        new HashSet<LightingEffect> { LightingEffect.Off },
        // Offline storage validates intent structurally, including capabilities
        // from a temporarily unavailable model. It never supplies write authority.
        new CustomPerformanceCapabilities(
            (from cpu in Enum.GetValues<CustomPerformanceLevel>()
             from gpu in Enum.GetValues<CustomPerformanceLevel>()
             select new CustomPerformanceCombination(cpu, gpu)).ToHashSet())
        {
            SupportsMaximumFans = true,
        });

    public static ProfileValidationPolicy CreateForDeviceCapabilities(
        DeviceCapabilities batteryCapabilities,
        DeviceCapabilities lightingCapabilities)
    {
        ArgumentNullException.ThrowIfNull(batteryCapabilities);
        ArgumentNullException.ThrowIfNull(lightingCapabilities);
        ProfileValidationPolicy safeDefaults = CreateUnverifiedSafeDefaults();
        var supportedLightingEffects = new HashSet<LightingEffect>
        {
            LightingEffect.Off,
        };
        supportedLightingEffects.UnionWith(
            lightingCapabilities.LightingEffects.Where(Enum.IsDefined));
        return new ProfileValidationPolicy(
            safeDefaults.SupportedPerformanceFanCombinations.Where(pair =>
                pair.Fans != FanMode.ManualCurve
                || ManualFanCurveCapabilityPolicy.SupportsPreset(batteryCapabilities, pair.Performance)).ToHashSet(),
            supportedLightingEffects,
            batteryCapabilities.CustomPerformance
                ?? new CustomPerformanceCapabilities(new HashSet<CustomPerformanceCombination>()),
            batteryCapabilities.FanSpeedRange,
            lightingCapabilities.KeyboardLightingLayoutId,
            lightingCapabilities.SupportsBreathingColorSelection,
            lightingCapabilities.SupportsWaveDirectionSelection,
            lightingCapabilities.SupportedBreathingColorModes,
            batteryCapabilities.FanSpeedRangesByPerformancePreset)
        {
            SupportsIndependentLightingControls = lightingCapabilities.SupportsIndependentLightingControls,
            SupportsVaporChamberLighting = lightingCapabilities.SupportsVaporChamberLighting,
            SupportsTouchpadStatusIndicator = lightingCapabilities.SupportsTouchpadStatusIndicator,
            SupportedFanModes = new HashSet<FanMode>(batteryCapabilities.FanModes),
            ManualFanCurveRequiresFullPower = batteryCapabilities.ReportsPerformanceWithManualFans,
            SupportsManualFansOnLimitedPower = batteryCapabilities.SupportsManualFansOnLimitedPower,
            SupportedPerformancePresets = new HashSet<PerformancePreset>(batteryCapabilities.PerformancePresets),
        };
    }
}

public sealed class ProfileSetValidator(ProfileValidationPolicy policy)
{
    private static readonly RgbColor NeutralColor = new(0, 0, 0);
    private static readonly ProfileSetValidator StoredThermalValidator = new(new ProfileValidationPolicy(
        (from performance in Enum.GetValues<PerformancePreset>()
         from fans in Enum.GetValues<FanMode>()
         where fans != FanMode.Stop
         select new PerformanceFanCombination(performance, fans)).ToHashSet(),
        new HashSet<LightingEffect> { LightingEffect.Off }));
    private readonly ProfileValidationPolicy validationPolicy =
        policy ?? throw new ArgumentNullException(nameof(policy));
    private Func<IReadOnlyList<DeviceCapabilities>>? possibleCapabilities;

    public static ProfileSetValidator CreateUnverifiedSafeDefaults() =>
        new(ProfileValidationPolicy.CreateUnverifiedSafeDefaults());

    public static ProfileSetValidator CreateForDeviceCapabilities(
        DeviceCapabilities capabilities) =>
        CreateForDeviceCapabilities(capabilities, capabilities);

    public static ProfileSetValidator CreateForLightingCapabilities(
        DeviceCapabilities capabilities) =>
        CreateForDeviceCapabilities(capabilities);

    public static ProfileSetValidator CreateForDeviceCapabilities(
        DeviceCapabilities batteryCapabilities,
        DeviceCapabilities lightingCapabilities) =>
        new(ProfileValidationPolicy.CreateForDeviceCapabilities(
            batteryCapabilities,
            lightingCapabilities));

    // For a laptop whose exact model is not known yet. Settings that any of its
    // possible models accepts are valid, so a USB device that arrives late cannot
    // discard a saved profile. Device writes keep their own exact-model admission.
    internal static ProfileSetValidator CreateForAnyDeviceCapabilities(
        Func<IReadOnlyList<DeviceCapabilities>> possibleCapabilities) =>
        new(ProfileValidationPolicy.CreateUnverifiedSafeDefaults()) { possibleCapabilities = possibleCapabilities };

    private bool IsValidForAPossibleModel(Action<ProfileSetValidator> validate)
    {
        if (possibleCapabilities is null)
        {
            return false;
        }
        InvalidDataException? failure = null;
        foreach (DeviceCapabilities capabilities in possibleCapabilities())
        {
            try
            {
                validate(CreateForDeviceCapabilities(capabilities));
                return true;
            }
            catch (InvalidDataException exception)
            {
                failure ??= exception;
            }
        }
        throw failure ?? Invalid("No possible laptop model is known.");
    }

    public void Validate(ProfileSet profiles)
        => ValidateCore(profiles, validateCustomCapabilities: true);

    // Persisted thermal intent is structural data, not hardware admission.
    // Current capability and power restrictions apply when thermal intent changes
    // or executes, so an unrelated edit never discards an older supported schema.
    internal void ValidateStoredCustomIntent(ProfileSet profiles)
        => ValidateCore(profiles, validateCustomCapabilities: false);

    internal void ValidateChangedThermalIntent(ProfileSet requested, ProfileSet saved)
    {
        if (IsValidForAPossibleModel(validator => validator.ValidateChangedThermalIntent(requested, saved)))
        {
            return;
        }
        foreach (PowerSource source in new[] { PowerSource.PluggedIn, PowerSource.Battery, PowerSource.UsbC })
        {
            PowerProfile next = ProfileForSource(requested, source);
            PowerProfile prior = ProfileForSource(saved, source);
            ValidateChangedThermalProfile(next, prior, source, force: false);
            foreach (ApplicationProfileDefinition application in requested.ApplicationProfiles)
            {
                ApplicationPowerProfileOverride? nextOverride = application.Overrides.ForPowerSource(source);
                if (nextOverride is null)
                {
                    continue;
                }
                ApplicationProfileDefinition? savedApplication = saved.ApplicationProfiles
                    .FirstOrDefault(item => item.Id == application.Id);
                ApplicationPowerProfileOverride? priorOverride = savedApplication?.Overrides.ForPowerSource(source);
                bool explicitThermalChanged = nextOverride.Performance != priorOverride?.Performance
                    || nextOverride.Fans != priorOverride?.Fans
                    || nextOverride.FanControl != priorOverride?.FanControl
                    || nextOverride.CustomPerformance != priorOverride?.CustomPerformance;
                PowerProfile resolved = ApplicationProfileResolution.Apply(next, nextOverride);
                if (nextOverride.CustomPerformance is { } explicitCustom
                    && explicitCustom != priorOverride?.CustomPerformance)
                {
                    ValidateCustomPerformance(resolved with { CustomPerformance = explicitCustom },
                        "changed application", validateCapabilities: true);
                }
                ValidateChangedThermalProfile(
                    resolved,
                    priorOverride is null ? prior : ApplicationProfileResolution.Apply(prior, priorOverride),
                    source, explicitThermalChanged);
            }
        }
    }

    private void ValidateChangedThermalProfile(PowerProfile requested, PowerProfile saved, PowerSource source, bool force)
    {
        if (!force && ThermalIntentEquals(requested, saved))
        {
            return;
        }
        ValidatePerformanceFanCombination(requested.Performance, requested.Fans, source);
        ValidateFanControl(requested, "changed");
        ValidateCustomPerformance(requested with
        {
            CustomPerformance = requested.Performance == PerformancePreset.Custom
                || requested.CustomPerformance != saved.CustomPerformance ? requested.CustomPerformance : null,
        }, "changed", validateCapabilities: true);
    }

    private static bool ThermalIntentEquals(PowerProfile first, PowerProfile second) =>
        first.Performance == second.Performance && first.Fans == second.Fans
        && first.FanControl == second.FanControl && first.CustomPerformance == second.CustomPerformance;

    private static PowerProfile ProfileForSource(ProfileSet profiles, PowerSource source) => source switch
    {
        PowerSource.PluggedIn => profiles.PluggedIn,
        PowerSource.Battery => profiles.Battery,
        PowerSource.UsbC => profiles.UsbC,
        _ => throw Invalid("The profile power source is invalid."),
    };

    private void ValidateCore(ProfileSet profiles, bool validateCustomCapabilities)
    {
        ArgumentNullException.ThrowIfNull(profiles);
        if (IsValidForAPossibleModel(validator => validator.ValidateCore(profiles, validateCustomCapabilities)))
        {
            return;
        }
        ValidateProfile(profiles.PluggedIn, "plugged-in", PowerSource.PluggedIn, validateCustomCapabilities);
        ValidateProfile(profiles.Battery, "battery", PowerSource.Battery, validateCustomCapabilities);
        ValidateProfile(profiles.UsbC, "low-power", PowerSource.UsbC, validateCustomCapabilities);
        ValidateBatteryPolicy(profiles.BatteryPolicy);
        ValidateLightingPowerPolicy(profiles.PluggedIn.LightingPowerPolicy);
        ValidateLightingPowerPolicy(profiles.Battery.LightingPowerPolicy);
        ValidateLightingPowerPolicy(profiles.UsbC.LightingPowerPolicy);
        ValidateLightingPowerPolicy(profiles.LightingPowerPolicy);
        ValidateWindowsPowerModes(profiles.WindowsPowerModes);
        ValidateApplicationProfiles(profiles, validateCustomCapabilities);
    }

    public void ValidatePreferences(BatteryAutomationPreferences preferences)
    {
        ArgumentNullException.ThrowIfNull(preferences);
        if (IsValidForAPossibleModel(validator => validator.ValidatePreferences(preferences)))
        {
            return;
        }
        if (!FanStopSettings.IsWellFormed(preferences.FanStopSettings))
        {
            throw Invalid("Fan Stop settings are invalid.");
        }
        if (!Enum.IsDefined(preferences.KeyboardLightingControlMode))
        {
            throw Invalid("The keyboard lighting control mode is undefined.");
        }

        if (!Enum.IsDefined(preferences.LightingRefreshRate))
        {
            throw Invalid("The lighting refresh rate is undefined.");
        }

        if (!Enum.IsDefined(preferences.ThermalControlPolicy))
        {
            throw Invalid("The thermal control policy is undefined.");
        }

        if (!Enum.IsDefined(preferences.ThermalPolicyUpgradeDisclosure))
        {
            throw Invalid("The thermal policy upgrade disclosure state is undefined.");
        }

        if (preferences.LastKnownLighting is { } lighting)
        {
            ValidateLighting(lighting, "last-known", allowStoredIndependentIntent: true);
        }
    }

    public void ValidatePerformanceFanCombination(
        PerformancePreset performance,
        FanMode fans)
    {
        if (IsValidForAPossibleModel(validator => validator.ValidatePerformanceFanCombination(performance, fans)))
        {
            return;
        }
        if (!Enum.IsDefined(performance))
        {
            throw Invalid("The performance preset is undefined.");
        }

        if (!Enum.IsDefined(fans))
        {
            throw Invalid("The fan mode is undefined.");
        }

        if (!validationPolicy.SupportedFanModes.Contains(fans))
        {
            throw Invalid("The selected fan mode is not supported by the active device capability.");
        }

        if (validationPolicy.SupportedPerformancePresets is { } presets && !presets.Contains(performance))
        {
            throw Invalid("The performance preset is not supported by the active device capability.");
        }

        bool hasPresetManualRange = fans is FanMode.Fixed or FanMode.ManualCurve or FanMode.Maximum
            && validationPolicy.FanSpeedRangesByPerformancePreset.Count > 0
            && validationPolicy.GetFanSpeedRange(performance) is { IsWellFormed: true };
        if (!hasPresetManualRange
            && !validationPolicy.SupportedPerformanceFanCombinations.Contains(
                new PerformanceFanCombination(performance, fans)))
        {
            throw Invalid(
                "The performance and fan combination is not supported by the active validation policy.");
        }
    }

    public void ValidatePerformanceFanCombination(
        PerformancePreset performance,
        FanMode fans,
        PowerSource source)
    {
        if (IsValidForAPossibleModel(validator =>
                validator.ValidatePerformanceFanCombination(performance, fans, source)))
        {
            return;
        }
        ValidatePerformanceSource(performance, source);
        if (fans == FanMode.ManualCurve && validationPolicy.ManualFanCurveRequiresFullPower
            && source != PowerSource.PluggedIn)
        {
            throw Invalid("Manual fan curves require confirmed full external power on this backend.");
        }
        if (!FanControlPowerPolicy.IsAvailable(source, fans, validationPolicy.SupportsManualFansOnLimitedPower))
        {
            throw Invalid("The selected fan mode is unavailable on this power source.");
        }

        ValidatePerformanceFanCombination(performance, fans);
    }

    private void ValidateProfile(
        PowerProfile? profile,
        string name,
        PowerSource source,
        bool validateCustomCapabilities)
    {
        if (profile is null)
        {
            throw Invalid($"The {name} profile is missing.");
        }

        ProfileSetValidator thermalValidator = validateCustomCapabilities ? this : StoredThermalValidator;
        try
        {
            thermalValidator.ValidatePerformanceFanCombination(profile.Performance, profile.Fans, source);
        }
        catch (InvalidDataException exception)
        {
            throw Invalid($"The {name} profile is invalid: {exception.Message}");
        }

        ValidateLighting(profile.Lighting, name, allowStoredIndependentIntent: !validateCustomCapabilities);
        ValidateCustomPerformance(profile, name, validateCustomCapabilities);
        ValidateGpuClockTuning(profile, name, source);
        thermalValidator.ValidateFanControl(profile, name);
        ValidateDisplay(profile.Display, name);
        ValidateLaptopBehavior(profile.LaptopBehavior, name);
        ValidateThxAudio(profile.ThxAudio, name);
        ValidateCoolingPad(profile.CoolingPad, name);
        if (!profile.BatteryProtectionEnabled.HasValue)
        {
            throw Invalid($"The {name} profile battery protection setting is missing.");
        }
    }

    private static void ValidateWindowsPowerModes(
        WindowsPowerModeAssociations associations)
    {
        if (associations is null)
        {
            throw Invalid("The Windows power mode associations are missing.");
        }
        foreach (PerformancePreset performance in Enum.GetValues<PerformancePreset>())
        {
            if (associations.ForPerformance(performance) is { } windowsPowerMode
                && !Enum.IsDefined(windowsPowerMode))
            {
                throw Invalid(
                    $"The Windows power mode associated with {performance} is undefined.");
            }
        }
    }

    private static void ValidatePerformanceSource(
        PerformancePreset performance,
        PowerSource source)
    {
        bool valid = PerformancePowerSourcePolicy.IsAllowed(source, performance);
        if (!valid)
        {
            throw Invalid("The performance preset is not valid for this power source.");
        }
    }

    private void ValidateCustomPerformance(PowerProfile profile, string name, bool validateCapabilities)
    {
        if (profile.Performance == PerformancePreset.Custom
            && profile.CustomPerformance?.MaximumFans == true && profile.Fans != FanMode.Automatic)
        {
            throw Invalid($"The {name} Custom maximum-fan flag requires Automatic fan mode, not fixed targets or a curve.");
        }
        if (profile.Performance == PerformancePreset.Custom
            && !CustomPerformanceSettings.IsWellFormed(profile.CustomPerformance))
        {
            throw Invalid(
                $"The {name} custom performance CPU/GPU levels are missing or invalid.");
        }

        if (profile.CustomPerformance is not null
            && !CustomPerformanceSettings.IsWellFormed(profile.CustomPerformance))
        {
            throw Invalid($"The {name} saved custom performance levels are invalid.");
        }

        if (validateCapabilities && profile.CustomPerformance is not null
            && (validationPolicy.CustomPerformance is { } admitted
                ? !admitted.Supports(profile.CustomPerformance)
                // Storage-only legacy policies must still load unchanged saved
                // settings. They never admit any new combination or fan flag;
                // hardware setters separately require explicit device support.
                : profile.CustomPerformance.Cpu == CustomPerformanceLevel.Boost
                    || profile.CustomPerformance.Gpu == CustomPerformanceLevel.Boost
                    || profile.CustomPerformance is { Cpu: CustomPerformanceLevel.High, Gpu: CustomPerformanceLevel.High }
                    || profile.CustomPerformance.MaximumFans))
        {
            throw Invalid(
                $"The {name} custom performance combination is not supported by this device.");
        }
    }

    private static void ValidateGpuClockTuning(
        PowerProfile profile,
        string name,
        PowerSource source)
    {
        if (profile.GpuClockTuning is not null && !PowerSourcePolicy.IsExternal(source))
        {
            throw Invalid($"The {name} profile cannot configure GPU clock tuning.");
        }

        if (profile.GpuClockTuning is not null
            && !GpuClockTuningSettings.IsWellFormed(profile.GpuClockTuning))
        {
            throw Invalid($"The {name} GPU clock tuning settings are invalid.");
        }

        if (profile.GpuClockTuning is not null
            && profile.CustomPerformance?.GpuClockOffsets is not null)
        {
            throw Invalid(
                $"The {name} profile contains both current and legacy GPU clock tuning settings.");
        }
    }

    private void ValidateFanControl(PowerProfile profile, string name)
    {
        FanControlSettings settings = profile.FanControl
            ?? FanControlSettings.FromLegacy(profile.Fans);
        if (profile.Fans == FanMode.Stop || settings.Mode == FanMode.Stop)
        {
            throw Invalid("Fan stop is selected only through the Battery Saver preference.");
        }
        bool legacyMaximum = profile.Fans == FanMode.Maximum
            && settings.Mode == FanMode.Fixed
            && settings.FixedSpeedRpm == FanControlSettings.MaximumSpeedRpm;
        if (settings.Mode != profile.Fans
            && !legacyMaximum)
        {
            throw Invalid($"The {name} fan settings do not match the selected fan mode.");
        }

        FanSpeedRange? selectedRange = validationPolicy.GetFanSpeedRange(profile.Performance);
        if (selectedRange is not { } range)
        {
            if (validationPolicy.FanSpeedRangesByPerformancePreset.Count > 0
                && settings.Mode is FanMode.Fixed or FanMode.ManualCurve or FanMode.Maximum)
            {
                throw Invalid(
                    $"The {name} performance preset does not support manual fan control.");
            }
            return;
        }

        bool supported = settings.Mode switch
        {
            // A legacy Maximum alias is semantic intent only when Maximum is
            // explicitly admitted. The typed backend selects its reviewed max;
            // 5400 is the legacy marker, never a guessed fixed target.
            FanMode.Fixed => legacyMaximum && validationPolicy.SupportedFanModes.Contains(FanMode.Maximum)
                || range.Supports(settings.FixedSpeedRpm),
            FanMode.Maximum => validationPolicy.SupportedFanModes.Contains(FanMode.Maximum),
            FanMode.ManualCurve => settings.ManualCurve.Cpu
                    .Concat(settings.ManualCurve.Gpu)
                    .All(point => range.Supports(point.SpeedRpm)),
            _ => true,
        };
        if (!supported)
        {
            throw Invalid(
                $"The {name} fan settings contain a speed outside the device range.");
        }
    }

    private void ValidateLighting(LightingSettings? lighting, string name, bool allowStoredIndependentIntent = false)
    {
        if (lighting is null)
        {
            throw Invalid($"The {name} lighting settings are missing.");
        }

        if (!Enum.IsDefined(lighting.Effect))
        {
            throw Invalid($"The {name} lighting effect is undefined.");
        }

        if (lighting.IndependentControls is { } independent
            && (!independent.IsWellFormed
                || !allowStoredIndependentIntent
                    && (!validationPolicy.SupportsIndependentLightingControls
                        || independent.VaporChamberLightingEnabled.HasValue && !validationPolicy.SupportsVaporChamberLighting
                        || independent.TouchpadStatusIndicatorEnabled.HasValue && !validationPolicy.SupportsTouchpadStatusIndicator)))
        {
            throw Invalid($"The {name} independent lighting settings are invalid or unavailable.");
        }

        if (validationPolicy.SupportsIndependentLightingControls
                && (!lighting.ControlsKeyboardEffect || validationPolicy.SupportedLightingEffects.Count == 0)
            || allowStoredIndependentIntent && lighting.IndependentControls is not null && !lighting.ControlsKeyboardEffect)
        {
            // Preserve the well-formed saved effect as unmanaged intent. This
            // capability applies only the independently opted-in nullable fields.
            if (!LightingSettingsValidation.IsWellFormed(lighting))
            {
                throw Invalid($"The {name} independent lighting settings are invalid.");
            }
            return;
        }
        if (!validationPolicy.SupportedLightingEffects.Contains(lighting.Effect))
        {
            throw Invalid($"The {name} lighting effect is not supported by the active validation policy.");
        }

        if (lighting.Brightness > 100
            || (lighting.Effect != LightingEffect.Off && lighting.Brightness == 0))
        {
            throw Invalid(
                $"The {name} lighting brightness must be between 1 and 100 percent when lighting is on.");
        }

        bool consumesColor = lighting.Effect is
            LightingEffect.Static or LightingEffect.Breathing or LightingEffect.Reactive
            or LightingEffect.Ripple
            or LightingEffect.Tidal or LightingEffect.Starlight;
        if (!consumesColor && lighting.Color != NeutralColor)
        {
            throw Invalid($"The {name} lighting effect does not accept a color.");
        }

        if (lighting.Effect == LightingEffect.Off && lighting.Brightness != 0)
        {
            throw Invalid($"The {name} lighting brightness must be zero when lighting is off.");
        }

        if (!LightingSettingsValidation.IsWellFormed(lighting))
        {
            throw Invalid($"The {name} lighting effect parameters are invalid.");
        }

        if (lighting.Parameters is BreathingLightingParameters breathing
            && !validationPolicy.SupportedBreathingColorModes.Contains(breathing.ColorMode))
        {
            throw Invalid($"The {name} lighting policy does not support this Breathing color mode.");
        }
        if (!validationPolicy.SupportsWaveDirectionSelection
            && lighting.Parameters is WaveLightingParameters { Direction: not LightingDirection.Rightward })
        {
            throw Invalid($"The {name} lighting policy supports the upstream Wave direction only.");
        }

        if (lighting.Parameters is SequenceLightingParameters sequence
            && !string.Equals(
                sequence.LayoutId,
                validationPolicy.KeyboardLightingLayoutId,
                StringComparison.Ordinal))
        {
            throw Invalid(
                $"The {name} imported animation targets a different keyboard layout.");
        }
    }

    private static void ValidateBatteryPolicy(BatteryPolicy? batteryPolicy)
    {
        if (batteryPolicy is null)
        {
            throw Invalid("The battery policy is missing.");
        }

        if (batteryPolicy.ChargeLimitPercent is < 50 or > 99)
        {
            throw Invalid("The enabled battery charge limit must be from 50 to 99 percent.");
        }
    }

    private static void ValidateLightingPowerPolicy(LightingPowerPolicy? policy)
    {
        if (policy?.IdleTimeoutMinutes is < 1 or > 60)
        {
            throw Invalid("The lighting idle timeout must be from 1 to 60 minutes.");
        }
    }

    private static void ValidateDisplay(DisplayProfileSettings? display, string name)
    {
        if (display is null)
        {
            // Null is the backward-compatible representation of an
            // unconfigured display profile.
            return;
        }

        ValidateDisplayKey(display.RefreshRateKey, name, "refresh rate");
        ValidateDisplayKey(display.ColorProfileKey, name, "color profile");
        if (display.BrightnessPercent is > 100)
        {
            throw Invalid($"The {name} display brightness must be from 0 to 100 percent.");
        }
    }

    private void ValidateApplicationProfiles(
        ProfileSet profiles,
        bool validateCustomCapabilities)
    {
        if (profiles.ApplicationProfiles is null
            || profiles.ApplicationProfiles.Count > ApplicationProfileDefinition.MaximumProfiles)
        {
            throw Invalid("The application profile collection is missing or too large.");
        }

        var ids = new HashSet<Guid>();
        var paths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        for (int index = 0; index < profiles.ApplicationProfiles.Count; index++)
        {
            ApplicationProfileDefinition? application = profiles.ApplicationProfiles[index];
            string name = $"application profile {index + 1}";
            if (application is null || application.Id == Guid.Empty || !ids.Add(application.Id))
            {
                throw Invalid($"The {name} identifier is missing or duplicated.");
            }
            if (string.IsNullOrWhiteSpace(application.Name)
                || application.Name.Length > ApplicationProfileDefinition.MaximumNameLength
                || application.Name.Any(char.IsControl))
            {
                throw Invalid($"The {name} name is invalid.");
            }
            if (!Enum.IsDefined(application.ActivationMode)
                || application.Overrides is null
                || !application.Overrides.IsConfigured)
            {
                throw Invalid($"The {name} activation or overrides are invalid.");
            }

            string normalizedPath;
            try
            {
                normalizedPath = ApplicationProfileDefinition.NormalizeExecutablePath(
                    application.ExecutablePath);
            }
            catch (Exception exception) when (exception is
                ArgumentException or NotSupportedException or PathTooLongException)
            {
                throw Invalid($"The {name} executable path is invalid: {exception.Message}");
            }
            if (!string.Equals(normalizedPath, application.ExecutablePath, StringComparison.Ordinal)
                || !paths.Add(normalizedPath))
            {
                throw Invalid($"The {name} executable path is not normalized or is duplicated.");
            }

            ValidateApplicationOverride(
                application.Overrides.PluggedIn,
                profiles.PluggedIn,
                $"{name} plugged-in override",
                PowerSource.PluggedIn,
                validateCustomCapabilities);
            ValidateApplicationOverride(
                application.Overrides.Battery,
                profiles.Battery,
                $"{name} battery override",
                PowerSource.Battery,
                validateCustomCapabilities);
            ValidateApplicationOverride(
                application.Overrides.UsbC,
                profiles.UsbC,
                $"{name} low-power override",
                PowerSource.UsbC,
                validateCustomCapabilities);
        }
    }

    private void ValidateApplicationOverride(
        ApplicationPowerProfileOverride? value,
        PowerProfile baseline,
        string name,
        PowerSource source,
        bool validateCustomCapabilities)
    {
        if (value is null)
        {
            return;
        }
        if (!value.IsConfigured)
        {
            throw Invalid($"The {name} is empty.");
        }
        ValidateProfile(
            ApplicationProfileResolution.Apply(baseline, value),
            name,
            source,
            validateCustomCapabilities);
    }

    private static void ValidateLaptopBehavior(
        LaptopBehaviorProfileSettings? behavior,
        string name)
    {
        if (behavior?.FunctionKeyPrimary is { } functionKeyMode
            && !Enum.IsDefined(functionKeyMode))
        {
            throw Invalid($"The {name} function key behavior is undefined.");
        }
    }

    private static void ValidateThxAudio(
        ThxAudioProfileSettings? settings,
        string name)
    {
        if (settings is null)
        {
            return;
        }

        if (!ThxAudioProfileSettings.IsWellFormed(settings))
        {
            throw Invalid($"The {name} THX audio settings are invalid.");
        }
    }

    private static void ValidateCoolingPad(CoolingPadSettings? settings, string name)
    {
        if (!CoolingPadSettings.IsProfileEntry(settings))
        {
            throw Invalid($"The {name} cooling pad settings are invalid.");
        }
    }

    private static void ValidateDisplayKey(string? value, string name, string setting)
    {
        if (value is null)
        {
            return;
        }

        if (value.Length is 0 or > 1024 || value.Any(char.IsControl))
        {
            throw Invalid($"The {name} display {setting} identifier is invalid.");
        }
    }

    private static InvalidDataException Invalid(string message) => new(message);
}
