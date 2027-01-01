using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;
using OpenBlade.Contracts;
using OpenBlade.Session;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's THX audio endpoint (agent-thx-audio-v1) is pinned
// against the production managed codec and dispatcher. requests records which
// request frames SessionAudioIpcCodec.ReadRequestAsync accepts, responses which
// response frames ReadResponseAsync accepts, and dispatch replays request
// sequences through the real SessionAudioRequestDispatcher with a scripted
// admission and worker and records each reply frame and the worker requests.
// The Rust tests in session_native/thx_audio replay every row. Regenerate with
// OPENBLADE_REGENERATE_SESSION_AUDIO_VECTORS set to the output directory.
public sealed class SessionAudioNativeVectorTests
{
    private const string FileName = "session-audio-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_SESSION_AUDIO_VECTORS";
    private const string Comment =
        "Recorded by SessionAudioNativeVectorTests; regenerate with OPENBLADE_REGENERATE_SESSION_AUDIO_VECTORS "
        + "set to this directory. requests: body is a request frame's JSON and valid whether "
        + "SessionAudioIpcCodec.ReadRequestAsync accepts it. responses: the same for ReadResponseAsync. dispatch: "
        + "each step sends request to one SessionAudioRequestDispatcher; admission (availability, error, model) is "
        + "what discovery observes, worker the next scripted worker result (state is ThxAudioState JSON), response "
        + "the reply frame's JSON and workerRequests the helper requests the worker received, as the helper request lines the client writes.";

    private static readonly JsonSerializerOptions Options = new(JsonSerializerDefaults.Web)
    {
        RespectRequiredConstructorParameters = true,
        UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
    };

    private const string Id = "'requestId':'0f8fad5b-d9cb-469f-a165-70867728950e'";
    private const string Head = "'version':2," + Id;

    private const string Speakers =
        "{'endpoint':0,'spatialEnabled':false,'equalizerEnabled':true,'selectedPresetId':'music',"
        + "'presets':[{'id':'game','name':'Game'},{'id':'music','name':'Music'},{'id':'custom','name':'Custom'}],"
        + "'equalizer':0,'selectedNativeProfileId':'music',"
        + "'equalizerBands':[{'frequencyHz':250,'gainDb':0},{'frequencyHz':500,'gainDb':1.5},{'frequencyHz':1000,'gainDb':0},"
        + "{'frequencyHz':2000,'gainDb':0},{'frequencyHz':4000,'gainDb':-2},{'frequencyHz':8000,'gainDb':0},{'frequencyHz':16000,'gainDb':0}],"
        + "'factoryPresetCurves':[],'soundNormalization':{'enabled':false,'levelPercent':55},"
        + "'voiceClarity':{'enabled':true,'levelPercent':35},'applicationProfiles':0,"
        + "'applicationProfileCatalog':[{'executableName':'r5apex.exe','supportsImmersive':true,'supportsCompetitive':false}],"
        + "'applicationAutomationPaused':true,'systemEffectsDisabled':true}";

    private const string SpeakersSpatial =
        "{'endpoint':0,'spatialEnabled':true,'equalizerEnabled':true,'selectedPresetId':'music',"
        + "'presets':[{'id':'game','name':'Game'},{'id':'music','name':'Music'},{'id':'custom','name':'Custom'}],"
        + "'equalizer':0,'selectedNativeProfileId':'ApexLegends_imm','equalizerBands':[],'factoryPresetCurves':[],"
        + "'soundNormalization':null,'voiceClarity':null,'applicationProfiles':0,'applicationProfileCatalog':[],"
        + "'applicationAutomationPaused':false,'systemEffectsDisabled':null}";

    private const string Headphones =
        "{'endpoint':1,'spatialEnabled':true,'equalizerEnabled':false,'selectedPresetId':null,'presets':[],"
        + "'equalizer':1,'selectedNativeProfileId':null,'equalizerBands':[],'factoryPresetCurves':[],"
        + "'soundNormalization':null,'voiceClarity':{'enabled':false,'levelPercent':0},'applicationProfiles':1,"
        + "'applicationProfileCatalog':[],'applicationAutomationPaused':false,'systemEffectsDisabled':null}";

