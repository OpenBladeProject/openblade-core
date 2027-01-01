using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;

namespace OpenBlade.Tray.Tests;

// The native Session Agent's key-triggered lighting input
// (openblade-domain::reactive_key_map) is pinned against managed. A slot row
// is ReactiveRawKeyboardInput.TryCreatePulses for one exact model, make code
// and RAWKEYBOARD flags, swept over every make code of the ushort range with
// the plain and the E0 flags; only the combinations that map are recorded, so
// every other combination must map to nothing. A flags row repeats the sweep
// of a few make codes over the flag bits, to pin that only the break, E0 and
// E1 bits matter. A path row is RazerBladeReactiveInputDevice.ClassifyPath and
// a model row is ClassifyModel. The Rust domain tests replay the same file.
public sealed class ReactiveKeyMapNativeVectorsTests
{
    private const string VectorsFile = "reactive-key-map-vectors.json";
    private const string RegenerateVariable =
        "OPENBLADE_REGENERATE_NATIVE_REACTIVE_KEY_MAP_VECTORS";

    private const string Comment =
        "Recorded by ReactiveKeyMapNativeVectorsTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_REACTIVE_KEY_MAP_VECTORS set to this directory. "
        + "A slot row is ReactiveRawKeyboardInput.TryCreatePulses for one model, make code "
        + "and flags (0 plain, 2 E0), swept over every ushort make code; only the rows that "
        + "map are recorded and the primary slot is the whole result (the secondary pulse is "
        + "always absent). A flags row sweeps a few make codes over the RAWKEYBOARD flag "
        + "bits, with a null slot where nothing maps. A path row is "
        + "RazerBladeReactiveInputDevice.ClassifyPath and a model row is ClassifyModel, "
        + "by the enum name.";

    private static readonly string[] Sections = ["slots", "flags", "paths", "models"];

    private static readonly (string Name, RazerBladeInputDeviceKind Kind)[] Models =
    [
        ("Rz09_0581", RazerBladeInputDeviceKind.Rz09_0581),
        ("Rz09_0528", RazerBladeInputDeviceKind.Rz09_0528),
    ];

    private static readonly ushort[] PlainAndExtended = [0, 2];

    private static readonly ushort[] SweptMakeCodes = [0x00, 0x1E, 0x37, 0x38, 0x56];

    private static readonly ushort[] SweptFlags =
        [0, 1, 2, 3, 4, 5, 6, 7, 0x08, 0x10, 0x18, 0x1F];

    // The identity is the exact internal keyboard collection of each laptop, as
    // Windows names the Raw Input device.
    private static readonly string?[] Paths =
    [
        @"\\?\HID#VID_1532&PID_02E0&MI_01#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02E0&MI_01&Col01#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\hid#vid_1532&pid_02e0&mi_01#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02E0&MI_00#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02E0&MI_02#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02E0&MI_03#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02E0#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02E00&MI_01#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02E0&MI_010#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02E0\&MI_01",
        @"\\?\HID#VID_1532&PID_02E0",
        @"\\?\HID#&MI_01#VID_1532&PID_02E0",
        @"\\?\HID#VID_1532&PID_02E1&MI_01#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02C6&MI_01#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02C6&MI_01&Col01#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02C6&MI_00#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02C6#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02C7&MI_01#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02C7&MI_00#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02C5&MI_01&Col01#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02C5&MI_03#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02A0&MI_01#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02A0#8&2a1b3c4d&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02C7&PID_02E0&MI_01#8&2a1b3c4d&0&0000",
        @"\\?\HID#VID_1532&PID_02E0&MI_01&PID_02C7#8&2a1b3c4d&0&0000",
        @"\\?\HID#VID_1532&PID_02E0&MI_01&PID_02A0#8&2a1b3c4d&0&0000",
        // An excluded identity wins wherever it appears: managed tests those first.
        @"\\?\HID#VID_1532&PID_02A0&MI_01#VID_1532&PID_02E0&MI_01",
        @"\\?\HID#VID_1532&PID_02C7&MI_01#VID_1532&PID_02E0&MI_01",
        @"\\?\HID#VID_1532&PID_02C5&MI_01#VID_1532&PID_02C6&MI_01",
        @"\\?\HID#VID_1532&PID_02C6&MI_01&PID_02E0#8&2a1b3c4d&0&0000",
        @"\\?\HID#VID_046D&PID_C534&MI_01#7&1f2e3d4c&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_0084&MI_01#7&1f2e3d4c&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\ACPI#PNP0303#4&2a1b3c4d&0",
        @"\\?\HID#VID_1532&PID_02E0&MI_01",
        @"VID_1532&PID_02E0&MI_01",
        @"VID_1532&PID_02E0&MI_01&",
        // Case folding is ordinal: the dotless and the dotted capital I are not I.
        @"\\?\HID#VID_1532&PID_02E0&M\u0131_01#8&2a1b3c4d&0&0000".Replace(@"\u0131", "\u0131"),
        @"\\?\HID#V\u0130D_1532&PID_02E0&MI_01#8&2a1b3c4d&0&0000".Replace(@"\u0130", "\u0130"),
        "\u00A0",
        "\u200B",
        string.Empty,
        " ",
        "\t\r\n",
        null,
    ];

