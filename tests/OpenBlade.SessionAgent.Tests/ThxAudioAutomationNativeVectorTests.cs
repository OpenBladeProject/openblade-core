using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;
using OpenBlade.Contracts;
using OpenBlade.Session;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's THX application profiles (agent-thx-audio-v1) are
// pinned against the production managed automation. statuses replays wire
// statuses through IpcMessageCodec into a ready ThxAudioAutomationCoordinator;
// coordinator drives the real coordinator over a scripted controller;
// controller drives the real SessionThxAudioAutomationController over a
// scripted dispatch and session; operations wires the real dispatcher,
// coordinator and controller as Program.cs does, over a scripted worker;
// outputs records WindowsThxActiveOutput.Classify and preferences
// UiPreferenceStore.LoadAsync. The Rust tests in
// session_native/thx_audio/automation replay every row. Regenerate with
// OPENBLADE_REGENERATE_THX_AUTOMATION_VECTORS set to the output directory.
public sealed class ThxAudioAutomationNativeVectorTests
{
    private const string FileName = "thx-audio-automation-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_THX_AUTOMATION_VECTORS";
    private const string Comment =
        "Recorded by ThxAudioAutomationNativeVectorTests; regenerate with OPENBLADE_REGENERATE_THX_AUTOMATION_VECTORS "
        + "set to this directory. settings: named thxAudio members as the Service status writes them. statuses: "
        + "wire holds the status members the automation reads (the capabilities and firmware members whole, and "
        + "each power profile's thxAudio); the coordinator is ready for game.exe on the speakers, and applied is "
        + "the target it applied, or null. coordinator: each step is integration, foreground, settings (an "
        + "admitted plugged-in status with these settings, or null for none), unavailable, manual or reset; "
        + "each application takes the next results entry (default Succeeded); after each step the coordinator "
        + "is idle and the record lists the targets applied during it and whether it is paused. controller: one "
        + "application of a target; sessions, integrations and outputs are consumed in order by the session "
        + "checks (defaults true, true and the target's endpoint; 'throw' fails the output read); each dispatch "
        + "takes the next responses entry ('throw' fails it, 'cancel' cancels the application first); requests "
        + "are the request frames sent, with the fixed request ID. operations: one dispatcher, coordinator and "
        + "controller wired as Program.cs wires them, an active session whose output is the foreground endpoint "
        + "and whose preference is the integration step; request steps are explicit requests and automatic steps "
        + "requests the automation sends through the dispatcher it holds, each answered by the next worker "
        + "entry, and each step records the reply, the helper lines the worker received and "
        + "whether automation is paused. outputs: Classify(name, container). preferences: the content of "
        + "preferences.json (null for none, bom for a UTF-8 byte order mark, PAD for a mebibyte of x) and the integration preference "
        + "the controller reads.";

    private static readonly JsonSerializerOptions Options = new(JsonSerializerDefaults.Web)
    {
        RespectRequiredConstructorParameters = true,
        UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
    };

    private const string RequestId = "0f8fad5b-d9cb-469f-a165-70867728950e";
    private const string Head = "'version':2,'requestId':'" + RequestId + "'";

    private static readonly string[] Members =
    [
        "deviceVerified", "writesBlocked", "controlAccess", "potentialControllers", "controllerDetectionWarning",
        "capabilities", "firmware", "observationReason", "activePowerSource",
    ];

    private static readonly string[] ProfileNames = ["pluggedIn", "battery", "usbC"];

    private static ThxAudioEndpointSettings EndpointSettings(
        int bands,
        bool normalization,
        bool spatial,
        bool equalizer,
        ThxEqualizerPreset preset,
        ThxAudioEnhancementSettings voice)
    {
        double[] Curve(double gain) => Enumerable.Repeat(gain, bands).ToArray();
        return new(spatial, equalizer, preset, new(Curve(1), Curve(2), Curve(0), Curve(-1.5), Curve(3)), voice,
            normalization ? new(false, 55) : null);
    }

    private static readonly ThxAudioProfileSettings Base = new(
        true,
        EndpointSettings(7, true, false, true, ThxEqualizerPreset.Music, new(true, 35)),
        EndpointSettings(10, false, true, false, ThxEqualizerPreset.Game, new(false, 0)),
        [
            new ThxApplicationAudioRule("Game.exe", ThxApplicationAudioOutput.Movie),
            new ThxApplicationAudioRule("r5apex.exe", ThxApplicationAudioOutput.Immersive),
            new ThxApplicationAudioRule("valorant.exe", ThxApplicationAudioOutput.Competitive),
            new ThxApplicationAudioRule("voice.exe", ThxApplicationAudioOutput.Voice),
        ]);

    private static readonly (string Name, ThxAudioProfileSettings Settings)[] Settings =
    [
        ("base", Base),
        ("routingOff", Base with { ApplicationRoutingEnabled = false }),
        ("louderClarity", Base with
        {
            Speakers = Base.Speakers with { VoiceClarity = new(true, 60) },
        }),
        ("normalizing", Base with
        {
            Speakers = Base.Speakers with { SoundNormalization = new(true, 40), SpatialEnabled = true },
        }),
        ("noRules", Base with { ApplicationRules = [] }),
        ("spatialSpeakers", Base with { Speakers = Base.Speakers with { SpatialEnabled = true } }),
        // A rule whose name equals another only ignoring ordinal case: the final sigma
        // U+03C2 and the sigma U+03C3 both fold to U+03A3.
        ("foldedRule", Base with
        {
            ApplicationRules = [new ThxApplicationAudioRule("\u03c3.exe", ThxApplicationAudioOutput.Immersive)],
        }),
    ];

    private static ThxAudioProfileSettings Named(string name) => Settings.Single(row => row.Name == name).Settings;

    private static string? NameOf(ThxAudioProfileSettings settings) =>
        Settings.FirstOrDefault(row => row.Settings.Equals(settings)).Name;

    // Readback states, as the helper reports them.
    private const string Bands7 =
        "[{'frequencyHz':250,'gainDb':0},{'frequencyHz':500,'gainDb':0},{'frequencyHz':1000,'gainDb':0},"
        + "{'frequencyHz':2000,'gainDb':0},{'frequencyHz':4000,'gainDb':0},{'frequencyHz':8000,'gainDb':0},"
        + "{'frequencyHz':16000,'gainDb':0}]";

    private const string MovieBands7 =
        "[{'frequencyHz':250,'gainDb':2},{'frequencyHz':500,'gainDb':2},{'frequencyHz':1000,'gainDb':2},"
        + "{'frequencyHz':2000,'gainDb':2},{'frequencyHz':4000,'gainDb':2},{'frequencyHz':8000,'gainDb':2},"
        + "{'frequencyHz':16000,'gainDb':2}]";

