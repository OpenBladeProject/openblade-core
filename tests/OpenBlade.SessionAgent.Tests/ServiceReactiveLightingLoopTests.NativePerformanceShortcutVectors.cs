using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.SessionAgent;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's performance-shortcut composition is pinned
// against the real managed loop. Each row patches a native Service status
// frame, delivers it, presses the shortcut, and records what managed
// selected and showed, the one request it sent, and its previews in order.
// The Rust test the_managed_loop_s_recorded_shortcuts_match replays each
// frame through the native decoder and composition. Regenerate with
// OPENBLADE_REGENERATE_NATIVE_PERFORMANCE_SHORTCUT_COMPOSITION_VECTORS.
public sealed partial class ServiceReactiveLightingLoopTests
{
    private const string NativePerformanceShortcutComposition = "performance-shortcut-composition-vectors.json";
    private const string RegenerateNativePerformanceShortcutComposition =
        "OPENBLADE_REGENERATE_NATIVE_PERFORMANCE_SHORTCUT_COMPOSITION_VECTORS";

    private const string NativePerformanceShortcutCompositionComment =
        "Recorded by ServiceReactiveLightingLoopTests.NativePerformanceShortcutVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_PERFORMANCE_SHORTCUT_COMPOSITION_VECTORS set to this directory. "
        + "Each row's frame is the first special-key-native-subscription-frames.json frame (a native "
        + "Service RZ09-0581 status) with the row's patch. The real ServiceReactiveLightingLoop receives "
        + "it, takes presses from source (always 0, the dedicated button: Fn+P runs through the "
        + "shared default Fn layer, which the native Agent does not port) inside one quiet "
        + "period, and every reply is Applied with the message Applied. selected lists the presets "
        + "ShowSelected showed, applied the ShowApplied messages, failed the ShowFailed count, request "
        + "the one override (value, lifetime, customPerformance) or cycle (source) sent, and previews "
        + "the preview presets in the order they were sent, null a clear.";

