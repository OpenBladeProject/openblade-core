using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

public sealed class ProfileStoreTests : IDisposable
{
    private readonly string storeDirectory = Path.Combine(
        Path.GetTempPath(),
        "OpenBlade.Tests",
        Guid.NewGuid().ToString("N"));

    [Theory]
    [InlineData(22, false)]
    [InlineData(23, true)]
    public void BatterySaverStopPreference_MigratesOffAndPreservesOrdinaryIntent(int schema, bool expected)
    {
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        profiles = profiles with { Battery = profiles.Battery with { StopFansInBatterySaver = true } };
        var store = new ProfileStore(Path.Combine(storeDirectory, "stop-profiles.json"));
        byte[] json = JsonSerializer.SerializeToUtf8Bytes(new ProfileDocument(schema, profiles),
            ProfileStore.SerializerOptions);
        ProfileSet result = store.ReadDocument(json);
        Assert.Equal(expected, result.Battery.StopFansInBatterySaver);
        Assert.Equal(profiles.Battery.Fans, result.Battery.Fans);
        Assert.Equal(profiles.Battery.FanControl, result.Battery.FanControl);
    }

    [Theory]
    [InlineData(PerformancePreset.Gaming)]
    [InlineData(PerformancePreset.Creator)]
    [InlineData(PerformancePreset.MaximumPower)]
    public void StoredMappedCurvePresetsRoundTripWithoutCurrentCapabilityAdmission(PerformancePreset performance)
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var settings = new FanControlSettings(FanMode.ManualCurve, 5500,
            new ManualFanCurve([new(40, 2200), new(80, 5500)], [new(40, 2200), new(80, 5500)], true));
        ProfileSet profiles = defaults with
        {
            PluggedIn = defaults.PluggedIn with { Performance = performance, Fans = FanMode.ManualCurve, FanControl = settings },
        };
        DeviceCapabilities capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            FanModes = new HashSet<FanMode> { FanMode.Automatic },
        };
        var store = new ProfileStore(Path.Combine(storeDirectory, "retained-mapped.json"),
            ProfileSetValidator.CreateForDeviceCapabilities(capabilities));
        byte[] json = JsonSerializer.SerializeToUtf8Bytes(new ProfileDocument(ProfileStore.CurrentSchemaVersion, profiles),
            ProfileStore.SerializerOptions);
        ProfileSet loaded = store.ReadDocument(json);
        Assert.Equal(performance, loaded.PluggedIn.Performance);
        Assert.Equal(settings, loaded.PluggedIn.FanControl);
    }

    [Fact]
    public void OperationalStopCannotBeSavedAsOrdinaryFanMode()
    {
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        profiles = profiles with
        {
            Battery = profiles.Battery with
            {
                Fans = FanMode.Stop,
                FanControl = FanControlSettings.FromLegacy(FanMode.Stop),
            },
        };
        Assert.Throws<InvalidDataException>(() => ProfileSetValidator.CreateUnverifiedSafeDefaults().Validate(profiles));
    }

    [Fact]
    public async Task CustomGpuBoostRoundTripsAndArrivesWithItsOwnSchema()
    {
        var store = new ProfileStore(Path.Combine(storeDirectory, "profiles.json"));
        var boost = new CustomPerformanceSettings(CustomPerformanceLevel.High, CustomPerformanceLevel.Boost);
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var game = new ApplicationProfileDefinition(Guid.NewGuid(), "Game", @"C:\Games\game.exe",
            ApplicationActivationMode.Foreground,
            new ApplicationProfileOverrideSet { PluggedIn = new() { CustomPerformance = boost } });
        ProfileSet power = defaults with
        {
            PluggedIn = defaults.PluggedIn with { Performance = PerformancePreset.Custom, CustomPerformance = boost },
        };
        ProfileSet application = defaults with { ApplicationProfiles = [game] };
        await store.SaveAsync(power with { ApplicationProfiles = [game] }, default);
        ProfileSet loaded = (await store.LoadAsync(default)).Profiles;
        Assert.Equal(boost, loaded.PluggedIn.CustomPerformance);
        Assert.Equal(boost, Assert.Single(loaded.ApplicationProfiles).Overrides.PluggedIn!.CustomPerformance);

        // Schema 28 builds refuse GPU Boost, so an entry there was not written by OpenBlade.
        foreach (ProfileSet profiles in new[] { power, application })
        {
            Assert.Throws<InvalidDataException>(() => store.ReadDocument(JsonSerializer.SerializeToUtf8Bytes(
                new ProfileDocument(28, profiles), ProfileStore.SerializerOptions), out _));
        }

        // CPU Boost keeps loading from the schemas that already had it.
        var cpuBoost = new CustomPerformanceSettings(CustomPerformanceLevel.Boost, CustomPerformanceLevel.High);
        Assert.Equal(cpuBoost, store.ReadDocument(JsonSerializer.SerializeToUtf8Bytes(
            new ProfileDocument(28, defaults with { PluggedIn = power.PluggedIn with { CustomPerformance = cpuBoost } }),
            ProfileStore.SerializerOptions), out bool migrated).PluggedIn.CustomPerformance);
        Assert.True(migrated);
    }

    [Fact]
    public async Task CoolingPadSettingsRoundTripAndArriveWithTheirOwnSchema()
    {
        var store = new ProfileStore(Path.Combine(storeDirectory, "profiles.json"));
        var pad = new CoolingPadSettings { FanMode = CoolingPadFanMode.Fixed, FixedRpm = 900 };
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var game = new ApplicationProfileDefinition(Guid.NewGuid(), "Game", @"C:\Games\game.exe",
            ApplicationActivationMode.Foreground,
            new ApplicationProfileOverrideSet { Battery = new() { CoolingPad = pad with { FixedRpm = 2400 } } });
        ProfileSet power = defaults with { PluggedIn = defaults.PluggedIn with { CoolingPad = pad } };
        ProfileSet application = defaults with { ApplicationProfiles = [game] };
        await store.SaveAsync(power with { ApplicationProfiles = [game] }, default);
        ProfileSet loaded = (await store.LoadAsync(default)).Profiles;
        Assert.Equal(pad, loaded.PluggedIn.CoolingPad);
        Assert.Null(loaded.Battery.CoolingPad);
        Assert.Equal(2400, Assert.Single(loaded.ApplicationProfiles).Overrides.Battery!.CoolingPad!.FixedRpm);

        // An earlier schema had no such entry, so one there was not written by OpenBlade.
        foreach (ProfileSet profiles in new[] { power, application })
        {
            Assert.Throws<InvalidDataException>(() => store.ReadDocument(JsonSerializer.SerializeToUtf8Bytes(
                new ProfileDocument(27, profiles), ProfileStore.SerializerOptions), out _));
        }
        Assert.Null(store.ReadDocument(JsonSerializer.SerializeToUtf8Bytes(
            new ProfileDocument(27, defaults), ProfileStore.SerializerOptions), out bool migrated).PluggedIn.CoolingPad);
        Assert.True(migrated);

        // Out-of-range values, entries that manage nothing, and the app permission are refused.
        foreach (CoolingPadSettings invalid in new[]
        {
            pad with { FixedRpm = 100_000 }, CoolingPadSettings.Default, pad with { AllowDemandApi = true },
        })
        {
            await Assert.ThrowsAnyAsync<Exception>(() => store.SaveAsync(
                defaults with { Battery = defaults.Battery with { CoolingPad = invalid } }, default));
        }
        Assert.Equal(pad, (await store.LoadAsync(default)).Profiles.PluggedIn.CoolingPad);
    }

    [Fact]
    public async Task SaveThenLoad_RoundTripsProfiles()
    {
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileStore store = new(path);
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
                    GamingModeEnabled: true)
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

        await store.SaveAsync(expected, CancellationToken.None);
        ProfileLoadResult result = await store.LoadAsync(CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Equal(expected, result.Profiles);
        Assert.False(File.Exists(path + ".tmp"));
    }

    [Theory]
    [InlineData(22)]
    [InlineData(23)]
    [InlineData(ProfileStore.CurrentSchemaVersion)]
    public async Task PreviousAndCurrentSchemas_PreserveSettingsAndUseOptionalIndependentAssociations(int schema)
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var definition = new ApplicationProfileDefinition(Guid.NewGuid(), "Game", @"C:\Games\game.exe",
            ApplicationActivationMode.WhileRunningAfterActivation, new ApplicationProfileOverrideSet
            {
                PluggedIn = new ApplicationPowerProfileOverride
                {
                    Performance = schema >= 23 ? PerformancePreset.Creator : PerformancePreset.Performance,
                },
            });
        ProfileSet configured = defaults with
        {
            ApplicationProfiles = [definition],
            PluggedIn = defaults.PluggedIn with
            {
                Performance = schema >= 23 ? PerformancePreset.Gaming : PerformancePreset.Balanced,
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
        JsonObject document = JsonSerializer.SerializeToNode(new ProfileDocument(schema, configured),
            ProfileStore.SerializerOptions)!.AsObject();
        if (schema == 22)
        {
            JsonObject associations = document["profiles"]!["windowsPowerModes"]!.AsObject();
            Assert.True(associations.Remove("turbo"));
            Assert.True(associations.Remove("maximumPower"));
            Assert.True(associations.Remove("gaming"));
            Assert.True(associations.Remove("creator"));
        }
        await File.WriteAllTextAsync(path, document.ToJsonString());
        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(CancellationToken.None);
        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Equal(definition, Assert.Single(result.Profiles.ApplicationProfiles));
        Assert.Equal((byte)65, result.Profiles.PluggedIn.Display!.BrightnessPercent);
        Assert.Equal(configured.PluggedIn.Performance, result.Profiles.PluggedIn.Performance);
        Assert.Equal(WindowsPowerMode.BestPowerEfficiency, result.Profiles.WindowsPowerModes.Performance);
        Assert.Equal(schema == 22 ? null : WindowsPowerMode.BestPerformance, result.Profiles.WindowsPowerModes.Turbo);
        Assert.Equal(schema == 22 ? null : WindowsPowerMode.Balanced, result.Profiles.WindowsPowerModes.MaximumPower);
        Assert.Equal(schema == 22 ? null : WindowsPowerMode.BestPerformance, result.Profiles.WindowsPowerModes.Gaming);
        Assert.Equal(schema == 22 ? null : WindowsPowerMode.BestPowerEfficiency, result.Profiles.WindowsPowerModes.Creator);
        Assert.Equal(ProfileStore.CurrentSchemaVersion, JsonNode.Parse(await File.ReadAllTextAsync(path))!["schemaVersion"]!.GetValue<int>());
    }

    [Fact]
    public async Task SaveThenLoad_RoundTripsSemanticThxSettings()
    {
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        static ThxEqualizerCurves Curves(int count, double gain)
        {
            double[] values = Enumerable.Repeat(gain, count).ToArray();
            return new(values, values, values, values, values);
        }
        ThxAudioProfileSettings expected = new(
            ApplicationRoutingEnabled: true,
            Speakers: new(
                SpatialEnabled: true,
                EqualizerEnabled: true,
                SelectedPreset: ThxEqualizerPreset.Movie,
                EqualizerCurves: Curves(7, 1.5),
                VoiceClarity: new(true, 25),
                SoundNormalization: new(true, 50)),
            Headphones: new(
                SpatialEnabled: true,
                EqualizerEnabled: true,
                SelectedPreset: ThxEqualizerPreset.Custom,
                EqualizerCurves: Curves(10, -2),
                VoiceClarity: new(true, 40),
                SoundNormalization: null),
            ApplicationRules:
            [
                new("GAME.EXE", ThxApplicationAudioOutput.Competitive),
            ]);

        await new ProfileStore(path).SaveAsync(defaults with
        {
            PluggedIn = defaults.PluggedIn with { ThxAudio = expected },
        }, CancellationToken.None);
        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(CancellationToken.None);

        ThxAudioProfileSettings actual = Assert.IsType<ThxAudioProfileSettings>(
            result.Profiles.PluggedIn.ThxAudio);
        Assert.True(actual.ApplicationRoutingEnabled);
        Assert.Equal(ThxEqualizerPreset.Movie, actual.Speakers.SelectedPreset);
        Assert.Equal(expected.Speakers.EqualizerCurves.Game, actual.Speakers.EqualizerCurves.Game);
        Assert.Equal("game.exe", Assert.Single(actual.ApplicationRules).ExecutableName);
        Assert.Contains($"\"schemaVersion\": {ProfileStore.CurrentSchemaVersion}",
            await File.ReadAllTextAsync(path), StringComparison.Ordinal);
    }

    [Fact]
    public async Task Load_Schema20PreservesUnconfiguredThxAsNullAndRewritesSchema()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        await File.WriteAllBytesAsync(path, JsonSerializer.SerializeToUtf8Bytes(
            new ProfileDocument(20, ProfileDefaults.CreateSafeDefaults()),
            ProfileStore.SerializerOptions));

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(CancellationToken.None);

        Assert.Null(result.Profiles.PluggedIn.ThxAudio);
        Assert.Null(result.Profiles.Battery.ThxAudio);
        Assert.Null(result.Profiles.UsbC.ThxAudio);
        Assert.Contains($"\"schemaVersion\": {ProfileStore.CurrentSchemaVersion}",
            await File.ReadAllTextAsync(path), StringComparison.Ordinal);
    }

    [Fact]
    public async Task Load_InvalidThxExecutableNameQuarantinesOriginalDocument()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet configured = defaults with
        {
            PluggedIn = defaults.PluggedIn with { ThxAudio = CreateThxSettings() },
        };
        string invalidJson = JsonSerializer.Serialize(
                new ProfileDocument(ProfileStore.CurrentSchemaVersion, configured),
                ProfileStore.SerializerOptions)
            .Replace("game.exe", "bad:name.exe", StringComparison.Ordinal);
        await File.WriteAllTextAsync(path, invalidJson);

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(CancellationToken.None);

        Assert.True(result.RecoveredFromInvalidFile);
        Assert.Equal(ConfigurationLoadDisposition.Quarantined, result.Disposition);
        Assert.Equal(invalidJson, await File.ReadAllTextAsync(path));
    }

    [Fact]
    public async Task Load_Schema11MigratesWindowsPowerModeToLeaveUnchanged()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet mislabeledLegacy = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                WindowsPowerMode = WindowsPowerMode.BestPerformance,
            },
        };
        await File.WriteAllBytesAsync(
            path,
            JsonSerializer.SerializeToUtf8Bytes(
                new ProfileDocument(ProfileStore.FormerSchemaVersion, mislabeledLegacy),
                ProfileStore.SerializerOptions));

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Null(result.Profiles.PluggedIn.WindowsPowerMode);
        Assert.Equal(
            WindowsPowerModeAssociations.LeaveUnchanged,
            result.Profiles.WindowsPowerModes);
        Assert.True(result.Profiles.PluggedIn.BatteryProtectionEnabled);
        Assert.Contains(
            $"\"schemaVersion\": {ProfileStore.CurrentSchemaVersion}",
            await File.ReadAllTextAsync(path),
            StringComparison.Ordinal);
    }

    [Theory]
    [InlineData(WindowsPowerMode.BestPerformance)]
    [InlineData(WindowsPowerMode.BestPowerEfficiency)]
    public async Task Load_Schema12MigratesDistinctPresetAssociations(WindowsPowerMode performanceMode)
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet configured = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                Performance = PerformancePreset.Performance,
                WindowsPowerMode = performanceMode,
            },
            Battery = defaults.Battery with
            {
                WindowsPowerMode = WindowsPowerMode.BestPowerEfficiency,
            },
            UsbC = defaults.UsbC with
            {
                WindowsPowerMode = WindowsPowerMode.Balanced,
            },
        };
        await File.WriteAllBytesAsync(
            path,
            JsonSerializer.SerializeToUtf8Bytes(
                new ProfileDocument(ProfileStore.PreviousSchemaVersion, configured),
                ProfileStore.SerializerOptions));

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Equal(
            performanceMode,
            result.Profiles.WindowsPowerModes.Performance);
        Assert.Null(result.Profiles.WindowsPowerModes.ForPerformance(PerformancePreset.Turbo));
        Assert.Null(result.Profiles.WindowsPowerModes.ForPerformance(PerformancePreset.MaximumPower));
        Assert.Null(result.Profiles.WindowsPowerModes.ForPerformance(PerformancePreset.Gaming));
        Assert.Null(result.Profiles.WindowsPowerModes.ForPerformance(PerformancePreset.Creator));
        Assert.Equal(
            WindowsPowerMode.BestPowerEfficiency,
            result.Profiles.WindowsPowerModes.BatterySaver);
        Assert.Equal(
            WindowsPowerMode.Balanced,
            result.Profiles.WindowsPowerModes.Balanced);
        Assert.Null(result.Profiles.WindowsPowerModes.Silent);
        Assert.Null(result.Profiles.PluggedIn.WindowsPowerMode);
        Assert.Null(result.Profiles.Battery.WindowsPowerMode);
        Assert.Null(result.Profiles.UsbC.WindowsPowerMode);
        Assert.Contains(
            $"\"schemaVersion\": {ProfileStore.CurrentSchemaVersion}",
            await File.ReadAllTextAsync(path),
            StringComparison.Ordinal);
    }

    [Fact]
    public async Task Load_Schema14ConflictingSamePresetLeavesWindowsUnchanged()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet conflicting = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                WindowsPowerMode = WindowsPowerMode.BestPerformance,
            },
            UsbC = defaults.UsbC with
            {
                WindowsPowerMode = WindowsPowerMode.Balanced,
            },
        };
        await File.WriteAllBytesAsync(
            path,
            JsonSerializer.SerializeToUtf8Bytes(
                new ProfileDocument(
                    ProfileStore.LegacyWindowsPowerModeSchemaVersion,
                    conflicting),
                ProfileStore.SerializerOptions));

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Null(result.Profiles.WindowsPowerModes.Balanced);
    }

    [Fact]
    public async Task Load_Schema14AgreeingSamePresetPreservesAssociation()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet agreeing = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                WindowsPowerMode = WindowsPowerMode.Balanced,
            },
            UsbC = defaults.UsbC with
            {
                WindowsPowerMode = WindowsPowerMode.Balanced,
            },
        };
        await File.WriteAllBytesAsync(
            path,
            JsonSerializer.SerializeToUtf8Bytes(
                new ProfileDocument(
                    ProfileStore.LegacyWindowsPowerModeSchemaVersion,
                    agreeing),
                ProfileStore.SerializerOptions));

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Equal(
            WindowsPowerMode.Balanced,
            result.Profiles.WindowsPowerModes.Balanced);
    }

    [Fact]
    public async Task Load_Schema14ConfiguredAndNullSamePresetLeavesWindowsUnchanged()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet mixed = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                WindowsPowerMode = WindowsPowerMode.BestPerformance,
            },
        };
        await File.WriteAllBytesAsync(
            path,
            JsonSerializer.SerializeToUtf8Bytes(
                new ProfileDocument(
                    ProfileStore.LegacyWindowsPowerModeSchemaVersion,
                    mixed),
                ProfileStore.SerializerOptions));

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Null(result.Profiles.WindowsPowerModes.Balanced);
    }

    [Fact]
    public void ReadDocument_Schema14RejectsUndefinedLegacyWindowsPowerModeBeforeMigration()
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet malformed = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                WindowsPowerMode = (WindowsPowerMode)999,
            },
        };
        byte[] json = JsonSerializer.SerializeToUtf8Bytes(
            new ProfileDocument(
                ProfileStore.LegacyWindowsPowerModeSchemaVersion,
                malformed),
            ProfileStore.SerializerOptions);

        InvalidDataException exception = Assert.Throws<InvalidDataException>(() =>
            new ProfileStore("unused").ReadDocument(json));

        Assert.Contains("legacy plugged-in Windows power mode is undefined", exception.Message);
    }

    [Fact]
    public void ReadDocument_CurrentSchemaRejectsMissingWindowsPowerModes()
    {
        JsonObject document = JsonSerializer.SerializeToNode(
            new ProfileDocument(
                ProfileStore.CurrentSchemaVersion,
                ProfileDefaults.CreateSafeDefaults()),
            ProfileStore.SerializerOptions)!.AsObject();
        document["profiles"]!.AsObject().Remove("windowsPowerModes");

        InvalidDataException exception = Assert.Throws<InvalidDataException>(() =>
            new ProfileStore("unused").ReadDocument(
                JsonSerializer.SerializeToUtf8Bytes(document)));

        Assert.Contains("missing Windows power mode associations", exception.Message);
    }

    [Fact]
    public async Task Load_CurrentSchemaNullProfilesPreservesQuarantinedDocument()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        await File.WriteAllTextAsync(
            path,
            $$"""
            {"schemaVersion": {{ProfileStore.CurrentSchemaVersion}}, "profiles": null}
            """);
        byte[] original = await File.ReadAllBytesAsync(path);

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);

        Assert.True(result.RecoveredFromInvalidFile);
        Assert.Equal(ConfigurationLoadDisposition.Quarantined, result.Disposition);
        Assert.Equal(ProfileDefaults.CreateSafeDefaults(), result.Profiles);

        ProfileLoadResult reloaded = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);
        Assert.True(reloaded.RecoveredFromInvalidFile);
        Assert.Equal(ConfigurationLoadDisposition.Quarantined, reloaded.Disposition);
        Assert.Equal(ProfileDefaults.CreateSafeDefaults(), reloaded.Profiles);
        Assert.Equal(original, await File.ReadAllBytesAsync(path));
    }

    [Fact]
    public async Task Load_PreviousSchemaDoesNotInventGpuClockOffsets()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        await File.WriteAllBytesAsync(
            path,
            JsonSerializer.SerializeToUtf8Bytes(
                new ProfileDocument(ProfileStore.PreviousSchemaVersion, defaults),
                ProfileStore.SerializerOptions));

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Null(result.Profiles.PluggedIn.CustomPerformance?.GpuClockOffsets);
        Assert.Equal(
            GamingModeKeyPolicy.Disabled,
            result.Profiles.PluggedIn
                .EffectiveLaptopBehavior
                .EffectiveGamingModeKeyPolicy);
        Assert.Contains(
            $"\"schemaVersion\": {ProfileStore.CurrentSchemaVersion}",
            await File.ReadAllTextAsync(path));
    }

    [Fact]
    public async Task Load_PreviousSchemaMigratesCustomGpuClockOffsetsToProfileTuning()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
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
        await File.WriteAllBytesAsync(
            path,
            JsonSerializer.SerializeToUtf8Bytes(
                new ProfileDocument(ProfileStore.PreviousSchemaVersion, legacy),
                ProfileStore.SerializerOptions));

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Null(result.Profiles.PluggedIn.CustomPerformance?.GpuClockOffsets);
        Assert.Equal(
            new GpuClockTuningSettings(Enabled: true, offsets),
            result.Profiles.PluggedIn.GpuClockTuning);
        Assert.Contains(
            $"\"schemaVersion\": {ProfileStore.CurrentSchemaVersion}",
            await File.ReadAllTextAsync(path),
            StringComparison.Ordinal);
    }

    [Fact]
    public async Task Load_PreviousSchemaKeepsBalancedGpuClockOffsetsDormant()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var offsets = new GpuClockOffsetSettings(125, 500);
        ProfileSet legacy = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                Performance = PerformancePreset.Balanced,
                CustomPerformance = new CustomPerformanceSettings(
                    CustomPerformanceLevel.High,
                    CustomPerformanceLevel.Medium)
                {
                    GpuClockOffsets = offsets,
                },
            },
        };
        await File.WriteAllBytesAsync(
            path,
            JsonSerializer.SerializeToUtf8Bytes(
                new ProfileDocument(ProfileStore.PreviousSchemaVersion, legacy),
                ProfileStore.SerializerOptions));

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Equal(offsets, result.Profiles.PluggedIn.CustomPerformance?.GpuClockOffsets);
        Assert.Null(result.Profiles.PluggedIn.GpuClockTuning);
    }

    [Fact]
    public void NormalizeLegacyBatteryProfile_PreservesOrdinaryUsbCWithoutInventingCustomIntent()
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();

        ProfileSet normalized = ProfileStore.NormalizeLegacyBatteryProfile(
            defaults, out bool migrated, batteryProtectionDefault: true);

        Assert.Equal(defaults, normalized);
        Assert.False(migrated);
        Assert.Null(normalized.UsbC.CustomPerformance);
    }

    [Fact]
    public void NormalizeLegacyBatteryProfile_MigratesUsbCGpuTuningButPreservesBatteryIntent()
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

        ProfileSet normalized = ProfileStore.NormalizeLegacyBatteryProfile(
            legacy,
            out _,
            batteryProtectionDefault: true);

        Assert.Null(normalized.Battery.GpuClockTuning);
        Assert.Equal(offsets, normalized.Battery.CustomPerformance?.GpuClockOffsets);
        Assert.Equal(new GpuClockTuningSettings(true, offsets), normalized.UsbC.GpuClockTuning);
        Assert.Null(normalized.UsbC.CustomPerformance?.GpuClockOffsets);
    }

    [Fact]
    public async Task Load_CorruptJsonReturnsSafeDefaultsAndReportsRecovery()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        await File.WriteAllTextAsync(path, "{not-json", CancellationToken.None);
        ProfileStore store = new(path);

        ProfileLoadResult result = await store.LoadAsync(CancellationToken.None);

        Assert.True(result.RecoveredFromInvalidFile);
        Assert.Equal(ProfileDefaults.CreateSafeDefaults(), result.Profiles);
        Assert.Equal(
            ProfileDefaults.CreateSafeDefaults(),
            (await store.LoadAsync(CancellationToken.None)).Profiles);
        Assert.False(File.Exists(path + ".tmp"));
    }

    [Fact]
    public async Task Load_SemanticallyInvalidJsonPreservesQuarantinedBytes()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        string json = """
            {
              "pluggedIn": {
                "performance": 999,
                "fans": 0,
                "lighting": { "effect": 0, "color": { "red": 0, "green": 0, "blue": 0 }, "brightness": 0 }
              },
              "battery": {
                "performance": 0,
                "fans": 0,
                "lighting": { "effect": 0, "color": { "red": 0, "green": 0, "blue": 0 }, "brightness": 0 }
              },
              "batteryPolicy": { "chargeLimitPercent": 80, "temporaryFullCharge": false }
            }
            """;
        await File.WriteAllTextAsync(path, json, CancellationToken.None);
        byte[] original = await File.ReadAllBytesAsync(path);
        ProfileStore store = new(path);

        ProfileLoadResult first = await store.LoadAsync(CancellationToken.None);
        ProfileLoadResult second = await store.LoadAsync(CancellationToken.None);

        Assert.True(first.RecoveredFromInvalidFile);
        Assert.Equal(ConfigurationLoadDisposition.Quarantined, first.Disposition);
        Assert.Equal(ProfileDefaults.CreateSafeDefaults(), first.Profiles);
        Assert.True(second.RecoveredFromInvalidFile);
        Assert.Equal(ConfigurationLoadDisposition.Quarantined, second.Disposition);
        Assert.Equal(ProfileDefaults.CreateSafeDefaults(), second.Profiles);
        Assert.Equal(original, await File.ReadAllBytesAsync(path));
        Assert.False(File.Exists(path + ".tmp"));
    }

    [Fact]
    public async Task Load_FutureSchemaRemainsBytePreservedAndRejectsEverySave()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileStore store = new(path);
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        await store.SaveAsync(profiles, CancellationToken.None);
        string future = (await File.ReadAllTextAsync(path))
            .Replace(
                $"\"schemaVersion\": {ProfileStore.CurrentSchemaVersion}",
                $"\"schemaVersion\": {ProfileStore.CurrentSchemaVersion + 1}, \"schemaVersion\": {ProfileStore.CurrentSchemaVersion}",
                StringComparison.Ordinal);
        await File.WriteAllTextAsync(path, future);
        byte[] preserved = await File.ReadAllBytesAsync(path);
        DateTime writeTime = File.GetLastWriteTimeUtc(path);

        ProfileLoadResult loaded = await store.LoadAsync(CancellationToken.None);
        await Assert.ThrowsAsync<ConfigurationQuarantinedException>(() =>
            store.SaveAsync(profiles, CancellationToken.None));
        await Assert.ThrowsAsync<ConfigurationQuarantinedException>(() =>
            new ProfileStore(path).SaveAsync(profiles, CancellationToken.None));

        Assert.Equal(ConfigurationLoadDisposition.Quarantined, loaded.Disposition);
        Assert.Equal(ConfigurationQuarantineReason.FutureSchema, loaded.QuarantineReason);
        Assert.Equal(preserved, await File.ReadAllBytesAsync(path));
        Assert.Equal(writeTime, File.GetLastWriteTimeUtc(path));
        Assert.Equal([path], Directory.GetFiles(storeDirectory));
    }

    [Fact]
    public async Task Save_InvalidProfilesThrowsBeforeReplacingExistingFile()
    {
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileStore store = new(path);
        ProfileSet valid = ProfileDefaults.CreateSafeDefaults();
        await store.SaveAsync(valid, CancellationToken.None);
        ProfileSet invalid = valid with
        {
            PluggedIn = valid.PluggedIn with { Fans = (FanMode)999 },
        };

        await Assert.ThrowsAsync<InvalidDataException>(() =>
            store.SaveAsync(invalid, CancellationToken.None));

        Assert.Equal(valid, (await store.LoadAsync(CancellationToken.None)).Profiles);
        Assert.False(File.Exists(path + ".tmp"));
    }

    [Fact]
    public async Task Load_CaseVariantSchemaMemberRecoversInsteadOfBindingLoosely()
    {
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileStore store = new(path);
        await store.SaveAsync(ProfileDefaults.CreateSafeDefaults(), CancellationToken.None);
        string json = (await File.ReadAllTextAsync(path))
            .Replace("\"schemaVersion\"", "\"SchemaVersion\"", StringComparison.Ordinal);
        await File.WriteAllTextAsync(path, json);

        ProfileLoadResult result = await store.LoadAsync(CancellationToken.None);

        Assert.True(result.RecoveredFromInvalidFile);
        Assert.Equal(ProfileDefaults.CreateSafeDefaults(), result.Profiles);
    }

    [Fact]
    public async Task Load_CurrentSchemaLegacyOffNormalizesAndRewritesTypedParameters()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        LightingSettings legacyOff = new(LightingEffect.Off, default, Brightness: 0);
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet legacy = defaults with
        {
            PluggedIn = defaults.PluggedIn with { Lighting = legacyOff },
            Battery = defaults.Battery with { Lighting = legacyOff },
            UsbC = defaults.UsbC with { Lighting = legacyOff },
        };
        byte[] json = JsonSerializer.SerializeToUtf8Bytes(
            new ProfileDocument(ProfileStore.CurrentSchemaVersion, legacy),
            ProfileStore.SerializerOptions);
        await File.WriteAllBytesAsync(path, json);

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.IsType<OffLightingParameters>(result.Profiles.PluggedIn.Lighting.Parameters);
        Assert.IsType<OffLightingParameters>(result.Profiles.Battery.Lighting.Parameters);
        Assert.IsType<OffLightingParameters>(result.Profiles.UsbC.Lighting.Parameters);
        Assert.Contains("\"kind\": \"off\"", await File.ReadAllTextAsync(path));
    }

    [Fact]
    public async Task Load_CurrentSchemaNonOffZeroBrightnessMigratesToVisibleSetting()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet legacy = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                Lighting = LightingSettingsFactory.BreathingSingle(default, 0),
            },
        };
        byte[] json = JsonSerializer.SerializeToUtf8Bytes(
            new ProfileDocument(ProfileStore.CurrentSchemaVersion, legacy),
            ProfileStore.SerializerOptions);
        await File.WriteAllBytesAsync(path, json);

        DeviceCapabilities capabilities = DeviceCapabilities.Unavailable() with
        {
            LightingEffects = new HashSet<LightingEffect>
            {
                LightingEffect.Off,
                LightingEffect.Breathing,
            },
        };
        ProfileLoadResult result = await new ProfileStore(
            path,
            ProfileSetValidator.CreateForLightingCapabilities(capabilities))
            .LoadAsync(CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Equal(
            LegacyLightingVisibilityNormalizer.VisibleRecoveryBrightness,
            result.Profiles.PluggedIn.Lighting.Brightness);
        Assert.Equal(
            LightingSettingsFactory.DefaultVisibleColor,
            result.Profiles.PluggedIn.Lighting.Color);
    }

    [Fact]
    public async Task Load_InvalidAudioMeterDecayNormalizesAndRewritesCurrentSchema()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet stored = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                Lighting = LightingSettingsFactory.AudioMeter(
                    colorBoost: 1,
                    brightness: 50,
                    decayMilliseconds: 375),
            },
        };
        await File.WriteAllBytesAsync(
            path,
            JsonSerializer.SerializeToUtf8Bytes(
                new ProfileDocument(ProfileStore.CurrentSchemaVersion, stored),
                ProfileStore.SerializerOptions));
        DeviceCapabilities capabilities = DeviceCapabilities.Unavailable() with
        {
            LightingEffects = new HashSet<LightingEffect>
            {
                LightingEffect.Off,
                LightingEffect.AudioMeter,
            },
        };

        ProfileLoadResult result = await new ProfileStore(
            path,
            ProfileSetValidator.CreateForLightingCapabilities(capabilities))
            .LoadAsync(CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Equal(
            500,
            Assert.IsType<AudioMeterLightingParameters>(
                result.Profiles.PluggedIn.Lighting.Parameters).DecayMilliseconds);
        string rewritten = await File.ReadAllTextAsync(path);
        Assert.Contains(
            $"\"schemaVersion\": {ProfileStore.CurrentSchemaVersion}",
            rewritten,
            StringComparison.Ordinal);
        Assert.Contains("\"decayMilliseconds\": 500", rewritten, StringComparison.Ordinal);
    }

    [Fact]
    public async Task Load_PreviousSchemaWithoutAudioMeterDecayDefaultsToOff()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet stored = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                Lighting = LightingSettingsFactory.AudioMeter(1, 50),
            },
        };
        JsonObject root = Assert.IsType<JsonObject>(JsonNode.Parse(
            JsonSerializer.Serialize(
                new ProfileDocument(ProfileStore.PreviousSchemaVersion, stored),
                ProfileStore.SerializerOptions)));
        JsonObject profiles = Assert.IsType<JsonObject>(root["profiles"]);
        JsonObject pluggedIn = Assert.IsType<JsonObject>(profiles["pluggedIn"]);
        JsonObject lighting = Assert.IsType<JsonObject>(pluggedIn["lighting"]);
        JsonObject parameters = Assert.IsType<JsonObject>(lighting["parameters"]);
        Assert.True(parameters.Remove("decayMilliseconds"));
        await File.WriteAllTextAsync(path, root.ToJsonString());
        DeviceCapabilities capabilities = DeviceCapabilities.Unavailable() with
        {
            LightingEffects = new HashSet<LightingEffect>
            {
                LightingEffect.Off,
                LightingEffect.AudioMeter,
            },
        };

        ProfileLoadResult result = await new ProfileStore(
            path,
            ProfileSetValidator.CreateForLightingCapabilities(capabilities))
            .LoadAsync(CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Equal(
            0,
            Assert.IsType<AudioMeterLightingParameters>(
                result.Profiles.PluggedIn.Lighting.Parameters).DecayMilliseconds);
        Assert.Contains(
            $"\"schemaVersion\": {ProfileStore.CurrentSchemaVersion}",
            await File.ReadAllTextAsync(path),
            StringComparison.Ordinal);
    }

    [Fact]
    public async Task Load_CurrentSchemaWithoutDisplaySettingsNormalizesAndRewritesProfiles()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet legacy = defaults with
        {
            PluggedIn = defaults.PluggedIn with { Display = null },
            Battery = defaults.Battery with { Display = null },
            UsbC = defaults.UsbC with { Display = null },
        };
        byte[] json = JsonSerializer.SerializeToUtf8Bytes(
            new ProfileDocument(ProfileStore.CurrentSchemaVersion, legacy),
            ProfileStore.SerializerOptions);
        await File.WriteAllBytesAsync(path, json);

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Equal(DisplayProfileSettings.Unconfigured(), result.Profiles.PluggedIn.Display);
        Assert.Equal(DisplayProfileSettings.Unconfigured(), result.Profiles.Battery.Display);
        Assert.Equal(DisplayProfileSettings.Unconfigured(), result.Profiles.UsbC.Display);
        Assert.DoesNotContain("\"display\": null", await File.ReadAllTextAsync(path));
    }

    [Fact]
    public async Task Load_SchemaFourGlobalLightingPolicyMigratesToEveryPowerProfile()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var policy = new LightingPowerPolicy(
            turnOffWhenDisplayTurnsOff: true,
            idleTimeoutMinutes: 12);
        ProfileSet legacy = defaults with
        {
            PluggedIn = defaults.PluggedIn with { LightingPowerPolicy = null },
            UsbC = defaults.UsbC with { LightingPowerPolicy = null },
            Battery = defaults.Battery with { LightingPowerPolicy = null },
            LightingPowerPolicy = policy,
        };
        await File.WriteAllBytesAsync(
            path,
            JsonSerializer.SerializeToUtf8Bytes(
                new ProfileDocument(ProfileStore.PreviousSchemaVersion, legacy),
                ProfileStore.SerializerOptions));

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Equal(policy, result.Profiles.PluggedIn.EffectiveLightingPowerPolicy);
        Assert.Equal(policy, result.Profiles.UsbC.EffectiveLightingPowerPolicy);
        Assert.Equal(policy, result.Profiles.Battery.EffectiveLightingPowerPolicy);
        Assert.Null(result.Profiles.LightingPowerPolicy);
        Assert.Contains(
            $"\"schemaVersion\": {ProfileStore.CurrentSchemaVersion}",
            await File.ReadAllTextAsync(path));
    }

    [Fact]
    public async Task Load_SchemaOneAddsUsbCAndNormalizesMissingDisplaySettings()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var legacy = new LegacyProfileDocument(
            ProfileStore.LegacySchemaVersion,
            new LegacyProfileSet(
                defaults.PluggedIn with { Display = null },
                defaults.Battery with
                {
                    Performance = PerformancePreset.Silent,
                    Display = null,
                },
                BatteryPolicy.Create(75)));
        await File.WriteAllBytesAsync(
            path,
            JsonSerializer.SerializeToUtf8Bytes(legacy, ProfileStore.SerializerOptions));

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Equal(DisplayProfileSettings.Unconfigured(), result.Profiles.PluggedIn.Display);
        Assert.Equal(DisplayProfileSettings.Unconfigured(), result.Profiles.Battery.Display);
        Assert.Equal(PerformancePreset.BatterySaver, result.Profiles.Battery.Performance);
        Assert.Equal(defaults.UsbC, result.Profiles.UsbC);
        Assert.Equal(75, result.Profiles.BatteryPolicy.ChargeLimitPercent);
        Assert.Contains(
            $"\"schemaVersion\": {ProfileStore.CurrentSchemaVersion}",
            await File.ReadAllTextAsync(path));
        Assert.DoesNotContain("\"display\": null", await File.ReadAllTextAsync(path));
    }

    [Fact]
    public async Task Load_SchemaOneClearsUnexpectedLegacyWindowsPowerMode()
    {
        Directory.CreateDirectory(storeDirectory);
        string path = Path.Combine(storeDirectory, "profiles.json");
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        var legacy = new LegacyProfileDocument(
            ProfileStore.LegacySchemaVersion,
            new LegacyProfileSet(
                defaults.PluggedIn with
                {
                    WindowsPowerMode = WindowsPowerMode.BestPerformance,
                },
                defaults.Battery with
                {
                    WindowsPowerMode = WindowsPowerMode.BestPowerEfficiency,
                },
                defaults.BatteryPolicy));
        await File.WriteAllBytesAsync(
            path,
            JsonSerializer.SerializeToUtf8Bytes(legacy, ProfileStore.SerializerOptions));

        ProfileLoadResult result = await new ProfileStore(path).LoadAsync(
            CancellationToken.None);

        Assert.False(result.RecoveredFromInvalidFile);
        Assert.Null(result.Profiles.PluggedIn.WindowsPowerMode);
        Assert.Null(result.Profiles.Battery.WindowsPowerMode);
        Assert.Equal(
            WindowsPowerModeAssociations.LeaveUnchanged,
            result.Profiles.WindowsPowerModes);
        Assert.DoesNotContain(
            "\"windowsPowerMode\":",
            await File.ReadAllTextAsync(path),
            StringComparison.Ordinal);
    }

    private static ThxAudioProfileSettings CreateThxSettings()
    {
        static ThxEqualizerCurves Curves(int count)
        {
            double[] values = new double[count];
            return new(values, values, values, values, values);
        }

        return new(
            ApplicationRoutingEnabled: true,
            Speakers: new(true, true, ThxEqualizerPreset.Game, Curves(7),
                new(false, 0), new(false, 0)),
            Headphones: new(true, true, ThxEqualizerPreset.Game, Curves(10),
                new(false, 0), null),
            ApplicationRules:
            [
                new("game.exe", ThxApplicationAudioOutput.Immersive),
            ]);
    }

    public void Dispose()
    {
        if (Directory.Exists(storeDirectory))
        {
            Directory.Delete(storeDirectory, recursive: true);
        }
    }
}
