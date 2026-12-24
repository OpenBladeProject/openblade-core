using System.Security.Principal;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Session;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's Tray window messages are pinned against managed:
// the registered message names SessionAgentEventEndpoint derives, and the
// wParam PerformanceShortcutNotificationSignal.Encode writes. The Rust
// session_events tests read the same file.
public sealed class SessionAgentEventNativeVectorTests
{
    private const string VectorFile = "session-event-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_SESSION_EVENT_VECTORS";
    private static readonly JsonSerializerOptions Readable = new() { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };

    private const string Comment =
        "Recorded by SessionAgentEventNativeVectorTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_SESSION_EVENT_VECTORS set to this directory. An endpoint row "
        + "holds the two message names SessionAgentEventEndpoint.Create derives for a user SID and "
        + "session. A performance row holds a PerformanceShortcutNotificationKind and a "
        + "PerformancePreset ordinal (or null), and expect is the wParam Encode returns, or refused "
        + "when it throws.";

    private const string Endpoints = """
        [
        {"sid":"S-1-5-21-1004336348-1177238915-682003330-1001","session":1},
        {"sid":"S-1-5-21-3623811015-3361044348-30300820-1013","session":2},
        {"sid":"S-1-5-21-0-0-0-500","session":0},
        {"sid":"S-1-12-1-1234567890-1234567890-1234567890-1234567890","session":2147483647}
        ]
        """;

    [Fact]
    public void NativeVectors_MatchManagedEndpointAndSignal()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, VectorFile)
            : Path.Combine(output, VectorFile);
        var expected = new JsonObject
        {
            ["comment"] = Comment,
            ["endpoints"] = JsonNode.Parse(Endpoints),
            ["performance"] = PerformanceInputs(),
        };
        JsonObject root = string.IsNullOrEmpty(output)
            ? JsonNode.Parse(File.ReadAllText(path))!.AsObject()
            : expected;

        // The file holds exactly the reviewed cases.
        Assert.True(JsonNode.DeepEquals(InputsOnly(root), InputsOnly(expected)));

        var failures = new List<string>();
        foreach (JsonNode? entry in root["endpoints"]!.AsArray())
        {
            JsonObject row = entry!.AsObject();
            SessionAgentEventEndpoint endpoint = SessionAgentEventEndpoint.Create(
                new SecurityIdentifier((string)row["sid"]!),
                (int)row["session"]!);
            Check(row, "displayBrightnessChanged", endpoint.DisplayBrightnessChangedMessageName);
            Check(row, "performanceShortcutNotification", endpoint.PerformanceShortcutNotificationMessageName);
        }

        foreach (JsonNode? entry in root["performance"]!.AsArray())
        {
            JsonObject row = entry!.AsObject();
            Check(row, "expect", Encode(row));
        }

        if (!string.IsNullOrEmpty(output))
        {
            // One case per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":")
                .Append(root["comment"]!.ToJsonString(Readable))
                .Append(",\n\"endpoints\":[\n")
                .AppendJoin(",\n", root["endpoints"]!.AsArray().Select(row => row!.ToJsonString(Readable)))
                .Append("\n],\n\"performance\":[\n")
                .AppendJoin(",\n", root["performance"]!.AsArray().Select(row => row!.ToJsonString(Readable)))
                .Append("\n]\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        Assert.Empty(failures);

        void Check(JsonObject vector, string member, JsonNode observed)
        {
            if (!string.IsNullOrEmpty(output))
            {
                vector[member] = observed;
            }
            else if (!JsonNode.DeepEquals(vector[member], observed))
            {
                failures.Add($"{vector.ToJsonString()}: {member} {observed.ToJsonString()}");
            }
        }

        static JsonObject InputsOnly(JsonObject root)
        {
            var inputs = (JsonObject)root.DeepClone();
            inputs.Remove("comment");
            foreach (JsonNode? row in inputs["endpoints"]!.AsArray())
            {
                row!.AsObject().Remove("displayBrightnessChanged");
                row.AsObject().Remove("performanceShortcutNotification");
            }

            foreach (JsonNode? row in inputs["performance"]!.AsArray())
            {
                row!.AsObject().Remove("expect");
            }

            return inputs;
        }
    }

    [Fact]
    public void NativeVectors_CoverEveryDefinedPresetAndKind()
    {
        // A new managed preset or kind must extend the native contract.
        Assert.Equal(10, Enum.GetValues<PerformancePreset>().Length);
        Assert.Equal(
            Enumerable.Range(0, 10),
            Enum.GetValues<PerformancePreset>().Select(preset => (int)preset));
        Assert.Equal(
            [PerformanceShortcutNotificationKind.CurrentMode, PerformanceShortcutNotificationKind.Failed],
            Enum.GetValues<PerformanceShortcutNotificationKind>());
    }

    // Every defined kind with no preset, every preset ordinal and the first
    // undefined ones, and the largest byte.
    private static JsonArray PerformanceInputs()
    {
        var rows = new JsonArray();
        foreach (int kind in new[] { 1, 2 })
        {
            rows.Add(new JsonObject { ["kind"] = kind, ["preset"] = null });
            foreach (int preset in Enumerable.Range(0, 12).Append(255))
            {
                rows.Add(new JsonObject { ["kind"] = kind, ["preset"] = preset });
            }
        }

        return rows;
    }

    private static JsonNode Encode(JsonObject row)
    {
        var kind = (PerformanceShortcutNotificationKind)(byte)(int)row["kind"]!;
        PerformancePreset? preset = row["preset"] is JsonNode value
            ? (PerformancePreset)(int)value
            : null;
        try
        {
            return JsonValue.Create((ulong)new PerformanceShortcutNotificationSignal(kind, preset).Encode());
        }
        catch (ArgumentOutOfRangeException)
        {
            return JsonValue.Create("refused");
        }
    }
}