    // Each patch is JSON written with single quotes.
    private static readonly (string Name, int Presses, string Patch)[] NativePerformanceShortcutRows =
    [
        ("plugged in", 1, "{}"),
        ("plugged in, a burst", 4, "{}"),
        ("plugged in, Performance desired", 1, "{'desiredState':{'performance':{'value':2,'source':1}}}"),
        ("an external change starts from the confirmed preset", 1,
            "{'externalChanges':[0],'confirmedState':{'performance':0}}"),
        ("an external change without a confirmed preset starts from the desired one", 1,
            "{'externalChanges':[0],'confirmedState':{'performance':null}}"),
        ("battery", 1, "{'activePowerSource':1,'desiredState':{'performance':{'value':4,'source':1}}}"),
        ("battery, a burst", 3, "{'activePowerSource':1,'desiredState':{'performance':{'value':4,'source':1}}}"),
        ("USB-C", 2, "{'activePowerSource':2}"),
        ("no capabilities", 3, "{'capabilities':null}"),
        ("Custom carries the plugged-in profile's levels", 1,
            "{'desiredState':{'performance':{'value':2,'source':1}},'capabilities':{'performancePresets':[1,0,2,3,4,5]},"
            + "'profiles':{'pluggedIn':{'customPerformance':{'cpu':2,'gpu':1,'maximumFans':false,'gpuClockOffsets':null}}}}"),
        ("Custom carries the USB-C profile's levels", 1,
            "{'activePowerSource':2,'desiredState':{'performance':{'value':2,'source':1}},'capabilities':{'performancePresets':[1,0,2,3,4,5]},"
            + "'profiles':{'usbC':{'customPerformance':{'cpu':0,'gpu':1,'maximumFans':false,'gpuClockOffsets':null}}}}"),
        ("writes blocked", 2, "{'writesBlocked':true}"),
        ("unverified", 1, "{'deviceVerified':false}"),
        ("unclassified external power", 3, "{'activePowerSource':3,'externalPowerPresent':true}"),
        ("a retained power source is unclassified", 1,
            "{'observationReason':3,'externalPowerPresent':true}"),
        ("unclassified Custom carries the override's levels", 1,
            "{'activePowerSource':3,'externalPowerPresent':true,'desiredState':{'performance':{'value':2,'source':1}},"
            + "'capabilities':{'performancePresets':[1,0,2,3,4,5]},'performanceOverride':{'value':5,'lifetime':0,"
            + "'customPerformance':{'cpu':2,'gpu':1,'maximumFans':false,'gpuClockOffsets':null},'gpuClockTuning':null}}"),
        ("unclassified Custom carries the confirmed levels", 1,
            "{'activePowerSource':3,'externalPowerPresent':true,'desiredState':{'performance':{'value':2,'source':1}},"
            + "'capabilities':{'performancePresets':[1,0,2,3,4,5]},"
            + "'confirmedState':{'performance':5,'customPerformance':{'cpu':2,'gpu':0,'maximumFans':false,'gpuClockOffsets':null}}}"),
        ("unclassified Custom falls back to the default levels", 1,
            "{'activePowerSource':3,'externalPowerPresent':true,'desiredState':{'performance':{'value':2,'source':1}},"
            + "'capabilities':{'performancePresets':[1,0,2,3,4,5]},"
            + "'confirmedState':{'performance':5,'customPerformance':{'cpu':2,'gpu':2,'maximumFans':false,'gpuClockOffsets':null}}}"),
        ("unclassified Custom with unsupported levels is skipped", 1,
            "{'activePowerSource':3,'externalPowerPresent':true,'desiredState':{'performance':{'value':2,'source':1}},"
            + "'capabilities':{'performancePresets':[1,0,2,3,4,5]},'performanceOverride':{'value':5,'lifetime':0,"
            + "'customPerformance':{'cpu':2,'gpu':2,'maximumFans':false,'gpuClockOffsets':null},'gpuClockTuning':null}}"),
        ("unclassified Custom with maximum fans needs Automatic fans", 1,
            "{'activePowerSource':3,'externalPowerPresent':true,'desiredState':{'performance':{'value':2,'source':1}},"
            + "'capabilities':{'performancePresets':[1,0,2,3,4,5],'customPerformance':{'supportsMaximumFans':true}},"
            + "'confirmedState':{'fans':1},'performanceOverride':{'value':5,'lifetime':0,"
            + "'customPerformance':{'cpu':1,'gpu':2,'maximumFans':true,'gpuClockOffsets':null},'gpuClockTuning':null}}"),
        ("unclassified Custom with maximum fans on Automatic fans", 1,
            "{'activePowerSource':3,'externalPowerPresent':true,'desiredState':{'performance':{'value':2,'source':1}},"
            + "'capabilities':{'performancePresets':[1,0,2,3,4,5],'customPerformance':{'supportsMaximumFans':true}},"
            + "'performanceOverride':{'value':5,'lifetime':0,"
            + "'customPerformance':{'cpu':1,'gpu':2,'maximumFans':true,'gpuClockOffsets':null},'gpuClockTuning':null}}"),
        ("unclassified without external power", 1, "{'activePowerSource':3}"),
        ("unclassified without ordinary control", 1,
            "{'activePowerSource':3,'externalPowerPresent':true,'capabilities':{'supportsOrdinaryThermalControlOnUnclassifiedExternalPower':false}}"),
        ("unclassified in another session", 1, "{'activePowerSource':3,'externalPowerPresent':true,'controlAccess':1}"),
        ("unclassified with a HyperBoost restore pending", 1,
            "{'activePowerSource':3,'externalPowerPresent':true,'hyperBoostRestorePending':true}"),
        ("unclassified with HyperBoost active", 1,
            "{'activePowerSource':3,'externalPowerPresent':true,'confirmedState':{'performance':null,'hyperBoostActive':true}}"),
        ("unclassified without confirmed fans", 1,
            "{'activePowerSource':3,'externalPowerPresent':true,'confirmedState':{'fans':null}}"),
        ("unclassified with an unconfirmed performance write", 1,
            "{'activePowerSource':3,'externalPowerPresent':true,'unconfirmedWrites':[0]}"),
        ("unclassified with an unconfirmed fan write", 1,
            "{'activePowerSource':3,'externalPowerPresent':true,'unconfirmedWrites':[1]}"),
    ];

