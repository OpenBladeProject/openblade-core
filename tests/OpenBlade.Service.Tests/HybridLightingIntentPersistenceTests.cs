using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

public sealed class HybridLightingIntentPersistenceTests : IDisposable
{
    private readonly string directory = Path.Combine(Path.GetTempPath(), "OpenBlade.HybridLightingIntentTests", Guid.NewGuid().ToString("N"));

    [Fact]
    public void WriteOnlyKeyboardEffect_RejectsNewAutomaticEffectAndRetainsExistingEffectContext()
    {
        ProfileSet original = ProfileDefaults.CreateSafeDefaults();
        LightingSettings effect = LightingSettingsFactory.SpectrumCycling(70) with
        {
            ControlsKeyboardEffect = true,
        };
        ProfileSet legacy = original with { PluggedIn = original.PluggedIn with { Lighting = effect } };
        Assert.Throws<InvalidDataException>(() =>
            ProfileSetValidator.ValidateChangedWriteOnlyKeyboardEffectIntent(legacy, original));

        ProfileSet independentEdit = legacy with
        {
            PluggedIn = legacy.PluggedIn with { Lighting = effect with { IndependentControls = new(Brightness: 40) } },
        };
        ProfileSetValidator.ValidateChangedWriteOnlyKeyboardEffectIntent(independentEdit, legacy);
    }

    [Theory]
    [InlineData(25, false)]
    [InlineData(26, true)]
    public void ProfilesMigrateMissingOptInWithoutChangingSavedEffect(int schema, bool enabled)
    {
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        LightingSettings lighting = profiles.PluggedIn.Lighting with { ControlsKeyboardEffect = enabled };
        profiles = profiles with { PluggedIn = profiles.PluggedIn with { Lighting = lighting } };
        byte[] json = JsonSerializer.SerializeToUtf8Bytes(new ProfileDocument(schema, profiles), ProfileStore.SerializerOptions);
        var store = new ProfileStore(Path.Combine(directory, "profiles.json"));
        ProfileSet loaded = store.ReadDocument(json, out bool migrated);
        Assert.Equal(enabled, loaded.PluggedIn.Lighting.ControlsKeyboardEffect);
        Assert.Equal(lighting, loaded.PluggedIn.Lighting);
        Assert.Equal(schema != ProfileStore.CurrentSchemaVersion, migrated);
    }

    [Theory]
    [InlineData(26, false)]
    [InlineData(27, true)]
    public void ProfilesPreserveIndependentAuthorityForPowerAndApplicationProfiles(
        int schema, bool controlsKeyboardEffect)
    {
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        LightingSettings lighting = LightingSettingsFactory.SpectrumCycling(70) with
        {
            ControlsKeyboardEffect = true,
            IndependentControls = new(42, null),
        };
        var applicationPowerOverride = new ApplicationPowerProfileOverride { Lighting = lighting };
        var application = new ApplicationProfileDefinition(
            Guid.NewGuid(), "Game", @"C:\Games\game.exe", ApplicationActivationMode.Foreground,
            new ApplicationProfileOverrideSet
            {
                PluggedIn = applicationPowerOverride,
                Battery = applicationPowerOverride,
                UsbC = applicationPowerOverride,
            });
        profiles = profiles with
        {
            PluggedIn = profiles.PluggedIn with { Lighting = lighting },
            Battery = profiles.Battery with { Lighting = lighting },
            UsbC = profiles.UsbC with { Lighting = lighting },
            ApplicationProfiles = [application],
        };
        ProfileSetValidator validator = ProfileSetValidator.CreateForDeviceCapabilities(
            DeviceCapabilities.SafeTargetDefaults() with
            {
                SupportsIndependentLightingControls = true,
                LightingEffects = new HashSet<LightingEffect> { LightingEffect.Spectrum },
            });
        var store = new ProfileStore(Path.Combine(directory, "profiles.json"), validator);
        byte[] json = JsonSerializer.SerializeToUtf8Bytes(
            new ProfileDocument(schema, profiles), ProfileStore.SerializerOptions);

        ProfileSet loaded = store.ReadDocument(json, out bool migrated);

        LightingSettings expected = lighting with { ControlsKeyboardEffect = controlsKeyboardEffect };
        ApplicationProfileOverrideSet overrides = Assert.Single(loaded.ApplicationProfiles).Overrides;
        Assert.Equal(expected, loaded.PluggedIn.Lighting);
        Assert.Equal(expected, loaded.Battery.Lighting);
        Assert.Equal(expected, loaded.UsbC.Lighting);
        Assert.Equal(expected, overrides.PluggedIn!.Lighting);
        Assert.Equal(expected, overrides.Battery!.Lighting);
        Assert.Equal(expected, overrides.UsbC!.Lighting);
        Assert.Equal(schema != ProfileStore.CurrentSchemaVersion, migrated);
    }

