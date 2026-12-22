using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// The native local dimming rules (rust/crates/openblade-protocol/src/local_dimming.rs)
// and the native Service's clearLocalDimming reply are pinned against managed: which
// exact models admit the Clear, every one-byte 0D/8F panel reply, the plan for every
// 07/8F byte, and what the runtime replies on the record native publishes for
// RZ09-0581, whose local dimming is observed only. The Rust tests replay every row.
public sealed partial class ServiceControlRuntimeTests
{
    private const string NativeLocalDimmingVectors = "local-dimming-vectors.json";
    private const string RegenerateNativeLocalDimmingVectors =
        "OPENBLADE_REGENERATE_NATIVE_LOCAL_DIMMING_VECTORS";

    private const string NativeLocalDimmingComment =
        "Recorded by ServiceControlRuntimeTests.NativeLocalDimmingVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_LOCAL_DIMMING_VECTORS set to this directory. models is every "
        + "RazerBladeModelCatalog entry with ExperimentalBladePort.SupportsLocalDimmingClear, false for a "
        + "model the experimental backend does not build. panels is LocalDimmingProtocol.TryDecodeMiniLedPanel, "
        + "null for a refused payload. plans is LocalDimmingProtocol.PlanClear for each byte. replies is "
        + "ServiceControlRuntime.ClearLocalDimmingAsync over the capability record of an exact RZ09-0581 "
        + "with every native group (ObservedOnly, SupportsClear false): its status (ControlOperationStatus "
        + "as a number), its message, and the Clear and setter calls the device received.";

    private static readonly string[] NativeLocalDimmingReplyCases =
        ["ready", "temporaryFullCharge", "lowPower", "writesPaused", "unverifiedDevice"];

    [Fact]
    public async Task NativeLocalDimmingVectors_MatchManaged()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeLocalDimmingVectors);
        var replies = new JsonArray();
        foreach (string name in NativeLocalDimmingReplyCases)
        {
            replies.Add(await NativeLocalDimmingReplyAsync(name));
        }

        var expected = new JsonObject
        {
            ["comment"] = NativeLocalDimmingComment,
            ["models"] = new JsonArray([.. RazerBladeModelCatalog.All.Select(NativeLocalDimmingModel)]),
            ["panels"] = new JsonArray([.. NativeLocalDimmingPanels().Select(NativeLocalDimmingPanel)]),
            ["plans"] = new JsonArray([.. Enumerable.Range(0, 256).Select(flags => NativeLocalDimmingPlan((byte)flags))]),
            ["replies"] = replies,
        };
        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":").Append(expected["comment"]!.ToJsonString());
            foreach (string section in new[] { "models", "panels", "plans", "replies" })
            {
                text.Append(",\n\"").Append(section).Append("\":[\n")
                    .AppendJoin(",\n", expected[section]!.AsArray().Select(row => row!.ToJsonString()))
                    .Append("\n]");
            }

            File.WriteAllText(Path.Combine(output, NativeLocalDimmingVectors), text.Append("\n}\n").ToString(),
                new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }

        JsonNode recorded = JsonNode.Parse(
            File.ReadAllText(Path.Combine(AppContext.BaseDirectory, NativeLocalDimmingVectors)))!;
        Assert.True(JsonNode.DeepEquals(recorded, expected), expected.ToJsonString());
    }

    private static JsonNode NativeLocalDimmingModel(RazerBladeModelInfo model)
    {
        int productId = Convert.ToInt32(model.UsbProductId, 16);
        ExperimentalBladeModel? experimental = ExperimentalBladeModels.All
            .SingleOrDefault(candidate => candidate.ProductId == productId);
        return new JsonObject
        {
            ["productId"] = productId,
            ["supportsClear"] = experimental is not null
                && ExperimentalBladePort.SupportsLocalDimmingClear(experimental),
        };
    }

    private static IEnumerable<byte[]> NativeLocalDimmingPanels() =>
        Enumerable.Range(0, 256).Select(value => new[] { (byte)value }).Append([]).Append([0x02, 0x00]);

    private static JsonNode NativeLocalDimmingPanel(byte[] payload) => new JsonObject
    {
        ["payload"] = new JsonArray([.. payload.Select(value => JsonValue.Create((int)value))]),
        ["miniLed"] = LocalDimmingProtocol.TryDecodeMiniLedPanel(payload, out bool miniLed) ? miniLed : null,
    };

    private static JsonNode NativeLocalDimmingPlan(byte flags)
    {
        LocalDimmingClearPlan plan = LocalDimmingProtocol.PlanClear(flags);
        return new JsonObject
        {
            ["flags"] = (int)flags,
            ["kind"] = plan.Kind.ToString(),
            ["value"] = (int)plan.Value,
            ["refusal"] = plan.Refusal,
        };
    }

    private async Task<JsonNode> NativeLocalDimmingReplyAsync(string name)
    {
        TestContext context = CreateWritableContext();
        using ServiceControlRuntime runtime = context.Runtime;
        context.Device.Capabilities = IdentifiedNativeCapabilities(NativeCapabilityRecordGroups.ToHashSet());
        Assert.Equal(new LocalDimmingCapabilities(DeviceFeatureAccess.ObservedOnly, SupportsClear: false),
            context.Device.Capabilities.LocalDimming);
        if (name == "temporaryFullCharge")
        {
            context.Device.ConfirmedState = context.Device.ConfirmedState with
            {
                Battery = new ConfirmedBatteryState(protectionEnabled: true, chargeLimitPercent: 80, temporaryFullCharge: true),
            };
        }

        await runtime.ObserveAsync(CancellationToken.None);
        switch (name)
        {
            case "lowPower":
                context.LowPowerGate.Enter();
                break;
            case "writesPaused":
                context.Provider.IsExperimentalWritesPaused = true;
                Assert.True(runtime.GetStatus().WritesBlocked);
                break;
            case "unverifiedDevice":
                context.Provider.Available = false;
                for (int observation = 0; observation < 3; observation++)
                {
                    await runtime.ObserveAsync(CancellationToken.None);
                }

                Assert.False(runtime.GetStatus().DeviceVerified);
                break;
            default:
                Assert.True(runtime.GetStatus().DeviceVerified);
                Assert.False(runtime.GetStatus().WritesBlocked);
                break;
        }

        int setters = context.Device.TotalSetterCalls;
        ControlOperationResult result = await runtime.ClearLocalDimmingAsync(CancellationToken.None);
        return new JsonObject
        {
            ["name"] = name,
            ["status"] = (int)result.Status,
            ["message"] = result.Message,
            ["clears"] = context.Device.LocalDimmingClearCalls,
            ["setters"] = context.Device.TotalSetterCalls - setters,
        };
    }
}
