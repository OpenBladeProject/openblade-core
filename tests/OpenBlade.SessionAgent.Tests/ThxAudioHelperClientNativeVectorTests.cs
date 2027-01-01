using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;
using OpenBlade.Session;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's THX helper client (agent-thx-audio-v1) bounds,
// classifies and retires helpers as the production managed
// ThxAudioHelperProcessClient does, writes included. Each case drives the real
// client over scripted children and records every worker result and every
// child call in order. The Rust test
// the_managed_client_s_recorded_outcomes_replay_alike replays each case
// through the native helper client. Regenerate with
// OPENBLADE_REGENERATE_THX_HELPER_CLIENT_VECTORS set to the output directory.
public sealed class ThxAudioHelperClientNativeVectorTests
{
    private const string FileName = "thx-helper-client-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_THX_HELPER_CLIENT_VECTORS";
    private const string Comment =
        "Recorded by ThxAudioHelperClientNativeVectorTests; regenerate with "
        + "OPENBLADE_REGENERATE_THX_HELPER_CLIENT_VECTORS set to this directory. children are started in order "
        + "(null: Start throws InvalidOperationException); each assigns to the lifetime owner as assign says, "
        + "answers its exchanges with replies in order (a helper response object, \"hang\" until cancelled, or "
        + "\"throws\" an IOException), exits with exitCode as it replies when exitCode is set, exits on a graceful "
        + "close when gracefulExit and on termination when terminates. requests are the helper requests in order; "
        + "exitBefore marks every started child exited before that request. results are the worker results and "
        + "events the client's calls on its children: start:N, assign, exchange:<request line>, close, confirm, "
        + "terminate.";

    private static readonly JsonSerializerOptions HelperJson = new(JsonSerializerDefaults.Web)
    {
        RespectRequiredConstructorParameters = true,
        UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
    };

    private const string State =
        "{'endpoint':0,'spatialEnabled':true,'equalizerEnabled':false,'selectedPresetId':null,'presets':[],"
        + "'equalizer':0,'selectedNativeProfileId':null,'equalizerBands':[],'factoryPresetCurves':[],"
        + "'soundNormalization':null,'voiceClarity':null,'applicationProfiles':2,'applicationProfileCatalog':[],"
        + "'applicationAutomationPaused':false,'systemEffectsDisabled':null}";

    private static JsonNode Reply(int status, int availability, string? error, bool state) => JsonNode.Parse(
        ("{'version':2,'status':" + status + ",'availability':" + availability + ",'error':"
            + (error is null ? "null" : "'" + error + "'") + ",'state':" + (state ? State : "null") + "}")
        .Replace('\'', '"'))!;

    private static readonly JsonNode Succeeded = Reply(0, 4, null, state: true);

    private static JsonObject Child(
        JsonNode[] replies,
        bool assign = true,
        int? exitCode = null,
        bool gracefulExit = true,
        bool terminates = true) => new()
        {
            ["assign"] = assign,
            ["replies"] = new JsonArray(replies.Select(reply => reply.DeepClone()).ToArray()),
            ["exitCode"] = exitCode,
            ["gracefulExit"] = gracefulExit,
            ["terminates"] = terminates,
        };

    private static JsonNode Hang => JsonValue.Create("hang")!;

    private static JsonNode Throws => JsonValue.Create("throws")!;

    private static readonly ThxAudioHelperRequest Read =
        new ThxHelperReadRequest(ThxAudioHelperProtocol.Version, ThxAudioEndpoint.Speakers);

    private static readonly ThxAudioHelperRequest Write =
        new ThxHelperSetPropertyRequest(ThxAudioHelperProtocol.Version, ThxAudioEndpoint.Speakers,
            "spatial_enabled", true);

    private static readonly ThxAudioHelperRequest Preset =
        new ThxHelperSelectPresetRequest(ThxAudioHelperProtocol.Version, ThxAudioEndpoint.Headphones,
            "game", [0, 1.5, 0, 0, 0, 0, 0, 0, 0, -12]);

