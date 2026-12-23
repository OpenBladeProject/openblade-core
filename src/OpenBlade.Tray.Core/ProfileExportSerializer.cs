using System.Text.Json;
using System.Text.Json.Serialization;
using OpenBlade.Contracts;

namespace OpenBlade.Tray;

public sealed record ProfileExportDocument(
    int SchemaVersion,
    string ApplicationVersion,
    DateTimeOffset ExportedAtUtc,
    ProfileSet Profiles);

public static class ProfileExportSerializer
{
    public const int CurrentSchemaVersion = 20;
    public const int MaximumFileSizeBytes = 1024 * 1024;

    private const int KeyboardEffectControlSchemaVersion = 17;

    private static readonly JsonSerializerOptions SerializerOptions =
        new(JsonSerializerDefaults.Web)
        {
            WriteIndented = true,
            RespectRequiredConstructorParameters = true,
            UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
            Converters =
            {
                new JsonStringEnumConverter(
                    JsonNamingPolicy.CamelCase,
                    allowIntegerValues: false),
            },
        };

    public static string Serialize(
        ProfileSet profiles,
        string applicationVersion,
        DateTimeOffset exportedAtUtc)
    {
        ArgumentNullException.ThrowIfNull(profiles);
        profiles = ClearLegacyWindowsPowerModes(profiles);
        ValidateBatteryProtection(profiles);
        ValidateWindowsPowerModes(profiles.WindowsPowerModes);
        ValidateThxAudio(profiles);
        ValidateApplicationProfiles(profiles);
        ValidateIndependentLighting(profiles);
        ValidateCoolingPad(profiles);
        if (string.IsNullOrWhiteSpace(applicationVersion))
        {
            throw new ArgumentException(
                "An application version is required.",
                nameof(applicationVersion));
        }

        return JsonSerializer.Serialize(
            new ProfileExportDocument(
                CurrentSchemaVersion,
                applicationVersion,
                exportedAtUtc.ToUniversalTime(),
                profiles),
            SerializerOptions);
    }

    public static ProfileSet Deserialize(string json)
    {
        if (json is not null && (json.Length > MaximumFileSizeBytes
            || System.Text.Encoding.UTF8.GetByteCount(json) > MaximumFileSizeBytes))
        {
            throw new InvalidDataException("Profile files cannot exceed 1 MiB.");
        }
        if (string.IsNullOrWhiteSpace(json))
        {
            throw new InvalidDataException("The profile file is empty.");
        }

        int schemaVersion = ReadSchemaVersion(json);
        ProfileSet profiles = schemaVersion switch
        {
            1 => DeserializeVersion1(json),
            2 => DeserializeVersion2(json),
            3 => DeserializeVersion3(json),
            4 => DeserializeVersion4(json),
            5 => DeserializeVersion5(json),
            6 => DeserializeVersion6(json),
            7 => DeserializeVersion7(json),
            8 => DeserializeVersion8(json),
            9 => DeserializeVersion9(json),
            10 => DeserializeVersion10(json),
            11 => DeserializeVersion11(json),
            12 => DeserializeVersion11(json),
            13 => DeserializeVersion11(json),
            14 or 15 or 16 or 17 or 18 or 19 or 20 => DeserializeCurrentShape(json),
            > CurrentSchemaVersion => throw new InvalidDataException(
                $"Profile schema {schemaVersion} was created by a newer version of OpenBlade."),
            _ => throw new InvalidDataException(
                $"Profile schema {schemaVersion} is not supported by this version of OpenBlade."),
        };
        if (schemaVersion < 14)
        {
            profiles = ClearSchema14Settings(profiles);
        }
        if (schemaVersion <= 10)
        {
            ValidateLegacyBatteryPolicy(profiles);
        }
        ValidateThxAudio(profiles);
        ValidateApplicationProfiles(profiles);
        ValidateIndependentLighting(profiles);
        ValidateCoolingPad(profiles);
        return schemaVersion == KeyboardEffectControlSchemaVersion
            ? LightingSettingsFactory.PreserveLegacyIndependentProfileIntent(profiles)
            : profiles;
    }

