using System.Reflection;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Session;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's THX helper (agent-thx-audio-v1) serves the legacy
// THX 2.6.5 COM backend as the production managed ThxAudioHelperCommand and
// LegacyThxAudioCommand serve it. Each case runs the real command over a
// scripted legacy adapter, a scripted exact default output and a scripted
// admission per Check, and records every response line and every call in
// order. The adapter's own parsers and the HRESULT exception mapping are
// recorded beside them. The Rust tests in helper/legacy/tests.rs replay each
// case. Regenerate with OPENBLADE_REGENERATE_THX_LEGACY_VECTORS set to the
// output directory.
public sealed class ThxAudioHelperLegacyNativeVectorTests
{
    private const string FileName = "thx-helper-legacy-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_THX_LEGACY_VECTORS";
    private const string Comment =
        "Recorded by ThxAudioHelperLegacyNativeVectorTests; regenerate with OPENBLADE_REGENERATE_THX_LEGACY_VECTORS "
        + "set to this directory. cases: each runs ThxAudioHelperCommand over a scripted legacy adapter. lines are "
        + "the helper request lines; admissions are consumed one per admission Check (model, availability, error, "
        + "mutationAllowed, stack); connects one per adapter construction (null connects, a string throws that "
        + "exception type); reads one per adapter Read (an object is the state, a string throws); sets one per "
        + "SetSpatial (null succeeds, a string throws); outputs one per exact default output read (a string is the "
        + "endpoint ID, null none, {throws} throws). responses are the command's output lines and calls every call "
        + "in order; v4 is the V4 client factory, which throws. parsers: LegacyThxAudioNativeAdapter.ParseOutputDevice, "
        + "ParseBoolean, ValidateMutationResult and IsExactServerPath, and the exception type Marshal.GetExceptionForHR "
        + "names: hresults.mapped lists every failure code of hresults.facilities that is not a COMException, "
        + "and successes throw nothing (null). adapter: the adapter's reviewed IDs, activation context, the COM slot of "
        + "each interface method, the registered APO key, SetSpatial's arguments over a recording interface, and the "
        + "exception Marshal.GetObjectForIUnknown raises for no object. ordinalIgnoreCase: string.Equals with "
        + "StringComparison.OrdinalIgnoreCase, which the legacy checks and V4 admission compare text with.";

    private const string Speakers = "{0.0.0.00000000}.{6f1b6a0e-3c2d-4e5f-8a9b-0c1d2e3f4a5b}";
    private const string Headphones = "{0.0.0.00000000}.{11111111-2222-3333-4444-555555555555}";
    private const string Changed = "The THX device or driver stack identity changed.";
    private const string ReadSpeakers = "{\"operation\":\"read\",\"version\":2,\"endpoint\":0}";
    private const string ReadHeadphones = "{\"operation\":\"read\",\"version\":2,\"endpoint\":1}";

    private static string Spatial(bool value, int endpoint = 0) =>
        "{\"operation\":\"setProperty\",\"propertyId\":\"spatial_enabled\",\"value\":"
        + (value ? "true" : "false") + ",\"version\":2,\"endpoint\":" + endpoint + "}";

    private static readonly string Equalizer =
        "{\"operation\":\"setProperty\",\"propertyId\":\"eq_enabled\",\"value\":true,\"version\":2,\"endpoint\":0}";
    private static readonly string Preset =
        "{\"operation\":\"selectPreset\",\"presetId\":\"game\",\"gainsDb\":[0,0,0,0,0,0,0,0,0,0],\"version\":2,\"endpoint\":1}";
    private static readonly string Enhancement =
        "{\"operation\":\"setEnhancement\",\"kind\":1,\"enabled\":true,\"levelPercent\":35,\"version\":2,\"endpoint\":0}";
    private static readonly string Profile =
        "{\"operation\":\"applyApplicationProfile\",\"executableName\":\"r5apex.exe\",\"mode\":0,\"version\":2,\"endpoint\":0}";