    // LegacyThxAudioCommand's state: the spatial switch only.
    private const string LegacySpeakers =
        "{'endpoint':0,'spatialEnabled':false,'equalizerEnabled':false,'selectedPresetId':null,'presets':[],"
        + "'equalizer':1,'selectedNativeProfileId':null,'equalizerBands':[],'factoryPresetCurves':[],"
        + "'soundNormalization':null,'voiceClarity':null,'applicationProfiles':2,"
        + "'applicationProfileCatalog':[],'applicationAutomationPaused':false,'systemEffectsDisabled':null}";

    private static readonly (string Case, string Body)[] Requests =
    [
        ("discover", "{'operation':'discover'," + Head + "}"),
        ("read speakers", "{'operation':'read'," + Head + ",'endpoint':0}"),
        ("connect headphones", "{'operation':'connect'," + Head + ",'endpoint':1}"),
        ("read without endpoint", "{'operation':'read'," + Head + "}"),
        ("read an undefined endpoint", "{'operation':'read'," + Head + ",'endpoint':2}"),
        ("discover with an endpoint", "{'operation':'discover'," + Head + ",'endpoint':0}"),
        ("operation not first", "{" + Head + ",'operation':'discover'}"),
        ("version 1", "{'operation':'discover','version':1," + Id + "}"),
        ("empty request ID", "{'operation':'discover','version':2,'requestId':'00000000-0000-0000-0000-000000000000'}"),
        ("unknown operation", "{'operation':'reset'," + Head + "}"),
        ("unknown member", "{'operation':'discover'," + Head + ",'extra':1}"),
        ("missing version", "{'operation':'discover'," + Id + "}"),
        ("set spatial", "{'operation':'setSpatial'," + Head + ",'endpoint':0,'enabled':true}"),
        ("set spatial without enabled", "{'operation':'setSpatial'," + Head + ",'endpoint':0}"),
        ("set equalizer", "{'operation':'setEqualizer'," + Head + ",'endpoint':1,'enabled':false}"),
        ("select a preset with seven speaker gains",
            "{'operation':'selectPreset'," + Head + ",'endpoint':0,'presetId':'game','gainsDb':[0,1,2,3,4,5,6]}"),
        ("select a preset with ten gains",
            "{'operation':'selectPreset'," + Head + ",'endpoint':1,'presetId':'custom','gainsDb':[0,0,0,0,0,0,0,0,0,-12]}"),
        ("select a preset with seven headphone gains",
            "{'operation':'selectPreset'," + Head + ",'endpoint':1,'presetId':'game','gainsDb':[0,1,2,3,4,5,6]}"),
        ("select a gain out of range",
            "{'operation':'selectPreset'," + Head + ",'endpoint':0,'presetId':'game','gainsDb':[0,1,2,3,4,5,12.5]}"),
        ("select an unknown preset",
            "{'operation':'selectPreset'," + Head + ",'endpoint':0,'presetId':'podcast','gainsDb':[0,1,2,3,4,5,6]}"),
        ("select a null preset",
            "{'operation':'selectPreset'," + Head + ",'endpoint':0,'presetId':null,'gainsDb':[0,1,2,3,4,5,6]}"),
        ("select null gains", "{'operation':'selectPreset'," + Head + ",'endpoint':0,'presetId':'game','gainsDb':null}"),
        ("enable voice clarity at 40",
            "{'operation':'setEnhancement'," + Head + ",'endpoint':1,'kind':1,'enabled':true,'levelPercent':40}"),
        ("enable normalization without a level",
            "{'operation':'setEnhancement'," + Head + ",'endpoint':0,'kind':0,'enabled':true,'levelPercent':null}"),
        ("disable with a level",
            "{'operation':'setEnhancement'," + Head + ",'endpoint':0,'kind':0,'enabled':false,'levelPercent':10}"),
        ("normalization on headphones",
            "{'operation':'setEnhancement'," + Head + ",'endpoint':1,'kind':0,'enabled':false,'levelPercent':null}"),
        ("a level above 100",
            "{'operation':'setEnhancement'," + Head + ",'endpoint':0,'kind':1,'enabled':true,'levelPercent':101}"),
        ("enhancement without a level member",
            "{'operation':'setEnhancement'," + Head + ",'endpoint':0,'kind':1,'enabled':true}"),
        ("an undefined enhancement",
            "{'operation':'setEnhancement'," + Head + ",'endpoint':0,'kind':2,'enabled':true,'levelPercent':null}"),
        ("apply an application profile",
            "{'operation':'applyApplicationProfile'," + Head + ",'endpoint':0,'executableName':'r5apex.exe','mode':0}"),
        ("an upper-case executable",
            "{'operation':'applyApplicationProfile'," + Head + ",'endpoint':0,'executableName':'R5apex.exe','mode':0}"),
        ("an executable with a path",
            "{'operation':'applyApplicationProfile'," + Head + ",'endpoint':0,'executableName':'games/r5apex.exe','mode':1}"),
        ("not an executable",
            "{'operation':'applyApplicationProfile'," + Head + ",'endpoint':0,'executableName':'r5apex','mode':1}"),
        ("an undefined mode",
            "{'operation':'applyApplicationProfile'," + Head + ",'endpoint':0,'executableName':'r5apex.exe','mode':2}"),
    ];