    private static int ReadSchemaVersion(string json)
    {
        try
        {
            using JsonDocument document = JsonDocument.Parse(json);
            if (document.RootElement.ValueKind != JsonValueKind.Object
                || !document.RootElement.TryGetProperty(
                    "schemaVersion",
                    out JsonElement schemaVersionElement)
                || schemaVersionElement.ValueKind != JsonValueKind.Number
                || !schemaVersionElement.TryGetInt32(out int schemaVersion))
            {
                throw new InvalidDataException(
                    "The profile file does not contain a valid schema version.");
            }

            if (schemaVersion < 18 && LightingSettingsValidation.ContainsZoneControlIntent(document.RootElement))
            {
                throw new InvalidDataException("Lighting zone controls require profile schema 18.");
            }
            if (schemaVersion < 19 && CoolingPadSettings.ContainsProfileEntry(document.RootElement))
            {
                throw new InvalidDataException("Cooling pad settings require profile schema 19.");
            }
            if (schemaVersion < 20 && CustomPerformanceSettings.ContainsGpuBoost(document.RootElement))
            {
                throw new InvalidDataException("Custom GPU Boost requires profile schema 20.");
            }
            if (schemaVersion < 16)
            {
                RejectLegacyIndependentLighting(document.RootElement);
            }
            if (schemaVersion < KeyboardEffectControlSchemaVersion)
            {
                RejectLegacyKeyboardEffectControl(document.RootElement);
            }
            return schemaVersion;
        }
        catch (Exception exception) when (exception is
            JsonException or NotSupportedException or ArgumentException)
        {
            throw InvalidDocument(exception);
        }
    }

    // A historical document cannot opt in to newly introduced firmware writes,
    // including properties in application overrides that a migration may discard.
    private static void RejectLegacyIndependentLighting(JsonElement element)
    {
        if (element.ValueKind == JsonValueKind.Object)
        {
            foreach (JsonProperty property in element.EnumerateObject())
            {
                if (string.Equals(property.Name, "independentControls", StringComparison.OrdinalIgnoreCase)
                    && property.Value.ValueKind != JsonValueKind.Null)
                {
                    throw new InvalidDataException("Independent lighting controls require profile schema 16.");
                }
                RejectLegacyIndependentLighting(property.Value);
            }
        }
        else if (element.ValueKind == JsonValueKind.Array)
        {
            foreach (JsonElement child in element.EnumerateArray())
            {
                RejectLegacyIndependentLighting(child);
            }
        }
    }

    private static void RejectLegacyKeyboardEffectControl(JsonElement element)
    {
        if (element.ValueKind == JsonValueKind.Object)
        {
            foreach (JsonProperty property in element.EnumerateObject())
            {
                if (string.Equals(property.Name, "controlsKeyboardEffect", StringComparison.OrdinalIgnoreCase)
                    && property.Value.ValueKind != JsonValueKind.False)
                {
                    throw new InvalidDataException("Keyboard effect control requires profile export schema 17.");
                }
                RejectLegacyKeyboardEffectControl(property.Value);
            }
        }
        else if (element.ValueKind == JsonValueKind.Array)
        {
            foreach (JsonElement child in element.EnumerateArray())
            {
                RejectLegacyKeyboardEffectControl(child);
            }
        }
    }

    private static void ValidateIndependentLighting(ProfileSet profiles)
    {
        static bool Valid(LightingSettings? lighting) =>
            lighting?.IndependentControls is not { } controls || controls.IsWellFormed;
        if (!Valid(profiles.PluggedIn.Lighting) || !Valid(profiles.Battery.Lighting)
            || !Valid(profiles.UsbC.Lighting)
            || profiles.ApplicationProfiles.Any(profile =>
                !Valid(profile.Overrides.PluggedIn?.Lighting)
                || !Valid(profile.Overrides.Battery?.Lighting)
                || !Valid(profile.Overrides.UsbC?.Lighting)))
        {
            throw new InvalidDataException("The profile file contains invalid independent lighting controls.");
        }
    }

    private static void ValidateCoolingPad(ProfileSet profiles)
    {
        if (!CoolingPadSettings.IsProfileEntry(profiles.PluggedIn.CoolingPad)
            || !CoolingPadSettings.IsProfileEntry(profiles.Battery.CoolingPad)
            || !CoolingPadSettings.IsProfileEntry(profiles.UsbC.CoolingPad)
            || profiles.ApplicationProfiles.Any(profile =>
                !CoolingPadSettings.IsProfileEntry(profile.Overrides.PluggedIn?.CoolingPad)
                || !CoolingPadSettings.IsProfileEntry(profile.Overrides.Battery?.CoolingPad)
                || !CoolingPadSettings.IsProfileEntry(profile.Overrides.UsbC?.CoolingPad)))
        {
            throw new InvalidDataException("The profile file contains invalid cooling pad settings.");
        }
    }

