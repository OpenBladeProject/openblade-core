using System.Globalization;
using System.IO;
using OpenBlade.Contracts;

namespace OpenBlade.Tray;

public static class ProfilePresentationFactory
{
    public static ProfilePresentation Create(
        PowerProfile profile,
        WindowsPowerModeAssociations windowsPowerModes,
        string profileName,
        LaptopBehaviorProfileSettings laptopBehaviorFallback,
        bool independentLightingControls = false)
    {
        ProfileValuePresentation Value(string settingName, string text) =>
            new(text, settingName, profileName);

        DisplayProfileSettings display = profile.Display ?? DisplayProfileSettings.Unconfigured();
        LaptopBehaviorProfileSettings savedLaptopBehavior =
            profile.EffectiveLaptopBehavior;
        bool? presentedStartupAnimation = savedLaptopBehavior.StartupAnimationEnabled
            ?? laptopBehaviorFallback.StartupAnimationEnabled;
        FunctionKeyPrimaryMode? presentedFunctionKeyPrimary =
            savedLaptopBehavior.FunctionKeyPrimary
            ?? laptopBehaviorFallback.FunctionKeyPrimary;
        bool? presentedGamingMode = savedLaptopBehavior.GamingModeEnabled
            ?? laptopBehaviorFallback.GamingModeEnabled;
        return new ProfilePresentation(
            Value(TrayText.Get("Laptop performance"), FormatPerformance(profile.Performance, profile.CustomPerformance)),
            Value(
                TrayText.Get("Windows power mode"),
                FormatWindowsPowerMode(windowsPowerModes.ForPerformance(profile.Performance))),
            Value(TrayText.Get("GPU tuning"), FormatGpuClockOffsets(ProfileGpuClockTuning.Resolve(profile))),
            Value(TrayText.Get("Fans"), FormatFanControl(profile.Fans, profile.FanControl)),
            Value(
                TrayText.Get("Battery protection"),
                FormatOptionalToggle(profile.BatteryProtectionEnabled)),
            Value(TrayText.Get("Lighting effect"), independentLightingControls ? TrayText.Get("Not applicable") : LightingPresentation.FormatLightingEffect(profile.Lighting)),
            Value(TrayText.Get("Lighting brightness"), independentLightingControls
                ? profile.Lighting.IndependentControls?.Brightness is { } independentBrightness
                    ? TrayText.Format("{0}%", independentBrightness) : TrayText.Get("Not set")
                : profile.Lighting.Effect == LightingEffect.Off
                ? TrayText.Get("Not applicable")
                : TrayText.Format("{0}%", profile.Lighting.Brightness)),
            Value(TrayText.Get("Lighting color"), independentLightingControls ? TrayText.Get("Not applicable") : LightingPresentation.FormatLightingColor(profile.Lighting)),
            Value(TrayText.Get("Laptop lid logo"), (independentLightingControls ? profile.Lighting.IndependentControls?.LogoMode : profile.Lighting.LogoMode) switch
            {
                LogoLightingMode.Static or LogoLightingMode.Breathing or LogoLightingMode.Off =>
                    LightingPresentation.LogoLightingModeLabel((independentLightingControls ? profile.Lighting.IndependentControls?.LogoMode : profile.Lighting.LogoMode)!.Value),
                _ => TrayText.Get("Not set"),
            }),
            Value(TrayText.Get("Display turns off"), profile.EffectiveLightingPowerPolicy.TurnOffWhenDisplayTurnsOff
                ? TrayText.Get("Turn lighting off")
                : TrayText.Get("Keep lighting on")),
            Value(TrayText.Get("Inactivity timeout"), profile.EffectiveLightingPowerPolicy.IdleTimeoutMinutes is int minutes
                ? TrayText.Format("{0} minutes", minutes)
                : TrayText.Get("Never")),
            Value(TrayText.Get("Refresh rate"), FormatDisplayRefreshRate(display.RefreshRateKey)),
            Value(TrayText.Get("HDR"), display.HdrEnabled switch
            {
                true => TrayText.Get("On"),
                false => TrayText.Get("Off"),
                null => TrayText.Get("Not set"),
            }),
            Value(TrayText.Get("Color profile"), FormatDisplayColorProfile(display.ColorProfileKey)),
            Value(TrayText.Get("Function keys"), presentedFunctionKeyPrimary switch
            {
                FunctionKeyPrimaryMode.FunctionKeys => TrayText.Get("Function keys"),
                FunctionKeyPrimaryMode.MultimediaKeys => TrayText.Get("Media keys"),
                _ => TrayText.Get("Not set"),
            }),
            Value(TrayText.Get("Gaming mode"), FormatOptionalToggle(presentedGamingMode)),
            Value(TrayText.Get("Block Windows key"), FormatOptionalToggle(
                profile.EffectiveLaptopBehavior
                    .EffectiveGamingModeKeyPolicy
                    .BlockWindowsKey)),
            Value(TrayText.Get("Block Alt+Tab"), FormatOptionalToggle(
                profile.EffectiveLaptopBehavior
                    .EffectiveGamingModeKeyPolicy
                    .BlockAltTab)),
            Value(
                TrayText.Get("Startup animation"),
                FormatOptionalToggle(presentedStartupAnimation)))
        {
            DisplayBrightness = Value(TrayText.Get("Display brightness"), display.BrightnessPercent is byte brightness
                ? TrayText.Format("{0}%", brightness) : TrayText.Get("Not set")),
            CoolingPad = Value(TrayText.Get("Cooling pad"), FormatCoolingPad(profile.CoolingPad)),
        };
    }