    private const string Presets =
        "[{'id':'game','name':'Game'},{'id':'movie','name':'Movie'},{'id':'music','name':'Music'},"
        + "{'id':'voice','name':'Voice'},{'id':'custom','name':'Custom'}]";

    private const string Catalog =
        "[{'executableName':'r5apex.exe','supportsImmersive':true,'supportsCompetitive':false},"
        + "{'executableName':'valorant.exe','supportsImmersive':true,'supportsCompetitive':false}]";

    private static string SpeakerState(
        bool spatial = false,
        string preset = "music",
        string bands = Bands7,
        string voice = "{'enabled':true,'levelPercent':35}",
        string? normalization = "{'enabled':false,'levelPercent':55}",
        string presets = Presets,
        int endpoint = 0) =>
        "{'endpoint':" + endpoint + ",'spatialEnabled':" + (spatial ? "true" : "false")
        + ",'equalizerEnabled':true,'selectedPresetId':'" + preset + "','presets':" + presets
        + ",'equalizer':0,'selectedNativeProfileId':null,'equalizerBands':" + bands
        + ",'factoryPresetCurves':[],'soundNormalization':" + (normalization ?? "null")
        + ",'voiceClarity':" + voice + ",'applicationProfiles':0,'applicationProfileCatalog':" + Catalog
        + ",'applicationAutomationPaused':false,'systemEffectsDisabled':null}";

    private static readonly string Speakers = SpeakerState();
    private static readonly string SpeakersMovie = SpeakerState(spatial: true, preset: "movie", bands: MovieBands7);

    private static string Ok(string state) => "{'status':0,'availability':4,'error':null,'state':" + state + "}";

    private static string Result(int status, int availability, string? error) =>
        "{'status':" + status + ",'availability':" + availability + ",'error':"
        + (error is null ? "null" : "'" + error + "'") + ",'state':null}";

    private sealed record ControllerCase(
        string Name,
        string Settings,
        string Executable,
        int Endpoint,
        string[] Responses,
        string? Sessions = null,
        string? Integrations = null,
        string? Outputs = null);

    private static readonly ControllerCase[] Controllers =
    [
        new("already applied reads only", "base", "notepad.exe", 0, [Ok(Speakers)]),
        new("a preset rule selects, then spatial", "base", "game.exe", 0,
            [Ok(Speakers), Ok(SpeakerState(preset: "movie", bands: MovieBands7)), Ok(SpeakersMovie)]),
        new("an applied rule reads only", "base", "GAME.EXE", 0, [Ok(SpeakersMovie)]),
        new("a selected preset with other gains selects it again", "base", "game.exe", 0,
            [Ok(SpeakerState(spatial: true, preset: "movie")), Ok(SpeakersMovie)]),
        new("matching gains under another preset select it", "base", "game.exe", 0,
            [Ok(SpeakerState(spatial: true, bands: MovieBands7)), Ok(SpeakersMovie)]),
        new("a catalog entry matches its rule ignoring case", "foldedRule", "\u03c2.exe", 0,
            [Ok(Speakers.Replace("r5apex.exe", "\u03c2.exe")), Ok(SpeakerState(spatial: true))]),
        new("an immersive rule applies the profile", "base", "r5apex.exe", 0,
            [Ok(Speakers), Ok(SpeakerState(spatial: true))]),
        new("an unsupported competitive rule", "base", "valorant.exe", 0, [Ok(Speakers)]),
        new("an advertised rule missing from the catalog", "base", "r5apex.exe", 0,
            [Ok(Speakers.Replace("r5apex.exe", "apex.exe"))]),
        new("a preset missing from the presets", "base", "voice.exe", 0,
            [Ok(SpeakerState(presets: "[{'id':'music','name':'Music'}]"))]),
        new("no voice clarity readback", "base", "notepad.exe", 0, [Ok(SpeakerState(voice: "null"))]),
        new("no normalization readback on the speakers", "base", "notepad.exe", 0,
            [Ok(SpeakerState(normalization: null))]),
        new("clarity and normalization follow the settings", "normalizing", "notepad.exe", 0,
            [Ok(Speakers), Ok(SpeakerState(spatial: true)),
                Ok(SpeakerState(spatial: true, normalization: "{'enabled':true,'levelPercent':40}"))]),
        new("a disabled enhancement ignores its level", "base", "notepad.exe", 0,
            [Ok(SpeakerState(voice: "{'enabled':true,'levelPercent':35}", normalization: "{'enabled':false,'levelPercent':10}"))]),
        new("a changed clarity level", "louderClarity", "notepad.exe", 0,
            [Ok(Speakers), Ok(SpeakerState(voice: "{'enabled':true,'levelPercent':60}"))]),
        new("headphones select, switch the equalizer and disable clarity", "base", "notepad.exe", 1,
            [Ok(SpeakerState(endpoint: 1, normalization: null, bands: "[]")),
                Ok(SpeakerState(endpoint: 1, normalization: null, preset: "game", bands: "[]")),
                Ok(SpeakerState(endpoint: 1, normalization: null, preset: "game", bands: "[]", spatial: true)),
                Ok(SpeakerState(endpoint: 1, normalization: null, preset: "game", bands: "[]", spatial: true)
                    .Replace("'equalizerEnabled':true", "'equalizerEnabled':false")),
                Ok(SpeakerState(endpoint: 1, normalization: null, preset: "game", bands: "[]", spatial: true,
                    voice: "{'enabled':false,'levelPercent':35}")
                    .Replace("'equalizerEnabled':true", "'equalizerEnabled':false"))]),
        new("routing disabled", "routingOff", "game.exe", 0, []),
        new("an unconfirmed read keeps its status", "base", "game.exe", 0,
            [Result(2, 4, "The THX helper timed out while reading state.")]),
        new("a read paused by an uncertain write", "base", "game.exe", 0,
            [Result(1, 4, "Read THX state before changing it.")]),
        new("a read of another endpoint fails", "base", "game.exe", 0, [Ok(SpeakerState(endpoint: 1))]),
        new("a read without state fails", "base", "game.exe", 0, ["{'status':0,'availability':4,'error':null,'state':null}"]),
        new("a refused first write keeps its status", "base", "game.exe", 0,
            [Ok(Speakers), Result(1, 4, "Read THX state before changing it.")]),
        new("a write without readback is indeterminate", "base", "game.exe", 0,
            [Ok(Speakers), "{'status':0,'availability':4,'error':null,'state':null}"]),
        new("a write confirmed on another endpoint is indeterminate", "base", "game.exe", 0,
            [Ok(Speakers), Ok(SpeakerState(endpoint: 1, preset: "movie", bands: MovieBands7))]),
        new("a later refusal after a write is indeterminate", "base", "game.exe", 0,
            [Ok(Speakers), Ok(SpeakerState(preset: "movie", bands: MovieBands7)), Result(2, 4, null)]),
        new("a failing dispatch before a write fails", "base", "game.exe", 0, ["throw"]),
        new("a failing dispatch after a write is indeterminate", "base", "game.exe", 0, [Ok(Speakers), "throw"]),
        new("cancellation before a write fails", "base", "game.exe", 0, ["cancel"]),
        new("cancellation during a write is indeterminate", "base", "game.exe", 0, [Ok(Speakers), "cancel"]),
        new("an inactive session before the read", "base", "game.exe", 0, [], Sessions: "[false]"),
        new("the session ends between checks", "base", "game.exe", 0, [], Sessions: "[true,false]"),
        new("the preference withdrawn before the read", "base", "game.exe", 0, [], Integrations: "[false]"),
        new("the preference withdrawn before a write", "base", "game.exe", 0, [Ok(Speakers)], Integrations: "[true,false]"),
        new("the preference withdrawn after a write", "base", "game.exe", 0,
            [Ok(Speakers), Ok(SpeakerState(preset: "movie", bands: MovieBands7))], Integrations: "[true,true,false]"),
        new("the output changes before a write", "base", "game.exe", 0, [Ok(Speakers)], Outputs: "[0,1]"),
        new("the output disappears before the read", "base", "game.exe", 0, [], Outputs: "[null]"),
        new("the output changes after a write", "base", "game.exe", 0,
            [Ok(Speakers), Ok(SpeakerState(preset: "movie", bands: MovieBands7))], Outputs: "[0,0,1]"),
        new("the output read fails before a write", "base", "game.exe", 0, [Ok(Speakers)], Outputs: "[0,'throw']"),
        new("the output read fails after a write", "base", "game.exe", 0,
            [Ok(Speakers), Ok(SpeakerState(preset: "movie", bands: MovieBands7))], Outputs: "[0,0,'throw']"),
    ];

