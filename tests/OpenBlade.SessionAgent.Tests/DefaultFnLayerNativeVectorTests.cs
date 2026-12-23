using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Tray;
using DeviceEntry = OpenBlade.SessionAgent.WindowsReactiveKeyboardSource.RawInputDeviceListEntry;
using Identity = OpenBlade.SessionAgent.WindowsReactiveKeyboardSource.InputDeviceIdentity;
using Role = OpenBlade.SessionAgent.WindowsReactiveKeyboardSource.KeyboardTopologyRole;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's default Fn layer is pinned against the managed
// classes it ports: SynapseDefaultFnLayerCatalog, SynapseRazerKeyReport,
// SynapseFnLayerInputState, Blade18DefaultFnInputState and the
// WindowsReactiveKeyboardSource helpers that gate it, and
// PlatformKeyboardDevice. Every row holds its inputs and the managed outputs;
// the Rust openblade-domain test default_fn_layer_vectors replays the same file.
public sealed class DefaultFnLayerNativeVectorTests
{
    private const string VectorFile = "default-fn-layer-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_DEFAULT_FN_LAYER_VECTORS";

    private const string Comment =
        "Recorded by DefaultFnLayerNativeVectorTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_DEFAULT_FN_LAYER_VECTORS set to this directory. "
        + "profiles: SynapseDefaultFnLayerCatalog.All, each row keyed by its USB product because two products share a model number. find/findByProductId: Find and FindByUsbProductId. "
        + "assigns: Blade18DefaultFnInputState.ProfileAssigns for each profile (null: none) over keys. "
        + "allowsFunctionRow: AllowsBlade18DefaultFunctionRow. passThrough: TryCreatePassThroughFnShortcut "
        + "for each action, as [admitted and held, admitted only, held only]. functionHeld: SynapseRazerKeyReport.IsFunctionHeld. "
        + "productIds/profilePaths: TryReadRazerProductId and IsProfileDevicePath. instanceIds/ancestries: "
        + "PlatformKeyboardDevice. topology: HasExclusiveBlade18Keyboard over a scripted device list "
        + "(count and list are the reader's return values, entries are [type, handle, role]). "
        + "fnSource: a fresh SynapseFnLayerInputState per sequence, the device built as ProcessRawInput builds "
        + "it from the verified model and the packet's product; after each step [observation, FunctionHeld, "
        + "IsAmbiguous, Read(), IsBoundCollection(1), IsBoundCollection(2)]. keyboard: a fresh "
        + "Blade18DefaultFnInputState per sequence; hook steps run ProcessBlade18KeyboardInput with a scripted "
        + "exclusive keyboard, reconcile steps ReconcileBlade18PassedThroughEdge; after each step its result "
        + "and HasActiveFunctionRowKeys.";

    private static readonly (uint Scan, bool Extended)[] Keys =
    [
        (0x3B, false), (0x3C, false), (0x3D, false), (0x3E, false), (0x3F, false), (0x40, false),
        (0x41, false), (0x42, false), (0x43, false), (0x44, false), (0x57, false), (0x58, false),
        (0x48, true), (0x4B, true), (0x50, true), (0x4D, true), (0x53, true),
        (0x19, false), (0x13, false), (0x14, false),
        // Unmapped: the same scan codes without or with the wrong extension, and ordinary keys.
        (0x48, false), (0x53, false), (0x19, true), (0x3B, true), (0x1E, false), (0x49, true), (0x51, true),
    ];

    private static readonly string?[] FindInputs =
    [
        "RZ09-0581", "rz09-0581", " RZ09-0528 ", "RZ09-0484X", "RZ09-0484-01", "RZ09-048", "RZ09-0999",
        "", " ", null, "\tRZ09-0287\n", "XRZ09-0287", "RZ09-0529", "RZ09-0530",
        // RZ09-03135 and RZ09-03102 are models of their own; other SKUs that start with
        // RZ09-0313 or RZ09-0310 keep the shorter number.
        "RZ09-03135", " rz09-03135 ", "RZ09-03135X", "RZ09-03138", "rz09-0313", "RZ09-03102E", "RZ09-03105",
        // Two USB products share this number, so it names neither.
        "RZ09-0238", "RZ09-02386",
    ];

    private static readonly string?[] ProductIdInputs =
    [
        "02E0", "02e0", "02A0", "0234", "0233", "0240", "0000", "02E", "02E00", "", null,
    ];

