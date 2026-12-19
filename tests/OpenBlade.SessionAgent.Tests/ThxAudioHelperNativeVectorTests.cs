using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Session;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's THX helper (agent-thx-audio-v1) reads state as
// the production managed ThxAudioHelperCommand reads it. Each case runs the
// real command over a scripted vendor client and a scripted admission per
// request, and records every response line and every vendor call, with its
// device, in order. The Rust test the_managed_helper_s_recorded_reads_replay_alike
// replays each case through the native helper command. Regenerate with
// OPENBLADE_REGENERATE_THX_HELPER_VECTORS set to the output directory.
public sealed class ThxAudioHelperNativeVectorTests
{
    private const string FileName = "thx-helper-read-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_THX_HELPER_VECTORS";
    private const string Comment =
        "Recorded by ThxAudioHelperNativeVectorTests; regenerate with OPENBLADE_REGENERATE_THX_HELPER_VECTORS set to "
        + "this directory. Each case runs ThxAudioHelperCommand over a scripted vendor client: properties maps a "
        + "property ID to the JSON text GetProperty returns (an absent ID throws InvalidOperationException), "
        + "presetList and selectedPreset are the GetPresetList and GetSelectedPreset texts, addDevice and "
        + "checkStatus the call results, systemEffects what the readSystemEffectsDisabled supplier returns per "
        + "output (\"throws\" throws). requests lists one read endpoint and its admission per line (model, "
        + "availability, error, requiresEndpointProbe, stack; mutations are never allowed). responses are the "
        + "command's output lines and calls every vendor and supplier call, with its device, in order; a vendor "
        + "call on a device that is not registered throws.";

    private static JsonObject Properties(
        bool spatial = true,
        bool equalizer = false,
        string normalization = "0.55",
        string clarity = "0.35",
        string[]? gains = null)
    {
        var properties = new JsonObject
        {
            ["spatial_enabled"] = spatial ? "true" : "false",
            ["eq_enabled"] = equalizer ? "true" : "false",
            ["volume_leveling_enabled"] = "false",
            ["volume_leveling_level"] = normalization,
            ["voice_clarity_enabled"] = "true",
            ["voice_clarity_level"] = clarity,
        };
        gains ??= ["0", "1", "-2.5", "3", "0", "0", "4.25", "0", "-12", "12"];
        for (int band = 1; band <= 10; band++)
        {
            properties[$"eq_band_{band}_gain_db"] = gains[band - 1];
        }
        return properties;
    }

    private static JsonObject Admission(
        string? model = "RZ09-0528",
        int availability = 5,
        string? error = null,
        bool probe = true,
        string stack = "stack-a") => new()
        {
            ["model"] = model,
            ["availability"] = availability,
            ["error"] = error,
            ["requiresEndpointProbe"] = probe,
            ["stack"] = stack,
        };

    private static JsonObject Request(int endpoint, JsonObject? admission = null) => new()
    {
        ["endpoint"] = endpoint,
        ["admission"] = admission ?? Admission(),
    };

    private static JsonObject SystemEffects(JsonNode? speakers, JsonNode? headphones) => new()
    {
        ["speakers"] = speakers,
        ["headphones"] = headphones,
    };

    private const string AllPresets = "[\"default\",\"custom\",\"music\",\"movie\",\"game\",\"podcast\"]";

    private static JsonObject Case(
        string name,
        JsonObject[] requests,
        JsonObject? properties = null,
        string presetList = AllPresets,
        string selectedPreset = "music",
        bool addDevice = true,
        bool checkStatus = true,
        JsonObject? systemEffects = null) => new()
        {
            ["case"] = name,
            ["properties"] = properties ?? Properties(),
            ["presetList"] = presetList,
            ["selectedPreset"] = selectedPreset,
            ["addDevice"] = addDevice,
            ["checkStatus"] = checkStatus,
            ["systemEffects"] = systemEffects ?? SystemEffects(false, true),
            ["requests"] = new JsonArray(requests),
        };

