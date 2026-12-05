using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// The native Service's explicit HyperBoost exit restores saved GPU clock tuning
// as managed's does (RestoreHyperBoostIntentAsync's performance step, which
// passes the restore intent's GpuClockTuning to ApplyPerformanceOutcomeAsync).
// These rows pin what managed SetHyperBoostAsync(false) replies and writes when
// the saved intent carries GPU tuning; the Rust tests replay each row on the
// native rig and name every deviation.
public sealed partial class ServiceControlRuntimeTests
{
    private const string NativeHyperBoostGpuExitVectors = "hyperboost-gpu-exit-vectors.json";
    private const string RegenerateNativeHyperBoostGpuExitVectors =
        "OPENBLADE_REGENERATE_NATIVE_HYPERBOOST_GPU_EXIT_VECTORS";

    private const string NativeHyperBoostGpuExitComment =
        "Recorded by ServiceControlRuntimeTests.NativeHyperBoostGpuExitVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_HYPERBOOST_GPU_EXIT_VECTORS set to this directory. Each row creates "
        + "the pad-less HyperBoost context on PluggedIn with RZ09-0581's GPU overclock envelope (core "
        + "-1000..400, memory -1000..3000, ReadWrite), stores a persistent Balanced performance override "
        + "with enabled GPU clock tuning (core 125, memory 500), which applies Balanced and the offsets, "
        + "enters HyperBoost through SetHyperBoostAsync(true), then prepares the row's GPU state and calls "
        + "SetHyperBoostAsync(false). match: the confirmed offsets still equal the tuning. gpuOnly: the "
        + "confirmed offsets read core 0, memory 0 (changed outside OpenBlade while HyperBoost ran). "
        + "refusedRange: as gpuOnly, and the GPU set is refused before any NVIDIA write with the provider's "
        + "range text. uncertain: as gpuOnly, and the GPU set fails indeterminate with the controller's "
        + "text for a refused core write whose restore cannot be confirmed, leaving the management "
        + "SubmissionUncertain with no confirmed offsets. Each row records the reply, the HyperBoost, "
        + "performance and completed GPU writes of the exit, the confirmed state after it, and whether "
        + "the status then blocks writes.";

    // (name, offsets the device confirms before the exit, the GPU set's failure).
    private static readonly (string Name, GpuClockOffsetSettings Confirmed, Func<Exception>? Failure)[]
        NativeHyperBoostGpuExitRows =
    [
        ("match", new GpuClockOffsetSettings(125, 500), null),
        ("gpuOnly", GpuClockOffsetSettings.Default, null),
        ("refusedRange", GpuClockOffsetSettings.Default, () => new CapabilityUnavailableException(
            "The requested GPU clock offsets are outside the ranges reported by the NVIDIA driver.")),
        ("uncertain", GpuClockOffsetSettings.Default, () => new BladeWriteException(
            WriteSubmissionState.Indeterminate,
            "GPU clock tuning failed. Unable to set the GPU core clock offset; NVIDIA NVML returned status 3.")),
    ];