    // Coordinator steps.
    private static string Integration(bool enabled) => "{'integration':" + (enabled ? "true" : "false") + "}";

    private static string Foreground(string? executable, int? endpoint) =>
        "{'foreground':{'executable':" + (executable is null ? "null" : "'" + executable + "'")
        + ",'endpoint':" + (endpoint?.ToString() ?? "null") + "}}";

    private static string SettingsStep(string? name) =>
        "{'settings':" + (name is null ? "null" : "'" + name + "'") + "}";

    private const string Unavailable = "{'unavailable':true}";
    private const string Manual = "{'manual':true}";
    private const string Reset = "{'reset':true}";

    private static readonly string[] Ready = [Integration(true), SettingsStep("base"), Foreground("game.exe", 0)];

    private static readonly (string Name, int[] Results, string[] Steps)[] Coordinators =
    [
        ("both opt-ins and a known output are required", [],
            [SettingsStep("base"), Foreground("game.exe", 0), Integration(true), Integration(false),
                Integration(true), Foreground(null, null), Foreground("game.exe", null), Foreground("game.exe", 1)]),
        ("routing disabled applies nothing", [],
            [Integration(true), SettingsStep("routingOff"), Foreground("game.exe", 0), SettingsStep("base")]),
        ("each foreground change applies its destination once", [],
            [.. Ready, Foreground("GAME.exe", 0), Foreground("r5apex.exe", 0), Foreground("notepad.exe", 0),
                Foreground("notepad.exe", 0), Foreground("notepad.exe", 1)]),
        ("a returned destination applies again", [],
            [.. Ready, Foreground("notepad.exe", 0), Foreground("game.exe", 0)]),
        ("an edited profile applies again", [],
            [.. Ready, SettingsStep("louderClarity"), SettingsStep("louderClarity"), SettingsStep("noRules")]),
        ("an unconfirmed status clears the destination", [],
            [.. Ready, Unavailable, SettingsStep("base"), SettingsStep(null), SettingsStep("base")]),
        ("names that do not normalize are unknown", [],
            [Integration(true), SettingsStep("base"), Foreground("game", 0), Foreground("  ", 0),
                Foreground("dir\\\\game.exe", 0), Foreground(" game.exe ", 0)]),
        ("failures are not retried", [1, 2],
            [.. Ready, SettingsStep("base"), Foreground("game.exe", 0), Foreground("notepad.exe", 0)]),
        ("an indeterminate application pauses until an explicit read", [3],
            [.. Ready, Foreground("notepad.exe", 0), SettingsStep("louderClarity"), Reset,
                Foreground("game.exe", 0)]),
        ("a manual operation pauses until an explicit read", [],
            [.. Ready, Manual, Foreground("notepad.exe", 0), Reset, Foreground("game.exe", 0)]),
        ("a cleared destination after a pause applies anew", [3],
            [.. Ready, Unavailable, Reset, SettingsStep("base")]),
        ("a reset without a destination resumes", [],
            [Integration(true), Manual, Reset, SettingsStep("base"), Foreground("game.exe", 0)]),
        ("another executable without a rule applies again", [],
            [.. Ready, Foreground("notepad.exe", 0), Foreground("calc.exe", 0)]),
        ("a rule matches its executable ignoring case", [],
            [Integration(true), SettingsStep("foldedRule"), Foreground("\u03c2.exe", 0)]),
    ];

    // Operations: explicit requests through the dispatcher.
    private const string Admission = "{'availability':4,'error':null,'model':'RZ09-0581'}";

    private static string Request(string body, params string[] workers) =>
        "{'request':" + body + ",'workers':[" + string.Join(",", workers) + "]}";

    private static string Workers(params string[] workers) => "{'workers':[" + string.Join(",", workers) + "]}";

    // A request the automation sends through the dispatcher it holds.
    private static string Automatic(string body, params string[] workers) =>
        "{'automatic':" + body + ",'workers':[" + string.Join(",", workers) + "]}";

    private static string ReadRequest(int endpoint) => "{'operation':'read'," + Head + ",'endpoint':" + endpoint + "}";

    private static string ConnectRequest(int endpoint) =>
        "{'operation':'connect'," + Head + ",'endpoint':" + endpoint + "}";

    private static string SpatialRequest(bool enabled) =>
        "{'operation':'setSpatial'," + Head + ",'endpoint':0,'enabled':" + (enabled ? "true" : "false") + "}";

    private static readonly string[] ApplyMovie =
    [
        Ok(Speakers), Ok(SpeakerState(preset: "movie", bands: MovieBands7)), Ok(SpeakersMovie),
    ];