    private static JsonObject Admission(
        string? model = "RZ09-0483",
        int availability = 4,
        string? error = null,
        bool mutationAllowed = true,
        string stack = "stack-a") => new()
        {
            ["model"] = model,
            ["availability"] = availability,
            ["error"] = error,
            ["mutationAllowed"] = mutationAllowed,
            ["stack"] = stack,
        };

    private static JsonObject State(bool spatial, bool headphones = false, string output = Speakers) => new()
    {
        ["output"] = output,
        ["spatial"] = spatial,
        ["headphones"] = headphones,
    };

    private static JsonObject Throws(string type) => new() { ["throws"] = type };

    private static JsonArray Array(params JsonNode?[] values) => new(values);

    private static JsonArray Repeat(int count, Func<JsonNode?> value) =>
        new(Enumerable.Range(0, count).Select(_ => value()).ToArray());

    private static JsonObject Case(
        string name,
        string[] lines,
        JsonArray admissions,
        JsonArray? connects = null,
        JsonArray? reads = null,
        JsonArray? sets = null,
        JsonArray? outputs = null) => new()
        {
            ["case"] = name,
            ["lines"] = new JsonArray(lines.Select(line => (JsonNode)JsonValue.Create(line)!).ToArray()),
            ["admissions"] = admissions,
            ["connects"] = connects ?? Repeat(4, () => null),
            ["reads"] = reads ?? Array(),
            ["sets"] = sets ?? Array(),
            ["outputs"] = outputs ?? Array(),
        };