    private static string Response(string status, string availability, string error, string state) =>
        "{'version':2," + Id + ",'status':" + status + ",'availability':" + availability
        + ",'error':" + error + ",'state':" + state + "}";

    private static readonly (string Case, string Body)[] Responses =
    [
        ("discovered", Response("0", "4", "null", "null")),
        ("discovered read-only", Response("0", "5", "null", "null")),
        ("success while unsupported without state", Response("0", "1", "null", "null")),
        ("success with state", Response("0", "5", "null", Speakers)),
        ("success with state while unsupported", Response("0", "1", "null", Speakers)),
        ("success with an error", Response("0", "4", "'x'", "null")),
        ("unavailable", Response("1", "2", "'The THX helper could not be started.'", "null")),
        ("unavailable without an error", Response("1", "2", "null", "null")),
        ("an untrimmed error", Response("2", "4", "' x'", "null")),
        ("a failure with state", Response("2", "4", "'x'", Speakers)),
        ("headphones", Response("0", "4", "null", Headphones)),
        ("normalization on headphones", Response("0", "4", "null",
            Headphones.Replace("'soundNormalization':null", "'soundNormalization':{'enabled':false,'levelPercent':0}"))),
        ("a selected preset outside the list", Response("0", "4", "null",
            Speakers.Replace("'selectedPresetId':'music'", "'selectedPresetId':'movie'"))),
        ("duplicate presets", Response("0", "4", "null",
            Speakers.Replace("{'id':'custom','name':'Custom'}", "{'id':'game','name':'Game'}"))),
        ("six speaker bands", Response("0", "4", "null",
            Speakers.Replace(",{'frequencyHz':16000,'gainDb':0}", ""))),
        ("a band gain out of range", Response("0", "4", "null",
            Speakers.Replace("'gainDb':-2", "'gainDb':-13"))),
        ("a level above 100", Response("0", "4", "null",
            Speakers.Replace("'levelPercent':35", "'levelPercent':101"))),
        ("a catalog entry without a mode", Response("0", "4", "null",
            Speakers.Replace("'supportsImmersive':true", "'supportsImmersive':false"))),
        ("an undefined availability", Response("0", "7", "null", "null")),
        ("a discovery with a base-audio proof", WithProof(Response("1", "2", "'x'", "null"), true, false, true, "'Install.'")),
        ("a ready base-audio proof", WithProof(Response("0", "4", "null", "null"), true, true, false, "'Ready.'")),
        ("a null base-audio proof", Response("0", "4", "null", "null")[..^1] + ",'baseAudio':null}"),
        ("a base-audio proof with state", WithProof(Response("0", "5", "null", Speakers), true, false, false, "'x'")),
        ("a ready proof without the exact root", WithProof(Response("0", "4", "null", "null"), false, true, false, "'x'")),
        ("an installable proof without the exact root", WithProof(Response("0", "4", "null", "null"), false, false, true, "'x'")),
        ("a ready and installable proof", WithProof(Response("0", "4", "null", "null"), true, true, true, "'x'")),
        ("an untrimmed proof detail", WithProof(Response("0", "4", "null", "null"), true, false, false, "' x'")),
        ("an empty proof detail", WithProof(Response("0", "4", "null", "null"), true, false, false, "''")),
        ("a proof detail of 1024 characters",
            WithProof(Response("0", "4", "null", "null"), true, false, false, "'" + new string('x', 1024) + "'")),
        ("a proof detail of 1025 characters",
            WithProof(Response("0", "4", "null", "null"), true, false, false, "'" + new string('x', 1025) + "'")),
    ];

