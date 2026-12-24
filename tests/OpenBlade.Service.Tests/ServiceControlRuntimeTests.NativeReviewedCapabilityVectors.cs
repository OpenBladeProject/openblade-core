using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// The native Service publishes each source-reviewed laptop's capability record
// from this file. It has no writer for them, so the record is managed's without
// write admission: ExperimentalBladePort.CreateCapabilities(model, enabled: false)
// with the panel mode a port offers beside it, written through the real status
// codec. Managed adds more once 0D/8F reported a mini-LED panel. Native does not
// send that getter, so the panel is unread here (miniLedPanel: null). Only the
// members that differ from DeviceCapabilities.Unavailable() are listed.
public sealed partial class ServiceControlRuntimeTests
{
    private const string NativeReviewedCapabilities = "reviewed_capabilities.json";
    private const string RegenerateNativeReviewedCapabilities =
        "OPENBLADE_REGENERATE_NATIVE_REVIEWED_CAPABILITIES";
    private const string NativeReviewedCapabilityComment =
        "Recorded by ServiceControlRuntimeTests.NativeReviewedCapabilityVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_REVIEWED_CAPABILITIES set to this directory. The evidence source of each "
        + "source-reviewed model and the members of ExperimentalBladePort.CreateCapabilities(model, "
        + "enabled: false) under WithNativePanelModeAdmission(miniLedPanel: null) that differ from "
        + "DeviceCapabilities.Unavailable().";

    [Fact]
    public async Task NativeReviewedCapabilityVectors_MatchManagedProducers()
    {
        async Task<JsonObject> EncodeAsync(DeviceCapabilities capabilities) =>
            (await EncodedStatusAsync(CreateContext(providerAvailable: true).Runtime.GetStatus() with
            {
                Capabilities = capabilities,
                ConfirmedState = null,
            }))["capabilities"]!.AsObject();

        JsonObject unavailable = await EncodeAsync(DeviceCapabilities.Unavailable());
        var rows = new List<string>();
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All)
        {
            JsonObject record = await EncodeAsync(ExperimentalBladePort.WithNativePanelModeAdmission(
                ExperimentalBladePort.CreateCapabilities(model, enabled: false), model, miniLedPanel: null));
            // A listed member replaces the unavailable one, so none may only be missing.
            Assert.All(unavailable, member => Assert.True(record.ContainsKey(member.Key), member.Key));
            var row = new JsonObject
            {
                ["evidenceSource"] = model.EvidenceSource,
                ["capabilities"] = new JsonObject(record
                    .Where(member => !unavailable.TryGetPropertyValue(member.Key, out JsonNode? value)
                        || !JsonNode.DeepEquals(value, member.Value))
                    .Select(member => KeyValuePair.Create(member.Key, member.Value?.DeepClone()))),
            };
            rows.Add($"\"{model.ModelNumber}/{model.ProductId:X4}\":{row.ToJsonString()}");
        }

        Assert.Equal(38, rows.Count);
        // One model per line keeps the shared file reviewable in a diff.
        string expected = "{\n\"comment\":" + JsonValue.Create(NativeReviewedCapabilityComment).ToJsonString()
            + ",\n\"models\":{\n" + string.Join(",\n", rows) + "\n}\n}\n";
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeReviewedCapabilities);
        if (!string.IsNullOrEmpty(output))
        {
            File.WriteAllText(
                Path.Combine(output, NativeReviewedCapabilities),
                expected,
                new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }

        Assert.Equal(expected, File.ReadAllText(Path.Combine(AppContext.BaseDirectory, NativeReviewedCapabilities)));
    }
}