    private static JsonObject Request(ThxAudioHelperRequest request, bool exitBefore = false) => new()
    {
        ["line"] = JsonSerializer.Serialize(request, HelperJson),
        ["exitBefore"] = exitBefore,
    };

    private static JsonObject Case(string name, JsonObject?[] children, params JsonObject[] requests) => new()
    {
        ["case"] = name,
        ["children"] = new JsonArray(children.Select(child => (JsonNode?)child).ToArray()),
        ["requests"] = new JsonArray(requests.Select(request => (JsonNode)request).ToArray()),
    };

    private static JsonObject[] Cases() =>
    [
        Case("a write is exchanged on the helper that read", [Child([Succeeded, Succeeded, Succeeded])],
            Request(Read), Request(Write), Request(Preset)),
        Case("a write that times out is indeterminate and never replayed", [
            Child([Succeeded, Hang]), Child([Succeeded]),
        ], Request(Read), Request(Write), Request(Read)),
        Case("a read that times out fails", [Child([Hang])], Request(Read)),
        Case("a helper that crashes mid-write", [Child([Succeeded, Throws]), Child([Succeeded])],
            Request(Read), Request(Preset), Request(Read)),
        Case("a helper that exits abnormally as it answers a write", [Child([Succeeded], exitCode: 3)],
            Request(Write)),
        Case("a helper that exits cleanly as it answers a write", [
            Child([Succeeded], exitCode: 0), Child([Succeeded]),
        ],
            Request(Write), Request(Read)),
        Case("an invalid answer to a write", [Child([Reply(0, 4, "Unexpected.", state: true)])],
            Request(Write)),
        Case("a succeeded answer without state", [Child([Reply(0, 4, null, state: false)])], Request(Write)),
        Case("an answer with an undefined status", [Child([Reply(4, 4, "Undefined.", state: false)])],
            Request(Write)),
        Case("a read-only answer to a write", [Child([Reply(0, 5, null, state: true)])], Request(Write)),
        Case("the helper's own indeterminate answer retires it", [
            Child([Reply(3, 4, "The THX mutation could not be confirmed by readback.", state: false)]),
            Child([Succeeded]),
        ], Request(Write), Request(Read)),
        Case("the helper's refusal of a write retires it", [
            Child([Reply(1, 5, "This THX stack requires model-specific write validation.", state: false)]),
        ], Request(Write)),
        Case("an unconfirmed exit after a write blocks until it exits", [
            Child([Reply(3, 4, "The THX mutation was not acknowledged.", state: false)],
                gracefulExit: false, terminates: false),
            Child([Succeeded]),
        ], Request(Write), Request(Read), Request(Write), Request(Read, exitBefore: true)),
        Case("an unconfirmed exit after a failed read", [
            Child([Reply(2, 4, "The THX service is not ready.", state: false)],
                gracefulExit: false, terminates: false),
        ], Request(Read), Request(Read)),
        Case("a graceful close that fails falls back to termination", [
            Child([Reply(3, 4, "THX mutation readback failed: SEHException.", state: false)], gracefulExit: false),
        ], Request(Write)),
        Case("a timed-out write whose termination is unconfirmed", [
            Child([Hang], terminates: false),
        ], Request(Write), Request(Read)),
        Case("a crash whose termination is unconfirmed", [Child([Throws], terminates: false)], Request(Preset)),
        Case("a helper that cannot be started", [null, Child([Succeeded])], Request(Write), Request(Read)),
        Case("a helper that cannot be contained", [Child([], assign: false)], Request(Write)),
        Case("a helper that cannot be contained or stopped", [Child([], assign: false, terminates: false)],
            Request(Write), Request(Read)),
    ];