    private static string FormatCoolingPad(CoolingPadSettings? settings)
    {
        if (settings is null)
        {
            return TrayText.Get("Not set");
        }
        string fan = settings.FanMode switch
        {
            CoolingPadFanMode.Off => TrayText.Get("Off"),
            CoolingPadFanMode.Fixed => TrayText.Format("Fixed, {0:N0} RPM", settings.FixedRpm),
            CoolingPadFanMode.HostCurve => TrayText.Get("Manual fan curve"),
            CoolingPadFanMode.Auto => TrayText.Get("Automatic"),
            _ => TrayText.Get("Leave unchanged"),
        };
        string lighting = settings.LightingMode switch
        {
            CoolingPadLightingMode.Off => TrayText.Get("Off"),
            CoolingPadLightingMode.Static => TrayText.Get("Static"),
            CoolingPadLightingMode.Breathing => TrayText.Get("Breathing"),
            CoolingPadLightingMode.Spectrum => TrayText.Get("Spectrum"),
            CoolingPadLightingMode.Wave => TrayText.Get("Wave"),
            CoolingPadLightingMode.KeyboardMirror => TrayText.Get("Mirror keyboard"),
            _ => TrayText.Get("Leave unchanged"),
        };
        return TrayText.Format("Fan: {0}{2}Lighting: {1}", fan, lighting, Environment.NewLine);
    }

    private static string FormatOptionalToggle(bool? value) => value switch
    {
        true => TrayText.Get("On"),
        false => TrayText.Get("Off"),
        null => TrayText.Get("Not set"),
    };

    internal static string FormatFanControl(FanMode fans, FanControlSettings? control)
    {
        FanControlSettings settings = control ?? FanControlSettings.FromLegacy(fans);
        if (fans == FanMode.Maximum
            && settings is { Mode: FanMode.Fixed, FixedSpeedRpm: FanControlSettings.MaximumSpeedRpm })
        {
            return FanModePresentation.Label(FanMode.Maximum);
        }
        return settings.Mode switch
        {
            FanMode.Fixed =>
                TrayText.Format("Fixed, {0:N0} RPM", settings.FixedSpeedRpm),
            FanMode.Automatic or FanMode.ManualCurve or FanMode.Maximum =>
                FanModePresentation.Label(settings.Mode),
            _ => TrayText.Get(settings.Mode.ToString()),
        };
    }

