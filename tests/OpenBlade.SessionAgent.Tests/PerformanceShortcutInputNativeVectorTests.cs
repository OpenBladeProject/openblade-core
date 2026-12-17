using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's performance-shortcut decoders are pinned against
// managed Rz09_0581PerformanceShortcutRawHidInput and
// Rz090528FunctionPInputState, routed as WindowsReactiveKeyboardSource routes
// a packet. The Rust performance_shortcut input tests read the same file.
public sealed class PerformanceShortcutInputNativeVectorTests
{
    private const string VectorFile = "performance-shortcut-input-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_PERFORMANCE_SHORTCUT_INPUT_VECTORS";

    private const string Comment =
        "Recorded by PerformanceShortcutInputNativeVectorTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_PERFORMANCE_SHORTCUT_INPUT_VECTORS set to this directory. Each "
        + "sequence starts fresh source state for one RazerBladeInputDeviceKind, admitted, and routes "
        + "its steps as WindowsReactiveKeyboardSource does: h:<hex> is a Raw HID report (RZ09-0528 "
        + "ObserveHid, the special-key decoder that also tracks Fn, then for RZ09-0581 the "
        + "performance decoder), k:<make>:<flags>:<vk> in hex is a Raw Input key (RZ09-0528 "
        + "TryCreateTrigger, then for RZ09-0581 TryCreateFunctionPTrigger), admit and deny set the "
        + "RZ09-0528 admission, and reset is ResetFunctionPInput's RequestReset. Other kinds reach "
        + "neither decoder. expect holds, per step, fn (the source's Fn before the step), the "
        + "trigger (a PerformanceShortcutSource name or null) and latches (the RZ09-0581 dedicated "
        + "and Fn+P latches after the step).";

    private static readonly (string Name, string[] Steps)[] Sequences =
    [
        ("button press and release", ["h:0400D3", "h:0400D3", "h:040000", "h:04D300", "h:04D3D3", "h:040000"]),
        ("button with Fn and in any slot", ["h:040AD3", "h:040A00", "h:0400000000D3", "h:040000"]),
        ("button in the last slot of a full snapshot", ["h:04" + new string('0', 124) + "D3", "h:040000"]),
        ("short reports", ["h:04D3", "h:04", "h:0400D3", "h:0400", "h:040000", "h:", "h:01"]),
        ("Fn+P keyboard report", ["h:040A00", "h:010013", "h:010013", "h:010000", "h:010013", "h:040000", "h:010013"]),
        ("Fn+P with a modifier or another key", ["h:040A00", "h:010213", "h:010014", "h:010013"]),
        ("Fn+P key", ["h:040A00", "k:19:0:50", "k:19:0:50", "k:19:1:50", "k:19:0:50", "h:040000", "k:19:0:50"]),
        ("Fn+P on both paths", ["h:040A00", "h:010013", "k:19:0:50", "h:010000", "k:19:1:50", "k:19:0:50", "h:010013"]),
        ("key flags", ["h:040A00", "k:19:2:50", "k:19:3:50", "k:19:4:50", "k:19:0:50", "k:19:5:50", "k:19:1:50"]),
        ("Fn released while P is held", ["h:040A00", "k:19:0:50", "h:040000", "h:040A00", "k:19:0:50", "k:19:1:50"]),
        ("Fn in a later slot and alternate Fn", ["h:04030A", "k:19:0:50", "k:19:1:50", "h:04000B", "h:010013"]),
        ("long reports", ["h:040A00000000000000000000", "h:01001300000000", "k:19:1:50", "h:04D30000000000"]),
        ("other reports", ["h:020A00", "h:05D300", "h:0100", "h:000A13"]),
        ("admission withdrawn and returned", ["h:040A00", "k:19:0:50", "k:19:1:50", "deny", "k:19:0:50", "admit", "k:19:1:50", "k:19:0:50", "k:19:1:50", "h:040A00", "k:19:0:50"]),
        ("reset", ["h:040A00", "reset", "k:19:0:50", "k:19:1:50", "h:040A00", "k:19:0:50", "reset", "h:040A00", "k:19:1:50", "k:19:0:50"]),
        ("RZ09-0528 key shape", ["h:040A00", "k:19:2:50", "k:19:0:51", "k:1A:0:50", "k:19:0:50"]),
        ("P held across Fn", ["k:19:0:50", "h:040A00", "k:19:0:50", "k:19:1:50", "k:19:0:50"]),
        ("Fn report while denied", ["deny", "h:040A00", "admit", "k:19:0:50", "h:040A00", "k:19:0:50"]),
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
        var rz090528 = new Rz090528FunctionPInputState();
        bool admitted = true;
        bool functionKey = false;
        bool dedicated = false;
        bool functionP = false;
        Span<bool> specialKeys = stackalloc bool[5];
        var results = new JsonArray();
        foreach (string step in steps)
        {
            bool fnBefore = functionKey;
            PerformanceShortcutSource? trigger = null;
            string[] parts = step.Split(':');
            switch (parts[0])
            {
                case "admit":
                    admitted = true;
                    break;
                case "deny":
                    admitted = false;
                    break;
                case "reset":
                    rz090528.RequestReset();
                    break;
                case "h" when routed:
                    {
                        byte[] report = Convert.FromHexString(parts[1]);
                        rz090528.ObserveHid(device, report, admitted);
                        _ = RazerBladeSpecialKeyRawHidInput.TryCreateTrigger(
                            device, report, ref functionKey, specialKeys, out _);
                        if (device == RazerBladeInputDeviceKind.Rz09_0581
                            && Rz09_0581PerformanceShortcutRawHidInput.TryCreateTrigger(
                                report, ref functionKey, ref dedicated, ref functionP,
                                out PerformanceShortcutSource source))
                        {
                            trigger = source;
                        }

                        break;
                    }
                case "k" when routed:
                    {
                        ushort make = Convert.ToUInt16(parts[1], 16);
                        ushort flags = Convert.ToUInt16(parts[2], 16);
                        ushort virtualKey = Convert.ToUInt16(parts[3], 16);
                        if (rz090528.TryCreateTrigger(device, make, flags, virtualKey, admitted))
                        {
                            trigger = PerformanceShortcutSource.FunctionP;
                        }

                        if (device == RazerBladeInputDeviceKind.Rz09_0581
                            && Rz09_0581PerformanceShortcutRawHidInput.TryCreateFunctionPTrigger(
                                make, flags, functionKey, ref functionP,
                                out PerformanceShortcutSource source))
                        {
                            trigger = source;
                        }

                        break;
                    }
            }

            results.Add(new JsonObject
            {
                ["fn"] = fnBefore,
                ["trigger"] = trigger?.ToString(),
                ["latches"] = new JsonArray(dedicated, functionP),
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
