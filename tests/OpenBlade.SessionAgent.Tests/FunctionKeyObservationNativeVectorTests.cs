using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's shared Fn observer is pinned against managed
// FunctionKeyObservation. Each sequence replays its steps on one fresh
// observation of one device kind and records Read() after each step. The Rust
// function_key tests read the same file.
public sealed class FunctionKeyObservationNativeVectorTests
{
    private const string VectorFile = "function-key-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_FUNCTION_KEY_VECTORS";

    private const string Comment =
        "Recorded by FunctionKeyObservationNativeVectorTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_FUNCTION_KEY_VECTORS set to this directory. Each sequence "
        + "starts a fresh FunctionKeyObservation (initial is Read() before any step) and replays "
        + "its steps for one RazerBladeInputDeviceKind: a step is a Raw HID report in hex for "
        + "Observe, assumeReleased or invalidate. expect is Read() after each step: true, false "
        + "or null for unknown.";

    private static readonly (string Name, string[] Steps)[] Sequences =
    [
        ("press and release", ["040A00", "040000"]),
        ("held Fn-layer keys", ["040A03", "040AD3", "040A00"]),
        ("value other than A", ["040B00", "040900", "040A00", "041000"]),
        ("long reports", ["040A0300000000000000", "040000000000"]),
        ("Fn in a later slot", ["04030A", "04D3000A00", "0400000A", "040300"]),
        ("alternate Fn key", ["04000B", "040000", "040B0A", "04D300"]),
        // The last slot of a full 64-byte snapshot. The Raw Input source
        // hands Observe at most 64 bytes, so no longer report reaches it.
        ("full snapshot", [
            "04" + new string('0', 124) + "0A",
            "040000",
            "04" + new string('0', 124) + "0B",
        ]),
        ("short reports", ["040A00", "04", "040A00", "040A", "040000"]),
        ("empty and other reports", ["040A00", "", "01", "0100", "01004B", "020A00", "050A00", "00"]),
        ("keyboard reports alone", ["01004B", "010000"]),
        ("reset after a hold", ["040A00", "assumeReleased", "040A00"]),
        ("reset after a short report", ["04", "assumeReleased"]),
        ("invalidate", ["040A00", "invalidate", "01004B", "040000"]),
        ("invalidate then reset", ["invalidate", "assumeReleased", "040A00"]),
    ];

    [Fact]
    public void NativeVectors_MatchManagedFunctionKeyObservation()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, VectorFile)
            : Path.Combine(output, VectorFile);
        var expected = new JsonObject
        {
            ["comment"] = Comment,
            ["sequences"] = SequenceInputs(),
        };
        JsonObject root = string.IsNullOrEmpty(output)
            ? JsonNode.Parse(File.ReadAllText(path))!.AsObject()
            : expected;

        // The file holds exactly the reviewed sequences.
        Assert.True(JsonNode.DeepEquals(InputsOnly(root), InputsOnly(expected)));

        var failures = new List<string>();
        foreach (JsonNode? entry in root["sequences"]!.AsArray())
        {
            JsonObject row = entry!.AsObject();
            var device = Enum.Parse<RazerBladeInputDeviceKind>((string)row["device"]!);
            var observation = new FunctionKeyObservation();
            Check(row, "initial", State(observation));
            var states = new JsonArray();
            foreach (JsonNode? step in row["steps"]!.AsArray())
            {
                switch ((string)step!)
                {
                    case "assumeReleased":
                        observation.AssumeReleased();
                        break;
                    case "invalidate":
                        observation.Invalidate();
                        break;
                    case string hex:
                        observation.Observe(device, Convert.FromHexString(hex));
                        break;
                }

                states.Add(State(observation));
            }

            Check(row, "expect", states);
        }

        if (!string.IsNullOrEmpty(output))
        {
            // One sequence per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":")
                .Append(root["comment"]!.ToJsonString())
                .Append(",\n\"sequences\":[\n")
                .AppendJoin(",\n", root["sequences"]!.AsArray().Select(row => row!.ToJsonString()))
                .Append("\n]\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        Assert.Empty(failures);

        void Check(JsonObject vector, string member, JsonNode? observed)
        {
            if (!string.IsNullOrEmpty(output))
            {
                vector[member] = observed;
            }
            else if (!JsonNode.DeepEquals(vector[member], observed))
            {
                failures.Add($"{vector["name"]} {member}: {observed?.ToJsonString() ?? "null"}");
            }
        }

        static JsonObject InputsOnly(JsonObject root)
        {
            var inputs = (JsonObject)root.DeepClone();
            inputs.Remove("comment");
            foreach (JsonNode? row in inputs["sequences"]!.AsArray())
            {
                row!.AsObject().Remove("initial");
                row.AsObject().Remove("expect");
            }

            return inputs;
        }
    }

    [Fact]
    public void NativeVectors_CoverEveryDeviceKind()
    {
        // A new managed device kind must extend the native contract.
        Assert.Equal(
            ["Unsupported", "Rz09_0581", "Rz09_0528", "Rz09_0484", "Rz09_0530", "Rz09_0529"],
            Enum.GetNames<RazerBladeInputDeviceKind>());
    }

    private static JsonArray SequenceInputs()
    {
        var rows = new JsonArray();
        foreach (string device in Enum.GetNames<RazerBladeInputDeviceKind>())
        {
            foreach ((string name, string[] steps) in Sequences)
            {
                rows.Add(new JsonObject
                {
                    ["name"] = $"{device}/{name}",
                    ["device"] = device,
                    ["steps"] = new JsonArray(steps.Select(step => (JsonNode?)JsonValue.Create(step)).ToArray()),
                });
            }
        }

        return rows;
    }

    private static JsonNode? State(FunctionKeyObservation observation) =>
        observation.Read() is bool pressed ? JsonValue.Create(pressed) : null;
}
