using System.Collections.Concurrent;
using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent releases its shared Fn observation where the real
// managed loop runs ResetFunctionPInput. Each row delivers native Service
// status frames, reconnects and a failed status stream to the loop and
// records, per step, whether the loop reset its source's Fn input. The Rust
// openblade-domain fn_input_reset tests and the Agent's roles replay the same
// file.
public sealed partial class ServiceReactiveLightingLoopTests
{
    private const string NativeFnInputResets = "fn-input-reset-vectors.json";
    private const string RegenerateNativeFnInputResets = "OPENBLADE_REGENERATE_NATIVE_FN_INPUT_RESET_VECTORS";

    private const string NativeFnInputResetComment =
        "Recorded by ServiceReactiveLightingLoopTests.NativeFnInputResetVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_FN_INPUT_RESET_VECTORS set to this directory. base is the first "
        + "special-key-native-subscription-frames.json frame (a native Service RZ09-0581 status), writable, "
        + "plugged in, with Driver mode active. A step is reconnect (the status watcher reconnects), fail "
        + "(the status stream fails, only as a row's last step) or a patch whose frame is base with that patch, delivered to the real ServiceReactiveLightingLoop. "
        + "expect holds, per step, whether the loop called its source's ResetFunctionPInput.";

    private const string RecordedFnInputBase =
        "{'writesBlocked':false,'activePowerSource':0,'keyboardDriverModeActive':true,'externalPowerPresent':false,"
        + "'hyperBoostRestorePending':false,'unconfirmedWrites':[],'observationReason':0,'controlAccess':0}";

    // Each patch is JSON written with single quotes.
    private static readonly (string Name, string[] Steps)[] NativeFnInputResetRows =
    [
        ("Driver mode leaves and returns",
            ["{}", "{}", "{'keyboardDriverModeActive':false}", "{'keyboardDriverModeActive':false}",
                "{'keyboardDriverModeActive':null}", "{}", "{'keyboardDriverModeActive':null}",
                "{'keyboardDriverModeActive':null}"]),
        ("starts without Driver mode",
            ["{'keyboardDriverModeActive':false}", "{'keyboardDriverModeActive':false}",
                "{'keyboardDriverModeActive':null}", "{}", "{'keyboardDriverModeActive':false}"]),
        ("unverified",
            ["{}", "{'deviceVerified':false}", "{'deviceVerified':false}", "{}", "{}"]),
        ("control access and power source",
            ["{}", "{'controlAccess':1}", "{'controlAccess':1}", "{'activePowerSource':1}",
                "{'activePowerSource':1}", "{'activePowerSource':2}", "{}"]),
        ("control access changes while denied",
            ["{'controlAccess':1}", "{'controlAccess':1}", "{'controlAccess':2}", "{'controlAccess':2}"]),
        ("Driver mode leaves while control is denied",
            ["{'controlAccess':1}", "{'controlAccess':1,'keyboardDriverModeActive':false}",
                "{'controlAccess':1,'keyboardDriverModeActive':false}"]),
        ("writes blocked", ["{}", "{'writesBlocked':true}", "{'writesBlocked':true}", "{}", "{}"]),
        ("unclassified power",
            ["{}", "{'activePowerSource':3}", "{'activePowerSource':3,'externalPowerPresent':true}",
                "{'observationReason':3}", "{'observationReason':3,'externalPowerPresent':true}", "{}"]),
        ("reconnect",
            ["{}", "reconnect", "{}", "{}", "reconnect", "{'keyboardDriverModeActive':false}",
                "{'keyboardDriverModeActive':false}"]),
        ("status stream fails", ["{}", "{}", "fail"]),
        ("status stream fails after Driver mode left",
            ["{}", "{'keyboardDriverModeActive':false}", "{'keyboardDriverModeActive':false}", "fail"]),
        ("RZ09-0528",
            ["{'firmware':{'modelNumber':'RZ09-0528'}}",
                "{'firmware':{'modelNumber':'RZ09-0528'},'keyboardDriverModeActive':false}",
                "{'firmware':{'modelNumber':'RZ09-0528'},'keyboardDriverModeActive':false}",
                "{'firmware':{'modelNumber':'RZ09-0528'}}"]),
        ("model changes",
            ["{}", "{'firmware':{'modelNumber':'RZ09-0528'}}", "{'firmware':{'modelNumber':'RZ09-0528'}}", "{}"]),
        ("another model leaves Driver mode",
            ["{'firmware':{'modelNumber':'RZ09-0484'}}",
                "{'firmware':{'modelNumber':'RZ09-0484'},'keyboardDriverModeActive':false}",
                "{'firmware':{'modelNumber':'RZ09-0484'},'keyboardDriverModeActive':null}",
                "{'firmware':{'modelNumber':'RZ09-0484'}}"]),
    ];