    [Theory]
    [InlineData("controlsKeyboardEffect")]
    [InlineData("ControlsKeyboardEffect")]
    [InlineData("CONTROLSKEYBOARDEFFECT")]
    public void OldProfileSchemaCannotSmuggleFullEffectOptIn(string property)
    {
        var document = JsonSerializer.SerializeToNode(new ProfileDocument(25, ProfileDefaults.CreateSafeDefaults()), ProfileStore.SerializerOptions)!;
        document["profiles"]!["pluggedIn"]!["lighting"]![property] = true;
        var store = new ProfileStore(Path.Combine(directory, "profiles.json"));
        Assert.Throws<InvalidDataException>(() => store.ReadDocument(JsonSerializer.SerializeToUtf8Bytes(document)));
    }

    [Fact]
    public void CurrentProfileRejectsMalformedOptInAndFutureSchema()
    {
        var document = JsonSerializer.SerializeToNode(new ProfileDocument(26, ProfileDefaults.CreateSafeDefaults()), ProfileStore.SerializerOptions)!;
        document["profiles"]!["pluggedIn"]!["lighting"]!["controlsKeyboardEffect"] = "true";
        var store = new ProfileStore(Path.Combine(directory, "profiles.json"));
        Assert.Throws<JsonException>(() => store.ReadDocument(JsonSerializer.SerializeToUtf8Bytes(document)));
        document["profiles"]!["pluggedIn"]!["lighting"]!.AsObject().Remove("controlsKeyboardEffect");
        document["schemaVersion"] = 28;
        Assert.Throws<InvalidDataException>(() => store.ReadDocument(JsonSerializer.SerializeToUtf8Bytes(document)));
    }