    internal static string FormatPerformance(
        PerformancePreset performance, CustomPerformanceSettings? settings, PowerSource? source = null) =>
        performance == PerformancePreset.Custom && settings is { } custom
            ? TrayText.Format(
                "Custom, CPU {0}, GPU {1}",
                CustomPerformanceLevelLabel(custom.Cpu),
                CustomPerformanceLevelLabel(custom.Gpu))
            : source is { } known ? PerformancePresetPresentation.Label(performance, known)
            : PerformancePresetPresentation.Label(performance);

    internal static string FormatGpuClockOffsets(GpuClockTuningSettings? tuning) =>
        tuning switch
        {
            { Enabled: true, Offsets: { } offsets } =>
                TrayText.Format(
                    "Core {0}, memory {1}",
                    FormatSignedMegahertz(offsets.CoreMegahertz),
                    FormatSignedMegahertz(offsets.MemoryMegahertz)),
            { Enabled: false } => TrayText.Get("Off"),
            _ => TrayText.Get("Not set"),
        };

    private static string FormatSignedMegahertz(int value) =>
        TrayText.Format("{0} MHz", value.ToString("+0;-0;0", CultureInfo.CurrentCulture));

    public static ProfilePresentation WithPending(
        ProfilePresentation saved,
        ProfilePresentation pending,
        bool fanControlChanged)
    {
        return new ProfilePresentation(
            MarkPending(saved.PowerMode, pending.PowerMode),
            MarkPending(saved.WindowsPowerMode, pending.WindowsPowerMode),
            MarkPending(saved.GpuTuning, pending.GpuTuning),
            MarkPending(
                saved.Fans,
                pending.Fans,
                fanControlChanged),
            MarkPending(saved.BatteryProtection, pending.BatteryProtection),
            MarkPending(saved.LightingEffect, pending.LightingEffect),
            MarkPending(saved.LightingBrightness, pending.LightingBrightness),
            MarkPending(saved.LightingColor, pending.LightingColor),
            MarkPending(saved.LogoLighting, pending.LogoLighting),
            MarkPending(saved.LightingDisplayOff, pending.LightingDisplayOff),
            MarkPending(saved.LightingIdle, pending.LightingIdle),
            MarkPending(saved.DisplayRefreshRate, pending.DisplayRefreshRate),
            MarkPending(saved.DisplayHdr, pending.DisplayHdr),
            MarkPending(saved.DisplayColorProfile, pending.DisplayColorProfile),
            MarkPending(saved.FunctionKeyBehavior, pending.FunctionKeyBehavior),
            MarkPending(saved.GamingMode, pending.GamingMode),
            MarkPending(saved.GamingModeWindowsKey, pending.GamingModeWindowsKey),
            MarkPending(saved.GamingModeAltTab, pending.GamingModeAltTab),
            MarkPending(saved.StartupAnimation, pending.StartupAnimation))
        {
            DisplayBrightness = MarkPending(saved.DisplayBrightness, pending.DisplayBrightness),
            CoolingPad = MarkPending(saved.CoolingPad, pending.CoolingPad),
        };
    }

    public static ProfileValuePresentation MarkPending(
        ProfileValuePresentation saved,
        ProfileValuePresentation pending,
        bool isPending = false) =>
        saved with
        {
            IsPending = isPending
                || !string.Equals(saved.Text, pending.Text, StringComparison.Ordinal),
            PendingText = pending.Text,
        };

    public static string FormatThermalProfile(PowerProfile profile) =>
        TrayText.Format(
            "{0} | {1} fans",
            FormatPerformance(profile.Performance, profile.CustomPerformance),
            FanModePresentation.Label(profile.Fans));

    public static string FormatPowerProfile(
        PowerProfile profile,
        WindowsPowerModeAssociations windowsPowerModes) =>
        TrayText.Format(
            "Laptop performance: {0}{5}Windows power mode: {1}{5}Fans: {2}{5}Lighting: {3}{5}Display: {4}",
            FormatPerformance(profile.Performance, profile.CustomPerformance),
            FormatWindowsPowerMode(windowsPowerModes.ForPerformance(profile.Performance)),
            FanModePresentation.Label(profile.Fans),
            LightingPresentation.FormatLightingProfile(profile.Lighting),
            FormatDisplayProfile(profile.Display),
            Environment.NewLine);

