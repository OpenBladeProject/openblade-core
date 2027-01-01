using System.Runtime.CompilerServices;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Threading.Channels;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's Dynamic Lighting observation is pinned against
// managed: which statuses make a laptop observable, the advisory one
// observation gives, the request IpcMessageCodec writes, and what the real
// ServiceLampArrayObservationLoop observes, sends and waits for in a sequence
// of statuses and intervals. The Rust replay reads the same file.
public sealed partial class ServiceLampArrayObservationLoopTests
{
    private const string VectorFile = "dynamic-lighting-agent-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_DYNAMIC_LIGHTING_AGENT_VECTORS";
    private static readonly string[] VectorSets = ["eligibility", "classifications", "requests", "loops"];
    private static readonly JsonSerializerOptions Readable = new() { Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };

    private const string VectorComment =
        "Recorded by ServiceLampArrayObservationLoopTests.NativeVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_DYNAMIC_LIGHTING_AGENT_VECTORS set to this directory. An eligibility "
        + "expects the listed model and product id a status makes observable, or null. A classification "
        + "expects the advisory of one connected observation, or null for no report. A request expects the "
        + "payload after the length prefix. A loop runs ServiceLampArrayObservationLoop over scripted "
        + "sources: a step first sets what is given of exact (how many exact arrays are present, or failed), "
        + "setting (or failed) and reply (the ControlOperationStatus, or failed), then publishes a status or "
        + "reconnects, or lets the pending interval elapse. It expects the step's observed product ids, sent "
        + "reports and requested intervals in seconds.";

    private const string Inputs = """
        {
        "eligibility":[
        {"model":"RZ09-0528","verified":true,"access":0},
        {"model":"RZ09-0529","verified":true,"access":0},
        {"model":"RZ09-0509","verified":true,"access":0},
        {"model":"RZ09-0510","verified":true,"access":0},
        {"model":"RZ09-0530","verified":true,"access":0},
        {"model":" rz09-0528XXXX ","verified":true,"access":0},
        {"model":"RZ09-0581","verified":true,"access":0},
        {"model":"RZ09-0483","verified":true,"access":0},
        {"model":"RZ09-9999","verified":true,"access":0},
        {"model":"","verified":true,"access":0},
        {"model":null,"verified":true,"access":0},
        {"model":"RZ09-0528","verified":false,"access":0},
        {"model":"RZ09-0528","verified":true,"access":1},
        {"model":"RZ09-0528","verified":true,"access":2}
        ],
        "classifications":[
        {"exact":0,"setting":"NotConfigured"},
        {"exact":0,"setting":"Enabled"},
        {"exact":0,"setting":"Disabled"},
        {"exact":1,"setting":"NotConfigured"},
        {"exact":1,"setting":"Enabled"},
        {"exact":1,"setting":"Disabled"},
        {"exact":2,"setting":"NotConfigured"},
        {"exact":2,"setting":"Enabled"},
        {"exact":2,"setting":"Disabled"}
        ],
        "requests":[
        {"request":"aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee","model":"RZ09-0528","advisory":2},
        {"request":"0f8fad5b-d9cb-469f-a165-70867728950e","model":"RZ09-0530","advisory":1}
        ],
        "loops":[
        {"name":"first-report","steps":[{"exact":1,"setting":"Enabled","reply":0,"status":{"model":"RZ09-0529"}}]},
        {"name":"switch-off","steps":[{"exact":1,"setting":"Disabled","reply":0,"status":{"model":"RZ09-0528"}}]},
        {"name":"no-array","steps":[{"exact":0,"setting":"NotConfigured","reply":0,"status":{"model":"RZ09-0528"}}]},
        {"name":"duplicate-arrays","steps":[{"exact":2,"setting":"Enabled","reply":0,"status":{"model":"RZ09-0528"}},{"exact":1,"elapse":true}]},
        {"name":"already-published","steps":[{"exact":1,"setting":"Enabled","reply":0,"status":{"model":"RZ09-0528","advisory":2}},{"elapse":true},{"setting":"Disabled","elapse":true}]},
        {"name":"published-then-forgotten","steps":[{"exact":1,"setting":"Enabled","reply":0,"status":{"model":"RZ09-0529"}},{"status":{"model":"RZ09-0529","advisory":2}},{"elapse":true},{"status":{"model":"RZ09-0529"}},{"elapse":true}]},
        {"name":"recorded-but-unpublished","steps":[{"exact":1,"setting":"Enabled","reply":0,"status":{"model":"RZ09-0529"}},{"elapse":true}]},
        {"name":"refused","steps":[{"exact":1,"setting":"Enabled","reply":2,"status":{"model":"RZ09-0529"}},{"elapse":true}]},
        {"name":"applied-is-not-stored","steps":[{"exact":1,"setting":"Enabled","reply":1,"status":{"model":"RZ09-0529"}}]},
        {"name":"failed-observation","steps":[{"exact":"failed","setting":"Enabled","reply":0,"status":{"model":"RZ09-0529"}},{"exact":1,"elapse":true}]},
        {"name":"failed-setting","steps":[{"exact":0,"setting":"failed","reply":0,"status":{"model":"RZ09-0529"}},{"setting":"NotConfigured","elapse":true}]},
        {"name":"failed-report","steps":[{"exact":1,"setting":"Enabled","reply":"failed","status":{"model":"RZ09-0529"}},{"reply":0,"elapse":true}]},
        {"name":"reconnect","steps":[{"exact":1,"setting":"Enabled","reply":0,"status":{"model":"RZ09-0529","advisory":2}},{"reconnect":true},{"status":{"model":"RZ09-0529"}}]},
        {"name":"other-session","steps":[{"exact":1,"setting":"Enabled","reply":0,"status":{"model":"RZ09-0529","access":1}},{"status":{"model":"RZ09-0529"}},{"status":{"model":"RZ09-0529","access":1}}]},
        {"name":"unverified","steps":[{"exact":1,"setting":"Enabled","reply":0,"status":{"model":"RZ09-0529","verified":false}}]},
        {"name":"unlisted-model","steps":[{"exact":1,"setting":"Enabled","reply":0,"status":{"model":"RZ09-0581"}}]}
        ]
        }
        """;