    private static string WithProof(string response, bool exactRoot, bool ready, bool canInstall, string detail) =>
        response[..^1] + ",'baseAudio':{'exactRoot':" + Bool(exactRoot) + ",'ready':" + Bool(ready)
        + ",'canInstall':" + Bool(canInstall) + ",'detail':" + detail + "}}";

    private static string Bool(bool value) => value ? "true" : "false";

    private sealed record Step(string Request, string? Admission = null, string? Worker = null);

    private static Step Discover(string admission) => new("{'operation':'discover'," + Head + "}", admission);

    private static Step Read(int endpoint, string worker) =>
        new("{'operation':'read'," + Head + ",'endpoint':" + endpoint + "}", Worker: worker);

    private static Step Connect(int endpoint, string? worker = null) =>
        new("{'operation':'connect'," + Head + ",'endpoint':" + endpoint + "}", Worker: worker);

    private static Step Spatial(bool enabled, string? worker = null) =>
        new("{'operation':'setSpatial'," + Head + ",'endpoint':0,'enabled':" + (enabled ? "true" : "false") + "}",
            Worker: worker);

    private static Step HeadphonesClarity(string? worker = null) =>
        new("{'operation':'setEnhancement'," + Head + ",'endpoint':1,'kind':1,'enabled':true,'levelPercent':35}",
            Worker: worker);

    private static string Result(int status, int availability, string? error, string? state) =>
        "{'status':" + status + ",'availability':" + availability + ",'error':"
        + (error is null ? "null" : "'" + error + "'") + ",'state':" + (state ?? "null") + "}";

    private static readonly string ReadSpeakers = Result(0, 4, null, Speakers);
    private const string WriteValidation = "This THX stack requires model-specific write validation.";

