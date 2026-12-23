using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;

namespace OpenBlade.Service.Tests;

// The native override migration is pinned against the managed store: each case
// is one stored document PersistentOverrideStore.LoadAsync opens, and its
// expectation is what that load leaves on disk. The Rust domain and host tests
// read the same file.
public sealed partial class ServiceControlRuntimeTests
{
    private const string NativeOverrideMigrationVectors = "override-migration-vectors.json";

    [Fact]
    public async Task NativeOverrideMigrationVectors_MatchManagedStoreOpen()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeProfileVectors);
        string source = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, NativeOverrideMigrationVectors)
            : Path.Combine(output, NativeOverrideMigrationVectors);
        JsonObject root = JsonNode.Parse(File.ReadAllText(source))!.AsObject();
        string directory = Path.Combine(Path.GetTempPath(), $"OpenBlade.Overrides.{Guid.NewGuid():N}");
        Directory.CreateDirectory(directory);
        var failures = new List<string>();
        try
        {
            int index = 0;
            foreach (JsonNode? entry in root["cases"]!.AsArray())
            {
                JsonObject vector = entry!.AsObject();
                JsonObject observed = await ObserveNativeOverrideMigrationAsync(
                    vector,
                    Path.Combine(directory, $"{index++}.json"));
                if (!string.IsNullOrEmpty(output))
                {
                    vector["expect"] = observed;
                }
                else if (!JsonNode.DeepEquals(vector["expect"], observed))
                {
                    failures.Add($"{vector["name"]}: {observed.ToJsonString()}");
                }
            }
        }
        finally
        {
            Directory.Delete(directory, recursive: true);
        }

        if (!string.IsNullOrEmpty(output))
        {
            // One case per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":")
                .Append(root["comment"]!.ToJsonString())
                .Append(",\n\"cases\":[\n")
                .AppendJoin(",\n", root["cases"]!.AsArray().Select(entry => entry!.ToJsonString()))
                .Append("\n]\n}\n");
            File.WriteAllText(source, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        Assert.Empty(failures);
    }

    private static async Task<JsonObject> ObserveNativeOverrideMigrationAsync(JsonObject vector, string path)
    {
        byte[] stored = Encoding.UTF8.GetBytes(
            vector["text"]?.GetValue<string>() ?? vector["document"]!.ToJsonString());
        await File.WriteAllBytesAsync(path, stored);
        bool refused;
        try
        {
            PersistentOverrideLoadResult result = await new PersistentOverrideStore(path).LoadAsync(CancellationToken.None);
            refused = result.Disposition == ConfigurationLoadDisposition.Quarantined;
        }
        catch (InvalidOperationException)
        {
            // A schema version that is not a number throws instead of quarantining.
            refused = true;
        }

        byte[] left = await File.ReadAllBytesAsync(path);
        bool kept = left.AsSpan().SequenceEqual(stored);
        if (refused)
        {
            Assert.True(kept);
            return new JsonObject { ["outcome"] = "refused" };
        }

        return kept
            ? new JsonObject { ["outcome"] = "kept" }
            : new JsonObject { ["outcome"] = "migrated", ["document"] = Encoding.UTF8.GetString(left) };
    }
}