    // Keep each historical reader isolated. A future schema can deserialize into
    // its own DTO and migrate to ProfileSet before returning from Deserialize.
    private static ProfileSet DeserializeVersion1(string json)
    {
        return NormalizeLegacyProfile(DeserializeDocument(json).Profiles);
    }

    private static ProfileSet DeserializeVersion2(string json)
    {
        return NormalizeLegacyProfile(DeserializeDocument(json).Profiles);
    }

    private static ProfileSet DeserializeVersion3(string json)
    {
        return NormalizeLegacyProfile(DeserializeDocument(json).Profiles);
    }

    private static ProfileSet DeserializeVersion4(string json)
    {
        return NormalizeLegacyProfile(DeserializeDocument(json).Profiles);
    }

    private static ProfileSet DeserializeVersion5(string json)
    {
        return NormalizeLegacyProfile(DeserializeDocument(json).Profiles);
    }

    private static ProfileSet DeserializeVersion6(string json)
    {
        return NormalizeLegacyProfile(DeserializeDocument(json).Profiles);
    }

    private static ProfileSet DeserializeVersion7(string json)
    {
        ProfileSet profiles = ClearLegacyWindowsPowerModes(
            NormalizeLegacyGpuClockTuning(
                NormalizeAudioMeterDecay(DeserializeDocument(json).Profiles)));
        profiles = profiles with
        {
            WindowsPowerModes = WindowsPowerModeAssociations.LeaveUnchanged,
        };
        ValidateBatteryProtection(profiles);
        return profiles;
    }

    private static ProfileSet DeserializeVersion8(string json)
    {
        ProfileSet profiles = MigrateLegacyWindowsPowerModes(
            NormalizeLegacyGpuClockTuning(
                NormalizeAudioMeterDecay(DeserializeDocument(json).Profiles)));
        ValidateBatteryProtection(profiles);
        return profiles;
    }

    private static ProfileSet DeserializeVersion9(string json)
    {
        ProfileSet profiles = MigrateLegacyWindowsPowerModes(
            NormalizeLegacyGpuClockTuning(
                NormalizeAudioMeterDecay(DeserializeDocument(json).Profiles)));
        ValidateBatteryProtection(profiles);
        return profiles;
    }

    private static ProfileSet DeserializeVersion10(string json)
    {
        return DeserializeCurrentShape(json);
    }

    private static ProfileSet DeserializeVersion11(string json)
    {
        return ClearApplicationProfiles(DeserializeCurrentShape(json));
    }

    private static ProfileSet DeserializeCurrentShape(string json)
    {
        RequireCurrentWindowsPowerModes(json);
        ProfileSet profiles = ClearLegacyWindowsPowerModes(
            NormalizeLegacyGpuClockTuning(
                NormalizeAudioMeterDecay(DeserializeDocument(json).Profiles)));
        ValidateBatteryProtection(profiles);
        ValidateWindowsPowerModes(profiles.WindowsPowerModes);
        return profiles;
    }

    private static ProfileSet ClearApplicationProfiles(ProfileSet profiles) => profiles with
    {
        ApplicationProfiles = [],
    };

    private static ProfileSet ClearSchema14Settings(ProfileSet profiles) =>
        ClearApplicationProfiles(profiles) with
        {
            PluggedIn = ClearSchema14Settings(profiles.PluggedIn),
            Battery = ClearSchema14Settings(profiles.Battery),
            UsbC = ClearSchema14Settings(profiles.UsbC),
        };

    private static PowerProfile ClearSchema14Settings(PowerProfile profile) => profile with
    {
        Display = profile.Display is null
            ? null
            : profile.Display with { BrightnessPercent = null },
    };

    private static void ValidateLegacyBatteryPolicy(ProfileSet profiles)
    {
        int chargeLimit = profiles.BatteryPolicy.ChargeLimitPercent;
        if (chargeLimit is < 50 or > 80 || chargeLimit % 5 != 0)
        {
            throw new InvalidDataException(
                "Profile schemas 1 through 10 require a battery charge limit from 50 to 80 percent in 5 percent steps.");
        }
    }

