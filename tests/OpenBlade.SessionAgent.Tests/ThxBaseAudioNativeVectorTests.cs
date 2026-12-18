using System.ComponentModel;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Session;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's base-audio diagnostic proof (agent-thx-audio-v1,
// session_native/thx_audio/base_audio) ports WindowsThxBaseAudioAdmission and
// the dispatcher's base-audio sanitizer. This drives the production managed
// code: Evaluate over scripted verifiers, the Capture composition over
// scripted Windows reads, ReadBaseAudioDiagnostics over fixed sensitive
// tokens, the discovery model gate, the default System.Text.Json inventory
// serialization and the parsed ThxBaseAudioPackage recipes. The Rust test
// the_managed_base_audio_vectors_replay replays the dump. Regenerate with
// OPENBLADE_REGENERATE_THX_BASE_AUDIO_VECTORS set to the output directory.
public sealed class ThxBaseAudioNativeVectorTests
{
    private const string FileName = "thx-base-audio-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_THX_BASE_AUDIO_VECTORS";
    private const string Comment =
        "Recorded by ThxBaseAudioNativeVectorTests; regenerate with OPENBLADE_REGENERATE_THX_BASE_AUDIO_VECTORS "
        + "set to this directory. exceptions: each managed exception type the verifiers or Windows reads raise, "
        + "with its HResult. recipes: SHA-256 of JsonSerializer.Serialize(ThxBaseAudioPackage.ForModel(model)). "
        + "digests: JsonSerializer.Serialize of node arrays and its SHA-256. evaluations: Evaluate with scripted "
        + "verifiers (rules match the pinned store INF file name or the inbox INF name, OrdinalIgnoreCase; "
        + "otherwise the pinned verifier returns '<file>=trusted-hash' and the inbox one '<inf>=trusted-windows-member'), "
        + "every verifier call in order, and the snapshot. captures: Capture over a scripted host profile and "
        + "inventory. sanitizer: ReadBaseAudioDiagnostics with DiagnosticText.Redact over fixed tokens. gating: "
        + "CaptureBaseAudioForDiagnostics per profile.";

    private static readonly string[] ExceptionTypes =
    [
        "InvalidDataException", "IOException", "FileNotFoundException", "DirectoryNotFoundException",
        "PathTooLongException", "UnauthorizedAccessException", "CryptographicException", "Win32Exception",
        "InvalidOperationException", "ArgumentException", "ArgumentOutOfRangeException",
    ];