    private static readonly string?[] ModelNumbers =
    [
        "RZ09-0581",
        "RZ09-0528",
        "RZ09-0484",
        "RZ09-0530",
        "RZ09-0529",
        "RZ09-0482",
        "rz09-0581",
        "RZ09-0581 ",
        " RZ09-0581",
        "RZ09-05810",
        string.Empty,
        null,
    ];

    [Fact]
    public void NativeReactiveKeyMapVectors_MatchManaged()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateVariable);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, VectorsFile)
            : Path.Combine(output, VectorsFile);
        var sections = new JsonObject
        {
            ["slots"] = SlotRows(),
            ["flags"] = FlagRows(),
            ["paths"] = PathRows(),
            ["models"] = ModelRows(),
        };

        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":")
                .Append(JsonValue.Create(Comment).ToJsonString());
            foreach (string section in Sections)
            {
                text.Append(",\n\"").Append(section).Append("\":[\n")
                    .AppendJoin(",\n", sections[section]!.AsArray().Select(row => row!.ToJsonString()))
                    .Append("\n]");
            }

            text.Append("\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }

        JsonObject recorded = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        Assert.Equal(["comment", .. Sections], recorded.Select(member => member.Key));
        Assert.Equal(Comment, recorded["comment"]!.GetValue<string>());
        foreach (string section in Sections)
        {
            Assert.True(
                JsonNode.DeepEquals(recorded[section], sections[section]),
                $"{section} no longer matches managed.");
        }
    }

    private static ushort? Slot(RazerBladeInputDeviceKind kind, ushort makeCode, ushort flags)
    {
        bool mapped = ReactiveRawKeyboardInput.TryCreatePulses(
            kind,
            makeCode,
            flags,
            out ReactiveKeyPulse primary,
            out ReactiveKeyPulse? secondary);
        Assert.Null(secondary);
        Assert.Null(primary.ObservedTimestamp);
        return mapped ? primary.MatrixSlot : null;
    }

    private static JsonArray SlotRows()
    {
        var rows = new JsonArray();
        foreach ((string name, RazerBladeInputDeviceKind kind) in Models)
        {
            for (int makeCode = 0; makeCode <= ushort.MaxValue; makeCode++)
            {
                foreach (ushort flags in PlainAndExtended)
                {
                    if (Slot(kind, (ushort)makeCode, flags) is { } slot)
                    {
                        rows.Add(new JsonObject
                        {
                            ["model"] = name,
                            ["makeCode"] = makeCode,
                            ["flags"] = flags,
                            ["slot"] = slot,
                        });
                    }
                }
            }
        }

        return rows;
    }

    private static JsonArray FlagRows()
    {
        var rows = new JsonArray();
        foreach ((string name, RazerBladeInputDeviceKind kind) in Models)
        {
            foreach (ushort makeCode in SweptMakeCodes)
            {
                foreach (ushort flags in SweptFlags)
                {
                    ushort? slot = Slot(kind, makeCode, flags);
                    rows.Add(new JsonObject
                    {
                        ["model"] = name,
                        ["makeCode"] = makeCode,
                        ["flags"] = flags,
                        ["slot"] = slot is { } mapped ? JsonValue.Create(mapped) : null,
                    });
                }
            }
        }

        return rows;
    }

    private static JsonArray PathRows()
    {
        var rows = new JsonArray();
        foreach (string? path in Paths)
        {
            rows.Add(new JsonObject
            {
                ["path"] = path,
                ["kind"] = RazerBladeReactiveInputDevice.ClassifyPath(path).ToString(),
            });
        }

        return rows;
    }

    private static JsonArray ModelRows()
    {
        var rows = new JsonArray();
        foreach (string? model in ModelNumbers)
        {
            rows.Add(new JsonObject
            {
                ["model"] = model,
                ["kind"] = RazerBladeReactiveInputDevice.ClassifyModel(model).ToString(),
            });
        }

        return rows;
    }
}