    [Fact]
    public async Task NativeVectors_MatchTheManagedObservationLoopAndCodec()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        bool regenerating = !string.IsNullOrEmpty(output);
        string path = Path.Combine(regenerating ? output! : AppContext.BaseDirectory, VectorFile);
        JsonObject expected = JsonNode.Parse(Inputs)!.AsObject();
        JsonObject root = regenerating
            ? JsonNode.Parse(Inputs)!.AsObject()
            : JsonNode.Parse(await File.ReadAllTextAsync(path))!.AsObject();

        // The file holds exactly the reviewed cases.
        Assert.True(JsonNode.DeepEquals(InputsOnly(root), InputsOnly(expected)));

        var failures = new List<string>();
        foreach (string set in VectorSets)
        {
            foreach (JsonNode? entry in root[set]!.AsArray())
            {
                JsonObject vector = entry!.AsObject();
                JsonNode? observed = set switch
                {
                    "eligibility" => Eligible(vector),
                    "classifications" => Classified(vector),
                    "requests" => await EncodedAsync(vector),
                    _ => await LoopAsync(vector),
                };
                if (regenerating)
                {
                    vector["expect"] = observed;
                }
                else if (!JsonNode.DeepEquals(vector["expect"], observed))
                {
                    failures.Add($"{set} {vector.ToJsonString()}: {observed?.ToJsonString()}");
                }
            }
        }