    private static JsonObject[] Cases() =>
    [
        Case("a first V4 read registers and reads both outputs", [Request(0), Request(1), Request(0)]),
        Case("a first headphones read probes the speakers too", [Request(1), Request(1)]),
        Case("RZ09-0581 speakers show seven bands", [
            Request(0, Admission("RZ09-0581")), Request(1, Admission("RZ09-0581")),
        ]),
        Case("without the endpoint probe only the requested output is read", [
            Request(1, Admission(probe: false)), Request(0, Admission(probe: false)),
        ]),
        Case("a changed stack identity ends the helper", [
            Request(0), Request(0, Admission(stack: "stack-b")), Request(0),
        ]),
        Case("a changed model ends the helper", [Request(0), Request(0, Admission("RZ09-0530"))]),
        Case("an unavailable admission is answered first", [
            Request(0, Admission(availability: 3, error: "Razer Synapse or THX Spatial Audio is active. Close it before controlling THX audio.")),
        ]),
        Case("an unavailable admission without an error", [Request(0, Admission(availability: 2))]),
        Case("an admission without a profile", [Request(0, Admission(model: null))]),
        Case("an admission without a stack identity", [Request(0, Admission(stack: ""))]),
        Case("a refused registration", [Request(0)], addDevice: false),
        Case("a service that is not ready", [Request(0)], checkStatus: false),
        Case("levels round half away from zero", [Request(0)],
            properties: Properties(normalization: "0.125", clarity: "0.555")),
        Case("levels at the bounds", [Request(0)], properties: Properties(normalization: "0", clarity: "1")),
        Case("a level above one", [Request(0)], properties: Properties(clarity: "1.01")),
        Case("a gain beyond twelve decibels", [Request(0)],
            properties: Properties(gains: ["0", "0", "0", "0", "0", "0", "0", "0", "0", "12.01"])),
        Case("a string boolean", [Request(0)], properties: Properties().Also(p => p["spatial_enabled"] = "\"true\"")),
        Case("a missing property throws", [Request(1)], properties: Properties().Also(p => p.Remove("voice_clarity_level"))),
        Case("podcast is the logical voice preset", [Request(0)], selectedPreset: "podcast"),
        Case("a quoted selected preset", [Request(0)], selectedPreset: "\"movie\""),
        Case("no selected preset", [Request(0)], selectedPreset: "null"),
        Case("a selected preset outside the list", [Request(0)], selectedPreset: "movie",
            presetList: "[\"game\",\"music\"]"),
        Case("unknown and application presets", [Request(0)],
            presetList: "[\"game\",\"ApexLegends_imm\",\"ApexLegends_cmm\",\"valorant_cmm\",\"dolby\"]",
            selectedPreset: "ApexLegends_imm"),
        Case("a duplicate preset list", [Request(0)], presetList: "[\"game\",\"game\"]"),
        Case("a preset list that is not an array", [Request(0)], presetList: "{\"game\":1}"),
        Case("an empty preset list", [Request(0)], presetList: "[]", selectedPreset: "null"),
        Case("unknown system effects are null", [Request(0), Request(1)], systemEffects: SystemEffects(null, null)),
        Case("a failing system effects reader is null", [Request(1), Request(0)],
            systemEffects: SystemEffects("throws", false)),
        Case("RZ09-0581 system effects name its own product", [Request(1, Admission("RZ09-0581"))],
            systemEffects: SystemEffects(true, false)),
    ];