    private static readonly string[] Paths =
    [
        @"\\?\HID#VID_1532&PID_02E0&MI_01&Col04#7&1d2f1f2a&0&0003#{4d1e55b2-f16f-11cf-88cb-001111000030}",
        @"\\?\HID#vid_1532&pid_02a0&mi_00#8&2&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#VID_1532&PID_02A0#8&2&0&0000#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"HID\VID_1532&PID_0234\7&1",
        "VID_1532&PID_0234",
        "VID_1532&PID_02",
        "VID_1532&PID_02G0&MI_00",
        "VID_1532&PID_02E0X",
        "VID_1532&PID_02E0_",
        "VID_1532&PID_02E0&VID_1532&PID_02E0",
        "VID_1532&PID_02E0VID_1532&PID_02A0",
        @"\\?\HID#VID_046D&PID_C52B&MI_00#8&1#{884b96c3-56ef-11d1-bc8c-00a0c91405dd}",
        @"\\?\HID#INTC816&Col01#3&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}",
        @"\??\HID#INTC816&Col01#3&0&0000#{guid}",
        @"\\?\HID#INTC816&Col01#3&0&0000#{guid",
        @"\\?\#{guid}",
        @"\\?\HID#INTC816#{guid}",
        @"\\?\HID#A#B#C#{guid}",
        @"\\?\HID\A#B#{guid}",
        @"\\?\HID#A\B#C#{guid}",
        @"\\.\HID#A#B#{guid}",
        @"HID#A#B#{guid}",
        @"\\?\HID#A#B#{g#{uid}",
        @"\\?\HID#VıD_1532&PID_02E0#1#{guid}",
        @"\\?\HID#VID_1532&PID_02É0#1#{guid}",
        "",
    ];

    private static readonly string[] ProfilePathProducts = ["02E0", "02A0", "0234"];

