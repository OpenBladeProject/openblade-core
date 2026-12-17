using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;
using OpenBlade.Session;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's THX helper (agent-thx-audio-v1) writes as the
// production managed ThxAudioHelperCommand writes. Each case runs the real
// command over a stateful scripted vendor client and a scripted admission, and
// records every response line and every admission check and vendor call, with
// its arguments, in order. The Rust test
// the_managed_helper_s_recorded_writes_replay_alike replays each case through
// the native helper command. Regenerate with
// OPENBLADE_REGENERATE_THX_HELPER_WRITE_VECTORS set to the output directory.
public sealed class ThxAudioHelperWriteNativeVectorTests
{
    private const string FileName = "thx-helper-write-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_THX_HELPER_WRITE_VECTORS";
    private const string Comment =
        "Recorded by ThxAudioHelperWriteNativeVectorTests; regenerate with OPENBLADE_REGENERATE_THX_HELPER_WRITE_VECTORS "
        + "set to this directory. Each case runs ThxAudioHelperCommand over a stateful scripted vendor client: "
        + "properties maps a property ID to the JSON text GetProperty returns (an absent ID throws "
        + "InvalidOperationException) and SetProperty stores its value text there; presetList is the GetPresetList "
        + "text; selectedPreset the GetSelectedPreset text, which SelectPreset replaces with the bare preset ID. "
        + "set maps a property ID to refuse (returns false), ignore (returns true and stores nothing) or throws; "
        + "select is the same for SelectPreset; failAfterSubmission names a property whose GetProperty throws once "
        + "any setter ran; checkStatus is CheckStatus's result. lines are the helper request lines, as the parent "
        + "serializes ThxAudioHelperRequest. admissions are consumed one per admission check, the last repeating "
        + "(model, availability, error, mutationAllowed, requiresEndpointProbe, stack). responses are the command's "
        + "output lines; calls every admission check and vendor call in order.";

    private static readonly JsonSerializerOptions HelperJson = new(JsonSerializerDefaults.Web)
    {
        RespectRequiredConstructorParameters = true,
        UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
    };

    private const ThxAudioEndpoint S = ThxAudioEndpoint.Speakers;
    private const ThxAudioEndpoint H = ThxAudioEndpoint.Headphones;
    private const string AllPresets =
        "[\"default\",\"custom\",\"music\",\"movie\",\"game\",\"podcast\",\"ApexLegends_imm\",\"ApexLegends_cmm\"]";
    private static readonly double[] CurrentGains = [0, 1, -2.5, 3, 0, 0, 4.25, 0, -12, 12];

    private static JsonObject Properties(bool spatial = true, string normalizationEnabled = "false")
    {
        var properties = new JsonObject
        {
            ["spatial_enabled"] = spatial ? "true" : "false",
            ["eq_enabled"] = "false",
            ["volume_leveling_enabled"] = normalizationEnabled,
            ["volume_leveling_level"] = "0.55",
            ["voice_clarity_enabled"] = "true",
            ["voice_clarity_level"] = "0.35",
        };
        string[] gains = ["0", "1", "-2.5", "3", "0", "0", "4.25", "0", "-12", "12"];
        for (int band = 1; band <= 10; band++)
        {
            properties[$"eq_band_{band}_gain_db"] = gains[band - 1];
        }
        return properties;
    }

    private static JsonObject Admission(
        string? model = "RZ09-0528",
        int availability = 4,
        string? error = null,
        bool mutationAllowed = true,
        bool probe = true,
        string stack = "stack-a") => new()
        {
            ["model"] = model,
            ["availability"] = availability,
            ["error"] = error,
            ["mutationAllowed"] = mutationAllowed,
            ["requiresEndpointProbe"] = probe,
            ["stack"] = stack,
        };

    private static ThxAudioHelperRequest Read(ThxAudioEndpoint endpoint) =>
        new ThxHelperReadRequest(ThxAudioHelperProtocol.Version, endpoint);