    private static readonly (string Case, Step[] Steps)[] Dispatch =
    [
        ("discovery is admission only", [
            Discover("{'availability':4,'error':null,'model':'RZ09-0581'}"),
            Discover("{'availability':5,'error':null,'model':'RZ09-0528'}"),
            Discover("{'availability':1,'error':'The exact Razer model could not be verified.','model':null}"),
            Discover("{'availability':3,'error':'Razer Synapse is active.','model':'RZ09-0530'}"),
            Discover("{'availability':4,'error':null,'model':null}"),
            Discover("{'availability':6,'error':'Legacy.','model':'RZ09-0482'}"),
        ]),
        ("a read confirms and a mutation reaches the worker", [
            Read(0, ReadSpeakers),
            Spatial(true, Result(1, 5, WriteValidation, null)),
            Spatial(true),
        ]),
        ("a mutation before any read", [Spatial(true)]),
        ("a read of the other endpoint does not confirm", [
            Read(1, ReadSpeakers),
            Spatial(true),
        ]),
        ("an indeterminate read is a failure", [
            Read(0, Result(3, 4, null, null)),
            Read(0, Result(2, 4, "The THX service is not ready.", null)),
        ]),
        ("an unavailable read clears both endpoints", [
            Read(0, ReadSpeakers),
            Read(1, Result(0, 4, null, Headphones)),
            Read(1, Result(1, 2, "A previous THX helper has not exited. THX audio remains blocked.", null)),
            Spatial(true),
        ]),
        ("a failed read keeps the other endpoint", [
            Read(0, ReadSpeakers),
            Read(1, Result(2, 4, "The THX helper timed out while reading state.", null)),
            Spatial(false, Result(2, 4, null, null)),
        ]),
        ("the dispatcher's own mutation checks", [
            Read(0, ReadSpeakers),
            Read(1, Result(0, 5, null, Headphones)),
            new("{'operation':'setEqualizer'," + Head + ",'endpoint':1,'enabled':true}"),
            new("{'operation':'selectPreset'," + Head + ",'endpoint':0,'presetId':'movie','gainsDb':[0,0,0,0,0,0,0]}"),
            new("{'operation':'applyApplicationProfile'," + Head + ",'endpoint':0,'executableName':'r5apex.exe','mode':1}"),
            new("{'operation':'applyApplicationProfile'," + Head + ",'endpoint':1,'executableName':'r5apex.exe','mode':0}"),
            new("{'operation':'setEnhancement'," + Head + ",'endpoint':0,'kind':1,'enabled':true,'levelPercent':35}",
                Worker: Result(0, 4, null, Speakers)),
        ]),
        ("a confirmed mutation keeps the read's Windows effects", [
            Read(0, ReadSpeakers),
            Spatial(true, Result(0, 4, null, Speakers.Replace("'spatialEnabled':false", "'spatialEnabled':true")
                .Replace("'systemEffectsDisabled':true", "'systemEffectsDisabled':null"))),
            new("{'operation':'applyApplicationProfile'," + Head + ",'endpoint':0,'executableName':'r5apex.exe','mode':0}",
                Worker: Result(0, 4, null, SpeakersSpatial)),
            new("{'operation':'selectPreset'," + Head + ",'endpoint':0,'presetId':'game','gainsDb':[0,1.5,0,0,-2,0,0]}",
                Worker: Result(0, 4, null, Speakers.Replace("'selectedPresetId':'music'", "'selectedPresetId':'game'"))),
        ]),
        ("an unconfirmed mutation pauses until an explicit read", [
            Read(0, ReadSpeakers),
            Spatial(true, Result(0, 4, null, Speakers)),
            Spatial(true),
            Connect(0),
            Read(0, ReadSpeakers),
            Connect(0, ReadSpeakers),
            Spatial(false, Result(3, 4, null, null)),
            Connect(1),
        ]),
        ("a failed mutation keeps its error or a default", [
            Read(0, ReadSpeakers),
            Spatial(true, Result(2, 4, null, null)),
            Read(0, ReadSpeakers),
            Spatial(true, Result(2, 5, "The THX mutation was not acknowledged.", null)),
        ]),
        ("every operation is sent as its typed helper request and confirmed", [
            Read(0, ReadSpeakers),
            new("{'operation':'setEqualizer'," + Head + ",'endpoint':0,'enabled':false}",
                Worker: Result(0, 4, null, Speakers.Replace("'equalizerEnabled':true", "'equalizerEnabled':false"))),
            new("{'operation':'selectPreset'," + Head + ",'endpoint':0,'presetId':'game','gainsDb':[0,1.5,0,0,-2,0,0]}",
                Worker: Result(0, 4, null, Speakers.Replace("'selectedPresetId':'music'", "'selectedPresetId':'game'"))),
            new("{'operation':'setEnhancement'," + Head + ",'endpoint':0,'kind':0,'enabled':true,'levelPercent':55}",
                Worker: Result(0, 4, null, Speakers.Replace(
                    "'soundNormalization':{'enabled':false,", "'soundNormalization':{'enabled':true,"))),
            new("{'operation':'setEnhancement'," + Head + ",'endpoint':0,'kind':1,'enabled':false,'levelPercent':null}",
                Worker: Result(0, 4, null, Speakers.Replace(
                    "'voiceClarity':{'enabled':true,", "'voiceClarity':{'enabled':false,"))),
            new("{'operation':'applyApplicationProfile'," + Head + ",'endpoint':0,'executableName':'r5apex.exe','mode':0}",
                Worker: Result(0, 4, null, SpeakersSpatial)),
            Spatial(false, Result(0, 4, null, Speakers)),
        ]),
        ("a readback that does not match pauses until an explicit read", [
            Read(0, ReadSpeakers),
            Read(1, Result(0, 4, null, Headphones)),
            new("{'operation':'setEqualizer'," + Head + ",'endpoint':0,'enabled':false}", Worker: ReadSpeakers),
            HeadphonesClarity(),
            Connect(1),
            Read(0, ReadSpeakers),
            HeadphonesClarity(Result(0, 4, null, Headphones.Replace(
                "'voiceClarity':{'enabled':false,'levelPercent':0}", "'voiceClarity':{'enabled':true,'levelPercent':35}"))),
        ]),
        ("a readback of the other endpoint is indeterminate", [
            Read(0, ReadSpeakers),
            Spatial(true, Result(0, 4, null, Headphones)),
            Spatial(true),
        ]),
        ("a failed write keeps the other endpoint", [
            Read(0, ReadSpeakers),
            Read(1, Result(0, 4, null, Headphones)),
            Spatial(true, Result(2, 4, "The THX service is not ready.", null)),
            HeadphonesClarity(Result(2, 4, "The preset ID was not returned by the current THX device.", null)),
            Spatial(true),
        ]),
        ("an unavailable write clears both endpoints", [
            Read(0, ReadSpeakers),
            Read(1, Result(0, 4, null, Headphones)),
            Spatial(true, Result(1, 2,
                "The THX device or driver stack identity changed. Connect again before controlling audio.", null)),
            HeadphonesClarity(),
        ]),
        ("a read-only refusal of a write clears both endpoints", [
            Read(0, ReadSpeakers),
            Read(1, Result(0, 4, null, Headphones)),
            Spatial(true, Result(1, 5, WriteValidation, null)),
            HeadphonesClarity(),
        ]),
        ("a write after Connect only reaches the worker", [
            Connect(0, ReadSpeakers),
            Spatial(true, Result(0, 4, null, Speakers.Replace("'spatialEnabled':false", "'spatialEnabled':true"))),
        ]),
        ("an indeterminate write keeps the helper's error until an explicit read", [
            Read(0, ReadSpeakers),
            Spatial(true, Result(3, 4, "The THX helper timed out after a possible mutation. Read state before retrying.", null)),
            Spatial(true),
            Connect(0),
            Read(0, ReadSpeakers),
            Spatial(true, Result(0, 4, null, Speakers.Replace("'spatialEnabled':false", "'spatialEnabled':true"))),
        ]),
        ("an unconfirmed helper exit after a write clears both and pauses", [
            Read(0, ReadSpeakers),
            Read(1, Result(0, 4, null, Headphones)),
            Spatial(true, Result(3, 2, "The THX helper exit could not be confirmed. THX audio remains blocked.", null)),
            Read(0, Result(1, 2, "A previous THX helper has not exited. THX audio remains blocked.", null)),
            HeadphonesClarity(),
            Read(1, Result(0, 4, null, Headphones)),
            HeadphonesClarity(Result(2, 4, "The THX service is not ready.", null)),
        ]),
        ("the legacy backend exposes only the spatial switch", [
            Discover("{'availability':4,'error':null,'model':'RZ09-0483'}"),
            Read(0, Result(0, 4, null, LegacySpeakers)),
            new("{'operation':'setEqualizer'," + Head + ",'endpoint':0,'enabled':true}"),
            new("{'operation':'selectPreset'," + Head + ",'endpoint':0,'presetId':'game','gainsDb':[0,0,0,0,0,0,0]}"),
            new("{'operation':'applyApplicationProfile'," + Head + ",'endpoint':0,'executableName':'r5apex.exe','mode':0}"),
            Spatial(true, Result(0, 4, null, LegacySpeakers.Replace("'spatialEnabled':false", "'spatialEnabled':true"))),
            new("{'operation':'setEnhancement'," + Head + ",'endpoint':0,'kind':1,'enabled':true,'levelPercent':35}",
                Worker: Result(2, 4, "Only spatial audio control is admitted for this THX version.", null)),
            Spatial(false),
            Read(0, Result(0, 4, null, LegacySpeakers.Replace("'spatialEnabled':false", "'spatialEnabled':true"))),
            Spatial(false, Result(3, 4, "Legacy THX settings could not be confirmed: COMException.", null)),
            Connect(0),
            Read(0, Result(0, 4, null, LegacySpeakers)),
        ]),
    ];