    public static string FormatWindowsPowerMode(WindowsPowerMode? mode) => mode switch
    {
        WindowsPowerMode.BestPowerEfficiency => TrayText.Get("Best power efficiency"),
        WindowsPowerMode.Balanced => TrayText.Get("Balanced"),
        WindowsPowerMode.BestPerformance => TrayText.Get("Best performance"),
        null => TrayText.Get("Leave unchanged"),
        _ => TrayText.Get("Unknown"),
    };

    public static string FormatDisplayProfile(DisplayProfileSettings? display)
    {
        DisplayProfileSettings value = display ?? DisplayProfileSettings.Unconfigured();
        List<string> settings = [];
        if (!string.IsNullOrWhiteSpace(value.RefreshRateKey))
        {
            settings.Add(value.RefreshRateKey);
        }
        if (value.HdrEnabled is bool hdrEnabled)
        {
            settings.Add(hdrEnabled ? TrayText.Get("HDR on") : TrayText.Get("HDR off"));
        }
        if (!string.IsNullOrWhiteSpace(value.ColorProfileKey))
        {
            settings.Add(value.ColorProfileKey);
        }
        if (value.BrightnessPercent is byte brightness)
        {
            settings.Add(TrayText.Format("Brightness {0}%", brightness));
        }
        return settings.Count == 0
            ? TrayText.Get("Not set")
            : string.Join(TrayText.Get(" | "), settings);
    }

    private static string FormatDisplayRefreshRate(string? key)
    {
        if (string.IsNullOrWhiteSpace(key))
        {
            return TrayText.Get("Not set");
        }

        string[] parts = key.Split('-', StringSplitOptions.RemoveEmptyEntries);
        if (parts.Length == 2
            && string.Equals(parts[0], "fixed", StringComparison.OrdinalIgnoreCase)
            && int.TryParse(parts[1], CultureInfo.InvariantCulture, out int fixedHertz))
        {
            return TrayText.Format("{0} Hz", fixedHertz);
        }
        if (parts.Length == 3
            && (string.Equals(parts[0], "dynamic", StringComparison.OrdinalIgnoreCase)
                || string.Equals(parts[0], "drr", StringComparison.OrdinalIgnoreCase))
            && int.TryParse(parts[1], CultureInfo.InvariantCulture, out int minimumHertz)
            && int.TryParse(parts[2], CultureInfo.InvariantCulture, out int maximumHertz))
        {
            return TrayText.Format(
                "Dynamic {0}–{1} Hz",
                minimumHertz,
                maximumHertz);
        }

        return key;
    }

    private static string FormatDisplayColorProfile(string? key)
    {
        if (string.IsNullOrWhiteSpace(key))
        {
            return TrayText.Get("Not set");
        }

        string fileName = Path.GetFileNameWithoutExtension(key);
        string normalized = fileName.Replace("_", " ", StringComparison.Ordinal)
            .Replace("-", " ", StringComparison.Ordinal)
            .Trim();
        return normalized.ToLowerInvariant() switch
        {
            "srgb" => "sRGB",
            "dci p3" or "dcip3" => "DCI-P3",
            "adobe rgb" or "adobergb" => "Adobe RGB",
            "rec 709" or "rec709" => "Rec. 709",
            "native" => TrayText.Get("Native"),
            _ => string.IsNullOrWhiteSpace(normalized) ? key : normalized,
        };
    }

    public static string CustomPerformanceLevelLabel(
        CustomPerformanceLevel level) => level switch
        {
            CustomPerformanceLevel.Low => TrayText.Get("Low"),
            CustomPerformanceLevel.Medium => TrayText.Get("Medium"),
            CustomPerformanceLevel.High => TrayText.Get("High"),
            CustomPerformanceLevel.Boost => TrayText.Get("Boost"),
            _ => level.ToString(),
        };

}
