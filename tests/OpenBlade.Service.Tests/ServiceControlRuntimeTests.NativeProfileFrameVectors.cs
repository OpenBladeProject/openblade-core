using System.Text.Json.Nodes;
using OpenBlade.Contracts;

namespace OpenBlade.Service.Tests;

// The native Windows Service refuses a profile save as managed does when its
// status would no longer fit one frame. Each row saves `requested` application
// profiles over `saved` ones through the real UpdateProfilesAsync and records
// the answer. The two Services write different statuses, so the rows stand
// away from the limit; the recorded limit bounds the difference. The Rust test
// in tools/openblade-windows-host reads the same file.
public sealed partial class ServiceControlRuntimeTests
{
    private const string NativeProfileFrameVectors = "profile-frame-limit-vectors.json";

    // How far from managed's limit a row stands, in application profiles.
    private const int NativeProfileFrameMargin = 6;

    [Fact]
    public async Task NativeProfileFrameVectors_MatchManagedDecisionsAroundTheLimit()
    {
        DeviceCapabilities capabilities = NativeProfileDeviceCapabilities(out ProfileSetValidator validator);
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ApplicationPowerProfileOverride lit = new() { Lighting = defaults.PluggedIn.Lighting };
        ProfileSet Sized(int count) => defaults with
        {
            ApplicationProfiles = Enumerable.Range(0, count).Select(index => new ApplicationProfileDefinition(
                new Guid(index + 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0), $"Game {index:D3}",
                ApplicationProfileDefinition.NormalizeExecutablePath($@"C:\Games\game-{index:D3}.exe"),
                ApplicationActivationMode.Foreground,
                new ApplicationProfileOverrideSet { PluggedIn = lit, Battery = lit, UsbC = lit })).ToArray(),
        };

        async Task<ControlOperationResult> SaveAsync(int saved, int requested)
        {
            TestContext context = CreateContext(providerAvailable: true, initialize: false, profileValidator: validator);
            using ServiceControlRuntime runtime = context.Runtime;
            context.Device.Capabilities = capabilities;
            // Stored directly, so that a set over the limit can be the saved one.
            await context.Store.SaveProfilesAsync(Sized(saved), CancellationToken.None);
            runtime.Initialize(await context.Store.LoadAsync(CancellationToken.None),
                PowerSource.PluggedIn, PersistentOverrideState.Empty);
            await runtime.ObserveAsync(CancellationToken.None);
            ControlOperationResult result = await runtime.UpdateProfilesAsync(Sized(requested), CancellationToken.None);
            Assert.Equal(result.Status == ControlOperationStatus.Stored ? requested : saved,
                runtime.GetStatus().Profiles.ApplicationProfiles.Count);
            return result;
        }

        int limit = 0;
        while ((await SaveAsync(0, limit + 1)).Status == ControlOperationStatus.Stored)
        {
            limit++;
        }

        int under = limit - NativeProfileFrameMargin, over = limit + NativeProfileFrameMargin;
        var rows = new JsonArray();
        foreach ((string name, int saved, int requested) in new[]
        {
            ("growth that fits is stored", 0, under),
            ("growth past the limit is refused", 0, over),
            ("growth of a set that fits past the limit is refused", under, over),
            ("a set over the limit is saved again unchanged", over + 2, over + 2),
            ("a set over the limit is made smaller while still over", over + 2, over),
            ("a set over the limit is made to fit", over + 2, under),
            ("a set over the limit is not grown", over + 2, over + 3),
        })
        {
            ControlOperationResult result = await SaveAsync(saved, requested);
            rows.Add(new JsonObject
            {
                ["name"] = name,
                ["saved"] = saved,
                ["requested"] = requested,
                ["status"] = (int)result.Status,
                ["message"] = result.Status == ControlOperationStatus.Stored ? null : result.Message,
            });
        }

        JsonNode request = await SerializeNativeProfileRequestAsync(Sized(1));
        var observed = new JsonObject
        {
            ["limit"] = limit,
            ["margin"] = NativeProfileFrameMargin,
            // One application profile as the Tray sends it; the others differ
            // in id, name and path only.
            ["application"] = request["applicationProfiles"]![0]!.DeepClone(),
            ["rows"] = rows,
        };

        if (Environment.GetEnvironmentVariable(RegenerateNativeProfileVectors) is { Length: > 0 } output)
        {
            WriteNativeProfileVector(Path.Combine(output, NativeProfileFrameVectors), observed);
            return;
        }

        JsonNode recorded = JsonNode.Parse(File.ReadAllText(
            Path.Combine(AppContext.BaseDirectory, NativeProfileFrameVectors)))!;
        Assert.True(JsonNode.DeepEquals(recorded, observed), observed.ToJsonString());
    }
}
