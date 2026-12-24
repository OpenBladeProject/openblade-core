using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's performance-shortcut decoder is pinned against
// managed Rz09_0581PerformanceShortcutRawHidInput, routed as
// WindowsReactiveKeyboardSource routes a packet. Fn+P runs through the shared
// default Fn layer, so no key and no keyboard report reaches this decoder.
// The Rust performance_shortcut input tests read the same file.
public sealed class PerformanceShortcutInputNativeVectorTests
{
    private const string VectorFile = "performance-shortcut-input-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_PERFORMANCE_SHORTCUT_INPUT_VECTORS";

    private const string Comment =
        "Recorded by PerformanceShortcutInputNativeVectorTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_PERFORMANCE_SHORTCUT_INPUT_VECTORS set to this directory. Each "
        + "sequence starts fresh source state for one RazerBladeInputDeviceKind and routes its steps "
        + "as WindowsReactiveKeyboardSource does: h:<hex> is a Raw HID report (the special-key "
        + "decoder that also tracks Fn, then for RZ09-0581 the performance decoder), and "
        + "k:<make>:<flags>:<vk> in hex is a Raw Input key, which reaches no performance decoder: "
        + "Fn+P runs through the shared default Fn layer. Other kinds reach neither decoder. expect "
        + "holds, per step, fn (the source's Fn before the step), the trigger (a "
        + "PerformanceShortcutSource name or null) and dedicated (the RZ09-0581 dedicated-button "
        + "latch after the step).";

    private static readonly (string Name, string[] Steps)[] Sequences =
    [
        ("button press and release", ["h:0400D3", "h:0400D3", "h:040000", "h:04D300", "h:04D3D3", "h:040000"]),
        ("button with Fn and in any slot", ["h:040AD3", "h:040A00", "h:0400000000D3", "h:040000"]),
        ("button in the last slot of a full snapshot", ["h:04" + new string('0', 124) + "D3", "h:040000"]),
        ("short reports", ["h:04D3", "h:04", "h:0400D3", "h:0400", "h:040000", "h:", "h:01"]),
        ("Fn+P keyboard report", ["h:040A00", "h:010013", "h:010013", "h:010000", "h:010013", "h:040000", "h:010013"]),
        ("Fn+P key", ["h:040A00", "k:19:0:50", "k:19:0:50", "k:19:1:50", "k:19:0:50", "h:040000", "k:19:0:50"]),
        ("Fn released while the button is held", ["h:040AD3", "h:0400D3", "h:040000", "h:040AD3", "h:040A00"]),
        ("Fn in a later slot and alternate Fn", ["h:04030A", "h:04000B", "h:0400D3", "h:040000"]),
        ("long reports", ["h:040A00000000000000000000", "h:01001300000000", "k:19:1:50", "h:04D30000000000"]),
        ("other reports", ["h:020A00", "h:05D300", "h:0100", "h:000A13"]),
    ];

    [Fact]
    public void NativeVectors_MatchManagedPerformanceShortcutInput()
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
            JsonArray observed = Replay(device, row["steps"]!.AsArray().Select(step => (string)step!));
            if (!string.IsNullOrEmpty(output))
            {
                row["expect"] = observed;
            }
            else if (!JsonNode.DeepEquals(row["expect"], observed))
            {
                failures.Add($"{row["device"]} {row["name"]}: {observed.ToJsonString()}");
            }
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
    }

    // WindowsReactiveKeyboardSource's routing for one device kind. A
    // profiled or unsupported kind never reaches these decoders.
    private static JsonArray Replay(RazerBladeInputDeviceKind device, IEnumerable<string> steps)
    {
        bool routed = device is RazerBladeInputDeviceKind.Rz09_0581 or RazerBladeInputDeviceKind.Rz09_0528;
        bool functionKey = false;
        bool dedicated = false;
        Span<bool> specialKeys = stackalloc bool[5];
        var results = new JsonArray();
        foreach (string step in steps)
        {
            bool fnBefore = functionKey;
            PerformanceShortcutSource? trigger = null;
            string[] parts = step.Split(':');
            if (parts[0] == "h" && routed)
            {
                byte[] report = Convert.FromHexString(parts[1]);
                _ = RazerBladeSpecialKeyRawHidInput.TryCreateTrigger(
                    device, report, ref functionKey, specialKeys, out _);
                if (device == RazerBladeInputDeviceKind.Rz09_0581
                    && Rz09_0581PerformanceShortcutRawHidInput.TryCreateTrigger(
                        report, ref functionKey, ref dedicated,
                        out PerformanceShortcutSource source))
                {
                    trigger = source;
                }
            }

            // A Raw Input key (k) reaches no performance decoder.
            results.Add(new JsonObject
            {
                ["fn"] = fnBefore,
                ["trigger"] = trigger?.ToString(),
                ["dedicated"] = dedicated,
            });
        }

        return results;
    }

    private static JsonObject InputsOnly(JsonObject root)
    {
        var inputs = (JsonObject)root.DeepClone();
        inputs.Remove("comment");
        foreach (JsonNode? row in inputs["sequences"]!.AsArray())
        {
            row!.AsObject().Remove("expect");
        }

        return inputs;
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
                    ["device"] = device,
                    ["name"] = name,
                    ["steps"] = new JsonArray(steps.Select(step => (JsonNode)step).ToArray()),
                });
            }
        }

        return rows;
    }
}