    private static void RequireCurrentWindowsPowerModes(string json)
    {
        using JsonDocument document = JsonDocument.Parse(json);
        if (!document.RootElement.TryGetProperty("profiles", out JsonElement profiles)
            || profiles.ValueKind != JsonValueKind.Object
            || !profiles.TryGetProperty("windowsPowerModes", out _))
        {
            throw new InvalidDataException(
                "The profile file is missing Windows power mode associations.");
        }
    }

    private static ProfileSet NormalizeLegacyProfile(ProfileSet profiles) =>
        ClearLegacyWindowsPowerModes(
            NormalizeLegacyBatteryProtection(
                NormalizeLegacyGpuClockTuning(NormalizeAudioMeterDecay(profiles)))) with
        {
            WindowsPowerModes = WindowsPowerModeAssociations.LeaveUnchanged,
        };

    private static ProfileSet MigrateLegacyWindowsPowerModes(ProfileSet profiles)
    {
        WindowsPowerModeAssociations associations =
            WindowsPowerModeAssociations.LeaveUnchanged;
        PowerProfile[] legacyProfiles =
        [
            profiles.PluggedIn,
            profiles.Battery,
            profiles.UsbC,
        ];
        // These legacy schemas stored only the original six association roles.
        // Keep that migration contract fixed as new per-preset roles are added.
        PerformancePreset[] legacyAssociationRoles =
        [
            PerformancePreset.Silent,
            PerformancePreset.Balanced,
            PerformancePreset.Performance,
            PerformancePreset.BatterySaver,
            PerformancePreset.BatteryBalanced,
            PerformancePreset.Custom,
        ];
        foreach (PerformancePreset performance in legacyAssociationRoles)
        {
            PowerProfile[] matching = legacyProfiles
                .Where(profile => profile.Performance == performance)
                .ToArray();
            WindowsPowerMode? mode = matching.Length > 0
                && matching.All(profile => profile.WindowsPowerMode == matching[0].WindowsPowerMode)
                    ? matching[0].WindowsPowerMode
                    : null;
            associations = associations.WithPerformance(performance, mode);
        }

        return ClearLegacyWindowsPowerModes(profiles) with
        {
            WindowsPowerModes = associations,
        };
    }

    private static ProfileSet ClearLegacyWindowsPowerModes(ProfileSet profiles) => profiles with
    {
        PluggedIn = profiles.PluggedIn with { WindowsPowerMode = null },
        Battery = profiles.Battery with { WindowsPowerMode = null },
        UsbC = profiles.UsbC with { WindowsPowerMode = null },
    };

    private static ProfileSet NormalizeLegacyBatteryProtection(ProfileSet profiles) =>
        profiles with
        {
            PluggedIn = profiles.PluggedIn with { BatteryProtectionEnabled = true },
            Battery = profiles.Battery with { BatteryProtectionEnabled = true },
            UsbC = profiles.UsbC with { BatteryProtectionEnabled = true },
        };

    private static void ValidateBatteryProtection(ProfileSet profiles)
    {
        if (!profiles.PluggedIn.BatteryProtectionEnabled.HasValue
            || !profiles.Battery.BatteryProtectionEnabled.HasValue
            || !profiles.UsbC.BatteryProtectionEnabled.HasValue)
        {
            throw new InvalidDataException(
                "The profile file is missing a battery protection setting.");
        }
    }

    private static void ValidateThxAudio(ProfileSet profiles)
    {
        foreach (PowerProfile profile in new[]
        {
            profiles.PluggedIn,
            profiles.Battery,
            profiles.UsbC,
        })
        {
            if (profile.ThxAudio is { } thxAudio
                && !ThxAudioProfileSettings.IsWellFormed(thxAudio))
            {
                throw new InvalidDataException(
                    "The profile file contains invalid THX audio settings.");
            }
        }
    }

    private static void ValidateWindowsPowerModes(
        WindowsPowerModeAssociations associations)
    {
        if (associations is null)
        {
            throw new InvalidDataException(
                "The profile file is missing Windows power mode associations.");
        }
        if (Enum.GetValues<PerformancePreset>().Any(performance =>
                associations.ForPerformance(performance) is { } mode
                && !Enum.IsDefined(mode)))
        {
            throw new InvalidDataException(
                "The profile file contains an undefined Windows power mode association.");
        }
    }