        if (regenerating)
        {
            // One case per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":").Append(JsonSerializer.Serialize(VectorComment, Readable));
            foreach (string set in VectorSets)
            {
                text.Append(",\n\"").Append(set).Append("\":[\n")
                    .AppendJoin(",\n", root[set]!.AsArray().Select(row => row!.ToJsonString(Readable)))
                    .Append("\n]");
            }
            text.Append("\n}\n");
            await File.WriteAllTextAsync(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        Assert.Empty(failures);

        static JsonObject InputsOnly(JsonObject root)
        {
            var inputs = (JsonObject)root.DeepClone();
            inputs.Remove("comment");
            foreach (string set in VectorSets)
            {
                foreach (JsonNode? row in inputs[set]!.AsArray())
                {
                    row!.AsObject().Remove("expect");
                }
            }

            return inputs;
        }
    }

    private static ServiceStatusSnapshot VectorStatus(JsonObject inputs)
    {
        ServiceStatusSnapshot status = Status(access: null);
        return status with
        {
            DeviceVerified = (bool?)inputs["verified"] ?? true,
            ControlAccess = (SessionControlAccess)((int?)inputs["access"] ?? 0),
            Firmware = (string?)inputs["model"] is { } model
                ? status.Firmware! with { ModelNumber = model }
                : null,
            WindowsDynamicLightingAdvisory = (WindowsDynamicLightingAdvisory)((int?)inputs["advisory"] ?? 0),
        };
    }

    private static JsonObject? Eligible(JsonObject vector) =>
        LampArraySessionEligibility.FromStatus(VectorStatus(vector)) is { Profile: { } profile }
            ? new JsonObject { ["model"] = profile.ModelNumber, ["productId"] = (int)profile.ProductId }
            : null;

    private static LampArrayObservation ExactObservation(int exact) => ApprovedObservation() with
    {
        EnumeratedDeviceCount = exact,
        ExactDeviceCount = exact,
        IsConnected = exact == 1 ? true : null,
    };

    private static JsonValue? Classified(JsonObject vector) =>
        WindowsDynamicLightingAdvisoryClassifier.Classify(
            ExactObservation((int)vector["exact"]!),
            Enum.Parse<DynamicLightingUserSetting>((string)vector["setting"]!)) is { } advisory
                ? JsonValue.Create((int)advisory)
                : null;

    private static async Task<JsonNode> EncodedAsync(JsonObject vector)
    {
        using var stream = new MemoryStream();
        await IpcMessageCodec.WriteRequestAsync(
            stream,
            new ReportWindowsDynamicLightingAdvisoryRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.Parse((string)vector["request"]!),
                (string)vector["model"]!,
                (WindowsDynamicLightingAdvisory)(int)vector["advisory"]!),
            CancellationToken.None);
        byte[] frame = stream.ToArray();
        Assert.Equal(frame.Length - 4, BitConverter.ToInt32(frame, 0));
        return JsonValue.Create(Encoding.UTF8.GetString(frame, 4, frame.Length - 4));
    }

    private static async Task<JsonNode> LoopAsync(JsonObject vector)
    {
        var script = new Script();
        var loop = new ServiceLampArrayObservationLoop(
            script,
            script,
            delay: script.DelayAsync,
            settingSource: script,
            advisoryReporter: script.ReportAsync);
        using var cancellation = new CancellationTokenSource(TimeSpan.FromSeconds(30));
        Task running = loop.RunAsync(cancellation.Token);
        LampArraySessionEligibility? eligibility = null;
        var results = new JsonArray();
        foreach (JsonNode? entry in vector["steps"]!.AsArray())
        {
            JsonObject step = entry!.AsObject();
            script.Set(step);
            // The loop observes once for each new eligibility and for each
            // interval that ends, and then asks for its next interval.
            bool observes = step["elapse"] is not null;
            if (observes)
            {
                script.Elapse();
            }
            else
            {
                ServiceStatusSnapshot? status = step["status"] is JsonObject inputs ? VectorStatus(inputs) : null;
                LampArraySessionEligibility? next = status is null
                    ? null
                    : LampArraySessionEligibility.FromStatus(status);
                observes = next is not null && next != eligibility;
                eligibility = next;
                await script.PublishAsync(status, cancellation.Token);
            }

            if (observes)
            {
                await WaitUntilAsync(() => script.HasInterval, cancellation.Token);
            }

            // Anything the loop does beyond that would be recorded too.
            await Task.Delay(30, cancellation.Token);
            results.Add(script.Take());
        }

        await cancellation.CancelAsync();
        await running;
        return results;
    }