    private static JsonObject[] Cases() =>
    [
        Case("a speakers read verifies the output twice", [ReadSpeakers], Array(Admission()),
            reads: Array(State(true)), outputs: Array(Speakers, Speakers)),
        Case("three headphones reads on RZ09-0482", [ReadHeadphones, ReadHeadphones, ReadHeadphones],
            Array(Admission("RZ09-0482"), Admission("RZ09-0482"), Admission("RZ09-0482")),
            reads: Array(State(false, true, Headphones), State(true, true, Headphones), State(true, true, Headphones)),
            outputs: Repeat(6, () => Headphones)),
        Case("RZ09-0484 reads", [ReadSpeakers], Array(Admission("RZ09-0484")),
            reads: Array(State(false)), outputs: Array(Speakers, Speakers)),
        Case("the output ID matches ignoring case", [ReadSpeakers], Array(Admission()),
            reads: Array(State(true)), outputs: Array(Speakers.ToUpperInvariant(), Speakers.ToUpperInvariant())),
        Case("no exact default output", [ReadSpeakers], Array(Admission()),
            reads: Array(State(true)), outputs: Array((JsonNode?)null)),
        Case("another default output", [ReadSpeakers], Array(Admission()),
            reads: Array(State(true)), outputs: Array(Headphones)),
        Case("a listening mode of the other endpoint", [ReadSpeakers], Array(Admission()),
            reads: Array(State(true, true)), outputs: Array(Speakers)),
        Case("a failing output read", [ReadSpeakers], Array(Admission()),
            reads: Array(State(true)), outputs: Array(Throws("InvalidDataException"))),
        Case("an output that changes during a read", [ReadSpeakers], Array(Admission()),
            reads: Array(State(true)), outputs: Array(Speakers, (JsonNode?)null)),
        Case("an adapter that cannot connect", [ReadSpeakers], Array(Admission()),
            connects: Array("COMException")),
        Case("a misregistered COM class", [ReadSpeakers], Array(Admission()),
            connects: Array("InvalidDataException")),
        Case("a service that is not running", [ReadSpeakers], Array(Admission()),
            connects: Array("InvalidOperationException")),
        Case("a read that throws", [ReadSpeakers], Array(Admission()), reads: Array("COMException")),
        Case("each request connects afresh", [ReadSpeakers, ReadSpeakers], Array(Admission(), Admission()),
            reads: Array(State(true), State(false)), outputs: Repeat(4, () => Speakers)),
        Case("a changed stack refuses the request", [ReadSpeakers, ReadSpeakers, ReadSpeakers],
            Array(Admission(), Admission(stack: "stack-b"), Admission()),
            reads: Array(State(true)), outputs: Array(Speakers, Speakers)),
        Case("a changed model refuses the request", [ReadSpeakers, ReadSpeakers],
            Array(Admission(), Admission("RZ09-0482")),
            reads: Array(State(true)), outputs: Array(Speakers, Speakers)),
        Case("an unavailable admission", [ReadSpeakers],
            Array(Admission(availability: 6, error: "The registered legacy THX APO is unavailable."))),
        Case("a controller-active admission", [Spatial(true)],
            Array(Admission(availability: 3,
                error: "Razer Synapse or THX Spatial Audio is active. Close it before controlling THX audio."))),
        Case("spatial on", [ReadSpeakers, Spatial(true)], Array(Admission(), Admission(), Admission()),
            reads: Array(State(false), State(false), State(false), State(true)),
            sets: Array((JsonNode?)null), outputs: Repeat(5, () => Speakers)),
        Case("spatial off on the headphones", [Spatial(false, 1)], Array(Admission(), Admission()),
            reads: Array(State(true, true, Headphones), State(true, true, Headphones), State(false, true, Headphones)),
            sets: Array((JsonNode?)null), outputs: Array(Headphones, Headphones, Headphones)),
        Case("a matching value is still set", [Spatial(true)], Array(Admission(), Admission()),
            reads: Array(State(true), State(true), State(true)),
            sets: Array((JsonNode?)null), outputs: Array(Speakers, Speakers, Speakers)),
        Case("a readback that does not match", [Spatial(true)], Array(Admission(), Admission()),
            reads: Array(State(false), State(false), State(false)),
            sets: Array((JsonNode?)null), outputs: Array(Speakers, Speakers, Speakers)),
        Case("a failing setter", [Spatial(true)], Array(Admission(), Admission()),
            reads: Array(State(false), State(false)), sets: Array("COMException"), outputs: Array(Speakers, Speakers)),
        Case("an oversized notification", [Spatial(true)], Array(Admission(), Admission()),
            reads: Array(State(false), State(false)), sets: Array("InvalidDataException"),
            outputs: Array(Speakers, Speakers)),
        Case("a failing readback", [Spatial(true)], Array(Admission(), Admission()),
            reads: Array(State(false), State(false), "COMException"), sets: Array((JsonNode?)null),
            outputs: Array(Speakers, Speakers)),
        Case("an output that changes after the write", [Spatial(true)], Array(Admission(), Admission()),
            reads: Array(State(false), State(false), State(true)), sets: Array((JsonNode?)null),
            outputs: Array(Speakers, Speakers, Headphones)),
        Case("an output that changes before the write", [Spatial(true)], Array(Admission(), Admission()),
            reads: Array(State(false), State(false)), outputs: Array(Speakers, (JsonNode?)null)),
        Case("a pre-write read that throws", [Spatial(true)], Array(Admission(), Admission()),
            reads: Array(State(false), "COMException"), outputs: Array(Speakers)),
        Case("the write admission becomes unavailable", [Spatial(true)],
            Array(Admission(), Admission(availability: 3,
                error: "Razer Synapse or THX Spatial Audio is active. Close it before controlling THX audio.")),
            reads: Array(State(false)), outputs: Array(Speakers)),
        Case("the write admission changes stack", [Spatial(true)],
            Array(Admission(), Admission(stack: "stack-b")), reads: Array(State(false)), outputs: Array(Speakers)),
        Case("the write admission changes model", [Spatial(true)],
            Array(Admission(), Admission("RZ09-0484")), reads: Array(State(false)), outputs: Array(Speakers)),
        Case("the write admission withdraws writes", [Spatial(true)],
            Array(Admission(), Admission(mutationAllowed: false)), reads: Array(State(false)), outputs: Array(Speakers)),
        Case("the first read fails before a write", [Spatial(true)], Array(Admission()),
            reads: Array("InvalidDataException")),
        Case("a write without write admission", [Spatial(true)], Array(Admission(mutationAllowed: false))),
        Case("the equalizer switch is not admitted", [Equalizer], Array(Admission())),
        Case("presets are not admitted", [Preset], Array(Admission())),
        Case("enhancements are not admitted", [Enhancement], Array(Admission())),
        Case("application profiles are not admitted", [Profile], Array(Admission())),
        Case("an identity change outranks a refused operation", [ReadSpeakers, Equalizer],
            Array(Admission(), Admission(stack: "stack-b")), reads: Array(State(true)), outputs: Array(Speakers, Speakers)),
        Case("successive writes on one helper", [ReadSpeakers, Spatial(true), Spatial(false)],
            Array(Admission(), Admission(), Admission(), Admission(), Admission()),
            reads: Array(State(false), State(false), State(false), State(true), State(true), State(true), State(false)),
            sets: Array(null, null), outputs: Repeat(8, () => Speakers)),
    ];