    private static readonly string[][] Ancestries =
    [
        [@"HID\INTC816&COL01\3&8349EB0&0&0000", @"ACPI\INTC10CC\2&DABA3FF&2", @"ACPI_HAL\PNP0C08\0"],
        [
            @"HID\CONVERTEDDEVICE&COL01\5&2603792D&0&0000",
            @"ButtonConverter\ConvertedDevice\4&1FD72D17&0&0",
            @"HID\INTC816&Col12\3&8349EB0&0&0011",
            @"ACPI\INTC10CC\2&DABA3FF&2",
        ],
        [@"hid\INTC816\1", @"buttonconverter\x\1", @"acpi\x\1"],
        [@"HID\VID_1532&PID_0F43&MI_01&COL01\8&1", @"USB\VID_1532&PID_0F43&MI_01\7&1", @"USB\VID_1532&PID_0F43\6&1"],
        [@"HID\{00001124-0000-1000-8000-00805F9B34FB}\1", @"BTHENUM\{00001124}\1", @"ACPI\PNP0A08\0"],
        [@"HID\X\1", @"ROOT\X\0000"],
        [@"HID\X\1", @"HID\Y\1"],
        [@"HID\X\1"],
        [@"ACPI\PNP0303\4&1", @"ACPI_HAL\PNP0C08\0"],
        [@"HIDX\X\1", @"ACPI\X\1"],
        [@"HID", @"ACPI\X\1"],
        [@"HID\X\1", @"ACPI"],
        [@"HID\X\1", @"ACPI\"],
        [@"HıD\X\1", @"ACPI\X\1"],
        [@"HID\X\1", @"AcPı\X\1"],
        [],
    ];

    private static readonly string[] FunctionHeldReports =
    [
        "040A", "040B", "0400", "04", "04000A", "04000000000B", "040C0D", "050A", "", "0A0A",
        "04" + new string('0', 124) + "0A", "04" + new string('0', 126) + "0A",
    ];

    // [count return, count, list return, entries as [type, handle, role]].
    private static readonly (string Name, bool Local, uint CountReturn, uint Count, uint ListReturn,
        (uint Type, long Handle, string? Role)[] Entries)[] TopologyCases =
    [
        ("laptop alone", true, 0, 1, 1, [(1, 1, "laptop")]),
        ("remote", false, 0, 1, 1, [(1, 1, "laptop")]),
        ("count failed", true, uint.MaxValue, 1, 1, [(1, 1, "laptop")]),
        ("count zero", true, 0, 0, 0, []),
        ("count too high", true, 0, 129, 1, [(1, 1, "laptop")]),
        ("count at bound", true, 0, 128, 1, [(1, 1, "laptop")]),
        ("list failed", true, 0, 2, uint.MaxValue, []),
        ("list empty", true, 0, 2, 0, []),
        ("list overflow", true, 0, 2, 3, [(1, 1, "laptop"), (1, 1, "laptop"), (1, 1, "laptop")]),
        ("list shorter", true, 0, 3, 1, [(1, 1, "laptop"), (1, 2, "other"), (1, 2, "other")]),
        ("other keyboard", true, 0, 2, 2, [(1, 1, "laptop"), (1, 2, "other")]),
        ("unknown keyboard", true, 0, 2, 2, [(1, 1, "laptop"), (1, 2, null)]),
        ("null handle", true, 0, 2, 2, [(1, 1, "laptop"), (1, 0, "laptop")]),
        ("platform", true, 0, 3, 3, [(1, 3, "platform"), (1, 1, "laptop"), (1, 4, "platform")]),
        ("platform alone", true, 0, 1, 1, [(1, 3, "platform")]),
        ("mice and hid", true, 0, 4, 4, [(0, 5, "other"), (2, 6, null), (1, 1, "laptop"), (3, 7, "other")]),
        ("no keyboard", true, 0, 1, 1, [(0, 5, "other")]),
        ("two laptop collections", true, 0, 2, 2, [(1, 1, "laptop"), (1, 8, "laptop")]),
        ("other before laptop", true, 0, 2, 2, [(1, 2, "other"), (1, 1, "laptop")]),
    ];

    private const string Verified = "verified";

    // Steps: "o <pid|-> <collection> <hex|-> <admitted 0|1>", "reset", "invalidate", "forget".
    private static readonly (string Name, string[] Steps)[] FnSourceSequences =
    [
        ("first press and release", ["o own 1 040A00 1", "o own 1 040000 1", "o own 1 040000 1"]),
        ("first released", ["o own 1 040000 1", "o own 1 040B00 1", "o own 1 040A0B 1"]),
        ("second collection", ["o own 1 040A00 1", "o own 1 040A00 1", "o own 2 040000 1", "o own 1 040000 1",
            "reset", "o own 2 040A00 1", "o own 1 040A00 1"]),
        ("other report id", ["o own 1 040A00 1", "o own 1 010A00 1", "o own 2 050000 1", "o own 1 040000 1"]),
        ("not admitted", ["o own 1 040A00 1", "o own 1 040000 0", "o own 1 040A00 1"]),
        ("another model", ["o own 1 040A00 1", "o other 1 040000 1", "o own 1 040A00 1"]),
        ("no product", ["o own 1 040A00 1", "o - 1 040000 1", "o own 1 040A00 1"]),
        ("zero collection", ["o own 1 040A00 1", "o own 0 040000 1", "o own 1 040000 1"]),
        ("empty report", ["o own 1 040A00 1", "o own 1 - 1", "o own 1 040A00 1"]),
        ("lengths", ["o own 1 04 1", "o own 1 040A 1", "o own 1 040A0000000000000000000000000000 1",
            "o own 1 04000000000000000000000000000000 1", "o own 1 040A00000000000000000000000000000000 1",
            "o own 1 04" + new string('0', 124) + "0A 1", "o own 1 04" + new string('0', 126) + "0A 1"]),
        ("invalidate", ["o own 1 040A00 1", "invalidate", "o own 2 040A00 1", "o own 1 040A00 1"]),
        ("forget", ["o own 1 040A00 1", "forget", "o own 1 040A00 1", "o own 1 040000 1", "forget",
            "invalidate"]),
        ("reset after ambiguity", ["o own 1 040000 1", "o own 2 040000 1", "reset", "o own 2 040000 1"]),
    ];

    private static readonly string[] FnSourceProducts = ["02A0", "028A", "02E0", ""];

    // Hook: "h <scan> <ext> <down> <wasDown> <fn> <admitted> <exclusive>".
    // Fresh: "f <scan> <ext>". Reconcile: "r <scan> <ext> <down> <backend>".
    // "passAll", "cancel", "c <scan> <ext>" (CancelPress).
    private static readonly (string Name, string[] Steps)[] KeyboardSequences =
    [
        ("fn then key", ["h 19 0 1 0 1 1 1", "h 19 0 1 1 1 1 1", "h 19 0 0 0 1 1 1"]),
        ("fn released before the key", ["h 3C 0 1 0 1 1 1", "h 3C 0 1 0 0 0 1", "h 3C 0 1 1 0 0 1",
            "h 3C 0 0 0 0 0 1"]),
        ("key before fn", ["h 19 0 1 0 0 1 1", "h 19 0 1 1 1 1 1", "h 19 0 0 0 1 1 1", "h 19 0 1 0 1 1 1",
            "h 19 0 0 0 1 1 1"]),
        ("first edge already down", ["h 3C 0 1 1 1 1 1", "h 3C 0 1 1 1 1 1", "h 3C 0 0 0 1 1 1"]),
        ("stale passed latch", ["h 48 1 1 0 0 1 1", "h 48 1 1 0 1 1 1", "h 48 1 0 0 1 1 1"]),
        ("not admitted", ["h 48 1 1 0 1 0 1", "h 48 1 0 0 1 1 1", "f 48 1"]),
        ("repeats", ["h 48 1 1 0 1 1 1", "h 48 1 1 1 1 1 1", "h 48 1 1 0 1 1 1", "h 48 1 0 0 1 1 1",
            "h 3B 0 1 0 1 1 1", "h 3B 0 1 1 1 1 1", "h 3B 0 0 0 1 1 1"]),
        ("topology lost mid press", ["h 3C 0 1 0 1 1 1", "h 3C 0 1 1 1 1 0", "h 3C 0 0 0 1 1 1",
            "h 3C 0 1 0 1 1 1", "h 3C 0 0 0 1 1 1"]),
        ("topology lost passes every press", ["h 19 0 1 0 1 1 1", "h 48 1 1 0 1 1 0", "h 19 0 0 0 1 1 1",
            "h 48 1 0 0 1 1 1", "f 48 1"]),
        ("topology refused on a new press", ["h 13 0 1 0 1 1 0", "h 13 0 0 0 1 1 1", "f 13 0", "f 13 0"]),
        ("fresh pass-through once", ["h 14 0 1 0 1 0 1", "f 14 0", "f 14 0", "h 14 0 1 1 1 1 1", "f 14 0",
            "h 14 0 0 0 1 1 1", "f 14 0"]),
        ("fresh pass-through needs fn", ["h 14 0 1 0 0 1 1", "f 14 0", "h 14 0 0 0 0 1 1"]),
        ("fresh after repeat down", ["h 19 0 1 1 1 0 1", "f 19 0", "h 19 0 0 0 1 0 1"]),
        ("cancel", ["h 3C 0 1 0 1 1 1", "h 19 0 1 0 1 1 1", "cancel", "h 3C 0 1 1 1 1 1", "h 19 0 0 0 1 1 1",
            "h 3C 0 0 0 1 1 1"]),
        ("cancel press", ["h 3C 0 1 0 1 1 1", "h 19 0 1 0 1 1 1", "c 19 0", "c 13 0", "h 19 0 0 0 1 1 1",
            "h 3C 0 0 0 1 1 1"]),
        ("pass all", ["h 3C 0 1 0 1 1 1", "h 14 0 1 0 0 1 1", "passAll", "h 3C 0 1 1 1 1 1", "f 14 0",
            "h 3C 0 0 0 1 1 1", "h 14 0 0 0 1 1 1"]),
        ("unmapped keys", ["h 1E 0 1 0 1 1 1", "h 48 0 1 0 1 1 1", "h 19 1 1 0 1 1 1", "h 1E 0 0 0 1 1 1",
            "f 1E 0", "r 1E 0 1 WindowsHook"]),
        ("release without press", ["h 19 0 0 0 1 1 1", "h 19 0 0 0 1 1 0"]),
        ("missed down then hook", ["r 48 1 1 RazerDriver", "h 48 1 1 1 1 1 1", "h 48 1 1 0 1 1 1",
            "h 48 1 0 0 1 1 1"]),
        ("missed release of consumed", ["h 50 1 1 0 1 1 1", "r 50 1 0 RazerDriver", "h 50 1 0 0 1 1 1"]),
        ("missed release canceled", ["h 50 1 1 0 1 1 1", "cancel", "r 50 1 0 WindowsHook"]),
        ("missed down of consumed", ["h 4D 1 1 0 1 1 1", "r 4D 1 1 WindowsHook", "h 4D 1 1 1 1 1 1",
            "h 4D 1 0 0 1 1 1"]),
        ("missed f-row edges by backend", ["r 3C 0 1 RazerDriver", "r 3C 0 1 Unknown", "r 3C 0 1 WindowsHook",
            "r 3C 0 0 RazerDriver", "r 3C 0 0 RazerDriver"]),
        ("tracked f-row drains under another backend", ["h 3C 0 1 0 1 1 1", "r 3C 0 1 RazerDriver",
            "r 3C 0 0 RazerDriver", "h 3C 0 0 0 1 1 1"]),
        ("missed untracked release", ["r 53 1 0 RazerDriver", "r 53 1 0 WindowsHook"]),
        ("every key", ["h 3B 0 1 0 1 1 1", "h 3D 0 1 0 1 1 1", "h 3E 0 1 0 1 1 1", "h 3F 0 1 0 1 1 1",
            "h 40 0 1 0 1 1 1", "h 41 0 1 0 1 1 1", "h 42 0 1 0 1 1 1", "h 43 0 1 0 1 1 1", "h 44 0 1 0 1 1 1",
            "h 57 0 1 0 1 1 1", "h 58 0 1 0 1 1 1", "h 4B 1 1 0 1 1 1", "h 53 1 1 0 1 1 1", "h 13 0 1 0 1 1 1",
            "h 14 0 1 0 1 1 1", "h 58 0 1 1 1 1 1", "h 53 1 1 1 1 1 1", "h 13 0 1 1 1 1 1",
            "h 3B 0 0 0 1 1 1", "h 3D 0 0 0 1 1 1", "h 3E 0 0 0 1 1 1", "h 3F 0 0 0 1 1 1",
            "h 40 0 0 0 1 1 1", "h 41 0 0 0 1 1 1", "h 42 0 0 0 1 1 1", "h 43 0 0 0 1 1 1",
            "h 44 0 0 0 1 1 1", "h 57 0 0 0 1 1 1", "h 58 0 0 0 1 1 1", "h 4B 1 0 0 1 1 1",
            "h 53 1 0 0 1 1 1", "h 13 0 0 0 1 1 1", "h 14 0 0 0 1 1 1"]),
    ];

    [Fact]
    public void NativeVectors_MatchManagedDefaultFnLayer()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, VectorFile)
            : Path.Combine(output, VectorFile);
        JsonObject expected = Inputs();
        JsonObject root = string.IsNullOrEmpty(output)
            ? JsonNode.Parse(File.ReadAllText(path))!.AsObject()
            : expected;