    private static ThxAudioHelperRequest Property(ThxAudioEndpoint endpoint, string property, bool value) =>
        new ThxHelperSetPropertyRequest(ThxAudioHelperProtocol.Version, endpoint, property, value);

    private static ThxAudioHelperRequest Spatial(ThxAudioEndpoint endpoint, bool value) =>
        Property(endpoint, "spatial_enabled", value);

    private static ThxAudioHelperRequest Preset(ThxAudioEndpoint endpoint, string preset, params double[] gains) =>
        new ThxHelperSelectPresetRequest(ThxAudioHelperProtocol.Version, endpoint, preset, gains);

    private static ThxAudioHelperRequest Enhancement(
        ThxAudioEndpoint endpoint, ThxAudioEnhancementKind kind, bool enabled, int? level) =>
        new ThxHelperSetEnhancementRequest(ThxAudioHelperProtocol.Version, endpoint, kind, enabled, level);

    private static ThxAudioHelperRequest Application(
        ThxAudioEndpoint endpoint, string executable, ThxAudioApplicationMode mode) =>
        new ThxHelperApplyApplicationProfileRequest(ThxAudioHelperProtocol.Version, endpoint, executable, mode);

    private static JsonObject Case(
        string name,
        ThxAudioHelperRequest[] requests,
        JsonObject[]? admissions = null,
        JsonObject? properties = null,
        string presetList = AllPresets,
        string selectedPreset = "music",
        JsonObject? set = null,
        string? select = null,
        string? failAfterSubmission = null,
        bool checkStatus = true) => new()
        {
            ["case"] = name,
            ["properties"] = properties ?? Properties(),
            ["presetList"] = presetList,
            ["selectedPreset"] = selectedPreset,
            ["set"] = set ?? new JsonObject(),
            ["select"] = select,
            ["failAfterSubmission"] = failAfterSubmission,
            ["checkStatus"] = checkStatus,
            ["admissions"] = new JsonArray((admissions ?? [Admission()]).Select(value => (JsonNode)value).ToArray()),
            ["lines"] = new JsonArray(requests
                .Select(request => (JsonNode)JsonSerializer.Serialize(request, HelperJson)!)
                .ToArray()),
        };