    [Fact]
    public async Task NativeThxHelperVectors_MatchTheManagedCommand()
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
            "The committed thx-helper-read-vectors.json differs from the managed helper command.");
    }

    private static async Task<(JsonArray Responses, JsonArray Calls)> RecordAsync(JsonObject row)
    {
        var vendor = new ScriptedVendor(row);
        JsonObject[] requests = row["requests"]!.AsArray().Select(value => value!.AsObject()).ToArray();
        var admission = new SequencedAdmission(requests.Select(request => request["admission"]!.AsObject()));
        string input = string.Concat(requests.Select(request =>
            $"{{\"operation\":\"read\",\"version\":2,\"endpoint\":{(int)request["endpoint"]!}}}\n"));
        using var writer = new StringWriter();
        var command = new ThxAudioHelperCommand(() => vendor, admission, new StringReader(input), writer,
            (productId, endpoint) =>
            {
                string role = endpoint == ThxAudioEndpoint.Speakers ? "speakers" : "headphones";
                vendor.Calls.Add($"effects:{productId}:{role}");
                JsonNode? value = row["systemEffects"]![role];
                return value?.GetValueKind() == JsonValueKind.String
                    ? throw new InvalidOperationException("The scripted reader failed.")
                    : (bool?)value;
            });
        await command.RunAsync(CancellationToken.None);
        var responses = new JsonArray(writer.ToString()
            .Split('\n', StringSplitOptions.RemoveEmptyEntries)
            .Select(line => (JsonNode)JsonValue.Create(line.TrimEnd('\r'))!)
            .ToArray());
        return (responses, new JsonArray(vendor.Calls.Select(call => (JsonNode)JsonValue.Create(call)!).ToArray()));
    }

    private sealed class SequencedAdmission(IEnumerable<JsonObject> admissions) : IThxAudioAdmissionSource
    {
        private readonly Queue<JsonObject> admissions = new(admissions);

        public ThxAudioAdmission Check()
        {
            JsonObject value = admissions.Dequeue();
            string? model = (string?)value["model"];
            ThxAudioCompatibilityProfile? profile = ThxAudioCompatibility.Profiles
                .SingleOrDefault(candidate => candidate.ModelNumber == model);
            return new ThxAudioAdmission((ThxAudioAvailability)(int)value["availability"]!, (string?)value["error"])
            {
                ProductId = profile?.ProductId,
                ModelNumber = profile?.ModelNumber,
                MutationAllowed = false,
                RequiresEndpointProbe = (bool)value["requiresEndpointProbe"]!,
                DriverStackIdentity = (string)value["stack"]!,
            };
        }
    }

    // A call on a device the command has not registered throws, so a read
    // sent to the wrong output cannot pass.
    private sealed class ScriptedVendor(JsonObject row) : IThxAudioNativeAdapter
    {
        private readonly HashSet<string> registered = [];

        public List<string> Calls { get; } = [];

        public bool AddDevice(string deviceJson)
        {
            Calls.Add("add:" + deviceJson);
            bool added = (bool)row["addDevice"]!;
            if (added)
            {
                registered.Add(deviceJson);
            }
            return added;
        }

        public bool CheckStatus(string deviceJson)
        {
            Calls.Add("check:" + Registered(deviceJson));
            return (bool)row["checkStatus"]!;
        }

        public bool RemoveDevice(string deviceJson)
        {
            Calls.Add("remove:" + Registered(deviceJson));
            registered.Remove(deviceJson);
            return true;
        }

        public string GetProperty(string deviceJson, string propertyId)
        {
            Calls.Add($"get:{Registered(deviceJson)}:{propertyId}");
            return (string?)row["properties"]![propertyId] ?? throw new InvalidOperationException();
        }

        public string GetPresetList(string deviceJson, string presetGroupId)
        {
            Calls.Add($"list:{Registered(deviceJson)}:{presetGroupId}");
            return (string)row["presetList"]!;
        }

        public string GetSelectedPreset(string deviceJson, string presetGroupId)
        {
            Calls.Add($"selected:{Registered(deviceJson)}:{presetGroupId}");
            return (string)row["selectedPreset"]!;
        }

        private string Registered(string deviceJson) => registered.Contains(deviceJson)
            ? deviceJson
            : throw new InvalidOperationException("The scripted device is not registered.");

        public bool SetProperty(string deviceJson, string propertyId, string jsonValue, string? propertyType) =>
            throw new InvalidOperationException("No write is recorded.");

        public bool SelectPreset(string deviceJson, string presetGroupId, string presetId) =>
            throw new InvalidOperationException("No write is recorded.");

        public void Dispose()
        {
        }
    }
}

internal static class ThxHelperVectorJson
{
    public static JsonObject Also(this JsonObject value, Action<JsonObject> change)
    {
        change(value);
        return value;
    }
}
