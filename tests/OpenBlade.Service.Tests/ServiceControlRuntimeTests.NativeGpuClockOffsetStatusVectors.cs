using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// The native Service publishes confirmedState.gpuClockOffsets from the GPU clock
// management's confirmed offsets. These rows pin what managed's status carries
// through the v92 codec after each GPU clock outcome of a performance override:
// the confirmed offsets after a confirmed write, and none after a relinquish or
// an uncertain submission. The Rust tests replay each row on the native rig.
public sealed partial class ServiceControlRuntimeTests
{
    private const string NativeGpuClockOffsetStatusVectors = "gpu-clock-offset-status-vectors.json";
    private const string RegenerateNativeGpuClockOffsetStatusVectors =
        "OPENBLADE_REGENERATE_NATIVE_GPU_CLOCK_OFFSET_STATUS_VECTORS";

    private const string NativeGpuClockOffsetStatusComment =
        "Recorded by ServiceControlRuntimeTests.NativeGpuClockOffsetStatusVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_GPU_CLOCK_OFFSET_STATUS_VECTORS set to this directory. Each row "
        + "observes a fresh context on PluggedIn, confirmed Balanced with Automatic fans, over the safe "
        + "target defaults with RZ09-0581's GPU overclock envelope (core "
        + "-1000..400, memory -1000..3000, ReadWrite) and stores a persistent Balanced performance "
        + "override with enabled GPU clock tuning core 125, memory 500, which the test GPU confirms with "
        + "its ranges. confirmed: nothing more. relinquished: then a Balanced override without tuning, "
        + "which relinquishes management. uncertain: then enabled tuning core 150, memory 600, whose GPU "
        + "write fails indeterminate and leaves no confirmed offsets. Each row records the last reply's "
        + "status, the GPU management state and the status's confirmedState.gpuClockOffsets through the "
        + "v92 codec.";

    // (name, the second override's offsets or null for none, whether its GPU write fails).
    private static readonly (string Name, GpuClockOffsetSettings? Second, bool Fails)[]
        NativeGpuClockOffsetStatusRows =
    [
        ("confirmed", null, false),
        ("relinquished", null, false),
        ("uncertain", new GpuClockOffsetSettings(150, 600), true),
    ];

    [Fact]
    public async Task NativeGpuClockOffsetStatusVectors_MatchManagedRuntime()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeGpuClockOffsetStatusVectors);
        var rows = new JsonArray();
        foreach (var row in NativeGpuClockOffsetStatusRows)
        {
            rows.Add(await GpuClockOffsetStatusRowAsync(row));
        }

        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, NativeGpuClockOffsetStatusVectors)
            : Path.Combine(output, NativeGpuClockOffsetStatusVectors);
        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":")
                .Append(JsonValue.Create(NativeGpuClockOffsetStatusComment).ToJsonString())
                .Append(",\n\"rows\":[\n")
                .AppendJoin(",\n", rows.Select(row => row!.ToJsonString()))
                .Append("\n]\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        JsonObject recorded = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        Assert.Equal(["comment", "rows"], recorded.Select(member => member.Key).ToArray());
        Assert.Equal(NativeGpuClockOffsetStatusComment, recorded["comment"]!.GetValue<string>());
        Assert.True(JsonNode.DeepEquals(recorded["rows"], rows), rows.ToJsonString());
    }

    private static PerformanceOverride BalancedWithGpuTuning(GpuClockOffsetSettings? offsets) =>
        new(PerformancePreset.Balanced, OverrideLifetime.Persistent)
        {
            GpuClockTuning = offsets is null ? null : new GpuClockTuningSettings(true, offsets),
        };

    private async Task<JsonObject> GpuClockOffsetStatusRowAsync(
        (string Name, GpuClockOffsetSettings? Second, bool Fails) row)
    {
        // Each row starts from empty stores so no row inherits another's state.
        if (Directory.Exists(directory))
        {
            Directory.Delete(directory, recursive: true);
        }

        Directory.CreateDirectory(directory);
        TestContext context = CreateContext(true, initialPowerSource: PowerSource.PluggedIn);
        using ServiceControlRuntime runtime = context.Runtime;
        context.Device.Capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            GpuOverclock = new GpuOverclockCapabilities(
                new DeviceNumericRange(-1000, 400, null),
                new DeviceNumericRange(-1000, 3000, null),
                DeviceFeatureAccess.ReadWrite),
        };
        context.Device.ConfirmedState = context.Device.ConfirmedState with
        {
            Performance = PerformancePreset.Balanced,
            Fans = FanMode.Automatic,
        };
        await runtime.ObserveAsync(CancellationToken.None);
        ControlOperationResult result = await runtime.SetPerformanceConfigurationOverrideAsync(
            BalancedWithGpuTuning(new(125, 500)),
            CancellationToken.None);
        Assert.True(result.Status == ControlOperationStatus.Applied, result.Message);
        if (row.Name != "confirmed")
        {
            if (row.Fails)
            {
                context.Device.GpuClockFailures.Enqueue(new BladeWriteException(
                    WriteSubmissionState.Indeterminate,
                    "GPU clock tuning failed. Unable to set the GPU core clock offset; NVIDIA NVML returned status 3."));
            }

            result = await runtime.SetPerformanceConfigurationOverrideAsync(
                BalancedWithGpuTuning(row.Second),
                CancellationToken.None);
        }

        JsonNode status = await EncodedStatusAsync(runtime.GetStatus());
        return new JsonObject
        {
            ["name"] = row.Name,
            ["status"] = (int)result.Status,
            ["gpuManagement"] = context.Device.GpuClockOffsetManagementState.ToString(),
            ["gpuClockOffsets"] = status["confirmedState"]!["gpuClockOffsets"]?.DeepClone(),
        };
    }
}