    private static JsonObject[] Cases() =>
    [
        Case("spatial off then on", [Read(S), Spatial(S, false), Spatial(S, true)]),
        Case("the spatial setter runs even when the value matches", [Read(S), Spatial(S, true)]),
        Case("the equalizer switch on the headphones", [Read(H), Property(H, "eq_enabled", true)]),
        Case("a new preset and ten gains in .NET number text", [
            Read(S),
            Preset(S, "game", 0, 1.5, -2.25, 0.1 + 0.2, 0.00001, 0.0001, -0.0, 12, -12, 0.07),
        ]),
        Case("the current preset and gains change nothing", [Read(S), Preset(S, "music", CurrentGains)]),
        Case("the current preset with new gains sets only the gains", [
            Read(H), Preset(H, "music", 0, 1, -2.5, 3, 0, 0, 4.25, 0, -12, 11.5),
        ]),
        Case("RZ09-0581 speakers carry seven gains after three zero bands", [
            Read(S), Preset(S, "movie", 3, -3, -4, 4, 5, 4, 2),
        ], admissions: [Admission("RZ09-0581")]),
        Case("RZ09-0581 headphones carry ten gains", [
            Read(H), Preset(H, "custom", 1, 1, 1, 0, 0, 2, 3, 3, 2, 1),
        ], admissions: [Admission("RZ09-0581")]),
        Case("RZ09-0581 speakers refuse ten gains", [Read(S), Preset(S, "game", CurrentGains)],
            admissions: [Admission("RZ09-0581")]),
        Case("RZ09-0528 speakers refuse seven gains", [Read(S), Preset(S, "game", 1, 2, 3, 4, 5, 6, 7)]),
        Case("voice selects the podcast preset", [Read(H), Preset(H, "voice", CurrentGains)]),
        Case("a preset the device does not list", [Read(S), Preset(S, "movie", CurrentGains)],
            presetList: "[\"music\",\"game\"]"),
        Case("voice clarity at a new level sets only the level", [
            Read(H), Enhancement(H, ThxAudioEnhancementKind.VoiceClarity, true, 40),
        ]),
        Case("disabling voice clarity", [Read(S), Enhancement(S, ThxAudioEnhancementKind.VoiceClarity, false, null)]),
        Case("normalization on without a level", [
            Read(S), Enhancement(S, ThxAudioEnhancementKind.SoundNormalization, true, null),
        ]),
        Case("normalization at its current level sets only the switch", [
            Read(S), Enhancement(S, ThxAudioEnhancementKind.SoundNormalization, true, 55),
        ]),
        Case("normalization at the bounds", [
            Read(S),
            Enhancement(S, ThxAudioEnhancementKind.SoundNormalization, true, 1),
            Enhancement(S, ThxAudioEnhancementKind.SoundNormalization, true, 100),
            Enhancement(S, ThxAudioEnhancementKind.SoundNormalization, true, 0),
        ]),
        Case("an application profile turns spatial on and selects its preset", [
            Read(S), Application(S, "r5apex.exe", ThxAudioApplicationMode.Immersive),
        ], properties: Properties(spatial: false)),
        Case("an application profile already applied changes nothing", [
            Read(H), Application(H, "r5apex.exe", ThxAudioApplicationMode.Competitive),
        ], selectedPreset: "ApexLegends_cmm"),
        Case("an application profile the device does not list", [
            Read(S), Application(S, "r5apex.exe", ThxAudioApplicationMode.Immersive),
        ], presetList: "[\"music\",\"ApexLegends_cmm\"]"),
        Case("an executable the catalog does not know", [
            Read(S), Application(S, "unknown.exe", ThxAudioApplicationMode.Immersive),
        ]),
        Case("a refused setter is not acknowledged and ends the helper", [Read(S), Spatial(S, false), Read(S)],
            set: new JsonObject { ["spatial_enabled"] = "refuse" }),
        Case("a refused band stops the sequence", [Read(S), Preset(S, "game", 1, 2, 3, 4, 5, 6, 7, 8, 9, 10)],
            set: new JsonObject { ["eq_band_4_gain_db"] = "refuse" }),
        Case("a refused preset selection sets no band", [Read(S), Preset(S, "game", CurrentGains)],
            select: "refuse"),
        Case("an ignored preset selection fails readback", [Read(S), Preset(S, "game", CurrentGains)],
            select: "ignore"),
        Case("an ignored write fails readback", [Read(S), Spatial(S, false)],
            set: new JsonObject { ["spatial_enabled"] = "ignore" }),
        Case("an ignored level fails readback", [
            Read(H), Enhancement(H, ThxAudioEnhancementKind.VoiceClarity, true, 80),
        ], set: new JsonObject { ["voice_clarity_level"] = "ignore" }),
        Case("a throwing setter is indeterminate", [Read(S), Property(S, "eq_enabled", true)],
            set: new JsonObject { ["eq_enabled"] = "throws" }),
        Case("a throwing preset selection is indeterminate", [Read(S), Preset(S, "game", CurrentGains)],
            select: "throws"),
        Case("a readback fault after submission is indeterminate", [Read(S), Spatial(S, false)],
            failAfterSubmission: "voice_clarity_level"),
        Case("a fault in the pre-write read submits nothing", [Spatial(S, false)],
            admissions: [Admission(probe: false)],
            properties: Properties().Also(p => p.Remove("voice_clarity_level"))),
        Case("a read-only stack refuses writes", [Read(S), Spatial(S, false)],
            admissions: [Admission(availability: 5, mutationAllowed: false)]),
        Case("a write before both outputs were read", [Spatial(S, false)]),
        Case("a write without the endpoint probe needs no read", [Property(H, "eq_enabled", true)],
            admissions: [Admission(probe: false)]),
        Case("a changed stack identity before a write", [Read(S), Spatial(S, false)],
            admissions: [Admission(), Admission(stack: "stack-b")]),
        Case("a changed stack identity at the write recheck", [Read(S), Spatial(S, false)],
            admissions: [Admission(), Admission(), Admission(stack: "stack-b")]),
        Case("a changed model at the write recheck", [Read(S), Spatial(S, false)],
            admissions: [Admission(), Admission(), Admission("RZ09-0530")]),
        Case("a competing controller at the write recheck", [Read(S), Spatial(S, false)],
            admissions: [Admission(), Admission(), Admission(availability: 3,
                error: "Razer Synapse or THX Spatial Audio is active. Close it before controlling THX audio.")]),
        Case("write admission withdrawn at the recheck", [Read(S), Spatial(S, false)],
            admissions: [Admission(), Admission(), Admission(availability: 5, mutationAllowed: false)]),
        Case("an unavailable admission refuses a write", [Spatial(S, false)],
            admissions: [Admission(availability: 2, error: "The THX native component is missing.")]),
        Case("a service that is not ready refuses a write", [Spatial(S, false)],
            admissions: [Admission(probe: false)], checkStatus: false),
        Case("successive writes reuse the helper", [
            Read(H),
            Property(H, "eq_enabled", true),
            Enhancement(H, ThxAudioEnhancementKind.VoiceClarity, true, 20),
            Spatial(H, false),
            Read(S),
            Enhancement(S, ThxAudioEnhancementKind.SoundNormalization, true, 70),
        ]),
        Case("an unknown property ID is refused", [Read(S), Property(S, "volume_leveling_enabled", true)]),
        Case("normalization on the headphones is refused", [
            Read(S), Enhancement(H, ThxAudioEnhancementKind.SoundNormalization, true, null),
        ]),
        Case("a level when disabling is refused", [
            Read(S), Enhancement(S, ThxAudioEnhancementKind.VoiceClarity, false, 10),
        ]),
        Case("a level above 100 is refused", [Read(S), Enhancement(S, ThxAudioEnhancementKind.VoiceClarity, true, 101)]),
        Case("an undefined logical preset is refused", [Read(S), Preset(S, "podcast", CurrentGains)]),
        Case("seven headphone gains are refused", [Read(S), Preset(H, "game", 1, 2, 3, 4, 5, 6, 7)]),
        Case("a gain beyond twelve decibels is refused", [Read(S), Preset(S, "game", 0, 0, 0, 0, 0, 0, 0, 0, 0, 12.5)]),
        Case("an upper-case executable is refused", [
            Read(S), Application(S, "R5apex.exe", ThxAudioApplicationMode.Immersive),
        ]),
        Case("a foreign protocol version is refused", [
            new ThxHelperSetPropertyRequest(1, S, "spatial_enabled", true),
        ]),
    ];