        // The file holds exactly the reviewed inputs.
        Assert.True(JsonNode.DeepEquals(InputsOnly(root), InputsOnly(expected)));

        var failures = new List<string>();
        bool record = !string.IsNullOrEmpty(output);
        void Check(JsonObject row, string member, JsonNode? observed)
        {
            if (record)
            {
                row[member] = observed;
            }
            else if (!JsonNode.DeepEquals(row[member], observed))
            {
                failures.Add($"{row["name"]?.ToString() ?? row.ToJsonString()} {member}: {observed?.ToJsonString() ?? "null"}");
            }
        }

        RecordProfiles(root, Check);
        foreach (JsonObject row in Rows(root, "find"))
        {
            Check(row, "expect", SynapseDefaultFnLayerCatalog.Find((string?)row["input"])?.ModelNumber);
        }
        foreach (JsonObject row in Rows(root, "findByProductId"))
        {
            Check(row, "expect",
                SynapseDefaultFnLayerCatalog.FindByUsbProductId((string?)row["input"])?.ModelNumber);
        }
        foreach (JsonObject row in Rows(root, "assigns"))
        {
            SynapseDefaultFnLayerProfile? profile = Profile((string?)row["usbProductId"]);
            var assigns = new JsonArray();
            foreach (JsonNode? key in root["keys"]!.AsArray())
            {
                assigns.Add(Blade18DefaultFnInputState.ProfileAssigns(
                    profile, (uint)key![0]!, (bool)key[1]!));
            }
            Check(row, "expect", assigns);
        }
        foreach (JsonObject row in Rows(root, "allowsFunctionRow"))
        {
            Check(row, "expect", WindowsReactiveKeyboardSource.AllowsBlade18DefaultFunctionRow(
                (uint)row["scan"]!, Enum.Parse<KeyboardInputBackend>((string)row["backend"]!)));
        }
        foreach (JsonObject row in Rows(root, "passThrough"))
        {
            var device = new SynapseFnLayerDevice(Profile((string?)row["usbProductId"]), true, false);
            var shortcuts = new JsonArray();
            foreach (Blade18DefaultFnAction action in Enum.GetValues<Blade18DefaultFnAction>())
            {
                foreach ((bool admitted, bool held) in new[] { (true, true), (true, false), (false, true) })
                {
                    shortcuts.Add(WindowsReactiveKeyboardSource.TryCreatePassThroughFnShortcut(
                        action, device, admitted, held, out Blade18FnShortcut shortcut)
                            ? shortcut.ToString()
                            : null);
                }
            }
            Check(row, "expect", shortcuts);
        }
        foreach (JsonObject row in Rows(root, "functionHeld"))
        {
            Check(row, "expect", SynapseRazerKeyReport.IsFunctionHeld(Convert.FromHexString((string)row["report"]!)));
        }
        foreach (JsonObject row in Rows(root, "paths"))
        {
            string input = (string)row["input"]!;
            Check(row, "productId",
                SynapseDefaultFnLayerCatalog.TryReadRazerProductId(input, out string id) ? id : null);
            var profiles = new JsonArray();
            foreach (string product in ProfilePathProducts)
            {
                profiles.Add(SynapseDefaultFnLayerCatalog.IsProfileDevicePath(input, Profile(product)));
            }
            Check(row, "profilePaths", profiles);
            Check(row, "instanceId", PlatformKeyboardDevice.TryGetInstanceId(input));
        }
        foreach (JsonObject row in Rows(root, "ancestries"))
        {
            string[] ancestors = row["input"]!.AsArray().Select(node => (string)node!).ToArray();
            Check(row, "expect", PlatformKeyboardDevice.IsPlatformAncestry(ancestors));
        }
        foreach (JsonObject row in Rows(root, "topology"))
        {
            Check(row, "expect", RecordTopology(row));
        }
        foreach (JsonObject row in Rows(root, "fnSource"))
        {
            Check(row, "expect", RecordFnSource(row));
        }
        foreach (JsonObject row in Rows(root, "keyboard"))
        {
            Check(row, "expect", RecordKeyboard(row));
        }