    [Fact]
    public void NativeThxBaseAudioVectors_MatchTheManagedAdmissionAndSanitizer()
    {
        var observed = new JsonObject
        {
            ["comment"] = Comment,
            ["exceptions"] = new JsonArray(ExceptionTypes.Select(type => (JsonNode)new JsonObject
            {
                ["type"] = type,
                ["hresult"] = Hex(Create(type, "m", 5).HResult),
            }).ToArray()),
            ["recipes"] = new JsonArray(new[] { "RZ09-0528", "RZ09-0530", "RZ09-0581" }.Select(model =>
            {
                ThxBaseAudioRecipe recipe = ThxBaseAudioPackage.ForModel(model);
                return (JsonNode)new JsonObject
                {
                    ["model"] = model,
                    ["family"] = recipe.Family,
                    ["identitySha256"] = Sha(JsonSerializer.Serialize(recipe)),
                };
            }).ToArray()),
            ["digests"] = new JsonArray(Digests().Select(Digest).ToArray()),
            ["evaluations"] = new JsonArray(Evaluations().Select(Record).ToArray()),
            ["captures"] = new JsonArray(Captures().Select(RecordCapture).ToArray()),
            ["sanitizer"] = new JsonArray(Sanitizations().Select(RecordSanitizer).ToArray()),
            ["gating"] = new JsonArray(ThxAudioCompatibility.Profiles.Select(p => (string?)p.ModelNumber)
                .Append(null).Select(model =>
                {
                    ThxAudioCompatibilityProfile? profile = model is null ? null
                        : ThxAudioCompatibility.Profiles.Single(p => p.ModelNumber == model);
                    bool queried = false;
                    _ = SessionAudioRequestDispatcher.CaptureBaseAudioForDiagnostics(profile, _ =>
                    {
                        queried = true;
                        return new(false, false, false, string.Empty, "Gated.");
                    });
                    return (JsonNode)new JsonObject { ["model"] = model, ["queried"] = queried };
                }).ToArray()),
        };
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        if (!string.IsNullOrEmpty(output))
        {
            string text = observed.ToJsonString(new JsonSerializerOptions
            {
                WriteIndented = true,
                Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
            }) + "\n";
            File.WriteAllText(Path.Combine(output, FileName), text.ReplaceLineEndings("\n"),
                new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }
        JsonNode committed = JsonNode.Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, FileName)))!;
        Assert.True(JsonNode.DeepEquals(committed, observed),
            "The committed thx-base-audio-vectors.json differs from the managed base-audio admission.");
    }

    private static string Hex(int value) => "0x" + value.ToString("X8", System.Globalization.CultureInfo.InvariantCulture);

    private static string Sha(string text) => Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(text)));

    private static Exception Create(string type, string message, int code) => type switch
    {
        "InvalidDataException" => new InvalidDataException(message),
        "IOException" => new IOException(message),
        "FileNotFoundException" => new FileNotFoundException(message),
        "DirectoryNotFoundException" => new DirectoryNotFoundException(message),
        "PathTooLongException" => new PathTooLongException(message),
        "UnauthorizedAccessException" => new UnauthorizedAccessException(message),
        "CryptographicException" => new CryptographicException(message),
        "Win32Exception" => new Win32Exception(code),
        "InvalidOperationException" => new InvalidOperationException(message),
        "ArgumentException" => new ArgumentException(message),
        "ArgumentOutOfRangeException" => new ArgumentOutOfRangeException(null, message),
        "KeyNotFoundException" => new KeyNotFoundException(message),
        _ => throw new ArgumentOutOfRangeException(nameof(type), type, null),
    };

    private sealed record Fault(string Type, string Message = "", int Code = 5);
    private sealed record Rule(string Inf, string? Result = null, Fault? Throw = null);
    private sealed record EvaluationCase(string Name, string Model, ThxBaseAudioNode[] Nodes,
        Rule[]? Pinned = null, Rule[]? Inbox = null);
    private sealed record CaptureCase(string Name, string Model, string? Host, ThxBaseAudioNode[]? Nodes,
        Fault? HostThrow = null, Fault? InventoryThrow = null);
    private sealed record SanitizerCase(string Name, string[] Tokens, ThxBaseAudioAdmissionSnapshot? Snapshot,
        Fault? ProviderThrow = null);

    private static ThxAudioCompatibilityProfile Profile(string model) =>
        ThxAudioCompatibility.Profiles.Single(p => p.ModelNumber == model);

    private static JsonNode FaultJson(Fault fault) => new JsonObject
    {
        ["type"] = fault.Type,
        ["message"] = fault.Message,
        ["code"] = fault.Code,
    };

    private static JsonNode Node(ThxBaseAudioNode node) => new JsonObject
    {
        ["id"] = node.Id,
        ["parent"] = node.Parent,
        ["hardwareIds"] = new JsonArray(node.HardwareIds.Select(id => (JsonNode)JsonValue.Create(id)!).ToArray()),
        ["compatibleIds"] = new JsonArray(node.CompatibleIds.Select(id => (JsonNode)JsonValue.Create(id)!).ToArray()),
        ["status"] = node.Status,
        ["problem"] = node.Problem,
        ["publishedInf"] = node.PublishedInf,
        ["storeInf"] = node.StoreInf,
        ["section"] = node.Section,
        ["provider"] = node.Provider,
        ["version"] = node.Version,
        ["service"] = node.Service,
        ["class"] = node.Class,
    };

    private static JsonNode Snapshot(ThxBaseAudioAdmissionSnapshot snapshot) => new JsonObject
    {
        ["exactRoot"] = snapshot.ExactRoot,
        ["ready"] = snapshot.Ready,
        ["canInstall"] = snapshot.CanInstall,
        ["target"] = snapshot.Target,
        ["identity"] = snapshot.Identity,
    };

    private static JsonNode Rules(Rule[]? rules) => new JsonArray((rules ?? []).Select(rule => (JsonNode)new JsonObject
    {
        ["inf"] = rule.Inf,
        ["result"] = rule.Result,
        ["throw"] = rule.Throw is null ? null : FaultJson(rule.Throw),
    }).ToArray());

    private static string Apply(Rule[]? rules, string key, string fallback)
    {
        Rule? rule = (rules ?? []).FirstOrDefault(r => string.Equals(r.Inf, key, StringComparison.OrdinalIgnoreCase));
        if (rule?.Throw is { } fault)
        {
            throw Create(fault.Type, fault.Message, fault.Code);
        }
        return rule?.Result ?? fallback;
    }

    private static JsonNode Digest(ThxBaseAudioNode[] nodes)
    {
        string json = JsonSerializer.Serialize(nodes);
        return new JsonObject
        {
            ["nodes"] = new JsonArray(nodes.Select(Node).ToArray()),
            ["json"] = json,
            ["sha256"] = Sha(json),
        };
    }

    private static JsonNode Record(EvaluationCase item)
    {
        var calls = new JsonArray();
        ThxBaseAudioAdmissionSnapshot result = WindowsThxBaseAudioAdmission.Evaluate(Profile(item.Model), item.Nodes,
            (node, recipe) =>
            {
                Assert.Same(ThxBaseAudioPackage.ForModel(item.Model), recipe);
                calls.Add((JsonNode)new JsonObject { ["verifier"] = "pinned", ["nodeId"] = node.Id });
                string name = Path.GetFileName(node.StoreInf);
                return Apply(item.Pinned, name, name + "=trusted-hash");
            },
            (inf, sys, bound) =>
            {
                calls.Add((JsonNode)new JsonObject
                {
                    ["verifier"] = "inbox",
                    ["inf"] = inf,
                    ["sys"] = sys,
                    ["boundStoreInf"] = bound,
                });
                return Apply(item.Inbox, inf, inf + "=trusted-windows-member");
            });
        return new JsonObject
        {
            ["name"] = item.Name,
            ["model"] = item.Model,
            ["nodes"] = new JsonArray(item.Nodes.Select(Node).ToArray()),
            ["pinned"] = Rules(item.Pinned),
            ["inbox"] = Rules(item.Inbox),
            ["calls"] = calls,
            ["expected"] = Snapshot(result),
        };
    }

    private static JsonNode RecordCapture(CaptureCase item)
    {
        var inventoryCalls = 0;
        ThxBaseAudioAdmissionSnapshot result = WindowsThxBaseAudioAdmission.Capture(Profile(item.Model),
            () => item.HostThrow is { } hostFault ? throw Create(hostFault.Type, hostFault.Message, hostFault.Code)
                : item.Host is null ? null : Profile(item.Host),
            _ =>
            {
                inventoryCalls++;
                return item.InventoryThrow is { } fault ? throw Create(fault.Type, fault.Message, fault.Code)
                    : item.Nodes ?? [];
            },
            (node, _) => Path.GetFileName(node.StoreInf) + "=trusted-hash",
            (inf, _, _) => inf + "=trusted-windows-member");
        return new JsonObject
        {
            ["name"] = item.Name,
            ["model"] = item.Model,
            ["host"] = item.Host,
            ["hostThrow"] = item.HostThrow is null ? null : FaultJson(item.HostThrow),
            ["nodes"] = item.Nodes is null ? null : new JsonArray(item.Nodes.Select(Node).ToArray()),
            ["inventoryThrow"] = item.InventoryThrow is null ? null : FaultJson(item.InventoryThrow),
            ["inventoryCalls"] = inventoryCalls,
            ["expected"] = Snapshot(result),
        };
    }

    private static JsonNode RecordSanitizer(SanitizerCase item)
    {
        ThxBaseAudioDiagnosticProof? proof = SessionAudioRequestDispatcher.ReadBaseAudioDiagnostics(
            () => item.ProviderThrow is { } fault ? throw Create(fault.Type, fault.Message, fault.Code) : item.Snapshot,
            value => DiagnosticText.Redact(value, item.Tokens));
        return new JsonObject
        {
            ["name"] = item.Name,
            ["tokens"] = new JsonArray(item.Tokens.Select(token => (JsonNode)JsonValue.Create(token)!).ToArray()),
            ["snapshot"] = item.Snapshot is null ? null : Snapshot(item.Snapshot),
            ["providerThrow"] = item.ProviderThrow is null ? null : FaultJson(item.ProviderThrow),
            ["expected"] = proof is null ? null : new JsonObject
            {
                ["exactRoot"] = proof.ExactRoot,
                ["ready"] = proof.Ready,
                ["canInstall"] = proof.CanInstall,
                ["detail"] = proof.Detail,
            },
        };
    }

    private const string Store = @"C:\Windows\System32\DriverStore\FileRepository\fixture";

    private static ThxBaseAudioNode N(string id, string parent, string hardware, string inf = "", string section = "",
        string service = "", string provider = "", string version = "", string deviceClass = "System",
        string[]? compatible = null) =>
        new(id, parent, [hardware], compatible ?? [], inf.Length == 0 ? 0x400u : 0x180200Au,
            inf.Length == 0 ? 28u : 0u, inf.Length == 0 ? "" : "oem42.inf",
            inf.Length == 0 ? "" : Store + "\\" + inf, section, provider, version, service, deviceClass);

    private static ThxBaseAudioNode Usb(string model) =>
        N(@"USB\VID_1532&PID_" + Profile(model).UsbProductId + @"\fixture", "", "") with
        {
            HardwareIds = [],
            Status = 0,
            Problem = 0,
            Class = "",
        };

    private static ThxBaseAudioNode IntelRoot(bool bound = false) => N(@"PCI\VEN_8086&DEV_E328&SUBSYS_30101A58&REV_04\3&11583659&0&F8",
        @"PCI\PARENT", @"PCI\VEN_8086&DEV_E328&SUBSYS_30101A58&REV_04", bound ? "IntcAudioBus.inf" : "",
        bound ? "IntcAudioBusPTLplus.NT" : "", bound ? "IntcAudioBus" : "", bound ? "Intel(R) Corporation" : "",
        bound ? "20.43.12634.0" : "", compatible: [@"PCI\VEN_8086&DEV_E328&CC_040380"]);

    private static ThxBaseAudioNode Realtek(string model = "RZ09-0528", bool bound = false) =>
        N(@"HDAUDIO\FUNC_01&VEN_10EC&DEV_0298&SUBSYS_1A58300E&REV_1000\4&1F0A2D4E&0&0001", @"PCI\HDA",
            Profile(model).CodecHardwareIds.Single(), bound ? "HDXACPRazer.inf" : "",
            bound ? "IntcAzAudModel.NTamd64" : "", bound ? "IntcAzAudAddService" : "",
            bound ? "Realtek Semiconductor Corp." : "", bound ? "6.0.9906.1" : "", "MEDIA", [@"HDAUDIO\FUNC_01"]);

    private static ThxBaseAudioNode[] IntelGraph()
    {
        ThxAudioCompatibilityProfile profile = Profile("RZ09-0581");
        ThxBaseAudioNode root = IntelRoot(true);
        var oed = N(@"INTELAUDIO\DSP_CTLR_DEV_E328&VEN_8086&DEV_0222&SUBSYS_30101A58&REV_0004\5&OED", root.Id,
            @"INTELAUDIO\DSP_CTLR_DEV_E328&VEN_8086&DEV_0222&SUBSYS_30101A58&REV_0004",
            "IntcOED.inf", "IntcOED_PTL_11.NT", "IntcOED", "Intel(R) Corporation", "20.43.12634.0");
        var sdw = N(@"INTELAUDIO\SDW_CTLR_DEV_E328&VEN_8086&DEV_0333&SUBSYS_30101A58\6&SDW", oed.Id,
            @"INTELAUDIO\SDW_CTLR_DEV_E328&VEN_8086&DEV_0333&SUBSYS_30101A58",
            "IntcSdwBus.inf", "IntcSdwBus.NT", "IntcSdwBus", "Intel(R) Corporation", "20.43.12634.0");
        var peripheral = N(@"SOUNDWIRE\PERIPHERAL\7&P", sdw.Id,
            @"SOUNDWIRE\SDCA_PERIPHERAL&MAN_025D&PART_0721&VER_03&SUBSYS_30101A58",
            "sdcamfd.inf", "SdcaMfd_Device.NT", "SdcaMfdInbox", "Microsoft", "10.0.26100.1", "System",
            [@"SOUNDWIRE\SDCA_PERIPHERAL"]);
        var function = N(@"SOUNDWIRE\FUNCTION\8&F", peripheral.Id,
            @"SOUNDWIRE\SDCA_FUNCTION_11&MAN_025D&FUNC_0721&TYPE_0B&VER_01&ADR_04&LID_03&UID_00&SUBSYS_30101A58",
            "sdcaclass.inf", "SdcaClass_Device.NT", "SdcaClassInbox", "Microsoft", "10.0.26100.1", "MEDIA",
            [@"SDCA_11\AUDIOFUNCTION"]);
        var dynamic = N(@"SOUNDWIRE\DYNAMIC\9&D", function.Id, profile.CodecHardwareIds[3], "sdcaclass.inf",
            "SdcaClass_Device_Child.NT", "", "Microsoft", "10.0.26100.1", "MEDIA") with
        { HardwareIds = [profile.CodecHardwareIds[3], @"SDCA\DynamicEnumChild"] };
        var aggregator = N(@"SOUNDWIRE\AGGREGATOR\9&A", sdw.Id, @"SOUNDWIRE\SDCA_AGGREGATOR", "sdcaaggregator.inf",
            "SdcaAggregator_Device.NT", "SdcaAggregatorInbox", "Microsoft", "10.0.26100.1", "MEDIA");
        var aggregated = N(@"SOUNDWIRE\AGGREGATED\10&S", aggregator.Id, profile.CodecHardwareIds[0],
            "sdcaaggregator.inf", "SdcaAggregator_ChildDevice.NT", "", "Microsoft", "10.0.26100.1", "MEDIA") with
        { HardwareIds = [profile.CodecHardwareIds[0], @"SDCA\AGGREGATEDSPEAKER"] };
        return [Usb("RZ09-0581"), root, oed, sdw, peripheral, function, dynamic, aggregator, aggregated];
    }

    private static ThxBaseAudioNode[] Replace(ThxBaseAudioNode[] nodes, string idPrefix,
        Func<ThxBaseAudioNode, ThxBaseAudioNode> change) =>
        nodes.Select(n => n.Id.StartsWith(idPrefix, StringComparison.Ordinal) ? change(n) : n).ToArray();

    private static ThxBaseAudioNode[] Without(ThxBaseAudioNode[] nodes, string idPrefix) =>
        nodes.Where(n => !n.Id.StartsWith(idPrefix, StringComparison.Ordinal)).ToArray();

    // Text that exercises the default JavaScriptEncoder: HTML-sensitive and
    // JSON-escaped ASCII, controls, DEL, Latin-1, BMP and astral characters.
    private const string Awkward = "Ünïcödé \"q\" <a&b> 'x' +y `z` back\\slash /fwd \t\n\r\b\f\u0001\u001f\u007f\u0080\u00a0\u2028\u2029\uffff 😀 \u0430";

    private static IEnumerable<ThxBaseAudioNode[]> Digests()
    {
        yield return [];
        yield return [Realtek()];
        yield return [N(@"SOUNDWIRE\ODD", Awkward, Awkward, "odd.inf", Awkward, Awkward, Awkward, Awkward, Awkward,
            [Awkward, ""]) with { Status = uint.MaxValue, Problem = 0 }];
        yield return IntelGraph();
    }

    private static IEnumerable<EvaluationCase> Evaluations()
    {
        Fault invalid = new("InvalidDataException", "Changed package member.");
        // Realtek: RZ09-0528 and RZ09-0530 share one recipe.
        yield return new("realtek unbound root can install", "RZ09-0528", [Usb("RZ09-0528"), Realtek()]);
        yield return new("realtek 0530 bound package is ready", "RZ09-0530",
            [Usb("RZ09-0530"), Realtek("RZ09-0530", true) with { HardwareIds = [Profile("RZ09-0530").CodecHardwareIds.Single()] }],
            Pinned: [new("HDXACPRazer.inf", Result: "bound-file-hashes")]);
        yield return new("realtek bound package is ready", "RZ09-0528", [Usb("RZ09-0528"), Realtek(bound: true)]);
        yield return new("realtek basic driver needs inbox trust", "RZ09-0528", [Usb("RZ09-0528"), Realtek(bound: true) with
        {
            StoreInf = Store + @"\hdaudio.inf", Section = "HdAudModel", Provider = "Microsoft",
            Version = "10.0.26100.1", Service = "HdAudAddService",
        }]);
        yield return new("realtek basic driver with untrusted inbox", "RZ09-0528", [Usb("RZ09-0528"), Realtek(bound: true) with
        {
            StoreInf = Store + @"\HDAUDIO.INF", Section = "hdaudmodel", Provider = "microsoft",
            Version = "10.0.26100.1", Service = "HdAudAddService",
        }], Inbox: [new("hdaudio.inf", Throw: new("CryptographicException", "No trusted catalog."))]);
        yield return new("realtek basic driver unhealthy", "RZ09-0528", [Usb("RZ09-0528"), Realtek(bound: true) with
        {
            StoreInf = Store + @"\hdaudio.inf", Section = "HdAudModel", Provider = "Microsoft",
            Version = "10.0.26100.1", Service = "HdAudAddService", Problem = 10,
        }]);
        yield return new("realtek newer version is preserved", "RZ09-0528",
            [Usb("RZ09-0528"), Realtek(bound: true) with { Version = "9.0.99999.0" }]);
        yield return new("realtek custom inf is preserved", "RZ09-0528",
            [Usb("RZ09-0528"), Realtek(bound: true) with { StoreInf = Store + @"\custom.inf" }]);
        yield return new("realtek pinned member changed", "RZ09-0528", [Usb("RZ09-0528"), Realtek(bound: true)],
            Pinned: [new("HDXACPRazer.inf", Throw: invalid)]);
        foreach (string type in new[] { "Win32Exception", "CryptographicException", "FileNotFoundException",
            "UnauthorizedAccessException", "IOException", "InvalidOperationException", "ArgumentException",
            "DirectoryNotFoundException", "PathTooLongException", "ArgumentOutOfRangeException" })
        {
            yield return new("realtek pinned verifier raises " + type, "RZ09-0528", [Usb("RZ09-0528"), Realtek(bound: true)],
                Pinned: [new("hdxacprazer.inf", Throw: new(type, "Private " + type + " detail.", 1168))]);
        }
        yield return new("realtek missing usb", "RZ09-0528", [Realtek()]);
        yield return new("realtek usb of another model", "RZ09-0528", [Usb("RZ09-0530"), Realtek()]);
        yield return new("realtek usb prefix only", "RZ09-0528",
            [Usb("RZ09-0528") with { Id = @"USB\VID_1532&PID_02C6X" }, Realtek()]);
        yield return new("realtek codec of another model", "RZ09-0528",
            [Usb("RZ09-0528"), Realtek("RZ09-0530")]);
        yield return new("realtek duplicate identities", "RZ09-0528",
            [Usb("RZ09-0528"), Realtek(), Realtek() with { Id = Realtek().Id.ToLowerInvariant() }]);
        yield return new("realtek incidental second root", "RZ09-0528", [Usb("RZ09-0528"), Realtek(),
            N(@"HDAUDIO\OTHER", @"PCI\OTHER", @"HDAUDIO\FUNC_01&VEN_10EC&DEV_0897&SUBSYS_1A58201E")]);
        yield return new("realtek compatible-only incidental root", "RZ09-0528", [Usb("RZ09-0528"), Realtek(),
            N(@"HDAUDIO\OTHER", @"PCI\OTHER", @"HDAUDIO\generic",
                compatible: [@"HDAUDIO\FUNC_01&VEN_10EC&DEV_0897&SUBSYS_1A58201E"])]);
        yield return new("realtek unrelated audio is hashed", "RZ09-0528", [Usb("RZ09-0528"), Realtek(),
            N(@"HDAUDIO\OTHER", @"PCI\OTHER", @"HDAUDIO\FUNC_01&VEN_10EC&DEV_0298&SUBSYS_99999999"),
            N(@"SOUNDWIRE\ODD", Awkward, Awkward, "odd.inf", Awkward, Awkward, Awkward, Awkward)]);
        yield return new("realtek root without parent", "RZ09-0528",
            [Usb("RZ09-0528"), Realtek() with { Parent = "" }]);
        yield return new("realtek unbound with stale published inf", "RZ09-0528",
            [Usb("RZ09-0528"), Realtek() with { PublishedInf = "oem99.inf" }]);
        yield return new("legacy model has no recipe", "RZ09-0482", [Usb("RZ09-0482")]);

        // Intel RZ09-0581.
        yield return new("intel unbound root can install", "RZ09-0581", [Usb("RZ09-0581"), IntelRoot()]);
        yield return new("intel unbound root with children", "RZ09-0581",
            [Usb("RZ09-0581"), IntelRoot(), IntelGraph()[2] with { Parent = IntelRoot().Id }]);
        yield return new("intel untrusted inbox role", "RZ09-0581", [Usb("RZ09-0581"), IntelRoot()],
            Inbox: [new("sdcamfd.inf", Throw: new("FileNotFoundException", "Missing inbox."))]);
        yield return new("intel complete graph is ready", "RZ09-0581", IntelGraph());
        yield return new("intel inbox untrusted on a bound codec", "RZ09-0581", IntelGraph(),
            Inbox: [new("sdcaclass.inf", Throw: new("CryptographicException", "Untrusted."))]);
        yield return new("intel root binding changed", "RZ09-0581",
            Replace(IntelGraph(), @"PCI\", n => n with { Version = "20.99.0.0" }));
        yield return new("intel root pinned verifier fails", "RZ09-0581", IntelGraph(),
            Pinned: [new("IntcAudioBus.inf", Throw: invalid)]);
        yield return new("intel duplicated oed", "RZ09-0581", [.. IntelGraph(),
            IntelGraph()[2] with { Id = @"INTELAUDIO\SECOND" }]);
        yield return new("intel sdw under root", "RZ09-0581",
            Replace(IntelGraph(), @"INTELAUDIO\SDW", n => n with { Parent = IntelRoot().Id }));
        yield return new("intel missing aggregated speaker", "RZ09-0581", Without(IntelGraph(), @"SOUNDWIRE\AGGREGATED"));
        yield return new("intel missing codecs", "RZ09-0581",
            Without(Without(IntelGraph(), @"SOUNDWIRE\AGGREGATED"), @"SOUNDWIRE\DYNAMIC"));
        yield return new("intel partial graph can install", "RZ09-0581",
            IntelGraph().Where(n => n.Id.StartsWith(@"USB\", StringComparison.Ordinal)
                || n.Id.StartsWith(@"PCI\", StringComparison.Ordinal)
                || n.Id.StartsWith(@"INTELAUDIO\DSP", StringComparison.Ordinal)).ToArray());
        yield return new("intel partial graph with soundwire", "RZ09-0581",
            IntelGraph().Where(n => !n.Id.StartsWith(@"INTELAUDIO\SDW", StringComparison.Ordinal)).ToArray());
        yield return new("intel unbound sdw child", "RZ09-0581",
            Replace(IntelGraph(), @"INTELAUDIO\SDW", n => n with
            {
                Status = 0x400,
                Problem = 28,
                PublishedInf = "",
                StoreInf = "",
                Section = "",
                Provider = "",
                Version = "",
                Service = "",
            }));
        yield return new("intel changed oed child", "RZ09-0581",
            Replace(IntelGraph(), @"INTELAUDIO\DSP", n => n with { Version = "20.99.99999.0" }));
        yield return new("intel unknown child inf", "RZ09-0581", [.. IntelGraph(),
            N(@"INTELAUDIO\UNKNOWN", IntelGraph()[2].Id, @"INTELAUDIO\UNKNOWN", "IntcFoo.inf", "Foo.NT", "Foo",
                "Intel(R) Corporation", "20.43.12634.0")]);
        yield return new("intel child with foreign ancestry", "RZ09-0581", [.. IntelGraph(),
            N(@"INTELAUDIO\ORPHAN", @"PCI\ELSEWHERE", @"INTELAUDIO\ORPHAN", "IntcDMic.inf", "IntcAudModel.NT",
                "IntcDMic", "Intel(R) Corporation", "20.43.12634.0", "MEDIA")]);
        foreach ((string inf, string section, string service, string deviceClass) in new[]
        {
            ("IntcDMic.inf", "IntcAudModel.NT", "IntcDMic", "MEDIA"),
            ("IntcBTAu.inf", "IntcAudModel.NT", "IntcBTAu", "MEDIA"),
            ("IntcUSB.inf", "IntcAudModel.NT", "IntcUSB", "MEDIA"),
            ("IntcSST.inf", "IntcAudModel.NT", "IntcSST", "MEDIA"),
            ("IntcSBtLe.inf", "Audio_Device.NT", "IntcSBtLe", "MEDIA"),
            ("IntcSSDW.inf", "Audio_Device.NT", "IntcSSdw", "MEDIA"),
        })
        {
            yield return new("intel reviewed child " + inf, "RZ09-0581", [.. IntelGraph(),
                N(@"INTELAUDIO\CHILD\" + inf, IntelGraph()[2].Id, @"INTELAUDIO\CHILD", inf, section, service,
                    "Intel(R) Corporation", "20.43.12634.0", deviceClass)]);
        }
        foreach (string version in new[] { "1.0.4139.0", "1.0.9999.0" })
        {
            yield return new("intel detection verification " + version, "RZ09-0581", [.. IntelGraph(),
                N(@"INTELAUDIO\DETECTION", IntelGraph()[2].Id,
                    @"INTELAUDIO\DIF_0000&UIF_0000&CTLR_DEV_E328&VEN_8086&DetectionVerification",
                    "DetectionVerificationDrv.inf", "IntcDVWin11.NT", "WUDFRd", "Intel(R) Corporation", version)]);
        }
        yield return new("intel codec outside soundwire", "RZ09-0581",
            Replace(IntelGraph(), @"SOUNDWIRE\DYNAMIC", n => n with { Parent = IntelRoot().Id }));
        yield return new("intel aggregated codec binding unknown", "RZ09-0581",
            Replace(IntelGraph(), @"SOUNDWIRE\AGGREGATOR", n => n with { Service = "Other" }));
        yield return new("intel peripheral part mismatch", "RZ09-0581",
            Replace(IntelGraph(), @"SOUNDWIRE\PERIPHERAL", n => n with
            {
                HardwareIds = [@"SOUNDWIRE\SDCA_PERIPHERAL&MAN_025D&PART_1320&VER_03&SUBSYS_30101A58"],
            }));
        yield return new("intel unobserved function alias", "RZ09-0581",
            Replace(Replace(IntelGraph(), @"SOUNDWIRE\FUNCTION", n => n with
            {
                HardwareIds = [@"SOUNDWIRE\SDCA_11&MAN_025D&FUNC_0721&TYPE_0B&VER_01&ADR_04&LID_03&UID_00&SUBSYS_30101A58"],
            }), @"SOUNDWIRE\DYNAMIC", n => n with
            {
                HardwareIds = [Profile("RZ09-0581").CodecHardwareIds[6], @"SDCA\DynamicEnumChild"],
            }));
        yield return new("intel codec id without dynamic suffix", "RZ09-0581",
            Replace(IntelGraph(), @"SOUNDWIRE\DYNAMIC", n => n with
            {
                HardwareIds = [Profile("RZ09-0581").CodecHardwareIds[1], @"SDCA\DynamicEnumChild"],
            }));
        yield return new("intel lower-case identities", "RZ09-0581",
            IntelGraph().Select(n => n with
            {
                Id = n.Id.ToLowerInvariant(),
                Parent = n.Parent.ToLowerInvariant(),
                HardwareIds = n.HardwareIds.Select(id => id.ToLowerInvariant()).ToArray(),
            }).ToArray());
        // The child INF map lower-cases with the invariant culture.
        foreach (string inf in new[] { "\u0130ntcOED.inf", "INTCOED.INF" })
        {
            yield return new("intel oed child named " + inf, "RZ09-0581",
                Replace(IntelGraph(), @"INTELAUDIO\DSP", n => n with { StoreInf = Store + "\\" + inf }));
        }
        yield return new("realtek awkward observation text", "RZ09-0528", [Usb("RZ09-0528"), Realtek(bound: true) with
        {
            Version = "6.0.9906.1\u00e9",
            Section = "Sec\u2028tion",
        }]);
    }

    private static IEnumerable<CaptureCase> Captures()
    {
        yield return new("host unknown", "RZ09-0581", null, IntelGraph());
        yield return new("host another model", "RZ09-0581", "RZ09-0528", IntelGraph());
        yield return new("host read fails", "RZ09-0581", null, IntelGraph(),
            HostThrow: new("UnauthorizedAccessException", "Private registry."));
        yield return new("inventory ready", "RZ09-0581", "RZ09-0581", IntelGraph());
        foreach (string type in new[] { "Win32Exception", "InvalidDataException", "IOException",
            "UnauthorizedAccessException", "CryptographicException", "InvalidOperationException", "ArgumentException" })
        {
            yield return new("inventory raises " + type, "RZ09-0528", "RZ09-0528", null,
                InventoryThrow: new(type, "Private inventory detail.", 13));
        }
    }

    private static IEnumerable<SanitizerCase> Sanitizations()
    {
        string[] tokens = ["neptu-user", "BLADE-PC", @"C:\Users\neptu-user", @"C:\Users\neptu-user\AppData\Local"];
        ThxBaseAudioAdmissionSnapshot S(string identity, string target = "", bool exact = true, bool ready = false,
            bool install = false) => new(exact, ready, install, target, identity);
        yield return new("no provider snapshot", tokens, null);
        yield return new("plain", tokens, S("The bound Realtek base package is complete and trusted. | inventory=AB"));
        yield return new("target replaced ignoring case", tokens,
            S(@"Target pci\ven_8086&dev_e328\private and PCI\VEN_8086&DEV_E328\PRIVATE again.",
                @"PCI\VEN_8086&DEV_E328\Private"));
        yield return new("sensitive tokens", tokens, S(@"Read C:\Users\neptu-user\AppData\Local\x by neptu-user on blade-pc."));
        yield return new("device identifiers", tokens, S(
            @"a PCI\VEN_1 b|USB\VID_1532&PID_02E0\x,c HDAUDIO\FUNC_01 d INTELAUDIO\X e SOUNDWIRE\Y f SDCA\Z "
            + @"g SWD\MMDEVAPI\{0} h SWC\VEN_THX&X i pci\lower j aPCI\no k _USB\no l 1SDCA\no m é PCI\yes "
            + @"n éPCI\no o ſDCA\long-s p SWC\ q (PCI\paren) r PCI\\double s PCIX\no t PCI/slash u USB\a|b,c"));
        yield return new("device identifier boundaries", tokens, S(
            "a \u0130NTELAUDIO\\dotted b \u0131ntelaudio\\dotless c \u200dPCI\\zwj d \u0301PCI\\mark "
            + "e \u00e9\u0301 PCI\\after-mark f \u2028PCI\\line g \u00a0USB\\nbsp\u3000tail"));
        yield return new("target and tokens overlap", ["blade"],
            S(@"Root PCI\BLADE\1 and blade, BLADE_X, xblade.", @"pci\blade\1"));
        yield return new("controls and whitespace", tokens, S("\t Line one\r\nline\u0001two\u007f\u0085 \u00a0"));
        yield return new("only controls", tokens, S("\u0001\u0002 \t\r\n"));
        yield return new("credentials", tokens, S("See https://user:secret@example.test/x and Authorization: Bearer abc123 and password=hunter2."));
        yield return new("long detail is cut and trimmed", tokens,
            S(new string('x', 1000) + "😀😀 " + new string(' ', 30) + "tail" + new string('y', 200)));
        yield return new("long detail counts utf16 units", tokens, S(string.Concat(Enumerable.Repeat("é😀", 400))));
        yield return new("not exact but install", tokens, S("Bad.", exact: false, install: true));
        yield return new("ready and install", tokens, S("Bad.", ready: true, install: true));
        yield return new("ready snapshot", tokens, S("Ready.", ready: true));
        yield return new("not exact", tokens, S("Not exact.", exact: false));
        yield return new("provider raises IOException", tokens, null, new("IOException", "Private detail must not escape."));
        yield return new("provider raises Win32Exception", tokens, null, new("Win32Exception", "", 5));
        yield return new("provider raises KeyNotFoundException", tokens, null, new("KeyNotFoundException", "x"));
    }
}