    private static IEnumerable<(string Name, ushort[] Units)> OutputDevices()
    {
        static ushort[] Units(string text, int capacity = 80)
        {
            var units = new ushort[capacity];
            for (int index = 0; index < Math.Min(text.Length, capacity); index++)
            {
                units[index] = text[index];
            }
            return units;
        }
        yield return ("an endpoint ID", Units(Speakers));
        yield return ("seventy-nine characters", Units(new string('a', 79)));
        yield return ("unterminated", Units(new string('a', 80)));
        yield return ("empty", Units(string.Empty));
        yield return ("a space and a tilde", Units(" ~"));
        yield return ("a control character", Units("a\tb"));
        yield return ("delete", Units("a\u007fb"));
        yield return ("a surrogate", Units("a\ud800b"));
        yield return ("non-ASCII", Units("caf\u00e9"));
        yield return ("text after the terminator", Units("ab\0cd"));
        yield return ("the wrong capacity", Units("ab", 79));
    }

    // The failure severity bit with each facility the activation, the typed
    // interfaces and the service and registry checks can report: FACILITY_NULL,
    // RPC, DISPATCH, STORAGE, ITF, WIN32, WINDOWS (CO_E_ server errors) and the
    // CLR's URT facility.
    private static readonly uint[] HResultFacilities = [0x8000, 0x8001, 0x8002, 0x8003, 0x8004, 0x8007, 0x8008, 0x8013];