        if (record)
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":").Append(root["comment"]!.ToJsonString());
            foreach ((string member, JsonNode? value) in root)
            {
                if (member == "comment")
                {
                    continue;
                }
                text.Append(",\n").Append(JsonSerializer.Serialize(member)).Append(":[\n")
                    .AppendJoin(",\n", value!.AsArray().Select(item => item!.ToJsonString()))
                    .Append("\n]");
            }
            File.WriteAllText(path, text.Append("\n}\n").ToString(),
                new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        Assert.Empty(failures);
    }

    [Fact]
    public void Catalog_CoversExactlyTheAdmittedModels()
    {
        // A model added to the admitted catalog must extend the native layer.
        Assert.Equal(
            RazerBladeModelCatalog.All.Select(model => model.ModelNumber).Order(),
            SynapseDefaultFnLayerCatalog.All.Select(profile => profile.ModelNumber).Order());
        Assert.Equal(
            ["Unknown", "WindowsHook", "RazerDriver"],
            Enum.GetNames<KeyboardInputBackend>());
        Assert.Equal(20, Enum.GetValues<Blade18DefaultFnAction>().Length);
    }

    private static IEnumerable<JsonObject> Rows(JsonObject root, string member) =>
        root[member]!.AsArray().Select(row => row!.AsObject());

    private static SynapseDefaultFnLayerProfile? Profile(string? usbProductId) =>
        string.IsNullOrEmpty(usbProductId)
            ? null
            : SynapseDefaultFnLayerCatalog.All.Single(profile => profile.UsbProductId == usbProductId);

    private static void RecordProfiles(JsonObject root, Action<JsonObject, string, JsonNode?> check)
    {
        JsonArray rows = root["profiles"]!.AsArray();
        Assert.Equal(SynapseDefaultFnLayerCatalog.All.Count, rows.Count);
        for (int index = 0; index < rows.Count; index++)
        {
            JsonObject row = rows[index]!.AsObject();
            SynapseDefaultFnLayerProfile profile = SynapseDefaultFnLayerCatalog.All[index];
            check(row, "expect", new JsonObject
            {
                ["model"] = profile.ModelNumber,
                ["synapseProductId"] = profile.SynapseProductId,
                ["shortcuts"] = (int)profile.Shortcuts,
                ["reportLength"] = profile.ReportLength,
                ["driverModeOwnsFunctionRow"] = profile.DriverModeOwnsFunctionRow,
            });
            Assert.Equal(profile.UsbProductId, (string)row["usbProductId"]!);
        }
    }

    private static JsonNode RecordTopology(JsonObject row)
    {
        var entries = row["entries"]!.AsArray()
            .Select(entry => (Type: (uint)entry![0]!, Handle: (long)entry[1]!, Role: (string?)entry[2]))
            .ToArray();
        uint countReturn = (uint)row["countReturn"]!;
        uint count = (uint)row["count"]!;
        uint listReturn = (uint)row["listReturn"]!;
        string? reason = null;
        int classified = 0;
        bool result = WindowsReactiveKeyboardSource.HasExclusiveBlade18Keyboard(
            (bool)row["local"]!,
            (DeviceEntry[]? devices, ref uint capacity, uint _) =>
            {
                if (devices is null)
                {
                    capacity = count;
                    return countReturn;
                }
                for (int index = 0; index < Math.Min(devices.Length, entries.Length); index++)
                {
                    devices[index] = new DeviceEntry { Device = (nint)entries[index].Handle, Type = entries[index].Type };
                }
                return listReturn;
            },
            handle =>
            {
                classified++;
                return entries.First(entry => entry.Handle == handle).Role switch
                {
                    "laptop" => Role.LaptopKeyboard,
                    "platform" => Role.PlatformDevice,
                    "other" => Role.Other,
                    _ => null,
                };
            },
            message => reason = message switch
            {
                "The input session is remote or could not be verified as local." => "RemoteSession",
                "The Raw Input device count failed or was outside the supported bounds." => "Count",
                "The Raw Input device list failed or changed during enumeration." => "List",
                "A keyboard identity could not be verified." => "UnverifiedKeyboard",
                "Another keyboard is present." => "AnotherKeyboard",
                "No laptop keyboard was found in the Raw Input device list." => "NoLaptopKeyboard",
                _ => throw new InvalidOperationException("Unknown topology reason: " + message),
            });
        Assert.Equal(result, reason is null);
        return new JsonObject { ["result"] = reason ?? "Exclusive", ["classified"] = classified };
    }

    private static JsonArray RecordFnSource(JsonObject row)
    {
        SynapseDefaultFnLayerProfile? verified = Profile((string?)row["usbProductId"]);
        var state = new SynapseFnLayerInputState();
        var states = new JsonArray();
        foreach (JsonNode? node in row["steps"]!.AsArray())
        {
            string[] step = ((string)node!).Split(' ');
            string observed = "-";
            switch (step[0])
            {
                case "reset":
                    state.Reset();
                    break;
                case "invalidate":
                    state.Invalidate();
                    break;
                case "forget":
                    state.InvalidateKnowledge();
                    break;
                case "o":
                    string? productId = step[1] switch
                    {
                        "own" => verified?.UsbProductId ?? "02A0",
                        "other" => verified?.UsbProductId == "0234" ? "02E0" : "0234",
                        _ => null,
                    };
                    var identity = new Identity(RazerBladeInputDeviceKind.Unsupported, productId);
                    SynapseDefaultFnLayerProfile? keyboard =
                        SynapseDefaultFnLayerCatalog.FindByUsbProductId(productId);
                    var device = new SynapseFnLayerDevice(
                        identity.IsDefaultFnLayerDevice(verified) ? verified : null,
                        keyboard is not null,
                        keyboard?.DriverModeOwnsFunctionRow == true);
                    observed = state.ObserveHid(
                        device,
                        (nint)long.Parse(step[2]),
                        step[3] == "-" ? Array.Empty<byte>() : Convert.FromHexString(step[3]),
                        step[4] == "1").ToString();
                    break;
                default:
                    throw new InvalidOperationException("Unknown step " + step[0]);
            }
            states.Add(new JsonArray(
                observed,
                state.FunctionHeld,
                state.IsAmbiguous,
                state.Read(),
                state.IsBoundCollection(1),
                state.IsBoundCollection(2)));
        }
        return states;
    }

    private static JsonArray RecordKeyboard(JsonObject row)
    {
        var state = new Blade18DefaultFnInputState();
        var results = new JsonArray();
        foreach (JsonNode? node in row["steps"]!.AsArray())
        {
            string[] step = ((string)node!).Split(' ');
            uint Scan() => Convert.ToUInt32(step[1], 16);
            bool Flag(int index) => step[index] == "1";
            JsonNode? result = null;
            switch (step[0])
            {
                case "h":
                    int asked = 0;
                    int lost = 0;
                    bool suppressed = WindowsReactiveKeyboardSource.ProcessBlade18KeyboardInput(
                        state, Scan(), Flag(2), Flag(3), Flag(4), Flag(5), Flag(6),
                        () =>
                        {
                            asked++;
                            return Flag(7);
                        },
                        () => lost++,
                        out Blade18DefaultFnInputEvent? input);
                    result = new JsonArray(suppressed, Event(input), asked != 0, lost != 0);
                    break;
                case "f":
                    result = state.TryTakeFreshPassThrough(Scan(), Flag(2), out Blade18DefaultFnAction action)
                        ? action.ToString()
                        : null;
                    break;
                case "r":
                    bool reconciled = WindowsReactiveKeyboardSource.ReconcileBlade18PassedThroughEdge(
                        state, Scan(), Flag(2), Flag(3), Enum.Parse<KeyboardInputBackend>(step[4]),
                        out Blade18DefaultFnInputEvent? release, out bool reinstall);
                    result = new JsonArray(reconciled, Event(release), reinstall);
                    break;
                case "c":
                    state.CancelPress(Scan(), Flag(2));
                    break;
                case "cancel":
                    state.Cancel();
                    break;
                case "passAll":
                    state.PassThroughAllPresses();
                    break;
                default:
                    throw new InvalidOperationException("Unknown step " + step[0]);
            }
            results.Add(new JsonArray(result, state.HasActiveFunctionRowKeys));
        }
        return results;

        static JsonNode? Event(Blade18DefaultFnInputEvent? input) =>
            input is { } value ? $"{value.Action}:{value.Phase}" : null;
    }

    private static JsonObject Inputs()
    {
        var root = new JsonObject { ["comment"] = Comment };
        root["profiles"] = new JsonArray(SynapseDefaultFnLayerCatalog.All
            .Select(profile => (JsonNode)new JsonObject { ["usbProductId"] = profile.UsbProductId }).ToArray());
        root["find"] = new JsonArray(FindInputs
            .Select(input => (JsonNode)new JsonObject { ["input"] = input }).ToArray());
        root["findByProductId"] = new JsonArray(ProductIdInputs
            .Select(input => (JsonNode)new JsonObject { ["input"] = input }).ToArray());
        root["keys"] = new JsonArray(Keys
            .Select(key => (JsonNode)new JsonArray(key.Scan, key.Extended)).ToArray());
        root["assigns"] = new JsonArray(SynapseDefaultFnLayerCatalog.All
            .Select(profile => profile.UsbProductId).Append(null)
            .Select(product => (JsonNode)new JsonObject { ["usbProductId"] = product }).ToArray());
        root["allowsFunctionRow"] = new JsonArray(
            new uint[] { 0x3A, 0x3B, 0x44, 0x45, 0x56, 0x57, 0x58, 0x59, 0x19, 0x48 }
                .SelectMany(scan => Enum.GetNames<KeyboardInputBackend>().Select(backend =>
                    (JsonNode)new JsonObject { ["scan"] = scan, ["backend"] = backend }))
                .Append(new JsonObject { ["scan"] = 0x3Bu, ["backend"] = "7" })
                .ToArray());
        root["passThrough"] = new JsonArray(SynapseDefaultFnLayerCatalog.All
            .Select(profile => profile.UsbProductId).Append(null)
            .Select(product => (JsonNode)new JsonObject { ["usbProductId"] = product }).ToArray());
        root["functionHeld"] = new JsonArray(FunctionHeldReports
            .Select(report => (JsonNode)new JsonObject { ["report"] = report }).ToArray());
        root["paths"] = new JsonArray(Paths
            .Select(input => (JsonNode)new JsonObject { ["input"] = input }).ToArray());
        root["ancestries"] = new JsonArray(Ancestries
            .Select(input => (JsonNode)new JsonObject
            {
                ["input"] = new JsonArray(input.Select(id => (JsonNode)id).ToArray()),
            }).ToArray());
        root["topology"] = new JsonArray(TopologyCases
            .Select(item => (JsonNode)new JsonObject
            {
                ["name"] = item.Name,
                ["local"] = item.Local,
                ["countReturn"] = item.CountReturn,
                ["count"] = item.Count,
                ["listReturn"] = item.ListReturn,
                ["entries"] = new JsonArray(item.Entries
                    .Select(entry => (JsonNode)new JsonArray(entry.Type, entry.Handle, entry.Role)).ToArray()),
            }).ToArray());
        root["fnSource"] = new JsonArray(FnSourceProducts
            .SelectMany(product => FnSourceSequences.Select(sequence => (JsonNode)new JsonObject
            {
                ["name"] = $"{(product.Length == 0 ? "unverified" : product)}/{sequence.Name}",
                ["usbProductId"] = product.Length == 0 ? null : product,
                ["steps"] = new JsonArray(sequence.Steps
                    .Select(step => (JsonNode)ExactLength(product, sequence.Name, step)).ToArray()),
            })).ToArray());
        root["keyboard"] = new JsonArray(KeyboardSequences
            .Select(sequence => (JsonNode)new JsonObject
            {
                ["name"] = sequence.Name,
                ["steps"] = new JsonArray(sequence.Steps.Select(step => (JsonNode)step).ToArray()),
            }).ToArray());
        return root;
    }

    // A profile with an exact report length reads the ordinary sequences with
    // its reports padded to that length; "lengths" keeps them as written.
    private static string ExactLength(string usbProductId, string sequence, string step)
    {
        string[] parts = step.Split(' ');
        if (parts[0] != "o" || parts[3] == "-" || sequence == "lengths"
            || Profile(usbProductId)?.ReportLength is not { } length)
        {
            return step;
        }
        parts[3] = parts[3].PadRight(length * 2, '0');
        return string.Join(' ', parts);
    }

    private static JsonObject InputsOnly(JsonObject root)
    {
        var inputs = (JsonObject)root.DeepClone();
        inputs.Remove("comment");
        foreach ((string _, JsonNode? value) in inputs)
        {
            foreach (JsonNode? row in value!.AsArray())
            {
                if (row is JsonObject item)
                {
                    foreach (string output in new[] { "expect", "productId", "profilePaths", "instanceId" })
                    {
                        item.Remove(output);
                    }
                }
            }
        }
        return inputs;
    }
}