    /// <summary>The loop's every source, with what one step recorded.</summary>
    private sealed class Script :
        IServiceStatusWatcher,
        ILampArrayObservationSource,
        IDynamicLightingUserSettingSource
    {
        private readonly object sync = new();
        private readonly Channel<ServiceWatchUpdate> updates = Channel.CreateUnbounded<ServiceWatchUpdate>();
        private readonly SemaphoreSlim handled = new(0);
        private JsonArray observed = [];
        private JsonArray sent = [];
        private JsonArray intervals = [];
        private TaskCompletionSource? interval;
        private JsonNode? exact;
        private JsonNode? setting;
        private JsonNode? reply;

        internal bool HasInterval
        {
            get { lock (sync) { return intervals.Count != 0; } }
        }

        internal void Set(JsonObject step)
        {
            lock (sync)
            {
                exact = step["exact"] ?? exact;
                setting = step["setting"] ?? setting;
                reply = step["reply"] ?? reply;
            }
        }

        internal void Elapse()
        {
            lock (sync) { interval!.SetResult(); }
        }

        internal async Task PublishAsync(ServiceStatusSnapshot? status, CancellationToken token)
        {
            updates.Writer.TryWrite(status is null
                ? new ServiceWatchUpdate.Reconnecting()
                : new ServiceWatchUpdate.Connected(status));
            await handled.WaitAsync(token);
        }

        internal JsonObject Take()
        {
            lock (sync)
            {
                var step = new JsonObject { ["observed"] = observed, ["sent"] = sent, ["intervals"] = intervals };
                (observed, sent, intervals) = ([], [], []);
                return step;
            }
        }

        public async IAsyncEnumerable<ServiceWatchUpdate> WatchStatusAsync(
            [EnumeratorCancellation] CancellationToken token)
        {
            await foreach (ServiceWatchUpdate update in updates.Reader.ReadAllAsync(token))
            {
                yield return update;
                handled.Release();
            }
        }

        public Task<LampArrayObservation> ObserveAsync(ushort productId, CancellationToken cancellationToken)
        {
            lock (sync)
            {
                observed.Add((int)productId);
                return Failed(exact)
                    ? Task.FromException<LampArrayObservation>(new IOException())
                    : Task.FromResult(ExactObservation((int)exact!));
            }
        }

        public DynamicLightingUserSetting Read()
        {
            lock (sync)
            {
                return Failed(setting)
                    ? throw new InvalidDataException()
                    : Enum.Parse<DynamicLightingUserSetting>((string)setting!);
            }
        }

        internal Task<ControlOperationResult> ReportAsync(
            ReportWindowsDynamicLightingAdvisoryRequest request,
            CancellationToken cancellationToken)
        {
            lock (sync)
            {
                sent.Add(new JsonObject { ["model"] = request.ModelNumber, ["advisory"] = (int)request.Advisory });
                return Failed(reply)
                    ? Task.FromException<ControlOperationResult>(new IOException())
                    : Task.FromResult(new ControlOperationResult((ControlOperationStatus)(int)reply!, "scripted"));
            }
        }

        internal async Task DelayAsync(TimeSpan requested, CancellationToken cancellationToken)
        {
            TaskCompletionSource pending;
            lock (sync)
            {
                intervals.Add(requested.TotalSeconds);
                interval = pending = new(TaskCreationOptions.RunContinuationsAsynchronously);
            }
            await pending.Task.WaitAsync(cancellationToken);
        }

        private static bool Failed(JsonNode? value) =>
            value!.GetValueKind() == JsonValueKind.String && (string)value! == "failed";
    }
}