    private static readonly (string Name, string[] Steps)[] Operations =
    [
        ("an automatic application reads then writes", [Workers(ApplyMovie), .. Ready]),
        ("an applied destination is not written", [Workers(Ok(SpeakersMovie)), .. Ready]),
        ("an indeterminate write pauses and an explicit read resumes without replay", [
            Workers(Ok(Speakers), Result(3, 4, "The THX helper timed out after a possible mutation. Read state before retrying.")),
            .. Ready,
            Foreground("notepad.exe", 0),
            Request(ReadRequest(0), Ok(Speakers)),
            Workers(ApplyMovie),
            Foreground("game.exe", 0)]),
        ("an explicit failed write pauses, and only a confirmed read resumes", [
            Request(ReadRequest(0), Ok(Speakers)),
            Request(SpatialRequest(true), Result(2, 4, "The THX service is not ready.")),
            Integration(true), SettingsStep("base"), Foreground("game.exe", 0),
            Request(ReadRequest(0), Result(2, 4, "The THX helper timed out while reading state.")),
            Request(ReadRequest(0), Ok(Speakers)),
            Workers(Ok(Speakers)),
            Foreground("notepad.exe", 0)]),
        ("an explicit confirmed write resumes", [
            Request(ReadRequest(0), Ok(Speakers)),
            Request(SpatialRequest(true), Ok(SpeakerState(spatial: true))),
            Workers(Ok(SpeakerState(spatial: true)), Ok(SpeakerState(spatial: false))),
            Integration(true), SettingsStep("base"), Foreground("notepad.exe", 0)]),
        ("an uncertain explicit write pauses until an explicit read, without replay", [
            Request(ReadRequest(0), Ok(Speakers)),
            Request(SpatialRequest(true), Result(3, 4, "The THX helper timed out after a possible mutation. Read state before retrying.")),
            Integration(true), SettingsStep("base"), Foreground("game.exe", 0),
            Request(ReadRequest(1), Ok(SpeakerState(endpoint: 1, normalization: null, bands: "[]"))),
            Workers(Ok(Speakers), Ok(SpeakerState(spatial: true))),
            Foreground("r5apex.exe", 0)]),
        ("a discovery does not pause", [
            Workers(Ok(SpeakersMovie)), .. Ready,
            Request("{'operation':'discover'," + Head + "}"),
            Workers(Ok(Speakers)), Foreground("notepad.exe", 0)]),
        ("a withdrawn preference applies nothing", [
            Integration(true), SettingsStep("base"), Integration(false), Foreground("game.exe", 0)]),
        ("an automatic read or connect is refused while an uncertain write pauses", [
            Request(ReadRequest(0), Ok(Speakers)),
            Request(SpatialRequest(true), Result(3, 4, "The THX helper timed out after a possible mutation. Read state before retrying.")),
            Automatic(ReadRequest(0)),
            Automatic(ConnectRequest(0)),
            Request(ReadRequest(0), Ok(Speakers)),
            Automatic(ReadRequest(0), Ok(Speakers))]),
        ("connect, discovery and a read without a state neither pause nor resume", [
            Workers(Ok(SpeakersMovie)), .. Ready,
            Request(ConnectRequest(0), Ok(SpeakersMovie)),
            Request(ReadRequest(0), Result(2, 4, "The THX helper timed out while reading state.")),
            Request(ConnectRequest(0), Ok(SpeakersMovie)),
            Request("{'operation':'discover'," + Head + "}"),
            Request(ReadRequest(0), Result(0, 4, null)),
            Request(ReadRequest(0), Ok(SpeakerState(endpoint: 1, normalization: null, bands: "[]"))),
            Request(ReadRequest(0), Ok(SpeakersMovie))]),
    ];