    private static JsonObject Parsers()
    {
        var outputs = new JsonArray();
        foreach ((string name, ushort[] units) in OutputDevices())
        {
            var row = new JsonObject
            {
                ["case"] = name,
                ["units"] = new JsonArray(units.Select(unit => (JsonNode)JsonValue.Create(unit)).ToArray()),
            };
            try
            {
                row["value"] = LegacyThxAudioNativeAdapter.ParseOutputDevice(units);
            }
            catch (Exception exception)
            {
                row["throws"] = exception.GetType().Name;
            }
            outputs.Add(row);
        }
        var booleans = new JsonArray();
        foreach (int value in new[] { 0, 1, 2, -1, int.MinValue })
        {
            var row = new JsonObject { ["value"] = value };
            try
            {
                row["result"] = LegacyThxAudioNativeAdapter.ParseBoolean(value);
            }
            catch (Exception exception)
            {
                row["throws"] = exception.GetType().Name;
            }
            booleans.Add(row);
        }
        var mutations = new JsonArray();
        foreach ((int result, ulong size) in new (int, ulong)[]
        {
            (0, 0), (1, 4096), (0, 4097), (0, ulong.MaxValue), (unchecked((int)0x80004005), 0),
            (unchecked((int)0x80070005), 4097), (unchecked((int)0x800706BA), 0),
        })
        {
            var row = new JsonObject { ["result"] = result, ["size"] = size };
            try
            {
                LegacyThxAudioNativeAdapter.ValidateMutationResult(result, size);
                row["throws"] = null;
            }
            catch (Exception exception)
            {
                row["throws"] = exception.GetType().Name;
            }
            mutations.Add(row);
        }
        // ThrowExceptionForHR throws only for a failure. Every failure code of
        // each facility the adapter's calls can return is swept; only the codes
        // that do not become a COMException are recorded.
        var mapped = new JsonArray();
        foreach (uint facility in HResultFacilities)
        {
            for (uint code = 0; code <= 0xFFFF; code++)
            {
                int hresult = unchecked((int)(facility << 16 | code));
                string name = Marshal.GetExceptionForHR(hresult)!.GetType().Name;
                if (name != nameof(COMException))
                {
                    mapped.Add(new JsonObject { ["hresult"] = hresult, ["exception"] = name });
                }
            }
        }
        var successes = new JsonArray();
        foreach (int hresult in new[] { 0, 1, int.MaxValue })
        {
            successes.Add(new JsonObject
            {
                ["hresult"] = hresult,
                ["exception"] = Marshal.GetExceptionForHR(hresult)?.GetType().Name,
            });
        }
        var hresults = new JsonObject
        {
            ["facilities"] = new JsonArray(HResultFacilities.Select(value => (JsonNode)JsonValue.Create(value)).ToArray()),
            ["mapped"] = mapped,
            ["successes"] = successes,
        };
        var paths = new JsonArray();
        const string server = @"C:\Windows\System32\VSSrv.exe";
        foreach (string value in new[]
        {
            server, @"c:\windows\system32\vssrv.exe", "\"" + server + "\"", "\"" + server, server + "\"",
            server + " -Embedding", "\"" + server + "\" -Embedding", @"%SystemRoot%\System32\VSSrv.exe",
            @"C:\Windows\System32\..\System32\VSSrv.exe", "VSSrv.exe", server + ",1", "\"\"", string.Empty,
            "\"" + server.ToUpperInvariant() + "\"", " " + server,
            // One quote with one extra character, and non-ASCII letters whose full
            // case mapping, but not OrdinalIgnoreCase, matches the server path.
            "\"" + server + "x", "x" + server + "\"", "C:\\W\u0131ndows\\System32\\VSSrv.exe",
            "C:\\Windows\\Sy\uFB06em32\\VSSrv.exe", "C:\\Windows\\System32\\V\u00DFrv.exe",
            // A dotless i or long s, whose upper case is ASCII but which OrdinalIgnoreCase
            // keeps apart, with trailing characters dropped to equal the path's UTF-8 length.
            "C:\\W\u0131ndows\\System32\\VSSrv.ex", "c:\\w\u0131ndows\\system32\\vssrv.ex",
            "C:\\W\u0131ndow\u017F\\\u017Fy\u017Ftem32\\V\u017F\u017F",
            "\"C:\\W\u0131ndow\u017F\\\u017Fy\u017Ftem32\\V\u017F\u017F\"",
        })
        {
            paths.Add(new JsonObject
            {
                ["value"] = value,
                ["expected"] = server,
                ["exact"] = LegacyThxAudioNativeAdapter.IsExactServerPath(value, server),
            });
        }
        return new JsonObject
        {
            ["outputDevices"] = outputs,
            ["booleans"] = booleans,
            ["mutationResults"] = mutations,
            ["hresults"] = hresults,
            ["serverPaths"] = paths,
        };
    }