    private static void ValidateApplicationProfiles(ProfileSet profiles)
    {
        if (profiles.ApplicationProfiles is null
            || profiles.ApplicationProfiles.Count > ApplicationProfileDefinition.MaximumProfiles)
        {
            throw new InvalidDataException("The application profile collection is invalid.");
        }
        var ids = new HashSet<Guid>();
        var paths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (ApplicationProfileDefinition? profile in profiles.ApplicationProfiles)
        {
            string normalized;
            try
            {
                normalized = profile is null
                    ? string.Empty
                    : ApplicationProfileDefinition.NormalizeExecutablePath(profile.ExecutablePath);
            }
            catch (Exception exception) when (exception is
                ArgumentException or NotSupportedException or PathTooLongException)
            {
                throw new InvalidDataException("An application profile executable path is invalid.", exception);
            }
            if (profile is null
                || profile.Id == Guid.Empty
                || !ids.Add(profile.Id)
                || string.IsNullOrWhiteSpace(profile.Name)
                || profile.Name.Length > ApplicationProfileDefinition.MaximumNameLength
                || profile.Name.Any(char.IsControl)
                || !Enum.IsDefined(profile.ActivationMode)
                || profile.Overrides?.IsConfigured != true
                || !string.Equals(profile.ExecutablePath, normalized, StringComparison.Ordinal)
                || !paths.Add(normalized)
                || !ValidDisplay(profile.Overrides.PluggedIn?.Display)
                || !ValidDisplay(profile.Overrides.Battery?.Display)
                || !ValidDisplay(profile.Overrides.UsbC?.Display))
            {
                throw new InvalidDataException("The profile file contains an invalid application profile.");
            }
        }
        if (!ValidDisplay(profiles.PluggedIn.Display)
            || !ValidDisplay(profiles.Battery.Display)
            || !ValidDisplay(profiles.UsbC.Display))
        {
            throw new InvalidDataException("The profile file contains invalid display brightness.");
        }
    }

    private static bool ValidDisplay(DisplayProfileSettings? display) =>
        display?.BrightnessPercent is not > 100;

    private static ProfileSet NormalizeAudioMeterDecay(ProfileSet profiles) => profiles with
    {
        PluggedIn = NormalizeAudioMeterDecay(profiles.PluggedIn),
        Battery = NormalizeAudioMeterDecay(profiles.Battery),
        UsbC = NormalizeAudioMeterDecay(profiles.UsbC),
    };

    private static ProfileSet NormalizeLegacyGpuClockTuning(ProfileSet profiles) => profiles with
    {
        PluggedIn = NormalizeLegacyGpuClockTuning(profiles.PluggedIn),
    };

    private static PowerProfile NormalizeLegacyGpuClockTuning(PowerProfile profile)
    {
        if (profile.GpuClockTuning is not null
            || profile.CustomPerformance is not { } customPerformance
            || ProfileGpuClockTuning.Resolve(profile) is not { } gpuClockTuning)
        {
            return profile;
        }

        return profile with
        {
            CustomPerformance = customPerformance with
            {
                GpuClockOffsets = null,
            },
            GpuClockTuning = gpuClockTuning,
        };
    }

    private static PowerProfile NormalizeAudioMeterDecay(PowerProfile profile) => profile with
    {
        Lighting = LightingSettingsFactory.NormalizeAudioMeterDecay(profile.Lighting),
    };

    private static ProfileExportDocument DeserializeDocument(string json)
    {
        ProfileExportDocument document;
        try
        {
            document = JsonSerializer.Deserialize<ProfileExportDocument>(
                json,
                SerializerOptions)
                ?? throw new InvalidDataException("The profile file is empty.");
        }
        catch (Exception exception) when (exception is
            JsonException or NotSupportedException or ArgumentException)
        {
            throw InvalidDocument(exception);
        }

        if (document.Profiles is null)
        {
            throw new InvalidDataException("The profile file does not contain profiles.");
        }

        return document;
    }

    private static InvalidDataException InvalidDocument(Exception exception) =>
        new(
            "The selected file is not a valid OpenBlade profile export.",
            exception);
}