    [Fact]
    public async Task NativePerformanceShortcutVectors_MatchTheManagedLoop()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativePerformanceShortcutComposition);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, NativePerformanceShortcutComposition)
            : Path.Combine(output, NativePerformanceShortcutComposition);
        JsonArray inputs = NativePerformanceShortcutInputs();
        JsonObject[] rows = string.IsNullOrEmpty(output)
            ? JsonNode.Parse(File.ReadAllText(path))!["rows"]!.AsArray().Select(row => row!.AsObject()).ToArray()
            : inputs.Select(row => row!.AsObject()).ToArray();

        // The file holds exactly the reviewed rows.
        Assert.True(JsonNode.DeepEquals(
            new JsonArray(rows.Select(row => (JsonNode)InputOnly(row)).ToArray()),
            inputs));

        var failures = new List<string>();
        foreach (JsonObject row in rows)
        {
            JsonObject observed = await RecordPerformanceShortcutAsync(
                (string)row["frame"]!,
                (int)row["source"]!,
                (int)row["presses"]!);
            foreach ((string name, JsonNode? value) in observed)
            {
                if (!string.IsNullOrEmpty(output))
                {
                    row[name] = value?.DeepClone();
                }
                else if (!JsonNode.DeepEquals(row[name], value))
                {
                    failures.Add($"{row["name"]}: {name} {value?.ToJsonString() ?? "null"}");
                }
            }
        }

        if (!string.IsNullOrEmpty(output))
        {
            var text = new StringBuilder("{\n\"comment\":")
                .Append(JsonValue.Create(NativePerformanceShortcutCompositionComment).ToJsonString())
                .Append(",\n\"rows\":[\n")
                .AppendJoin(",\n", rows.Select(row => row.ToJsonString()))
                .Append("\n]\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        Assert.Empty(failures);
    }

    private static async Task<JsonObject> RecordPerformanceShortcutAsync(string frame, int source, int presses)
    {
        ServiceStatusSnapshot status = await DecodeNativeStatusAsync(frame);
        var client = new WatchClient();
        var factory = new RecordingSourceFactory();
        var notifications = new RecordingNotificationSink();
        await using var loop = new ServiceReactiveLightingLoop(
            client,
            factory,
            new ServiceReactiveLightingLoopOptions(
                ShortcutNotifications: notifications,
                PerformanceShortcutQuietPeriod: TimeSpan.FromMilliseconds(100)));
        using var cancellation = new CancellationTokenSource();
        Task running = loop.RunAsync(cancellation.Token);
        await WaitUntilAsync(() => factory.CreateCount == 1);
        client.Publish(status);
        // The loop has applied the status once it asks for the next one.
        await WaitUntilAsync(() => client.DeliveryCount == 1);

        for (int press = 0; press < presses; press++)
        {
            factory.Last!.PublishPerformanceShortcut((PerformanceShortcutSource)source);
        }

        await WaitUntilAsync(() => client.PerformanceSelections.Count + client.PerformanceShortcuts.Count == 1);
        // The send clears its press's preview last.
        await WaitUntilAsync(() => client.PerformancePreviews.Any(preview => preview.Preset is null));
        // The outcome follows the clear; nothing else is sent.
        await Task.Delay(TimeSpan.FromMilliseconds(300));
        cancellation.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => running);

        JsonObject request = client.PerformanceSelections.TryPeek(out PerformanceOverride? sent)
            ? new JsonObject
            {
                ["override"] = new JsonObject
                {
                    ["value"] = (int)sent.Value,
                    ["lifetime"] = (int)sent.Lifetime,
                    ["customPerformance"] = sent.CustomPerformance is { } custom
                        ? new JsonObject
                        {
                            ["cpu"] = (int)custom.Cpu,
                            ["gpu"] = (int)custom.Gpu,
                            ["maximumFans"] = custom.MaximumFans,
                            ["gpuClockOffsets"] = custom.GpuClockOffsets is null ? null : "set",
                        }
                        : null,
                },
            }
            : new JsonObject { ["cycle"] = (int)Assert.Single(client.PerformanceShortcuts) };
        Assert.True(client.PerformanceSelections.Count + client.PerformanceShortcuts.Count == 1);
        return new JsonObject
        {
            ["selected"] = new JsonArray(notifications.Selected.Select(preset => (JsonNode)(int)preset).ToArray()),
            ["applied"] = new JsonArray(notifications.AppliedMessages.Select(message => (JsonNode)message).ToArray()),
            ["failed"] = notifications.FailureMessages.Count,
            ["request"] = request,
            ["previews"] = new JsonArray(client.PerformancePreviews
                .Select(preview => preview.Preset is { } preset ? (JsonNode)(int)preset : null)
                .ToArray()),
        };
    }

    private static JsonArray NativePerformanceShortcutInputs()
    {
        string subscription = File.ReadAllText(Path.Combine(AppContext.BaseDirectory, NativeSpecialKeyFrames));
        string baseFrame = (string)JsonNode.Parse(subscription)!["frames"]![0]!["frame"]!;
        // The recorded status is writes-blocked on unclassified power; every
        // row starts from a writable, plugged-in status with Driver mode
        // active, Balanced desired and confirmed, on Automatic fans.
        const string Writable =
            "{'writesBlocked':false,'activePowerSource':0,'keyboardDriverModeActive':true,'externalPowerPresent':false,"
            + "'hyperBoostRestorePending':false,'unconfirmedWrites':[],'observationReason':0,"
            + "'desiredState':{'performance':{'value':1,'source':1}},"
            + "'confirmedState':{'performance':1,'fans':0,'hyperBoostActive':false}}";
        var rows = new JsonArray();
        foreach ((string name, int presses, string patch) in NativePerformanceShortcutRows)
        {
            JsonObject frame = JsonNode.Parse(baseFrame)!.AsObject();
            JsonObject status = frame["status"]!.AsObject();
            Merge(status, JsonNode.Parse(Writable.Replace('\'', '"'))!.AsObject());
            Merge(status, JsonNode.Parse(patch.Replace('\'', '"'))!.AsObject());
            rows.Add(new JsonObject
            {
                ["name"] = name,
                ["source"] = (int)PerformanceShortcutSource.DedicatedButton,
                ["presses"] = presses,
                ["frame"] = frame.ToJsonString(),
            });
        }

        return rows;
    }

    // Objects merge member by member; anything else replaces.
    private static void Merge(JsonObject target, JsonObject patch)
    {
        foreach ((string name, JsonNode? value) in patch)
        {
            if (value is JsonObject inner && target[name] is JsonObject existing)
            {
                Merge(existing, inner);
            }
            else
            {
                target[name] = value?.DeepClone();
            }
        }
    }

    private static JsonObject InputOnly(JsonObject row) => new()
    {
        ["name"] = row["name"]?.DeepClone(),
        ["source"] = row["source"]?.DeepClone(),
        ["presses"] = row["presses"]?.DeepClone(),
        ["frame"] = row["frame"]?.DeepClone(),
    };
}