    [Fact]
    public async Task NativeFnInputResetVectors_MatchTheManagedLoop()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeFnInputResets);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, NativeFnInputResets)
            : Path.Combine(output, NativeFnInputResets);
        JsonObject expected = NativeFnInputResetInputs();
        JsonObject root = string.IsNullOrEmpty(output)
            ? JsonNode.Parse(File.ReadAllText(path))!.AsObject()
            : expected;

        // The file holds exactly the reviewed rows.
        Assert.True(JsonNode.DeepEquals(FnInputResetInputsOnly(root), FnInputResetInputsOnly(expected)));

        string baseFrame = (string)root["base"]!;
        var failures = new List<string>();
        foreach (JsonNode? entry in root["rows"]!.AsArray())
        {
            JsonObject row = entry!.AsObject();
            JsonArray observed = await RecordFnInputResetsAsync(
                baseFrame,
                row["steps"]!.AsArray().Select(step => (string)step!).ToArray());
            if (!string.IsNullOrEmpty(output))
            {
                row["expect"] = observed;
            }
            else if (!JsonNode.DeepEquals(row["expect"], observed))
            {
                failures.Add($"{row["name"]}: {observed.ToJsonString()}");
            }
        }

        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":")
                .Append(root["comment"]!.ToJsonString())
                .Append(",\n\"base\":")
                .Append(root["base"]!.ToJsonString())
                .Append(",\n\"rows\":[\n")
                .AppendJoin(",\n", root["rows"]!.AsArray().Select(row => row!.ToJsonString()))
                .Append("\n]\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        Assert.Empty(failures);
    }

    private static async Task<JsonArray> RecordFnInputResetsAsync(string baseFrame, string[] steps)
    {
        var client = new WatchClient();
        var factory = new RecordingSourceFactory();
        var failures = new ConcurrentQueue<Exception>();
        await using var loop = new ServiceReactiveLightingLoop(
            client,
            factory,
            new ServiceReactiveLightingLoopOptions(ErrorHandler: failures.Enqueue));
        using var cancellation = new CancellationTokenSource();
        Task running = loop.RunAsync(cancellation.Token);
        await WaitUntilAsync(() => factory.CreateCount == 1);
        RecordingSource source = factory.Last!;

        var resets = new JsonArray();
        for (int index = 0; index < steps.Length; index++)
        {
            int before = Volatile.Read(ref source.FunctionPResetCount);
            if (steps[index] == "fail")
            {
                // The stream stays failed, so nothing can follow it.
                Assert.Equal(steps.Length - 1, index);
                client.FailWatch(new IOException("The status stream failed."));
                await WaitUntilAsync(() => !failures.IsEmpty);
                resets.Add(Volatile.Read(ref source.FunctionPResetCount) != before);
                break;
            }

            if (steps[index] == "reconnect")
            {
                client.Reconnect();
            }
            else
            {
                JsonObject frame = JsonNode.Parse(baseFrame)!.AsObject();
                Merge(frame["status"]!.AsObject(), JsonNode.Parse(steps[index].Replace('\'', '"'))!.AsObject());
                client.Publish(await DecodeNativeStatusAsync(frame.ToJsonString()));
            }

            // The loop has applied the update once it asks for the next one.
            int delivered = index + 1;
            await WaitUntilAsync(() => client.DeliveryCount == delivered);
            resets.Add(Volatile.Read(ref source.FunctionPResetCount) != before);
        }

        // One source served every step.
        Assert.Equal(1, factory.CreateCount);
        cancellation.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => running);
        return resets;
    }

    private static JsonObject NativeFnInputResetInputs()
    {
        string subscription = File.ReadAllText(Path.Combine(AppContext.BaseDirectory, NativeSpecialKeyFrames));
        JsonObject frame = JsonNode.Parse((string)JsonNode.Parse(subscription)!["frames"]![0]!["frame"]!)!.AsObject();
        Merge(frame["status"]!.AsObject(), JsonNode.Parse(RecordedFnInputBase.Replace('\'', '"'))!.AsObject());
        var rows = new JsonArray();
        foreach ((string name, string[] steps) in NativeFnInputResetRows)
        {
            rows.Add(new JsonObject
            {
                ["name"] = name,
                ["steps"] = new JsonArray(steps.Select(step => (JsonNode)step).ToArray()),
            });
        }

        return new JsonObject
        {
            ["comment"] = NativeFnInputResetComment,
            ["base"] = frame.ToJsonString(),
            ["rows"] = rows,
        };
    }

    private static JsonObject FnInputResetInputsOnly(JsonObject root)
    {
        var inputs = (JsonObject)root.DeepClone();
        inputs.Remove("comment");
        foreach (JsonNode? row in inputs["rows"]!.AsArray())
        {
            row!.AsObject().Remove("expect");
        }

        return inputs;
    }
}
