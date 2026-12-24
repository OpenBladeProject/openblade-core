using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's THX application catalog (agent-thx-audio-v1,
// session_native/thx_audio/profiles.rs) is the production managed
// ThxAudioApplicationProfileCatalog. This records every row in the ordinal
// order managed lists them; the Rust test the_catalog_is_the_managed_catalog
// replays the dump. Regenerate with OPENBLADE_REGENERATE_THX_CATALOG_VECTORS
// set to the output directory.
public sealed class ThxAudioApplicationProfileCatalogNativeVectorTests
{
    private const string FileName = "thx-application-profile-catalog.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_THX_CATALOG_VECTORS";
    private const string Comment =
        "Recorded by ThxAudioApplicationProfileCatalogNativeVectorTests; regenerate with "
        + "OPENBLADE_REGENERATE_THX_CATALOG_VECTORS set to this directory. profiles lists every "
        + "ThxAudioApplicationProfileCatalog row in ordinal executable-name order with its immersive and "
        + "competitive native preset IDs (null when the mode has none).";

    [Fact]
    public void NativeThxCatalogVectors_MatchTheManagedCatalog()
    {
        var profiles = new JsonArray(ThxAudioApplicationProfileCatalog.Profiles
            .OrderBy(pair => pair.Key, StringComparer.Ordinal)
            .Select(pair => (JsonNode)new JsonObject
            {
                ["executableName"] = pair.Key,
                ["immersivePresetId"] = pair.Value.ImmersivePresetId,
                ["competitivePresetId"] = pair.Value.CompetitivePresetId,
            })
            .ToArray());
        var observed = new JsonObject
        {
            ["comment"] = Comment,
            ["maximumProfiles"] = ThxAudioApplicationProfileCatalog.MaximumProfiles,
            ["profiles"] = profiles,
        };
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        if (!string.IsNullOrEmpty(output))
        {
            string text = observed.ToJsonString(new JsonSerializerOptions
            {
                WriteIndented = true,
                Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
            }) + "\n";
            File.WriteAllText(Path.Combine(output, FileName), text.ReplaceLineEndings("\n"),
                new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }
        JsonNode committed = JsonNode.Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, FileName)))!;
        Assert.True(JsonNode.DeepEquals(committed, observed),
            "The committed thx-application-profile-catalog.json differs from the managed catalog.");
    }
}
