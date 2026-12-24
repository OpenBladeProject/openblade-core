using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.Tray.Tests;

public sealed class ProfileExportSerializerTests
{
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void ZoneFieldsRequireCurrentExportSchemaAndRoundTripWithoutKeyboardIntent(bool touchpad)
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        IndependentLightingSettings fields = touchpad ? new(null, null, null, true) : new(null, null, false);
        ProfileSet source = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                Lighting = defaults.PluggedIn.Lighting with { IndependentControls = fields },
            },
        };
        string json = ProfileExportSerializer.Serialize(source, "0.62.0", DateTimeOffset.UtcNow);
        Assert.Equal(fields, ProfileExportSerializer.Deserialize(json).PluggedIn.Lighting.IndependentControls);
        JsonNode historical = JsonNode.Parse(json)!;
        historical["schemaVersion"] = 17;
        Assert.Throws<InvalidDataException>(() => ProfileExportSerializer.Deserialize(historical.ToJsonString()));
    }

    [Fact]
    public void CoolingPadSettingsRoundTripInTheCurrentExportOnly()
    {
        var pad = new CoolingPadSettings { FanMode = CoolingPadFanMode.Fixed, FixedRpm = 900 };
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet source = defaults with { Battery = defaults.Battery with { CoolingPad = pad } };
        string json = ProfileExportSerializer.Serialize(source, "1.0.0", DateTimeOffset.UtcNow);
        Assert.Equal(pad, ProfileExportSerializer.Deserialize(json).Battery.CoolingPad);
        JsonNode document = JsonNode.Parse(json)!;
        document["schemaVersion"] = 18;
        Assert.Throws<InvalidDataException>(() => ProfileExportSerializer.Deserialize(document.ToJsonString()));
        document["schemaVersion"] = 19;
        document["profiles"]!["battery"]!["coolingPad"]!["fixedRpm"] = 100_000;
        Assert.Throws<InvalidDataException>(() => ProfileExportSerializer.Deserialize(document.ToJsonString()));
    }

    [Fact]
    public void CurrentSchema_RoundTripsPartialIndependentLightingWithoutChangingEffectWrapper()
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        LightingSettings lighting = defaults.PluggedIn.Lighting with
        {
            IndependentControls = new(42, null),
        };
        ProfileSet source = defaults with { PluggedIn = defaults.PluggedIn with { Lighting = lighting } };
        string json = ProfileExportSerializer.Serialize(source, "1.0.0", DateTimeOffset.UtcNow);
        Assert.Equal(20, JsonNode.Parse(json)!["schemaVersion"]!.GetValue<int>());
        Assert.Equal(lighting, ProfileExportSerializer.Deserialize(json).PluggedIn.Lighting);
    }

    [Theory]
    [InlineData(14)]
    [InlineData(15)]
    public void PreviousSchemas_MissingOrNullIndependentLightingRemainsUnmanaged(int schema)
    {
        string json = ProfileExportSerializer.Serialize(ProfileDefaults.CreateSafeDefaults(), "1.0.0", DateTimeOffset.UtcNow);
        JsonNode document = JsonNode.Parse(json)!;
        document["schemaVersion"] = schema;
        document["profiles"]!["pluggedIn"]!["lighting"]!.AsObject().Remove("independentControls");
        ProfileSet imported = ProfileExportSerializer.Deserialize(document.ToJsonString());
        Assert.Null(imported.PluggedIn.Lighting.IndependentControls);
        Assert.Null(imported.Battery.Lighting.IndependentControls);
        Assert.Null(imported.UsbC.Lighting.IndependentControls);
    }

    [Theory]
    [InlineData(1)]
    [InlineData(13)]
    [InlineData(14)]
    [InlineData(15)]
    public void PreviousSchemas_CannotIntroduceIndependentLightingWrites(int schema)
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        string json = ProfileExportSerializer.Serialize(defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                Lighting = defaults.PluggedIn.Lighting with { IndependentControls = new(null, LogoLightingMode.Off) },
            },
        }, "1.0.0", DateTimeOffset.UtcNow);
        JsonNode document = JsonNode.Parse(json)!;
        document["schemaVersion"] = schema;
        Assert.Throws<InvalidDataException>(() => ProfileExportSerializer.Deserialize(document.ToJsonString()));
    }

    [Fact]
    public void PreviousSchema_RejectsConfiguredIndependentControlsBeforeDiscardingApplicationOverrides()
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var definition = new ApplicationProfileDefinition(Guid.NewGuid(), "Game", @"C:\Games\game.exe",
            ApplicationActivationMode.WhileRunningAfterActivation, new ApplicationProfileOverrideSet
            {
                Battery = new ApplicationPowerProfileOverride
                {
                    Lighting = defaults.Battery.Lighting with { IndependentControls = new(60, null) },
                },
            });
        string json = ProfileExportSerializer.Serialize(defaults with { ApplicationProfiles = [definition] },
            "1.0.0", DateTimeOffset.UtcNow);
        JsonNode document = JsonNode.Parse(json)!;
        document["schemaVersion"] = 13;
        Assert.Throws<InvalidDataException>(() => ProfileExportSerializer.Deserialize(document.ToJsonString()));
    }

    [Fact]
    public void CurrentSchema_RejectsEmptyIndependentLightingIntent()
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet source = defaults with
        {
            Battery = defaults.Battery with
            {
                Lighting = defaults.Battery.Lighting with { IndependentControls = new(null, null) },
            },
        };
        Assert.Throws<InvalidDataException>(() => ProfileExportSerializer.Serialize(source, "1.0.0", DateTimeOffset.UtcNow));
    }

    [Fact]
    public void CurrentSchemaRoundTripsApplicationProfilesAndBrightness()
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var definition = new ApplicationProfileDefinition(
            Guid.NewGuid(),
            "Game",
            @"C:\Games\game.exe",
            ApplicationActivationMode.WhileRunningAfterActivation,
            new ApplicationProfileOverrideSet
            {
                PluggedIn = new ApplicationPowerProfileOverride
                {
                    Performance = PerformancePreset.Performance,
                    Display = new DisplayProfileSettings(null, true, null)
                    {
                        BrightnessPercent = 75,
                    },
                },
            });

        string json = ProfileExportSerializer.Serialize(defaults with
        {
            ApplicationProfiles = [definition],
        }, "1.0.0", DateTimeOffset.UtcNow);
        ProfileSet imported = ProfileExportSerializer.Deserialize(json);

        Assert.Equal(
            ProfileExportSerializer.CurrentSchemaVersion,
            JsonNode.Parse(json)!["schemaVersion"]!.GetValue<int>());
        Assert.Equal(definition, Assert.Single(imported.ApplicationProfiles));
    }

    [Theory]
    [InlineData(14)]
    [InlineData(15)]
    [InlineData(16)]
    public void PreviousAndCurrentSchemas_PreserveSettingsAndUseOptionalIndependentAssociations(int schema)
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var definition = new ApplicationProfileDefinition(Guid.NewGuid(), "Game", @"C:\Games\game.exe",
            ApplicationActivationMode.WhileRunningAfterActivation, new ApplicationProfileOverrideSet
            {
                PluggedIn = new ApplicationPowerProfileOverride
                {
                    Performance = schema == 15 ? PerformancePreset.Creator : PerformancePreset.Performance,
                },
            });
        ProfileSet configured = defaults with
        {
            ApplicationProfiles = [definition],
            PluggedIn = defaults.PluggedIn with
            {
                Performance = schema == 15 ? PerformancePreset.Gaming : PerformancePreset.Balanced,
                Display = new DisplayProfileSettings(null, true, null) { BrightnessPercent = 65 },
            },
            WindowsPowerModes = defaults.WindowsPowerModes with
            {
                Performance = WindowsPowerMode.BestPowerEfficiency,
                Turbo = WindowsPowerMode.BestPerformance,
                MaximumPower = WindowsPowerMode.Balanced,
                Gaming = WindowsPowerMode.BestPerformance,
                Creator = WindowsPowerMode.BestPowerEfficiency,
            },
        };
        JsonObject document = JsonNode.Parse(ProfileExportSerializer.Serialize(configured, "1.0.0", DateTimeOffset.UtcNow))!.AsObject();
        Assert.Equal(ProfileExportSerializer.CurrentSchemaVersion, document["schemaVersion"]!.GetValue<int>());
        document["schemaVersion"] = schema;
        if (schema == 14)
        {
            JsonObject associations = document["profiles"]!["windowsPowerModes"]!.AsObject();
            Assert.True(associations.Remove("turbo"));
            Assert.True(associations.Remove("maximumPower"));
            Assert.True(associations.Remove("gaming"));
            Assert.True(associations.Remove("creator"));
        }
        ProfileSet imported = ProfileExportSerializer.Deserialize(document.ToJsonString());
        Assert.Equal(definition, Assert.Single(imported.ApplicationProfiles));
        Assert.Equal((byte)65, imported.PluggedIn.Display!.BrightnessPercent);
        Assert.Equal(configured.PluggedIn.Performance, imported.PluggedIn.Performance);
        Assert.Equal(WindowsPowerMode.BestPowerEfficiency, imported.WindowsPowerModes.Performance);
        Assert.Equal(schema == 14 ? null : WindowsPowerMode.BestPerformance, imported.WindowsPowerModes.Turbo);
        Assert.Equal(schema == 14 ? null : WindowsPowerMode.Balanced, imported.WindowsPowerModes.MaximumPower);
        Assert.Equal(schema == 14 ? null : WindowsPowerMode.BestPerformance, imported.WindowsPowerModes.Gaming);
        Assert.Equal(schema == 14 ? null : WindowsPowerMode.BestPowerEfficiency, imported.WindowsPowerModes.Creator);
    }

    [Fact]
    public void CurrentSchema_RoundTripsThxSemanticSettingsWithoutNativeIds()
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        static ThxEqualizerCurves Curves(int count)
        {
            double[] values = new double[count];
            return new(values, values, values, values, values);
        }
        ThxAudioProfileSettings thx = new(
            ApplicationRoutingEnabled: true,
            Speakers: new(true, true, ThxEqualizerPreset.Game, Curves(7),
                new(true, 20), new(true, 30)),
            Headphones: new(true, true, ThxEqualizerPreset.Music, Curves(10),
                new(false, 0), null),
            ApplicationRules:
            [
                new("GAME.EXE", ThxApplicationAudioOutput.Immersive),
            ]);

        string json = ProfileExportSerializer.Serialize(defaults with
        {
            PluggedIn = defaults.PluggedIn with { ThxAudio = thx },
        }, "1.0.0", DateTimeOffset.UtcNow);
        ProfileSet imported = ProfileExportSerializer.Deserialize(json);

        Assert.Equal(ProfileExportSerializer.CurrentSchemaVersion,
            JsonNode.Parse(json)!["schemaVersion"]!.GetValue<int>());
        Assert.Equal("game.exe", Assert.Single(
            imported.PluggedIn.ThxAudio!.ApplicationRules).ExecutableName);
        Assert.DoesNotContain("nativeProfile", json, StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public void Serialize_RejectsMalformedThxGainGeometry()
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var curves = new ThxEqualizerCurves([0, 0], [0, 0], [0, 0], [0, 0], [0, 0]);
        var invalid = new ThxAudioProfileSettings(
            ApplicationRoutingEnabled: false,
            Speakers: new(true, true, ThxEqualizerPreset.Game, curves,
                new(false, 0), new(false, 0)),
            Headphones: new(true, true, ThxEqualizerPreset.Game, curves,
                new(false, 0), null),
            ApplicationRules: []);

        Assert.Throws<InvalidDataException>(() => ProfileExportSerializer.Serialize(
            defaults with
            {
                PluggedIn = defaults.PluggedIn with { ThxAudio = invalid },
            },
            "1.0.0",
            DateTimeOffset.UtcNow));
    }

    [Fact]
    public void Deserialize_InvalidThxExecutableNameIsReportedAsInvalidDocument()
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        static ThxEqualizerCurves Curves(int count)
        {
            double[] values = new double[count];
            return new(values, values, values, values, values);
        }
        var settings = new ThxAudioProfileSettings(
            ApplicationRoutingEnabled: true,
            Speakers: new(true, true, ThxEqualizerPreset.Game, Curves(7),
                new(false, 0), new(false, 0)),
            Headphones: new(true, true, ThxEqualizerPreset.Game, Curves(10),
                new(false, 0), null),
            ApplicationRules:
            [
                new("game.exe", ThxApplicationAudioOutput.Game),
            ]);
        string invalidJson = ProfileExportSerializer.Serialize(
            defaults with
            {
                PluggedIn = defaults.PluggedIn with { ThxAudio = settings },
            },
            "1.0.0",
            DateTimeOffset.UtcNow)
            .Replace("game.exe", "bad:name.exe", StringComparison.Ordinal);

        InvalidDataException exception = Assert.Throws<InvalidDataException>(() =>
            ProfileExportSerializer.Deserialize(invalidJson));

        Assert.Equal("The selected file is not a valid OpenBlade profile export.",
            exception.Message);
        Assert.IsType<ArgumentException>(exception.InnerException);
    }

    [Fact]
    public void CustomGpuBoost_RoundTripsInTheCurrentExportOnly()
    {
        var custom = new CustomPerformanceSettings(CustomPerformanceLevel.Boost, CustomPerformanceLevel.Boost);
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet source = defaults with
        {
            PluggedIn = defaults.PluggedIn with { Performance = PerformancePreset.Custom, CustomPerformance = custom },
        };
        string json = ProfileExportSerializer.Serialize(source, "1.0.0", DateTimeOffset.UtcNow);
        Assert.Equal(custom, ProfileExportSerializer.Deserialize(json).PluggedIn.CustomPerformance);
        JsonNode document = JsonNode.Parse(json)!;
        document["schemaVersion"] = 19;
        Assert.Throws<InvalidDataException>(() => ProfileExportSerializer.Deserialize(document.ToJsonString()));
    }

    [Fact]
    public void ExpandedCustom_RoundTripsAndLegacyVersionDefaultsMaximumFansOff()
    {
        var custom = new CustomPerformanceSettings(CustomPerformanceLevel.Boost, CustomPerformanceLevel.High) { MaximumFans = true };
        var defaults = ProfileDefaults.CreateSafeDefaults();
        var profiles = defaults with { PluggedIn = defaults.PluggedIn with { Performance = PerformancePreset.Custom, CustomPerformance = custom } };
        string json = ProfileExportSerializer.Serialize(profiles, "0.28.0", DateTimeOffset.UtcNow);
        Assert.Equal(custom, ProfileExportSerializer.Deserialize(json).PluggedIn.CustomPerformance);
        JsonNode document = JsonNode.Parse(json)!;
        document["schemaVersion"] = 11;
        document["profiles"]!["pluggedIn"]!["customPerformance"]!["cpu"] = "medium";
        document["profiles"]!["pluggedIn"]!["customPerformance"]!.AsObject().Remove("maximumFans");
        Assert.False(ProfileExportSerializer.Deserialize(document.ToJsonString()).PluggedIn.CustomPerformance!.MaximumFans);
    }

    [Fact]
    public void Serialize_WritesReadableVersionedJsonWithEveryProfile()
    {
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        DateTimeOffset exportedAt = new(2026, 7, 20, 9, 30, 0, TimeSpan.Zero);

        string json = ProfileExportSerializer.Serialize(
            profiles,
            "0.1.0+abcdef0",
            exportedAt);

        using JsonDocument document = JsonDocument.Parse(json);
        JsonElement root = document.RootElement;
        Assert.Equal(
            ProfileExportSerializer.CurrentSchemaVersion,
            root.GetProperty("schemaVersion").GetInt32());
        Assert.Equal("0.1.0+abcdef0", root.GetProperty("applicationVersion").GetString());
        Assert.Equal(exportedAt, root.GetProperty("exportedAtUtc").GetDateTimeOffset());
        JsonElement exportedProfiles = root.GetProperty("profiles");
        Assert.Equal(
            "balanced",
            exportedProfiles.GetProperty("pluggedIn").GetProperty("performance").GetString());
        Assert.Equal(
            "batterySaver",
            exportedProfiles.GetProperty("battery").GetProperty("performance").GetString());
        Assert.Equal(
            "balanced",
            exportedProfiles.GetProperty("usbC").GetProperty("performance").GetString());
        Assert.Equal(
            80,
            exportedProfiles.GetProperty("batteryPolicy")
                .GetProperty("chargeLimitPercent")
                .GetInt32());
        Assert.True(exportedProfiles.GetProperty("pluggedIn")
            .GetProperty("batteryProtectionEnabled").GetBoolean());
        Assert.True(exportedProfiles.GetProperty("battery")
            .GetProperty("batteryProtectionEnabled").GetBoolean());
        Assert.True(exportedProfiles.GetProperty("usbC")
            .GetProperty("batteryProtectionEnabled").GetBoolean());
        Assert.False(exportedProfiles.GetProperty("pluggedIn")
            .TryGetProperty("windowsPowerMode", out _));
        Assert.Equal(
            JsonValueKind.Null,
            exportedProfiles.GetProperty("windowsPowerModes")
                .GetProperty("balanced").ValueKind);
    }

    [Fact]
    public void Serialize_RejectsMissingVersion()
    {
        Assert.Throws<ArgumentException>(() => ProfileExportSerializer.Serialize(
            ProfileDefaults.CreateSafeDefaults(),
            " ",
            DateTimeOffset.UtcNow));
    }

    [Fact]
    public void Deserialize_RoundTripsEveryProfile()
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet expected = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = new CustomPerformanceSettings(
                    CustomPerformanceLevel.High,
                    CustomPerformanceLevel.Medium),
                GpuClockTuning = new GpuClockTuningSettings(
                    Enabled: true,
                    new GpuClockOffsetSettings(125, 500)),
                LaptopBehavior = new LaptopBehaviorProfileSettings(
                    StartupAnimationEnabled: true,
                    FunctionKeyPrimary: FunctionKeyPrimaryMode.FunctionKeys,
                    GamingModeEnabled: false)
                {
                    GamingModeKeyPolicy = new GamingModeKeyPolicy(
                        BlockWindowsKey: true,
                        BlockAltTab: true),
                },
            },
            WindowsPowerModes = defaults.WindowsPowerModes.WithPerformance(
                PerformancePreset.Custom,
                WindowsPowerMode.BestPerformance),
        };
        string json = ProfileExportSerializer.Serialize(
            expected,
            "0.1.0+abcdef0",
            DateTimeOffset.UtcNow);

        ProfileSet actual = ProfileExportSerializer.Deserialize(json);

        Assert.Equal(expected, actual);
    }

    [Fact]
    public void Deserialize_VersionElevenRoundTripsWholePercentChargeLimit()
    {
        ProfileSet expected = ProfileDefaults.CreateSafeDefaults() with
        {
            BatteryPolicy = BatteryPolicy.Create(99),
        };

        string json = ProfileExportSerializer.Serialize(
            expected,
            "0.17.0",
            DateTimeOffset.UtcNow);

        Assert.Equal(expected, ProfileExportSerializer.Deserialize(json));
    }

    [Fact]
    public void Deserialize_VersionSevenPreservesBatteryProtectionAndLeavesPowerModeUnmanaged()
    {
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        profiles = profiles with
        {
            PluggedIn = profiles.PluggedIn with
            {
                BatteryProtectionEnabled = false,
            },
            Battery = profiles.Battery with
            {
                BatteryProtectionEnabled = true,
                WindowsPowerMode = WindowsPowerMode.BestPowerEfficiency,
            },
            UsbC = profiles.UsbC with
            {
                BatteryProtectionEnabled = false,
            },
        };
        string legacyJson = ProfileExportSerializer.Serialize(
            profiles,
            "0.5.6",
            DateTimeOffset.UtcNow).Replace(
                $"\"schemaVersion\": {ProfileExportSerializer.CurrentSchemaVersion}",
                "\"schemaVersion\": 7",
                StringComparison.Ordinal);

        ProfileSet imported = ProfileExportSerializer.Deserialize(legacyJson);

        Assert.False(imported.PluggedIn.BatteryProtectionEnabled);
        Assert.True(imported.Battery.BatteryProtectionEnabled);
        Assert.False(imported.UsbC.BatteryProtectionEnabled);
        Assert.Null(imported.Battery.WindowsPowerMode);
        Assert.Equal(
            WindowsPowerModeAssociations.LeaveUnchanged,
            imported.WindowsPowerModes);
    }

    [Theory]
    [InlineData(WindowsPowerMode.BestPerformance)]
    [InlineData(WindowsPowerMode.BestPowerEfficiency)]
    public void Deserialize_VersionNineMigratesPresetWindowsPowerModes(WindowsPowerMode performanceMode)
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet legacy = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                Performance = PerformancePreset.Performance,
            },
        };
        JsonObject document = JsonNode.Parse(ProfileExportSerializer.Serialize(
            legacy,
            "0.14.2",
            DateTimeOffset.UtcNow))!.AsObject();
        document["schemaVersion"] = 9;
        JsonObject profiles = document["profiles"]!.AsObject();
        profiles.Remove("windowsPowerModes");
        profiles["pluggedIn"]!["windowsPowerMode"] = JsonNamingPolicy.CamelCase.ConvertName(performanceMode.ToString());
        profiles["battery"]!["windowsPowerMode"] = "bestPowerEfficiency";
        profiles["usbC"]!["windowsPowerMode"] = "balanced";

        ProfileSet imported = ProfileExportSerializer.Deserialize(document.ToJsonString());

        Assert.Equal(performanceMode,
            imported.WindowsPowerModes.Performance);
        Assert.Null(imported.WindowsPowerModes.ForPerformance(PerformancePreset.Turbo));
        Assert.Null(imported.WindowsPowerModes.ForPerformance(PerformancePreset.MaximumPower));
        Assert.Null(imported.WindowsPowerModes.ForPerformance(PerformancePreset.Gaming));
        Assert.Null(imported.WindowsPowerModes.ForPerformance(PerformancePreset.Creator));
        Assert.Equal(WindowsPowerMode.BestPowerEfficiency,
            imported.WindowsPowerModes.BatterySaver);
        Assert.Equal(WindowsPowerMode.Balanced,
            imported.WindowsPowerModes.Balanced);
        Assert.Null(imported.WindowsPowerModes.Silent);
        Assert.Null(imported.PluggedIn.WindowsPowerMode);
    }

    [Fact]
    public void Deserialize_VersionNinePreservesAgreeingSamePresetAssociation()
    {
        JsonObject document = CreateVersionNineDocument();
        JsonObject profiles = document["profiles"]!.AsObject();
        profiles["pluggedIn"]!["windowsPowerMode"] = "balanced";
        profiles["usbC"]!["windowsPowerMode"] = "balanced";

        ProfileSet imported = ProfileExportSerializer.Deserialize(document.ToJsonString());

        Assert.Equal(WindowsPowerMode.Balanced, imported.WindowsPowerModes.Balanced);
    }

    [Fact]
    public void Deserialize_VersionNineConflictingSamePresetLeavesWindowsUnchanged()
    {
        JsonObject document = CreateVersionNineDocument();
        JsonObject profiles = document["profiles"]!.AsObject();
        profiles["pluggedIn"]!["windowsPowerMode"] = "bestPerformance";
        profiles["usbC"]!["windowsPowerMode"] = "balanced";

        ProfileSet imported = ProfileExportSerializer.Deserialize(document.ToJsonString());

        Assert.Null(imported.WindowsPowerModes.Balanced);
    }

    [Fact]
    public void Deserialize_VersionNineConfiguredAndNullSamePresetLeavesWindowsUnchanged()
    {
        JsonObject document = CreateVersionNineDocument();
        JsonObject profiles = document["profiles"]!.AsObject();
        profiles["pluggedIn"]!["windowsPowerMode"] = "bestPerformance";

        ProfileSet imported = ProfileExportSerializer.Deserialize(document.ToJsonString());

        Assert.Null(imported.WindowsPowerModes.Balanced);
    }

    [Fact]
    public void Deserialize_VersionNineRejectsNumericLegacyWindowsPowerMode()
    {
        JsonObject document = CreateVersionNineDocument();
        document["profiles"]!["pluggedIn"]!["windowsPowerMode"] = 999;

        InvalidDataException exception = Assert.Throws<InvalidDataException>(() =>
            ProfileExportSerializer.Deserialize(document.ToJsonString()));

        Assert.Contains("not a valid OpenBlade profile export", exception.Message);
    }

    [Fact]
    public void Deserialize_VersionTenRejectsMissingWindowsPowerModes()
    {
        JsonObject document = JsonNode.Parse(ProfileExportSerializer.Serialize(
            ProfileDefaults.CreateSafeDefaults(),
            "0.15.0",
            DateTimeOffset.UtcNow))!.AsObject();
        document["schemaVersion"] = 10;
        document["profiles"]!.AsObject().Remove("windowsPowerModes");

        InvalidDataException exception = Assert.Throws<InvalidDataException>(() =>
            ProfileExportSerializer.Deserialize(document.ToJsonString()));

        Assert.Contains("missing Windows power mode associations", exception.Message);
    }

    [Fact]
    public void Deserialize_VersionTenPreservesLegacyChargeLimit()
    {
        ProfileSet expected = ProfileDefaults.CreateSafeDefaults() with
        {
            BatteryPolicy = BatteryPolicy.Create(75),
        };
        string json = ProfileExportSerializer.Serialize(
            expected,
            "0.16.0",
            DateTimeOffset.UtcNow).Replace(
                $"\"schemaVersion\": {ProfileExportSerializer.CurrentSchemaVersion}",
                "\"schemaVersion\": 10",
                StringComparison.Ordinal);

        Assert.Equal(expected, ProfileExportSerializer.Deserialize(json));
    }

    [Fact]
    public void Deserialize_VersionTenRejectsVersionElevenChargeLimit()
    {
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults() with
        {
            BatteryPolicy = BatteryPolicy.Create(99),
        };
        string json = ProfileExportSerializer.Serialize(
            profiles,
            "0.17.0",
            DateTimeOffset.UtcNow).Replace(
                $"\"schemaVersion\": {ProfileExportSerializer.CurrentSchemaVersion}",
                "\"schemaVersion\": 10",
                StringComparison.Ordinal);

        InvalidDataException exception = Assert.Throws<InvalidDataException>(() =>
            ProfileExportSerializer.Deserialize(json));

        Assert.Contains("schemas 1 through 10", exception.Message);
    }

    [Theory]
    [InlineData("null")]
    [InlineData("[]")]
    [InlineData("\"invalid\"")]
    public void Deserialize_VersionTenRejectsNonObjectProfiles(string profilesJson)
    {
        string json = $$"""
            {
              "schemaVersion": 10,
              "applicationVersion": "0.16.0",
              "exportedAtUtc": "2026-08-20T00:00:00+00:00",
              "profiles": {{profilesJson}}
            }
            """;

        InvalidDataException exception = Assert.Throws<InvalidDataException>(() =>
            ProfileExportSerializer.Deserialize(json));

        Assert.Contains("missing Windows power mode associations", exception.Message);
    }

    private static JsonObject CreateVersionNineDocument()
    {
        JsonObject document = JsonNode.Parse(ProfileExportSerializer.Serialize(
            ProfileDefaults.CreateSafeDefaults(),
            "0.14.2",
            DateTimeOffset.UtcNow))!.AsObject();
        document["schemaVersion"] = 9;
        document["profiles"]!.AsObject().Remove("windowsPowerModes");
        return document;
    }

    [Fact]
    public void Deserialize_VersionFiveMigratesCustomGpuClockOffsets()
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var offsets = new GpuClockOffsetSettings(125, 500);
        ProfileSet legacy = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = new CustomPerformanceSettings(
                    CustomPerformanceLevel.High,
                    CustomPerformanceLevel.Medium)
                {
                    GpuClockOffsets = offsets,
                },
            },
        };
        string json = ProfileExportSerializer.Serialize(
            legacy,
            "0.1.0+abcdef0",
            DateTimeOffset.UtcNow).Replace(
                $"\"schemaVersion\": {ProfileExportSerializer.CurrentSchemaVersion}",
                "\"schemaVersion\": 5",
                StringComparison.Ordinal);

        ProfileSet imported = ProfileExportSerializer.Deserialize(json);

        Assert.Null(imported.PluggedIn.CustomPerformance?.GpuClockOffsets);
        Assert.Equal(
            new GpuClockTuningSettings(Enabled: true, offsets),
            imported.PluggedIn.GpuClockTuning);
    }

    [Theory]
    [InlineData(PerformancePreset.Balanced, false)]
    [InlineData(PerformancePreset.Balanced, true)]
    [InlineData(PerformancePreset.Custom, true)]
    public void Deserialize_PreservesDormantLegacyOffsetsAndExplicitGpuTuning(
        PerformancePreset performance,
        bool hasExplicitTuning)
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var legacyOffsets = new GpuClockOffsetSettings(125, 500);
        GpuClockTuningSettings? explicitTuning = hasExplicitTuning
            ? new GpuClockTuningSettings(false, new GpuClockOffsetSettings(50, 100))
            : null;
        ProfileSet profiles = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                Performance = performance,
                CustomPerformance = CustomPerformanceSettings.Default with
                {
                    GpuClockOffsets = legacyOffsets,
                },
                GpuClockTuning = explicitTuning,
            },
        };
        string json = ProfileExportSerializer.Serialize(
            profiles,
            "0.1.0+abcdef0",
            DateTimeOffset.UtcNow);

        ProfileSet imported = ProfileExportSerializer.Deserialize(json);

        Assert.Equal(explicitTuning, imported.PluggedIn.GpuClockTuning);
        Assert.Equal(legacyOffsets, imported.PluggedIn.CustomPerformance?.GpuClockOffsets);
    }

    [Fact]
    public void Deserialize_VersionFiveDoesNotMigrateGpuTuningOutsidePluggedIn()
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var offsets = new GpuClockOffsetSettings(125, 500);
        var legacyCustom = new CustomPerformanceSettings(
            CustomPerformanceLevel.High,
            CustomPerformanceLevel.Medium)
        {
            GpuClockOffsets = offsets,
        };
        ProfileSet legacy = defaults with
        {
            Battery = defaults.Battery with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = legacyCustom,
            },
            UsbC = defaults.UsbC with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = legacyCustom,
            },
        };
        string json = ProfileExportSerializer.Serialize(
            legacy,
            "0.1.0+abcdef0",
            DateTimeOffset.UtcNow).Replace(
                $"\"schemaVersion\": {ProfileExportSerializer.CurrentSchemaVersion}",
                "\"schemaVersion\": 5",
                StringComparison.Ordinal);

        ProfileSet imported = ProfileExportSerializer.Deserialize(json);

        Assert.Null(imported.Battery.GpuClockTuning);
        Assert.Equal(offsets, imported.Battery.CustomPerformance?.GpuClockOffsets);
        Assert.Null(imported.UsbC.GpuClockTuning);
        Assert.Equal(offsets, imported.UsbC.CustomPerformance?.GpuClockOffsets);
    }

    [Fact]
    public void Deserialize_RejectsUnsupportedSchema()
    {
        string json = ProfileExportSerializer.Serialize(
            ProfileDefaults.CreateSafeDefaults(),
            "0.1.0+abcdef0",
            DateTimeOffset.UtcNow).Replace(
                $"\"schemaVersion\": {ProfileExportSerializer.CurrentSchemaVersion}",
                $"\"schemaVersion\": {ProfileExportSerializer.CurrentSchemaVersion + 1}",
                StringComparison.Ordinal);

        InvalidDataException exception = Assert.Throws<InvalidDataException>(
            () => ProfileExportSerializer.Deserialize(json));

        Assert.Contains($"schema {ProfileExportSerializer.CurrentSchemaVersion + 1}", exception.Message, StringComparison.OrdinalIgnoreCase);
        Assert.Contains("newer version", exception.Message, StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public void Deserialize_RejectsObsoleteSchemaThroughVersionDispatcher()
    {
        string json = ProfileExportSerializer.Serialize(
            ProfileDefaults.CreateSafeDefaults(),
            "0.1.0+abcdef0",
            DateTimeOffset.UtcNow).Replace(
                $"\"schemaVersion\": {ProfileExportSerializer.CurrentSchemaVersion}",
                "\"schemaVersion\": 0",
                StringComparison.Ordinal);

        InvalidDataException exception = Assert.Throws<InvalidDataException>(
            () => ProfileExportSerializer.Deserialize(json));

        Assert.Contains("schema 0", exception.Message, StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public void Deserialize_Version1WithoutLaptopBehaviorMigratesAsUnconfigured()
    {
        string json = ProfileExportSerializer.Serialize(
            ProfileDefaults.CreateSafeDefaults(),
            "0.1.0+abcdef0",
            DateTimeOffset.UtcNow).Replace(
                $"\"schemaVersion\": {ProfileExportSerializer.CurrentSchemaVersion}",
                "\"schemaVersion\": 1",
                StringComparison.Ordinal);

        ProfileSet imported = ProfileExportSerializer.Deserialize(json);

        Assert.False(imported.PluggedIn.EffectiveLaptopBehavior.IsConfigured);
        Assert.False(imported.UsbC.EffectiveLaptopBehavior.IsConfigured);
        Assert.False(imported.Battery.EffectiveLaptopBehavior.IsConfigured);
    }

    [Fact]
    public void Deserialize_NormalizesInvalidAudioMeterDecay()
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet profiles = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                Lighting = LightingSettingsFactory.AudioMeter(1, 50, 375),
            },
        };
        string json = ProfileExportSerializer.Serialize(
            profiles,
            "0.1.0+abcdef0",
            DateTimeOffset.UtcNow);

        ProfileSet imported = ProfileExportSerializer.Deserialize(json);

        Assert.Equal(
            500,
            Assert.IsType<AudioMeterLightingParameters>(
                imported.PluggedIn.Lighting.Parameters).DecayMilliseconds);
    }

    [Fact]
    public void Deserialize_RejectsNumericEnumValues()
    {
        string json = ProfileExportSerializer.Serialize(
            ProfileDefaults.CreateSafeDefaults(),
            "0.1.0+abcdef0",
            DateTimeOffset.UtcNow).Replace(
                "\"performance\": \"balanced\"",
                "\"performance\": 999",
                StringComparison.Ordinal);

        Assert.Throws<InvalidDataException>(() =>
            ProfileExportSerializer.Deserialize(json));
    }

    [Theory]
    [InlineData("")]
    [InlineData("not json")]
    [InlineData("{\"profiles\":{}}")]
    [InlineData("{\"schemaVersion\":1,\"unexpected\":true}")]
    public void Deserialize_RejectsInvalidDocuments(string json)
    {
        Assert.Throws<InvalidDataException>(() =>
            ProfileExportSerializer.Deserialize(json));
    }
}