    [Fact]
    public async Task NativeHyperBoostGpuExitVectors_MatchManagedRuntime()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeHyperBoostGpuExitVectors);
        var rows = new JsonArray();
        foreach (var row in NativeHyperBoostGpuExitRows)
        {
            rows.Add(await NativeHyperBoostGpuExitAsync(row));
        }

        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, NativeHyperBoostGpuExitVectors)
            : Path.Combine(output, NativeHyperBoostGpuExitVectors);
        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":")
                .Append(JsonValue.Create(NativeHyperBoostGpuExitComment).ToJsonString())
                .Append(",\n\"rows\":[\n")
                .AppendJoin(",\n", rows.Select(row => row!.ToJsonString()))
                .Append("\n]\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        JsonObject recorded = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        Assert.Equal(["comment", "rows"], recorded.Select(member => member.Key).ToArray());
        Assert.Equal(NativeHyperBoostGpuExitComment, recorded["comment"]!.GetValue<string>());
        Assert.True(JsonNode.DeepEquals(recorded["rows"], rows), rows.ToJsonString());
    }

    private async Task<JsonObject> NativeHyperBoostGpuExitAsync(
        (string Name, GpuClockOffsetSettings Confirmed, Func<Exception>? Failure) row)
    {
        // Each row starts from empty stores so no row inherits another's state.
        if (Directory.Exists(directory))
        {
            Directory.Delete(directory, recursive: true);
        }

        Directory.CreateDirectory(directory);
        TestContext context = CreateContext(
            true,
            initialPowerSource: PowerSource.PluggedIn,
            hyperBoostPadDiscoverySource: new FixedCoolingPadDiscoverySource(CoolingPadConnectionState.Absent),
            hyperBoostOwnershipJournalStore: new RecordingHyperBoostOwnershipJournalStore());
        using ServiceControlRuntime runtime = context.Runtime;
        ConfigurePadlessHyperBoost(context);
        context.Device.Capabilities = context.Device.Capabilities with
        {
            GpuOverclock = new GpuOverclockCapabilities(
                new DeviceNumericRange(-1000, 400, null),
                new DeviceNumericRange(-1000, 3000, null),
                DeviceFeatureAccess.ReadWrite),
        };
        await runtime.ObserveAsync(CancellationToken.None);
        var tuning = new GpuClockTuningSettings(true, new GpuClockOffsetSettings(125, 500));
        ControlOperationResult saved = await runtime.SetPerformanceConfigurationOverrideAsync(
            new PerformanceOverride(PerformancePreset.Balanced, OverrideLifetime.Persistent)
            {
                GpuClockTuning = tuning,
            },
            CancellationToken.None);
        Assert.True(saved.Status == ControlOperationStatus.Applied, saved.Message);
        ControlOperationResult entered = await runtime.SetHyperBoostAsync(true, CancellationToken.None);
        Assert.True(entered.Status == ControlOperationStatus.Applied, entered.Message);

        context.Device.ConfirmedState = context.Device.ConfirmedState with
        {
            GpuClockOffsets = new GpuClockOffsetCapabilities(
                "Test NVIDIA GPU",
                new GpuClockOffsetRange(-1000, 400, row.Confirmed.CoreMegahertz),
                new GpuClockOffsetRange(-1000, 3000, row.Confirmed.MemoryMegahertz)),
        };
        if (row.Failure is { } failure)
        {
            context.Device.GpuClockFailures.Enqueue(failure());
        }

        int hyperBoostBefore = context.Device.HyperBoostSetCalls;
        int performanceBefore = context.Device.PerformanceSetCalls;
        int gpuBefore = context.Device.GpuClockSetCalls;
        ControlOperationResult result = await runtime.SetHyperBoostAsync(false, CancellationToken.None);
        ConfirmedDeviceState confirmed = context.Device.ConfirmedState;
        GpuClockOffsetSettings? offsets = confirmed.GpuClockOffsets?.Current;
        return new JsonObject
        {
            ["name"] = row.Name,
            ["status"] = (int)result.Status,
            ["message"] = result.Message,
            ["hyperBoostWrites"] = context.Device.HyperBoostSetCalls - hyperBoostBefore,
            ["performanceWrites"] = context.Device.PerformanceSetCalls - performanceBefore,
            ["gpuWrites"] = context.Device.GpuClockSetCalls - gpuBefore,
            ["hyperBoostActive"] = confirmed.HyperBoostActive,
            ["performance"] = confirmed.Performance?.ToString(),
            ["offsets"] = offsets is null
                ? null
                : new JsonObject
                {
                    ["coreMegahertz"] = offsets.CoreMegahertz,
                    ["memoryMegahertz"] = offsets.MemoryMegahertz,
                },
            ["gpuManagement"] = context.Device.GpuClockOffsetManagementState.ToString(),
            ["writesBlocked"] = runtime.GetStatus().WritesBlocked,
        };
    }
}