    [Theory]
    [InlineData(8, false, false, false)]
    [InlineData(9, true, false, true)]
    [InlineData(9, true, true, false)]
    [InlineData(10, true, true, true)]
    public async Task OverridesMigrateLegacyIntentAndRoundTripCurrentIntent(
        int schema, bool enabled, bool independent, bool expectedKeyboardControl)
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "overrides.json");
        var original = new PersistentOverrideState(null, null,
            LightingSettingsFactory.SpectrumCycling(70) with
            {
                ControlsKeyboardEffect = enabled,
                IndependentControls = independent ? new(42, null) : null,
            });
        await File.WriteAllBytesAsync(path, JsonSerializer.SerializeToUtf8Bytes(
            new { schemaVersion = schema, overrides = original }, ProfileStore.SerializerOptions));

        PersistentOverrideLoadResult result = await new PersistentOverrideStore(path).LoadAsync(default);

        Assert.False(result.Recovered);
        PersistentOverrideState expected = original with
        {
            Lighting = original.Lighting! with { ControlsKeyboardEffect = expectedKeyboardControl },
        };
        Assert.Equal(expected, result.Overrides);
        Assert.Equal(10, JsonNode.Parse(await File.ReadAllTextAsync(path))!["schemaVersion"]!.GetValue<int>());
        Assert.Equal(expected, (await new PersistentOverrideStore(path).LoadAsync(default)).Overrides);
    }

    [Fact]
    public async Task OldOverrideOptInIsQuarantinedWithoutReinterpretation()
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "overrides.json");
        byte[] original = JsonSerializer.SerializeToUtf8Bytes(new
        {
            schemaVersion = 8,
            overrides = new PersistentOverrideState(null, null,
                LightingSettingsFactory.SpectrumCycling(70) with { ControlsKeyboardEffect = true }),
        }, ProfileStore.SerializerOptions);
        await File.WriteAllBytesAsync(path, original);
        var store = new PersistentOverrideStore(path);
        PersistentOverrideLoadResult result = await store.LoadAsync(default);
        Assert.True(result.Recovered);
        Assert.Equal(ConfigurationLoadDisposition.Quarantined, result.Disposition);
        Assert.Equal(original, await File.ReadAllBytesAsync(path));
        await Assert.ThrowsAsync<ConfigurationQuarantinedException>(() => store.SaveAsync(PersistentOverrideState.Empty, default));
    }

    [Theory]
    [InlineData(25)]
    [InlineData(26)]
    public async Task ConfigurationMigratesLegacyLastKnownIndependentIntent(int legacySchema)
    {
        Directory.CreateDirectory(directory);
        string profilesPath = Path.Combine(directory, "profiles.json");
        string preferencesPath = Path.Combine(directory, "preferences.json");
        string markerPath = Path.Combine(directory, "configuration.json");
        var store = new BatteryConfigurationStore(profilesPath, preferencesPath, markerPath);
        BatteryConfiguration initial = await store.LoadAsync(default);
        LightingSettings baseline = initial.Profiles.PluggedIn.Lighting with
        {
            IndependentControls = new(42, null),
        };
        LightingSettings combined = baseline with { ControlsKeyboardEffect = true };
        await store.SaveConfigurationAsync(initial.Profiles,
            initial.Preferences with { LastKnownLighting = combined }, default);
        BatteryConfiguration current = await new BatteryConfigurationStore(profilesPath, preferencesPath, markerPath).LoadAsync(default);
        Assert.Equal(combined, current.Preferences.LastKnownLighting);

        JsonNode profiles = JsonNode.Parse(await File.ReadAllTextAsync(profilesPath))!;
        JsonNode preferences = JsonNode.Parse(await File.ReadAllTextAsync(preferencesPath))!;
        profiles["schemaVersion"] = legacySchema;
        preferences["schemaVersion"] = legacySchema;
        if (legacySchema == 25)
        {
            preferences["preferences"]!["lastKnownLighting"]!.AsObject().Remove("controlsKeyboardEffect");
        }
        byte[] profileBytes = JsonSerializer.SerializeToUtf8Bytes(profiles, ProfileStore.SerializerOptions);
        byte[] preferenceBytes = JsonSerializer.SerializeToUtf8Bytes(preferences, ProfileStore.SerializerOptions);
        await File.WriteAllBytesAsync(profilesPath, profileBytes);
        await File.WriteAllBytesAsync(preferencesPath, preferenceBytes);
        await File.WriteAllBytesAsync(markerPath, JsonSerializer.SerializeToUtf8Bytes(new BatteryConfigurationCommit(legacySchema,
            Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(profileBytes)),
            Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(preferenceBytes))), ProfileStore.SerializerOptions));
        BatteryConfiguration migrated = await new BatteryConfigurationStore(profilesPath, preferencesPath, markerPath).LoadAsync(default);
        Assert.False(migrated.Recovered);
        Assert.False(migrated.Preferences.LastKnownLighting!.ControlsKeyboardEffect);
        Assert.Equal(baseline, migrated.Preferences.LastKnownLighting);
        Assert.Equal(27, JsonNode.Parse(await File.ReadAllTextAsync(markerPath))!["schemaVersion"]!.GetValue<int>());
    }

    public void Dispose()
    {
        if (Directory.Exists(directory))
        {
            Directory.Delete(directory, recursive: true);
        }
    }
}
