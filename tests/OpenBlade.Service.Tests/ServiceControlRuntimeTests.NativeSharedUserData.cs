using System.Security.Principal;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;

namespace OpenBlade.Service.Tests;

// The files under one user's data folder are the only state that the managed
// and the native Service both write. Changing the installed backend must lose
// nothing in them, and neither may read the other's bytes differently.
//
// The shared vector holds the folder twice: "managed" as the managed stores
// write it here, and "native" as the native stores leave it after one change
// to the charge limit, the saved performance override and the thermal ledger.
// The Rust test makes that change on real files and pins the bytes; this one
// requires that managed sees the change and nothing else, and that undoing it
// gives back the first bytes.
//
// Regenerate with OPENBLADE_REGENERATE_NATIVE_SHARED_USER_DATA set to the
// directory of the vector: this test first, then the Rust test.
public sealed partial class ServiceControlRuntimeTests
{
    private const string NativeSharedUserData = "shared-user-data-vectors.json";
    private const string RegenerateNativeSharedUserData = "OPENBLADE_REGENERATE_NATIVE_SHARED_USER_DATA";
    private const string SharedUserSid = "S-1-5-21-1-2-3-1001";

    [Fact]
    public async Task NativeSharedUserData_ReturnsFromTheNativeServiceUnchanged()
    {
        _ = NativeProfileDeviceCapabilities(out ProfileSetValidator validator);
        string userDirectory = Path.Combine(directory, "users", SharedUserSid);
        var sid = new SecurityIdentifier(SharedUserSid);
        JsonObject ledger = JsonNode.Parse(ReadVector("thermal-convergence-ledger-vectors.json"))!["transitions"]!.AsArray()
            .Single(row => (string)row!["name"]! == "intent-change-elsewhere-keeps-evidence")!.AsObject();
        ThermalConvergenceLedgerState settled = Ledger(2), refreshed = Ledger(3);

        (ProfileSet profiles, BatteryAutomationPreferences preferences, PersistentOverrideState overrides) = SharedUserSettings();
        await using (UserConfigurationContext first = await LoadAsync())
        {
            await first.Store.SaveConfigurationAsync(profiles, preferences, CancellationToken.None);
            await first.OverrideStore.SaveAsync(overrides, CancellationToken.None);
            Assert.True((await first.ThermalConvergenceStore!.TrySaveAsync(null, settled, CancellationToken.None)).Applied);
        }
        SortedDictionary<string, string> managed = ReadFiles();

        if (Environment.GetEnvironmentVariable(RegenerateNativeSharedUserData) is { Length: > 0 } output)
        {
            string path = Path.Combine(output, NativeSharedUserData);
            JsonNode? native = File.Exists(path) ? JsonNode.Parse(File.ReadAllText(path))!["native"]?.DeepClone() : null;
            var vector = new JsonObject { ["managed"] = JsonSerializer.SerializeToNode(managed), ["native"] = native ?? new JsonObject() };
            File.WriteAllText(path, vector.ToJsonString(new JsonSerializerOptions { WriteIndented = true }).ReplaceLineEndings("\n") + "\n");
            return;
        }
        using JsonDocument pinned = JsonDocument.Parse(ReadVector(NativeSharedUserData));
        Assert.Equal(Files("managed"), managed);

        // The native Service ran. It writes the same files and no other.
        SortedDictionary<string, string> returned = Files("native");
        Assert.Equal(managed.Keys, returned.Keys);
        Assert.Equal(managed["battery-preferences.json"], returned["battery-preferences.json"]);
        foreach ((string name, string text) in returned)
        {
            await File.WriteAllTextAsync(Path.Combine(userDirectory, name), text);
        }
        await using (UserConfigurationContext second = await LoadAsync())
        {
            Assert.Equal(ConfigurationLoadDisposition.Admitted, second.Disposition);
            Assert.False(second.Configuration.Recovered);
            AssertSame(profiles with { BatteryPolicy = BatteryPolicy.Create(75) }, second.Configuration.Profiles);
            AssertSame(preferences, second.Configuration.Preferences);
            // Custom levels and GPU offsets belong to the Custom override that
            // Balanced replaced.
            AssertSame(overrides with { Performance = PerformancePreset.Balanced, CustomPerformance = null, GpuClockTuning = null }, second.Overrides);
            Assert.True(second.ThermalConvergence!.IsAuthoritative);
            AssertSame(refreshed, second.ThermalConvergence.State);
            // Reading it wrote nothing.
            Assert.Equal(returned, ReadFiles());

            await second.Store.SaveProfilesAsync(profiles, CancellationToken.None);
            await second.OverrideStore.SaveAsync(overrides, CancellationToken.None);
            Assert.True((await second.ThermalConvergenceStore!.TrySaveAsync(second.ThermalConvergence.Sha256, settled, CancellationToken.None)).Applied);
        }
        Assert.Equal(managed, ReadFiles());

        Task<UserConfigurationContext> LoadAsync() =>
            new UserConfigurationRepository(directory, validator).LoadAsync(sid, CancellationToken.None);
        SortedDictionary<string, string> Files(string step) =>
            new(pinned.RootElement.GetProperty(step).Deserialize<Dictionary<string, string>>()!, StringComparer.Ordinal);
        SortedDictionary<string, string> ReadFiles() =>
            new(Directory.EnumerateFiles(userDirectory).ToDictionary(path => Path.GetFileName(path), File.ReadAllText), StringComparer.Ordinal);
        ThermalConvergenceLedgerState Ledger(int step) =>
            ledger["states"]![step]!["state"].Deserialize<ThermalConvergenceLedgerState>(ProfileStore.SerializerOptions)!;
        static void AssertSame<T>(T expected, T actual) =>
            Assert.Equal(JsonSerializer.Serialize(expected, ProfileStore.SerializerOptions), JsonSerializer.Serialize(actual, ProfileStore.SerializerOptions));
    }

    private static string ReadVector(string name) => File.ReadAllText(Path.Combine(AppContext.BaseDirectory, name), Encoding.UTF8);

    // A document of every kind with values that are not the defaults.
    private static (ProfileSet, BatteryAutomationPreferences, PersistentOverrideState) SharedUserSettings()
    {
        JsonArray cases = JsonNode.Parse(ReadVector(NativeProfileVectors))!["cases"]!.AsArray();
        ProfileSet rich = Profiles("rich plugged-in profile");
        ProfileSet profiles = rich with { ApplicationProfiles = Profiles("application profile with every override").ApplicationProfiles };
        LightingSettings lighting = profiles.PluggedIn.Lighting;
        var preferences = new BatteryAutomationPreferences(
            AlwaysOverrideExternalLightingChanges: true,
            LastKnownLighting: lighting,
            LightingRefreshRate: LightingRefreshRate.SixtyHz,
            ThermalPolicyUpgradeDisclosure: ThermalPolicyUpgradeDisclosureState.Acknowledged)
        {
            FanStopSettings = FanStopSettings.Default with { CpuLimitCelsius = 50 },
        };
        return (profiles, preferences, new PersistentOverrideState(
            PerformancePreset.Custom, profiles.PluggedIn.Fans, lighting,
            profiles.PluggedIn.CustomPerformance, profiles.PluggedIn.FanControl, profiles.PluggedIn.GpuClockTuning));

        ProfileSet Profiles(string name) => JsonSerializer.Deserialize<ProfileDocument>(
            (string)cases.Single(entry => (string)entry!["name"]! == name)!["expect"]!["document"]!, ProfileStore.SerializerOptions)!.Profiles;
    }
}