    private static readonly (string Name, string? Container, int? Expect)[] OutputNames =
    [
        ("Speakers (Realtek Audio Jack)", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("Speakers (2- Realtek Audio Jack)", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("Headphones (Realtek Audio Jack)", "8f8a8a8e-1b2c-4d5e-8f90-a1b2c3d4e5f6", null),
        ("Speakers (Realtek(R) Audio)", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("Realtek Audio Jack", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("Speakers (Realtek Audio Jack) ", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("Speakers (Realtek Audio Jack)\n", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("Speakers (Realtek Audio Jack\n)", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("Speakers (12- Realtek Audio Jack Front)", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("Speakers (- Realtek Audio Jack)", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("Speakers (2-Realtek Audio Jack)", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("Speakers (realtek audio jack)", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("A (B) (Realtek Audio Jack)", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("Speakers (Realtek Audio Jack)", "00000000-0000-0000-0000-000000000000", null),
        ("Speakers (Realtek Audio Jack)", null, null),
        ("", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("   ", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("(Realtek Audio Jack)" + new string('x', 1004), "00000000-0000-0000-ffff-ffffffffffff", null),
        (new string('x', 1004) + "(Realtek Audio Jack)", "00000000-0000-0000-ffff-ffffffffffff", null),
        (new string('x', 1005) + "(Realtek Audio Jack)", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("Speakers (Realtek Audio Jack)\n\n", "00000000-0000-0000-ffff-ffffffffffff", null),
        ("Speakers (\u0662- Realtek Audio Jack)", "00000000-0000-0000-ffff-ffffffffffff", null),
    ];

    // PAD in a content stands for a mebibyte of x, so the file exceeds the limit.
    private const int Pad = 1024 * 1024;

    private static readonly (string Name, string? Content, bool Bom)[] PreferenceFiles =
    [
        ("missing", null, false),
        ("enabled", "{'thxAudioIntegrationEnabled':true}", false),
        ("disabled", "{'thxAudioIntegrationEnabled':false}", false),
        ("absent", "{}", false),
        ("upper case", "{'ThxAudioIntegrationEnabled':true}", false),
        ("byte order mark", "{'thxAudioIntegrationEnabled':true}", true),
        ("a string", "{'thxAudioIntegrationEnabled':'true'}", false),
        ("a number", "{'thxAudioIntegrationEnabled':1}", false),
        ("null", "{'thxAudioIntegrationEnabled':null}", false),
        ("malformed", "{'thxAudioIntegrationEnabled':true", false),
        ("an array", "[true]", false),
        ("a repeated member", "{'thxAudioIntegrationEnabled':false,'thxAudioIntegrationEnabled':true}", false),
        ("empty", "", false),
        ("over a mebibyte", "{'thxAudioIntegrationEnabled':true,'x':'PAD'}", false),
        ("a repeated member, enabled first", "{'thxAudioIntegrationEnabled':true,'thxAudioIntegrationEnabled':false}", false),
        ("a case-variant repeat", "{'thxAudioIntegrationEnabled':false,'ThxAudioIntegrationEnabled':true}", false),
        ("a case-variant repeat, enabled first", "{'ThxAudioIntegrationEnabled':true,'thxAudioIntegrationEnabled':false}", false),
        ("an unknown member", "{'thxAudioIntegrationEnabled':true,'futureMember':{'a':[1,'b']}}", false),
        ("valid other members", "{'thxAudioIntegrationEnabled':true,'snapTapEnabled':true,'theme':'Dark','dashboardCards':[{'kind':'Fans','isPinned':true}]}", false),
        ("a malformed other member", "{'thxAudioIntegrationEnabled':true,'snapTapEnabled':'yes'}", false),
        ("an undefined enum name", "{'thxAudioIntegrationEnabled':true,'theme':'Purple'}", false),
        ("a malformed date", "{'thxAudioIntegrationEnabled':true,'updateCheckRetryAfter':'tomorrow'}", false),
        ("a wrong-typed nested item", "{'thxAudioIntegrationEnabled':true,'dashboardCards':[{'kind':'Fans','isPinned':'yes'}]}", false),
        ("a wrong-typed nested list", "{'thxAudioIntegrationEnabled':true,'dashboardCards':{'kind':'Fans'}}", false),
        ("a null member, then enabled", "{'thxAudioIntegrationEnabled':null,'thxAudioIntegrationEnabled':true}", false),
        ("a number member, then enabled", "{'thxAudioIntegrationEnabled':1,'thxAudioIntegrationEnabled':true}", false),
        ("63 nested arrays", "{'thxAudioIntegrationEnabled':true,'x':" + new string('[', 63) + new string(']', 63) + "}", false),
        ("64 nested arrays", "{'thxAudioIntegrationEnabled':true,'x':" + new string('[', 64) + new string(']', 64) + "}", false),
        ("brackets in a string", "{'thxAudioIntegrationEnabled':true,'x':'\\\"" + new string('[', 70) + "'}", false),
        ("a lone surrogate in an unknown member", "{'thxAudioIntegrationEnabled':true,'x':'\\ud800'}", false),
        ("a number out of range in an unknown member", "{'thxAudioIntegrationEnabled':true,'x':1e999}", false),
    ];

    [Fact]
    public async Task NativeThxAutomationVectors_MatchTheManagedAutomation()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        var settings = new JsonObject();
        foreach ((string name, ThxAudioProfileSettings value) in Settings)
        {
            settings[name] = (await WireAsync(Status(value)))["profiles"]!["pluggedIn"]!["thxAudio"]!.DeepClone();
        }
        var observed = new JsonObject
        {
            ["comment"] = Comment,
            ["settings"] = settings,
            ["statuses"] = await RecordStatusesAsync(),
            ["coordinator"] = new JsonArray(await Task.WhenAll(Coordinators.Select(async row =>
                (JsonNode)new JsonObject
                {
                    ["case"] = row.Name,
                    ["results"] = new JsonArray(row.Results.Select(value => (JsonNode)value).ToArray()),
                    ["steps"] = await RecordCoordinatorAsync(row.Results, row.Steps),
                }))),
            ["controller"] = new JsonArray(await Task.WhenAll(Controllers.Select(async row =>
                (JsonNode)await RecordControllerAsync(row)))),
            ["operations"] = new JsonArray(await Task.WhenAll(Operations.Select(async row => (JsonNode)new JsonObject
            {
                ["case"] = row.Name,
                ["admission"] = JsonNode.Parse(Json(Admission)),
                ["steps"] = await RecordOperationsAsync(row.Steps),
            }))),
            ["outputs"] = new JsonArray(OutputNames.Select(row => (JsonNode)new JsonObject
            {
                ["name"] = row.Name,
                ["container"] = row.Container,
                ["endpoint"] = WindowsThxActiveOutput.Classify(
                    row.Name, row.Container is null ? null : Guid.Parse(row.Container)) is { } endpoint
                    ? (int)endpoint : null,
            }).ToArray()),
            ["preferences"] = new JsonArray(await Task.WhenAll(PreferenceFiles.Select(async row =>
                (JsonNode)new JsonObject
                {
                    ["case"] = row.Name,
                    ["content"] = row.Content is null ? null : Json(row.Content),
                    ["bom"] = row.Bom,
                    ["enabled"] = await ReadPreferenceAsync(row.Content is null ? null : Json(row.Content), row.Bom),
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
            "The committed thx-audio-automation-vectors.json differs from the managed automation.");
    }

    private static string Json(string singleQuoted) => singleQuoted.Replace('\'', '"');

    private static ServiceStatusSnapshot Status(
        ThxAudioProfileSettings? settings,
        string modelNumber = "RZ09-0581",
        string productId = ThxAudioProductIds.Rznb12)
    {
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet profiles = defaults with { PluggedIn = defaults.PluggedIn with { ThxAudio = settings } };
        return new(1, true, false, [], null, [], "test",
            new DeviceCapabilities(new HashSet<PerformancePreset>(), new HashSet<FanMode>(),
                new HashSet<LightingEffect>(), new HashSet<int>(), false, false)
            { ThxAudio = new(DeviceFeatureAccess.ReadWrite, productId) },
            null, profiles,
            new DesiredDeviceState(
                new(profiles.PluggedIn.Performance, SettingValueSource.PowerProfile),
                new(profiles.PluggedIn.Fans, SettingValueSource.PowerProfile),
                new(profiles.PluggedIn.Lighting, SettingValueSource.PowerProfile),
                new(profiles.BatteryPolicy, true, false)),
            PowerSource.PluggedIn, null, null, null, null, false)
        {
            Firmware = new("test", "test", "test", "test", modelNumber),
            ServiceVersion = "test",
        };
    }

    private static async Task<JsonObject> WireAsync(ServiceStatusSnapshot status)
    {
        using MemoryStream stream = new();
        await IpcMessageCodec.WriteServerFrameAsync(
            stream, new ServiceStatusEvent(OpenBladeIpc.ProtocolVersion, status), CancellationToken.None);
        return JsonNode.Parse(stream.ToArray().AsSpan(4))!["status"]!.AsObject();
    }

    // The status members the automation reads, edited on the wire and read
    // back through the managed codec, which may refuse the status.
    private static async Task<JsonArray> RecordStatusesAsync()
    {
        (string Name, Action<JsonObject> Edit)[] rows =
        [
            ("admitted", _ => { }),
            ("unverified", status => status["deviceVerified"] = false),
            ("writes blocked", status => status["writesBlocked"] = true),
            ("an inactive session", status => status["controlAccess"] = 1),
            ("not interactive", status => status["controlAccess"] = 2),
            ("a potential controller", status => status["potentialControllers"] = new JsonArray("Razer Synapse")),
            ("a controller warning", status => status["controllerDetectionWarning"] = "Detection failed."),
            ("an empty controller warning", status => status["controllerDetectionWarning"] = ""),
            ("no capabilities", status => status["capabilities"] = null),
            ("no THX capability", status => status["capabilities"]!["thxAudio"] = null),
            ("a read-only capability", status => status["capabilities"]!["thxAudio"]!["access"] = 1),
            ("an unavailable capability", status => status["capabilities"]!["thxAudio"]!["access"] = 0),
            ("an undefined access", status => status["capabilities"]!["thxAudio"]!["access"] = 3),
            ("another product", status => status["capabilities"]!["thxAudio"]!["productId"] = "rznb11"),
            ("an unknown product", status => status["capabilities"]!["thxAudio"]!["productId"] = "rznb13"),
            ("RZ09-0528 with rznb11", status =>
            {
                status["firmware"]!["modelNumber"] = "RZ09-0528";
                status["capabilities"]!["thxAudio"]!["productId"] = "rznb11";
            }),
            ("RZ09-0530 with rznb11", status =>
            {
                status["firmware"]!["modelNumber"] = "RZ09-0530";
                status["capabilities"]!["thxAudio"]!["productId"] = "rznb11";
            }),
            ("RZ09-0528 with rznb12", status => status["firmware"]!["modelNumber"] = "RZ09-0528"),
            ("RZ09-0482 with rznb11", status =>
            {
                status["firmware"]!["modelNumber"] = "RZ09-0482";
                status["capabilities"]!["thxAudio"]!["productId"] = "rznb11";
            }),
            ("RZ09-0482 with thx-2.6.5", status =>
            {
                status["firmware"]!["modelNumber"] = "RZ09-0482";
                status["capabilities"]!["thxAudio"]!["productId"] = "thx-2.6.5";
            }),
            ("RZ09-0483 with thx-2.6.5", status =>
            {
                status["firmware"]!["modelNumber"] = "RZ09-0483";
                status["capabilities"]!["thxAudio"]!["productId"] = "thx-2.6.5";
            }),
            ("RZ09-0484 with thx-2.6.5", status =>
            {
                status["firmware"]!["modelNumber"] = "RZ09-0484";
                status["capabilities"]!["thxAudio"]!["productId"] = "thx-2.6.5";
            }),
            ("a lower-case model", status => status["firmware"]!["modelNumber"] = "rz09-0581"),
            ("no firmware", status => status["firmware"] = null),
            ("no model number", status => status["firmware"]!["modelNumber"] = null),
            ("a retained power source", status => status["observationReason"] = 3),
            ("another observation reason", status => status["observationReason"] = 1),
            ("an undefined observation reason", status => status["observationReason"] = 4),
            ("on battery without settings", status => status["activePowerSource"] = 1),
            ("on battery", status =>
            {
                status["activePowerSource"] = 1;
                status["profiles"]!["battery"]!["thxAudio"] = status["profiles"]!["pluggedIn"]!["thxAudio"]!.DeepClone();
                status["profiles"]!["battery"]!["thxAudio"]!["speakers"]!["spatialEnabled"] = true;
                status["profiles"]!["pluggedIn"]!["thxAudio"] = null;
            }),
            ("on USB-C", status =>
            {
                status["activePowerSource"] = 2;
                status["profiles"]!["usbC"]!["thxAudio"] = status["profiles"]!["pluggedIn"]!["thxAudio"]!.DeepClone();
            }),
            ("an unknown power source", status => status["activePowerSource"] = 3),
            ("routing disabled", status =>
                status["profiles"]!["pluggedIn"]!["thxAudio"]!["applicationRoutingEnabled"] = false),
            ("malformed settings in another profile", status =>
            {
                status["profiles"]!["battery"]!["thxAudio"] = status["profiles"]!["pluggedIn"]!["thxAudio"]!.DeepClone();
                status["profiles"]!["battery"]!["thxAudio"]!["speakers"]!["equalizerCurves"]!["game"] = new JsonArray(1, 2);
            }),
            ("a gain out of range", status =>
                status["profiles"]!["pluggedIn"]!["thxAudio"]!["speakers"]!["equalizerCurves"]!["game"] =
                    new JsonArray(1, 1, 1, 1, 1, 1, 13)),
            ("duplicate rules", status =>
                status["profiles"]!["pluggedIn"]!["thxAudio"]!["applicationRules"]!.AsArray().Add(
                    new JsonObject { ["executableName"] = "GAME.EXE", ["output"] = 0 })),
            ("an undefined rule output", status =>
                status["profiles"]!["pluggedIn"]!["thxAudio"]!["applicationRules"]![0]!["output"] = 7),
            ("headphones normalization", status =>
                status["profiles"]!["pluggedIn"]!["thxAudio"]!["headphones"]!["soundNormalization"] =
                    new JsonObject { ["enabled"] = false, ["levelPercent"] = 50 }),
        ];
        var recorded = new JsonArray();
        foreach ((string name, Action<JsonObject> edit) in rows)
        {
            JsonObject status = await WireAsync(Status(Base));
            edit(status);
            var wire = new JsonObject();
            foreach (string member in Members)
            {
                wire[member] = status[member]?.DeepClone();
            }
            var profiles = new JsonObject();
            foreach (string profile in ProfileNames)
            {
                profiles[profile] = status["profiles"]![profile]!["thxAudio"]?.DeepClone();
            }
            wire["profiles"] = profiles;

            var controller = new ScriptedController([]);
            await using var coordinator = new ThxAudioAutomationCoordinator(controller);
            coordinator.SetIntegrationEnabled(true);
            coordinator.ObserveForeground(new("game.exe", ThxAudioEndpoint.Speakers));
            ServiceStatusSnapshot? read = await ReadStatusAsync(status);
            if (read is null)
            {
                coordinator.MarkUnavailable();
            }
            else
            {
                coordinator.Observe(read);
            }
            await coordinator.WhenIdleAsync();
            recorded.Add(new JsonObject
            {
                ["case"] = name,
                ["wire"] = wire,
                ["applied"] = controller.Targets.Count == 0 ? null : Target(Assert.Single(controller.Targets)),
            });
        }
        return recorded;
    }

    private static async Task<ServiceStatusSnapshot?> ReadStatusAsync(JsonObject status)
    {
        using MemoryStream original = new();
        await IpcMessageCodec.WriteServerFrameAsync(
            original, new ServiceStatusEvent(OpenBladeIpc.ProtocolVersion, Status(Base)), CancellationToken.None);
        JsonObject frame = JsonNode.Parse(original.ToArray().AsSpan(4))!.AsObject();
        frame["status"] = status.DeepClone();
        byte[] payload = Encoding.UTF8.GetBytes(frame.ToJsonString());
        var stream = new MemoryStream();
        stream.Write(BitConverter.GetBytes(payload.Length));
        stream.Write(payload);
        stream.Position = 0;
        try
        {
            return ((ServiceStatusEvent)await IpcMessageCodec.ReadServerFrameAsync(stream, CancellationToken.None)).Status;
        }
        catch (Exception exception) when (exception is InvalidDataException or JsonException
            or NotSupportedException or ArgumentException)
        {
            return null;
        }
    }

    private static JsonObject Target(ThxAudioAutomationTarget target) => new()
    {
        ["executable"] = target.ExecutableName,
        ["endpoint"] = (int)target.Endpoint,
        ["settings"] = NameOf(target.Settings) ?? throw new InvalidDataException("The target's settings are not named."),
        ["rule"] = target.ApplicationRule is { } rule
            ? new JsonObject { ["executableName"] = rule.ExecutableName, ["output"] = (int)rule.Output }
            : null,
    };

    private static async Task<JsonArray> RecordCoordinatorAsync(int[] results, string[] steps)
    {
        var controller = new ScriptedController(results);
        await using var coordinator = new ThxAudioAutomationCoordinator(controller);
        var recorded = new JsonArray();
        foreach (string step in steps)
        {
            int before = controller.Targets.Count;
            JsonObject value = JsonNode.Parse(Json(step))!.AsObject();
            await ApplyStepAsync(coordinator, value, (_, _) => { });
            await coordinator.WhenIdleAsync();
            recorded.Add(new JsonObject
            {
                ["step"] = value.DeepClone(),
                ["applied"] = new JsonArray(controller.Targets.Skip(before).Select(target => (JsonNode)Target(target)).ToArray()),
                ["paused"] = coordinator.IsPaused,
            });
        }
        return recorded;
    }

    // One coordinator step; foreground reports the observed executable and endpoint.
    private static async Task ApplyStepAsync(
        ThxAudioAutomationCoordinator coordinator,
        JsonObject step,
        Action<string?, int?> foreground)
    {
        (string kind, JsonNode? value) = Assert.Single(step);
        switch (kind)
        {
            case "integration":
                coordinator.SetIntegrationEnabled((bool)value!);
                break;
            case "foreground":
                string? executable = (string?)value!["executable"];
                int? endpoint = (int?)value["endpoint"];
                foreground(executable, endpoint);
                coordinator.ObserveForeground(new(executable, (ThxAudioEndpoint?)endpoint));
                break;
            case "settings":
                coordinator.Observe(Status(value is null ? null : Named((string)value!)));
                break;
            case "unavailable":
                coordinator.MarkUnavailable();
                break;
            case "manual":
                coordinator.PauseForManualOperation();
                break;
            case "reset":
                await coordinator.ResetAfterExplicitReadAsync();
                break;
            default:
                throw new InvalidDataException($"Unknown step {kind}.");
        }
    }

    private static async Task<JsonObject> RecordControllerAsync(ControllerCase row)
    {
        ThxAudioProfileSettings settings = Named(row.Settings);
        Queue<JsonNode?> sessions = Values(row.Sessions);
        Queue<JsonNode?> integrations = Values(row.Integrations);
        Queue<JsonNode?> outputs = Values(row.Outputs);
        Queue<string> responses = new(row.Responses.Select(Json));
        var requests = new JsonArray();
        using var cancellation = new CancellationTokenSource();
        var controller = new SessionThxAudioAutomationController(
            async (request, token) =>
            {
                requests.Add(await RequestFrameAsync(request));
                string response = responses.Dequeue();
                if (response == "throw")
                {
                    throw new InvalidOperationException("The dispatch failed.");
                }
                if (response == "cancel")
                {
                    cancellation.Cancel();
                    token.ThrowIfCancellationRequested();
                }
                JsonNode value = JsonNode.Parse(response)!;
                return new SessionAudioResponse(SessionAudioIpc.ProtocolVersion, request.RequestId,
                    (ThxAudioOperationStatus)(int)value["status"]!, (ThxAudioAvailability)(int)value["availability"]!,
                    (string?)value["error"], value["state"]?.Deserialize<ThxAudioState>(Options));
            },
            _ => Task.FromResult(integrations.TryDequeue(out JsonNode? enabled) ? (bool)enabled! : true),
            () => sessions.TryDequeue(out JsonNode? active) ? (bool)active! : true,
            () =>
            {
                if (!outputs.TryDequeue(out JsonNode? endpoint))
                {
                    return (ThxAudioEndpoint)row.Endpoint;
                }
                if (endpoint is JsonValue text && text.TryGetValue(out string? failure) && failure == "throw")
                {
                    throw new InvalidOperationException("The output read failed.");
                }
                return endpoint is null ? null : (ThxAudioEndpoint)(int)endpoint;
            });
        string executable = ThxApplicationAudioRule.NormalizeExecutableName(row.Executable);
        var target = new ThxAudioAutomationTarget(settings,
            settings.ApplicationRules.FirstOrDefault(rule => string.Equals(
                rule.ExecutableName, executable, StringComparison.OrdinalIgnoreCase)),
            (ThxAudioEndpoint)row.Endpoint, executable);
        ThxAudioOperationStatus status = await controller.ApplyAsync(target, cancellation.Token);
        Assert.Empty(responses);
        return new JsonObject
        {
            ["case"] = row.Name,
            ["target"] = Target(target),
            ["sessions"] = Array(row.Sessions),
            ["integrations"] = Array(row.Integrations),
            ["outputs"] = Array(row.Outputs),
            ["responses"] = new JsonArray(row.Responses.Select(response =>
                response is "throw" or "cancel" ? (JsonNode)response : JsonNode.Parse(Json(response))).ToArray()),
            ["requests"] = requests,
            ["status"] = (int)status,
        };

        static Queue<JsonNode?> Values(string? values) =>
            new(values is null ? [] : JsonNode.Parse(Json(values))!.AsArray().Select(value => value?.DeepClone()));

        static JsonArray Array(string? values) =>
            values is null ? [] : JsonNode.Parse(Json(values))!.AsArray();
    }

    // A request frame's JSON with the fixed request ID.
    private static async Task<string> RequestFrameAsync(SessionAudioRequest request)
    {
        var frame = new MemoryStream();
        await SessionAudioIpcCodec.WriteRequestAsync(frame, request with { RequestId = Guid.Parse(RequestId) });
        return Encoding.UTF8.GetString(frame.ToArray(), 4, (int)frame.Length - 4);
    }

    private static async Task<JsonArray> RecordOperationsAsync(string[] steps)
    {
        var admission = new ScriptedAdmission(JsonNode.Parse(Json(Admission))!);
        var worker = new ScriptedWorker();
        var dispatcher = new SessionAudioRequestDispatcher(admission, worker);
        bool integration = false;
        ThxAudioEndpoint? output = null;
        var controller = new SessionThxAudioAutomationController(
            dispatcher.DispatchAutomationAsync,
            _ => Task.FromResult(integration),
            () => true,
            () => output);
        await using var coordinator = new ThxAudioAutomationCoordinator(new Gated(dispatcher, controller));
        dispatcher.ManualOperationStarting += coordinator.PauseForManualOperation;
        dispatcher.ExplicitReadSucceeded += _ => coordinator.ResetAfterExplicitReadAsync();
        dispatcher.ManualOperationSucceeded += _ => coordinator.ResetAfterExplicitReadAsync();
        dispatcher.ApplicationAutomationPausedProvider = () => coordinator.IsPaused;
        var recorded = new JsonArray();
        foreach (string step in steps)
        {
            JsonObject value = JsonNode.Parse(Json(step))!.AsObject();
            worker.Requests.Clear();
            string? reply = null;
            if (value["workers"] is JsonArray workers)
            {
                foreach (JsonNode? result in workers)
                {
                    worker.Results.Enqueue(result!.DeepClone());
                }
            }
            if (value["integration"] is { } enabled)
            {
                // The controller reads the preference the step sets.
                integration = (bool)enabled;
            }
            if (value["request"] is { } body)
            {
                SessionAudioRequest request = await ReadRequestAsync(body);
                reply = await WriteResponseAsync(await dispatcher.DispatchAsync(request, CancellationToken.None));
            }
            else if (value["automatic"] is { } automatic)
            {
                // Managed `RunAutomationAsync` around `DispatchAutomationAsync`, as
                // the controller sends it; the reply is recorded as a frame would carry it.
                SessionAudioRequest request = await ReadRequestAsync(automatic);
                SessionAudioResponse response = await dispatcher.RunAutomationAsync(
                    token => dispatcher.DispatchAutomationAsync(request, token), CancellationToken.None);
                reply = await WriteResponseAsync(response);
            }
            else if (value.Count == 1 && !value.ContainsKey("workers"))
            {
                await ApplyStepAsync(coordinator, value, (_, endpoint) => output = (ThxAudioEndpoint?)endpoint);
            }
            await coordinator.WhenIdleAsync();
            recorded.Add(new JsonObject
            {
                ["step"] = value.DeepClone(),
                ["response"] = reply,
                ["workerRequests"] = new JsonArray(worker.Requests.Select(line => (JsonNode)line).ToArray()),
                ["paused"] = coordinator.IsPaused,
            });
        }
        Assert.Empty(worker.Results);
        Assert.False(worker.Unscripted);
        return recorded;
    }

    private static async Task<SessionAudioRequest> ReadRequestAsync(JsonNode body)
    {
        byte[] payload = Encoding.UTF8.GetBytes(body.ToJsonString());
        var input = new MemoryStream();
        input.Write(BitConverter.GetBytes(payload.Length));
        input.Write(payload);
        input.Position = 0;
        return await SessionAudioIpcCodec.ReadRequestAsync(input);
    }

    // The reply body, or null when the server would fail the write and close the
    // connection without a reply.
    private static async Task<string?> WriteResponseAsync(SessionAudioResponse response)
    {
        var frame = new MemoryStream();
        try
        {
            await SessionAudioIpcCodec.WriteResponseAsync(frame, response);
            return Encoding.UTF8.GetString(frame.ToArray(), 4, (int)frame.Length - 4);
        }
        catch (InvalidDataException)
        {
            return null;
        }
    }

    // UiPreferenceStore.LoadAsync as the controller reads it: a failed read is false.
    private static async Task<bool> ReadPreferenceAsync(string? content, bool bom)
    {
        string directory = Path.Combine(Path.GetTempPath(), $"openblade-native-thx-{Guid.NewGuid():N}");
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "preferences.json");
        try
        {
            if (content is not null)
            {
                await File.WriteAllTextAsync(path, content.Replace("PAD", new string('x', Pad)), new UTF8Encoding(bom));
            }
            try
            {
                return (await new UiPreferenceStore(path).LoadAsync()).ThxAudioIntegrationEnabled;
            }
            catch
            {
                return false;
            }
        }
        finally
        {
            Directory.Delete(directory, recursive: true);
        }
    }

    // Program.cs's SessionThxAudioAutomationController.ApplyAsync: the
    // application holds the dispatcher's operation gate.
    private sealed class Gated(SessionAudioRequestDispatcher dispatcher, SessionThxAudioAutomationController inner)
        : IThxAudioAutomationController
    {
        public Task<ThxAudioOperationStatus> ApplyAsync(ThxAudioAutomationTarget target, CancellationToken token) =>
            dispatcher.RunAutomationAsync(cancellation => inner.ApplyAsync(target, cancellation), token);
    }

    private sealed class ScriptedController(int[] results) : IThxAudioAutomationController
    {
        private readonly Queue<int> results = new(results);

        internal List<ThxAudioAutomationTarget> Targets { get; } = [];

        public Task<ThxAudioOperationStatus> ApplyAsync(ThxAudioAutomationTarget target, CancellationToken token)
        {
            Targets.Add(target);
            return Task.FromResult(results.TryDequeue(out int status)
                ? (ThxAudioOperationStatus)status
                : ThxAudioOperationStatus.Succeeded);
        }
    }

    private sealed class ScriptedAdmission(JsonNode value) : IThxAudioAdmissionSource
    {
        public ThxAudioAdmission Check()
        {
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
        internal Queue<JsonNode> Results { get; } = [];

        internal List<string> Requests { get; } = [];

        internal bool Unscripted { get; private set; }

        public Task<ThxAudioWorkerResult> ExecuteAsync(
            ThxAudioHelperRequest request,
            CancellationToken cancellationToken)
        {
            Requests.Add(JsonSerializer.Serialize(request, Options));
            // The dispatcher handles a throwing worker, so an unscripted request
            // is noted and fails the recording afterwards.
            if (!Results.TryDequeue(out JsonNode? value))
            {
                Unscripted = true;
                throw new InvalidOperationException("The worker was not scripted.");
            }
            JsonNode? state = value["state"];
            return Task.FromResult(new ThxAudioWorkerResult(
                (ThxAudioOperationStatus)(int)value!["status"]!,
                (ThxAudioAvailability)(int)value["availability"]!,
                (string?)value["error"],
                state is null ? null : state.Deserialize<ThxAudioState>(Options)));
        }
    }
}