    // string.Equals with OrdinalIgnoreCase over text shaped like what the legacy
    // registration and service checks and V4 admission compare: ASCII case,
    // one-to-one non-ASCII case, full case mappings, letters whose upper case is
    // ASCII (alone and with a trailing character dropped), and a surrogate pair.
    private static JsonArray OrdinalIgnoreCase()
    {
        const string codec = @"HDAUDIO\FUNC_01&VEN_10EC&DEV_0298&SUBSYS_1A58300E";
        var rows = new JsonArray();
        foreach ((string left, string right) in new[]
        {
            ("VSSrv", "vssrv"), ("VSSrv", "V\u017F\u017F"), ("VSSrv", "V\u017FSr"), ("VSSrv", "V\u017FSrv"),
            ("VSSrv.exe", "V\u017F\u017Frv.e"), ("LocalService", "LOCALSERVICE"), ("Windows", "W\u0131ndows"),
            ("S", "\u017F"), ("I", "\u0131"), ("i", "\u0130"), ("k", "\u212A"), ("STRASSE", "Stra\u00DFe"),
            ("STRA\u00DFE", "stra\u00DFe"), ("ab", "a"), ("B\u00E4r", "B\u00C4R"),
            ("\u03A3\u0391\u03A3", "\u03C3\u03B1\u03C2"), ("\u01C5", "\u01C6"), ("\U00010400", "\U00010428"),
            (codec, codec.ToLowerInvariant()), (codec, "HDAUD\u0131O" + codec["HDAUDIO".Length..]),
            ("oem12.inf", "OEM12.\u0131nf"), ("RazerAppEngine", "razerappengine"),
            ("RazerAppEngine", "RazerAppEng\u0131ne"),
        })
        {
            rows.Add(new JsonObject
            {
                ["left"] = left,
                ["right"] = right,
                ["equal"] = string.Equals(left, right, StringComparison.OrdinalIgnoreCase),
            });
        }
        return rows;
    }

