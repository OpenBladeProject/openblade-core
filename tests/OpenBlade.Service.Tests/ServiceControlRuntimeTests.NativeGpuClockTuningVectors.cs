using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// The native Service serves setGpuClockTuning as managed's SetGpuClockTuningAsync
// does: the GPU half of a performance step, admitted in managed's order, with the
// override it commits only once the readback confirmed. These rows pin what
// managed replies, writes and stores for each refusal and outcome the native
// request reproduces; the Rust tests replay each row on the native rig and name
// every deviation.
public sealed partial class ServiceControlRuntimeTests
{
    private const string NativeGpuClockTuningVectors = "gpu-clock-tuning-vectors.json";
    private const string RegenerateNativeGpuClockTuningVectors =
        "OPENBLADE_REGENERATE_NATIVE_GPU_CLOCK_TUNING_VECTORS";

    private const string NativeGpuClockTuningComment =
        "Recorded by ServiceControlRuntimeTests.NativeGpuClockTuningVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_GPU_CLOCK_TUNING_VECTORS set to this directory. Each row creates a "
        + "context on PluggedIn with Balanced and Automatic fans confirmed, RZ09-0581's GPU overclock envelope "
        + "(core -1000..400, memory -1000..3000, ReadWrite) and confirmed offsets core 0, memory 0, then calls "
        + "SetGpuClockTuningAsync with enabled tuning core 125, memory 500, persistent, and records the reply, "
        + "the GPU, performance and HyperBoost writes it made, the confirmed offsets and management state "
        + "after it, the performance override the status then holds and whether writes are blocked. "
        + "matches: the confirmed offsets already equal the tuning. temporary: the lifetime is until the "
        + "power source changes. battery and unclassified: the power source is Battery or an unclassified "
        + "adapter. controller: a competing controller is present. unownedHyperBoost: HyperBoost is active "
        + "and was not entered by the service. ownedHyperBoost: the service entered HyperBoost. "
        + "refusedRange: the GPU set is refused before any NVIDIA write with the provider's range text. "
        + "uncertain: the GPU set fails indeterminate and its restore cannot be confirmed. powerChange: the "
        + "power source becomes Battery after the state read that admits the request. canceledBefore: the "
        + "caller cancels after that read. canceledAfter: the caller cancels once the NVIDIA write completed.";

    private static readonly string[] NativeGpuClockTuningRows =
    [
        "applied",
        "matches",
        "temporary",
        "battery",
        "unclassified",
        "controller",
        "unownedHyperBoost",
        "ownedHyperBoost",
        "refusedRange",
        "uncertain",
        "powerChange",
        "canceledBefore",
        "canceledAfter",
    ];