    [Fact]
    public async Task NativeThxHelperClientVectors_MatchTheManagedClient()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        var cases = new JsonArray();
        foreach (JsonObject row in Cases())
        {
            (JsonArray results, JsonArray events) = await RecordAsync(row);
            row["results"] = results;
            row["events"] = events;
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
            "The committed thx-helper-client-vectors.json differs from the managed helper client.");
    }

    private static async Task<(JsonArray Results, JsonArray Events)> RecordAsync(JsonObject row)
    {
        var events = new List<string>();
        var factory = new ScriptedFactory(row["children"]!.AsArray(), events);
        var results = new JsonArray();
        await using var client = new ThxAudioHelperProcessClient(
            TimeSpan.FromMilliseconds(100), TimeSpan.FromMilliseconds(150), factory);
        foreach (JsonNode? value in row["requests"]!.AsArray())
        {
            if ((bool)value!["exitBefore"]!)
            {
                factory.ExitAll();
            }
            ThxAudioHelperRequest request =
                JsonSerializer.Deserialize<ThxAudioHelperRequest>((string)value["line"]!, HelperJson)!;
            ThxAudioWorkerResult result = await client.ExecuteAsync(request, CancellationToken.None);
            results.Add(new JsonObject
            {
                ["status"] = (int)result.Status,
                ["availability"] = (int)result.Availability,
                ["error"] = result.Error,
                ["state"] = result.State is null ? null : JsonSerializer.SerializeToNode(result.State, HelperJson),
            });
        }
        return (results, new JsonArray(events.Select(value => (JsonNode)JsonValue.Create(value)!).ToArray()));
    }

    private sealed class ScriptedFactory(JsonArray children, List<string> events) : IThxAudioHelperChildFactory
    {
        private readonly List<ScriptedChild> started = [];
        private int next;

        public IThxAudioHelperChild Start()
        {
            int index = next++;
            events.Add($"start:{index}");
            JsonObject script = children[index]?.AsObject()
                ?? throw new InvalidOperationException("The scripted helper could not be started.");
            var child = new ScriptedChild(script, events);
            started.Add(child);
            return child;
        }

        public void ExitAll()
        {
            foreach (ScriptedChild child in started)
            {
                child.HasExited = true;
            }
        }

        public ValueTask DisposeAsync() => ValueTask.CompletedTask;
    }

    private sealed class ScriptedChild(JsonObject script, List<string> events)
        : IThxAudioHelperChild
    {
        private readonly Queue<JsonNode> replies = new(script["replies"]!.AsArray().Select(value => value!));
        private int? exitCode;

        public bool HasExited { get; set; }

        public int? ExitCode => HasExited ? exitCode ?? 0 : null;

        public bool AssignToLifetimeOwner()
        {
            events.Add("assign");
            return (bool)script["assign"]!;
        }

        public async Task<ThxAudioHelperResponse> ExchangeAsync(
            ThxAudioHelperRequest request,
            CancellationToken cancellationToken)
        {
            events.Add("exchange:" + JsonSerializer.Serialize(request, HelperJson));
            JsonNode reply = replies.Dequeue();
            if ((int?)script["exitCode"] is int code)
            {
                HasExited = true;
                exitCode = code;
            }
            if (reply.GetValueKind() == JsonValueKind.String)
            {
                if ((string)reply! == "hang")
                {
                    await Task.Delay(Timeout.Infinite, cancellationToken);
                }
                throw new IOException("The scripted helper pipe broke.");
            }
            return reply.Deserialize<ThxAudioHelperResponse>(HelperJson)!;
        }

        public Task<bool> ConfirmExitAsync(CancellationToken cancellationToken)
        {
            events.Add("confirm");
            HasExited |= (bool)script["gracefulExit"]!;
            return Task.FromResult(HasExited);
        }

        public Task CloseConnectionAsync()
        {
            events.Add("close");
            return Task.CompletedTask;
        }

        public Task<bool> TerminateAndConfirmExitAsync()
        {
            events.Add("terminate");
            HasExited |= (bool)script["terminates"]!;
            return Task.FromResult(HasExited);
        }

        public ValueTask DisposeAsync() => ValueTask.CompletedTask;
    }
}