    // The adapter's COM contract as managed declares it: the reviewed IDs,
    // the activation context, each interface method's COM slot, the
    // registered APO key admission reads, SetSpatial's arguments over a
    // recording interface, and the exception a successful activation that
    // returns no object raises.
    private static JsonObject Adapter()
    {
        Type adapter = typeof(LegacyThxAudioNativeAdapter);
        string Constant(string name) => (string)adapter
            .GetField(name, BindingFlags.NonPublic | BindingFlags.Static)!.GetRawConstantValue()!;
        // An IUnknown-based interface's methods follow IUnknown's three slots in
        // declaration order, as the runtime lays out its COM vtable.
        static JsonObject Slots(Type type)
        {
            Assert.Equal(ComInterfaceType.InterfaceIsIUnknown, type.GetCustomAttribute<InterfaceTypeAttribute>()!.Value);
            var slots = new JsonObject();
            int slot = 3;
            foreach (MethodInfo method in type.GetMethods().OrderBy(method => method.MetadataToken))
            {
                slots[method.Name] = slot++;
            }
            return slots;
        }
        var spatial = new JsonArray();
        foreach (bool enabled in new[] { true, false })
        {
            var thx = new RecordingThx();
            var instance = (LegacyThxAudioNativeAdapter)RuntimeHelpers.GetUninitializedObject(adapter);
            void Set(string name, object value) =>
                adapter.GetField(name, BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(instance, value);
            Set("ownerThread", Environment.CurrentManagedThreadId);
            Set("originator", "OpenBlade-originator");
            Set("thx", thx);
            instance.SetSpatial(enabled);
            spatial.Add(new JsonObject
            {
                ["enabled"] = enabled,
                ["originator"] = thx.Originator,
                ["argument"] = thx.Enabled,
                ["notification"] = thx.Notification,
            });
        }
        string nullObject;
        try
        {
            Marshal.GetObjectForIUnknown(0);
            nullObject = "none";
        }
        catch (Exception exception)
        {
            nullObject = exception.GetType().Name;
        }
        return new JsonObject
        {
            ["settingsClass"] = Constant("SettingsClass"),
            ["thxClass"] = Constant("ThxClass"),
            ["settingsInterface"] = Constant("SettingsInterface"),
            ["thxInterface"] = Constant("ThxInterface"),
            ["appId"] = Constant("AppId"),
            ["typeLibrary"] = Constant("TypeLibrary"),
            ["universalMarshaler"] = Constant("UniversalMarshaler"),
            ["activationContext"] = LegacyThxAudioNativeAdapter.ActivationContext,
            ["legacyApoKey"] = WindowsThxAudioAdmissionSource.LegacyApoKey,
            ["slots"] = new JsonObject
            {
                ["settings"] = Slots(typeof(LegacyThxAudioNativeAdapter.ILegacySettings)),
                ["thx"] = Slots(typeof(LegacyThxAudioNativeAdapter.ILegacyThxSettings)),
            },
            ["setSpatial"] = spatial,
            ["nullObject"] = nullObject,
        };
    }

    [Fact]
    public async Task NativeThxLegacyVectors_MatchTheManagedCommand()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        var cases = new JsonArray();
        foreach (JsonObject row in Cases())
        {
            (JsonArray responses, JsonArray calls) = await RecordAsync(row);
            row["responses"] = responses;
            row["calls"] = calls;
            cases.Add(row);
        }
        var observed = new JsonObject { ["comment"] = Comment, ["cases"] = cases, ["parsers"] = Parsers(), ["adapter"] = Adapter(), ["ordinalIgnoreCase"] = OrdinalIgnoreCase() };
        string text = observed.ToJsonString(new JsonSerializerOptions
        {
            WriteIndented = true,
            Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
        }) + "\n";
        if (!string.IsNullOrEmpty(output))
        {
            File.WriteAllText(Path.Combine(output, FileName), text.ReplaceLineEndings("\n"),
                new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }
        JsonNode committed = JsonNode.Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, FileName)))!;
        Assert.True(JsonNode.DeepEquals(committed, observed),
            "The committed thx-helper-legacy-vectors.json differs from the managed helper command.");
    }

    private static async Task<(JsonArray Responses, JsonArray Calls)> RecordAsync(JsonObject row)
    {
        var calls = new List<string>();
        var connects = new Queue<JsonNode?>(row["connects"]!.AsArray());
        var reads = new Queue<JsonNode?>(row["reads"]!.AsArray());
        var sets = new Queue<JsonNode?>(row["sets"]!.AsArray());
        var outputs = new Queue<JsonNode?>(row["outputs"]!.AsArray());
        var admission = new SequencedAdmission(row["admissions"]!.AsArray().Select(value => value!.AsObject()), calls);
        string input = string.Concat(row["lines"]!.AsArray().Select(line => (string)line! + "\n"));
        using var writer = new StringWriter();
        var command = new ThxAudioHelperCommand(
            () =>
            {
                calls.Add("v4");
                throw new InvalidOperationException("The V4 client must not load for a legacy profile.");
            },
            admission, new StringReader(input), writer,
            createLegacyNative: () =>
            {
                calls.Add("connect");
                string? fault = (string?)connects.Dequeue();
                return fault is null ? new ScriptedNative(reads, sets, calls) : throw Fault(fault);
            },
            readLegacyOutput: (profile, endpoint) =>
            {
                calls.Add($"output:{profile.ModelNumber}:{(endpoint == ThxAudioEndpoint.Speakers ? "speakers" : "headphones")}");
                JsonNode? value = outputs.Dequeue();
                return value is JsonObject thrown ? throw Fault((string)thrown["throws"]!) : (string?)value;
            });
        await command.RunAsync(CancellationToken.None);
        var responses = new JsonArray(writer.ToString()
            .Split('\n', StringSplitOptions.RemoveEmptyEntries)
            .Select(line => (JsonNode)JsonValue.Create(line.TrimEnd('\r'))!)
            .ToArray());
        return (responses, new JsonArray(calls.Select(call => (JsonNode)JsonValue.Create(call)!).ToArray()));
    }

    private static Exception Fault(string type) => type switch
    {
        "COMException" => new COMException("Scripted.", unchecked((int)0x80004005)),
        "InvalidDataException" => new InvalidDataException("Scripted."),
        "InvalidOperationException" => new InvalidOperationException("Scripted."),
        _ => throw new ArgumentException("Unscripted exception type " + type),
    };

    private sealed class SequencedAdmission(IEnumerable<JsonObject> admissions, List<string> calls)
        : IThxAudioAdmissionSource
    {
        private readonly Queue<JsonObject> admissions = new(admissions);

        public ThxAudioAdmission Check()
        {
            calls.Add("admission");
            JsonObject value = admissions.Dequeue();
            string? model = (string?)value["model"];
            ThxAudioCompatibilityProfile? profile = ThxAudioCompatibility.Profiles
                .SingleOrDefault(candidate => candidate.ModelNumber == model);
            return new ThxAudioAdmission((ThxAudioAvailability)(int)value["availability"]!, (string?)value["error"])
            {
                ProductId = profile?.ProductId,
                ModelNumber = profile?.ModelNumber,
                MutationAllowed = (bool)value["mutationAllowed"]!,
                RequiresEndpointProbe = false,
                DriverStackIdentity = (string)value["stack"]!,
            };
        }
    }

    private sealed class ScriptedNative(Queue<JsonNode?> reads, Queue<JsonNode?> sets, List<string> calls)
        : ILegacyThxAudioNativeAdapter
    {
        public LegacyThxAudioNativeState Read()
        {
            calls.Add("read");
            JsonNode? value = reads.Dequeue();
            return value is JsonObject state
                ? new((string)state["output"]!, (bool)state["spatial"]!, (bool)state["headphones"]!)
                : throw Fault((string)value!);
        }

        public void SetSpatial(bool enabled)
        {
            calls.Add(enabled ? "set:true" : "set:false");
            string? fault = (string?)sets.Dequeue();
            if (fault is not null)
            {
                throw Fault(fault);
            }
        }

        public void Dispose() => calls.Add("dispose");
    }

    // Records SetSpatialProcessingState's arguments; the adapter calls
    // nothing else on it here.
    private sealed class RecordingThx : LegacyThxAudioNativeAdapter.ILegacyThxSettings
    {
        public string? Originator { get; private set; }
        public int Enabled { get; private set; }
        public int Notification { get; private set; }

        public int SetSpatialProcessingState(string originator, int enabled, out ulong size, byte[] message)
        {
            (Originator, Enabled, Notification, size) = (originator, enabled, message.Length, 0);
            return 0;
        }

        public int Init(uint processId) => throw new NotSupportedException();
        public int GetSpatialProcessingState(out int enabled) => throw new NotSupportedException();
        public int GetProcessingMode(out uint mode) => throw new NotSupportedException();
        public int SetProcessingMode(string originator, uint mode, out ulong size, byte[] message) => throw new NotSupportedException();
        public int GetCustomRoomType(out uint room) => throw new NotSupportedException();
        public int SetCustomRoomType(string originator, uint room, out ulong size, byte[] message) => throw new NotSupportedException();
        public int GetCurrentModeEQGains(float[] gains) => throw new NotSupportedException();
        public int SetCurrentModeEQGains(string originator, float[] gains, out ulong size, byte[] message) => throw new NotSupportedException();
        public int ResetCurrentModeEQGains(string originator, out ulong size, byte[] message) => throw new NotSupportedException();
        public int GetListeningMode(out int isHeadphones) => throw new NotSupportedException();
        public int SetListeningMode(string originator, int isHeadphones, out ulong size, byte[] message) => throw new NotSupportedException();
        public int GetBassBoostState(out int enabled) => throw new NotSupportedException();
        public int SetBassBoostState(string originator, int enabled, out ulong size, byte[] message) => throw new NotSupportedException();
        public int GetDialogEnhanceState(out int enabled) => throw new NotSupportedException();
        public int SetDialogEnhanceState(string originator, int enabled, out ulong size, byte[] message) => throw new NotSupportedException();
        public int GetDRCLevel(out float value) => throw new NotSupportedException();
        public int SetDRCLevel(string originator, float value, out ulong size, byte[] message) => throw new NotSupportedException();
        public int GetTiltEnabled(out int enabled) => throw new NotSupportedException();
        public int SetTiltEnabled(string originator, int enabled, out ulong size, byte[] message) => throw new NotSupportedException();
        public int GetParam(uint parameter, out float value) => throw new NotSupportedException();
        public int SetParam(string originator, uint parameter, float value, out ulong size, byte[] message) => throw new NotSupportedException();
    }
}