    [Fact]
    public async Task NativeSessionAudioVectors_MatchTheManagedCodecAndDispatcher()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        var observed = new JsonObject
        {
            ["comment"] = Comment,
            ["requests"] = new JsonArray(await Task.WhenAll(Requests.Select(async row => (JsonNode)new JsonObject
            {
                ["case"] = row.Case,
                ["body"] = Json(row.Body),
                ["valid"] = await AcceptsAsync(Json(row.Body), SessionAudioIpcCodec.ReadRequestAsync),
            }))),
            ["responses"] = new JsonArray(await Task.WhenAll(Responses.Select(async row => (JsonNode)new JsonObject
            {
                ["case"] = row.Case,
                ["body"] = Json(row.Body),
                ["valid"] = await AcceptsAsync(Json(row.Body), SessionAudioIpcCodec.ReadResponseAsync),
            }))),
            ["dispatch"] = new JsonArray(await Task.WhenAll(Dispatch.Select(async row => (JsonNode)new JsonObject
            {
                ["case"] = row.Case,
                ["steps"] = await RecordAsync(row.Steps),
            }))),
        };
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
            "The committed session-audio-vectors.json differs from the managed codec and dispatcher.");
    }

    private static string Json(string singleQuoted) => singleQuoted.Replace('\'', '"');

    private static async Task<bool> AcceptsAsync<T>(string body, Func<Stream, CancellationToken, Task<T>> read)
    {
        byte[] payload = Encoding.UTF8.GetBytes(body);
        var stream = new MemoryStream();
        stream.Write(BitConverter.GetBytes(payload.Length));
        stream.Write(payload);
        stream.Position = 0;
        try
        {
            await read(stream, CancellationToken.None);
            return true;
        }
        catch (Exception exception) when (exception is InvalidDataException or JsonException
            or NotSupportedException or ArgumentException or EndOfStreamException)
        {
            return false;
        }
    }

    private static async Task<JsonArray> RecordAsync(Step[] steps)
    {
        var admission = new ScriptedAdmission();
        var worker = new ScriptedWorker();
        var dispatcher = new SessionAudioRequestDispatcher(admission, worker);
        var recorded = new JsonArray();
        foreach (Step step in steps)
        {
            string body = Json(step.Request);
            admission.Next = step.Admission is null ? null : JsonNode.Parse(Json(step.Admission));
            worker.Next = step.Worker is null ? null : JsonNode.Parse(Json(step.Worker));
            worker.Requests.Clear();
            var input = new MemoryStream();
            byte[] payload = Encoding.UTF8.GetBytes(body);
            input.Write(BitConverter.GetBytes(payload.Length));
            input.Write(payload);
            input.Position = 0;
            SessionAudioRequest request = await SessionAudioIpcCodec.ReadRequestAsync(input);
            SessionAudioResponse response = await dispatcher.DispatchAsync(request, CancellationToken.None);
            var frame = new MemoryStream();
            string? reply = null;
            try
            {
                await SessionAudioIpcCodec.WriteResponseAsync(frame, response);
                reply = Encoding.UTF8.GetString(frame.ToArray(), 4, (int)frame.Length - 4);
            }
            catch (InvalidDataException)
            {
                // The server fails the write and closes the connection without a reply.
            }
            recorded.Add(new JsonObject
            {
                ["request"] = body,
                ["admission"] = step.Admission is null ? null : JsonNode.Parse(Json(step.Admission)),
                ["worker"] = step.Worker is null ? null : JsonNode.Parse(Json(step.Worker)),
                ["response"] = reply,
                ["workerRequests"] = new JsonArray(worker.Requests.Select(value => (JsonNode)value).ToArray()),
            });
        }
        return recorded;
    }

    private sealed class ScriptedAdmission : IThxAudioAdmissionSource
    {
        public JsonNode? Next { get; set; }

        public ThxAudioAdmission Check()
        {
            JsonNode value = Next ?? throw new InvalidOperationException("Admission was not scripted.");
            string? model = (string?)value["model"];
            ThxAudioCompatibilityProfile? profile = ThxAudioCompatibility.Profiles
                .SingleOrDefault(candidate => candidate.ModelNumber == model);
            return new ThxAudioAdmission((ThxAudioAvailability)(int)value["availability"]!, (string?)value["error"])
            {
                ProductId = profile?.ProductId,
                ModelNumber = profile?.ModelNumber,
            };
        }
    }

    private sealed class ScriptedWorker : IThxAudioWorker
    {
        public JsonNode? Next { get; set; }

        public List<string> Requests { get; } = [];

        public Task<ThxAudioWorkerResult> ExecuteAsync(
            ThxAudioHelperRequest request,
            CancellationToken cancellationToken)
        {
            Requests.Add(JsonSerializer.Serialize(request, Options));
            JsonNode value = Next ?? throw new InvalidOperationException("The worker was not scripted.");
            Next = null;
            JsonNode? state = value["state"];
            return Task.FromResult(new ThxAudioWorkerResult(
                (ThxAudioOperationStatus)(int)value["status"]!,
                (ThxAudioAvailability)(int)value["availability"]!,
                (string?)value["error"],
                state is null ? null : state.Deserialize<ThxAudioState>(Options)));
        }
    }
}