    [Fact]
    public async Task NativeThxHelperWriteVectors_MatchTheManagedCommand()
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
        var observed = new JsonObject { ["comment"] = Comment, ["cases"] = cases };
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
            "The committed thx-helper-write-vectors.json differs from the managed helper command.");
    }

    private static async Task<(JsonArray Responses, JsonArray Calls)> RecordAsync(JsonObject row)
    {
        var calls = new List<string>();
        var vendor = new StatefulVendor(row, calls);
        var admission = new SequencedAdmission(row["admissions"]!.AsArray().Select(value => value!.AsObject()), calls);
        string input = string.Concat(row["lines"]!.AsArray().Select(line => (string)line! + "\n"));
        using var writer = new StringWriter();
        var command = new ThxAudioHelperCommand(() => vendor, admission, new StringReader(input), writer,
            (productId, endpoint) =>
            {
                calls.Add($"effects:{productId}:{(endpoint == ThxAudioEndpoint.Speakers ? "speakers" : "headphones")}");
                return false;
            });
        await command.RunAsync(CancellationToken.None);
        var responses = new JsonArray(writer.ToString()
            .Split('\n', StringSplitOptions.RemoveEmptyEntries)
            .Select(line => (JsonNode)JsonValue.Create(line.TrimEnd('\r'))!)
            .ToArray());
        return (responses, new JsonArray(calls.Select(call => (JsonNode)JsonValue.Create(call)!).ToArray()));
    }

    private sealed class SequencedAdmission(IEnumerable<JsonObject> admissions, List<string> calls)
        : IThxAudioAdmissionSource
    {
        private readonly Queue<JsonObject> admissions = new(admissions);

        public ThxAudioAdmission Check()
        {
            calls.Add("admission");
            JsonObject value = admissions.Count > 1 ? admissions.Dequeue() : admissions.Peek();
            string? model = (string?)value["model"];
            ThxAudioCompatibilityProfile? profile = ThxAudioCompatibility.Profiles
                .SingleOrDefault(candidate => candidate.ModelNumber == model);
            return new ThxAudioAdmission((ThxAudioAvailability)(int)value["availability"]!, (string?)value["error"])
            {
                ProductId = profile?.ProductId,
                ModelNumber = profile?.ModelNumber,
                MutationAllowed = (bool)value["mutationAllowed"]!,
                RequiresEndpointProbe = (bool)value["requiresEndpointProbe"]!,
                DriverStackIdentity = (string)value["stack"]!,
            };
        }
    }

    private sealed class StatefulVendor(JsonObject row, List<string> calls) : IThxAudioNativeAdapter
    {
        private readonly JsonObject properties = row["properties"]!.DeepClone().AsObject();
        private string selected = (string)row["selectedPreset"]!;
        private bool submitted;

        public bool AddDevice(string deviceJson)
        {
            calls.Add("add:" + deviceJson);
            return true;
        }

        public bool CheckStatus(string deviceJson)
        {
            calls.Add("check:" + deviceJson);
            return (bool)row["checkStatus"]!;
        }

        public bool RemoveDevice(string deviceJson)
        {
            calls.Add("remove:" + deviceJson);
            return true;
        }

        public string GetProperty(string deviceJson, string propertyId)
        {
            calls.Add("get:" + propertyId);
            if (submitted && propertyId == (string?)row["failAfterSubmission"])
            {
                throw new InvalidOperationException("The scripted readback failed.");
            }
            return (string?)properties[propertyId] ?? throw new InvalidOperationException();
        }

        public bool SetProperty(string deviceJson, string propertyId, string jsonValue, string? propertyType)
        {
            calls.Add($"set:{propertyId}={jsonValue}:{propertyType ?? "null"}");
            submitted = true;
            switch ((string?)row["set"]![propertyId])
            {
                case "refuse":
                    return false;
                case "ignore":
                    return true;
                case "throws":
                    throw new InvalidOperationException("The scripted setter failed.");
            }
            properties[propertyId] = jsonValue;
            return true;
        }

        public string GetPresetList(string deviceJson, string presetGroupId)
        {
            calls.Add("list:" + presetGroupId);
            return (string)row["presetList"]!;
        }

        public string GetSelectedPreset(string deviceJson, string presetGroupId)
        {
            calls.Add("selected:" + presetGroupId);
            return selected;
        }

        public bool SelectPreset(string deviceJson, string presetGroupId, string presetId)
        {
            calls.Add($"select:{presetGroupId}={presetId}");
            submitted = true;
            switch ((string?)row["select"])
            {
                case "refuse":
                    return false;
                case "ignore":
                    return true;
                case "throws":
                    throw new InvalidOperationException("The scripted selection failed.");
            }
            selected = presetId;
            return true;
        }

        public void Dispose()
        {
        }
    }
}