    [Fact]
    public async Task NativeGpuClockTuningVectors_MatchManagedRuntime()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeGpuClockTuningVectors);
        var rows = new JsonArray();
        foreach (string name in NativeGpuClockTuningRows)
        {
            rows.Add(await NativeGpuClockTuningAsync(name));
        }

        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, NativeGpuClockTuningVectors)
            : Path.Combine(output, NativeGpuClockTuningVectors);
        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":")
                .Append(JsonValue.Create(NativeGpuClockTuningComment).ToJsonString())
                .Append(",\n\"rows\":[\n")
                .AppendJoin(",\n", rows.Select(row => row!.ToJsonString()))
                .Append("\n]\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        JsonObject recorded = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        Assert.Equal(["comment", "rows"], recorded.Select(member => member.Key).ToArray());
        Assert.Equal(NativeGpuClockTuningComment, recorded["comment"]!.GetValue<string>());
        Assert.True(JsonNode.DeepEquals(recorded["rows"], rows), rows.ToJsonString());
    }

    private static void ConfigureGpuClockTuning(TestContext context, GpuClockOffsetSettings confirmed)
    {
        context.Device.Capabilities = context.Device.Capabilities with
        {
            GpuOverclock = new GpuOverclockCapabilities(
                new DeviceNumericRange(-1000, 400, null),
                new DeviceNumericRange(-1000, 3000, null),
                DeviceFeatureAccess.ReadWrite),
        };
        context.Device.ConfirmedState = context.Device.ConfirmedState with
        {
            GpuClockOffsets = new GpuClockOffsetCapabilities(
                "Test NVIDIA GPU",
                new GpuClockOffsetRange(-1000, 400, confirmed.CoreMegahertz),
                new GpuClockOffsetRange(-1000, 3000, confirmed.MemoryMegahertz)),
        };
    }

    private async Task<JsonObject> NativeGpuClockTuningAsync(string name)
    {
        // Each row starts from empty stores so no row inherits another's state.
        if (Directory.Exists(directory))
        {
            Directory.Delete(directory, recursive: true);
        }

        Directory.CreateDirectory(directory);
        var tuning = new GpuClockTuningSettings(true, new GpuClockOffsetSettings(125, 500));
        var confirmed = GpuClockOffsetSettings.Default;
        TestContext context;
        switch (name)
        {
            case "battery":
                context = CreateWritableContext(initialPowerSource: PowerSource.Battery);
                break;
            case "unclassified":
                context = CreateWritableContext(initialPowerSource: PowerSource.ExternalUnknown);
                break;
            case "controller":
                context = CreateWritableContext(conflicts: ["RazerAppEngine"]);
                break;
            case "unownedHyperBoost":
                context = CreateContext(
                    providerAvailable: true,
                    hyperBoostPadDiscoverySource: new FixedCoolingPadDiscoverySource(CoolingPadConnectionState.Absent),
                    hyperBoostOwnershipJournalStore: new RecordingHyperBoostOwnershipJournalStore());
                ConfigurePadlessHyperBoost(context, active: true);
                break;
            case "ownedHyperBoost":
                context = await CreateOwnedHyperBoostGpuContextAsync(new RecordingHyperBoostOwnershipJournalStore());
                break;
            default:
                context = CreateWritableContext();
                break;
        }

        if (name == "matches")
        {
            confirmed = tuning.Offsets;
        }

        ConfigureGpuClockTuning(context, confirmed);
        using ServiceControlRuntime runtime = context.Runtime;
        if (name == "unclassified")
        {
            // The adapter classifies nothing while Windows reports external power.
            context.Telemetry.Current = CreateTelemetry(PowerSource.ExternalUnknown);
            context.Device.AdapterPowerFailure = new IOException("Adapter classification unavailable.");
        }

        await runtime.ObserveAsync(CancellationToken.None);
        using var cancellation = new CancellationTokenSource();
        switch (name)
        {
            case "refusedRange":
                context.Device.GpuClockFailures.Enqueue(new CapabilityUnavailableException(
                    "The requested GPU clock offsets are outside the ranges reported by the NVIDIA driver."));
                break;
            case "uncertain":
                context.Device.GpuClockFailures.Enqueue(new BladeWriteException(
                    WriteSubmissionState.Indeterminate,
                    "GPU clock tuning failed. Unable to set the GPU core clock offset; NVIDIA NVML returned status 3."));
                break;
            case "powerChange":
                context.Device.AfterReadState = () => context.Telemetry.Current = CreateTelemetry(PowerSource.Battery);
                break;
            case "canceledBefore":
                context.Device.AfterReadState = cancellation.Cancel;
                break;
            case "canceledAfter":
                context.Device.AfterGpuClockSet = cancellation.Cancel;
                break;
        }

        OverrideLifetime lifetime = name == "temporary"
            ? OverrideLifetime.UntilPowerSourceChange
            : OverrideLifetime.Persistent;
        int hyperBoostBefore = context.Device.HyperBoostSetCalls;
        int performanceBefore = context.Device.PerformanceSetCalls;
        int gpuBefore = context.Device.GpuClockSetCalls;
        ControlOperationResult result = await runtime.SetGpuClockTuningAsync(
            tuning, lifetime, static () => true, cancellation.Token);
        ConfirmedDeviceState state = context.Device.ConfirmedState;
        GpuClockOffsetSettings? offsets = state.GpuClockOffsets?.Current;
        PerformanceOverride? stored = runtime.GetStatus().PerformanceOverride;
        return new JsonObject
        {
            ["name"] = name,
            ["status"] = (int)result.Status,
            ["message"] = result.Message,
            ["hyperBoostWrites"] = context.Device.HyperBoostSetCalls - hyperBoostBefore,
            ["performanceWrites"] = context.Device.PerformanceSetCalls - performanceBefore,
            ["gpuWrites"] = context.Device.GpuClockSetCalls - gpuBefore,
            ["offsets"] = offsets is null
                ? null
                : new JsonObject
                {
                    ["coreMegahertz"] = offsets.CoreMegahertz,
                    ["memoryMegahertz"] = offsets.MemoryMegahertz,
                },
            ["gpuManagement"] = context.Device.GpuClockOffsetManagementState.ToString(),
            ["override"] = stored is null
                ? null
                : new JsonObject
                {
                    ["value"] = (int)stored.Value,
                    ["lifetime"] = (int)stored.Lifetime,
                    ["gpuClockTuning"] = stored.GpuClockTuning is null
                        ? null
                        : new JsonObject
                        {
                            ["enabled"] = stored.GpuClockTuning.Enabled,
                            ["coreMegahertz"] = stored.GpuClockTuning.Offsets.CoreMegahertz,
                            ["memoryMegahertz"] = stored.GpuClockTuning.Offsets.MemoryMegahertz,
                        },
                },
            ["writesBlocked"] = runtime.GetStatus().WritesBlocked,
        };
    }
}
