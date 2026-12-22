using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// The native local dimming rules (rust/crates/openblade-protocol/src/local_dimming.rs)
// are pinned against managed: which exact models admit the Clear, every one-byte 0D/8F
// panel reply, and the plan for every 07/8F byte. The Rust tests replay every row.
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
        + "null for a refused payload. plans is LocalDimmingProtocol.PlanClear for each byte.";

    [Fact]
    public void NativeLocalDimmingVectors_MatchManaged()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeLocalDimmingVectors);
        var expected = new JsonObject
        {
            ["comment"] = NativeLocalDimmingComment,
            ["models"] = new JsonArray([.. RazerBladeModelCatalog.All.Select(NativeLocalDimmingModel)]),
            ["panels"] = new JsonArray([.. NativeLocalDimmingPanels().Select(NativeLocalDimmingPanel)]),
            ["plans"] = new JsonArray([.. Enumerable.Range(0, 256).Select(flags => NativeLocalDimmingPlan((byte)flags))]),
        };
        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":").Append(expected["comment"]!.ToJsonString());
            foreach (string section in new[] { "models", "panels", "plans" })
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
}
