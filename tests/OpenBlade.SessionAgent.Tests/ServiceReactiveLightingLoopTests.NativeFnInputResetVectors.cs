using System.Collections.Concurrent;
using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent releases its shared Fn observation where the real
// managed loop runs ResetFunctionPInput. Each row delivers native Service
// status frames, reconnects and a failed status stream to the loop and
// records, per step, whether the loop reset its source's Fn input. The driver
// rows also record what the loop gives the driver's function row on a
// RZ09-0484. The Rust openblade-domain fn_input_reset tests and the Agent's
// roles replay the same file.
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
        + "expect holds, per step, whether the loop called its source's ResetFunctionPInput. "
        + "driverRows are rows whose frames are base with driverBase and then the step's patch: expect holds, per step, "
        + "that reset, IsBlade18DriverFunctionRowAdmitted and ReadFunctionKeyPrimaryMode (null when unknown).";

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

    private const string RecordedDriverRowBase =
        "{'firmware':{'modelNumber':'RZ09-0484'},'capabilities':{'hostManagedLaptopControls':[1,2],'oneShotLaptopControls':[]}}";

    private static readonly (string Name, string[] Steps)[] NativeDriverRowRows =
    [
        ("the status names the mode",
            ["{}", "{'functionKeyPrimary':0}", "{'functionKeyPrimary':1}", "{}",
                "{'functionKeyPrimary':0," + RecordedPluggedIn + "}"]),
        ("the power source's profile names it",
            ["{" + RecordedPluggedIn + "}", "{'activePowerSource':1," + RecordedPluggedIn + "}",
                "{'activePowerSource':1,'profiles':{'battery':{'laptopBehavior':" + Behavior(mode: "1") + "}}}",
                "{'activePowerSource':2,'profiles':{'usbC':{'laptopBehavior':" + Behavior(mode: "1") + "}}}",
                "{'activePowerSource':2," + RecordedPluggedIn + "}"]),
        ("the effective behavior overrides the profile",
            ["{'effectiveLaptopBehavior':" + Behavior(mode: "1") + "}",
                "{'effectiveLaptopBehavior':" + Behavior(mode: "0") + "," + RecordedPluggedIn + "}",
                "{'effectiveLaptopBehavior':" + Behavior(gaming: "false") + "," + RecordedPluggedIn + "}",
                "{'effectiveLaptopBehavior':" + Behavior(startup: "true") + "," + RecordedPluggedIn + "}",
                "{'effectiveLaptopBehavior':" + Behavior(policy: "{'blockWindowsKey':false,'blockAltTab':false}")
                    + "," + RecordedPluggedIn + "}",
                "{'effectiveLaptopBehavior':" + Behavior() + "," + RecordedPluggedIn + "}"]),
        ("the power source is not classified",
            ["{'activePowerSource':3,'externalPowerPresent':true," + RecordedPluggedIn + "}",
                "{'activePowerSource':3," + RecordedPluggedIn + "}",
                "{'observationReason':3," + RecordedPluggedIn + "}",
                "{'observationReason':3,'externalPowerPresent':true," + RecordedPluggedIn + "}",
                "{" + RecordedPluggedIn + "}"]),
        ("the control is not the host's",
            ["{'capabilities':{'hostManagedLaptopControls':[2]}}", "{}",
                "{'capabilities':{'hostManagedLaptopControls':[]}}",
                "{'capabilities':{'hostManagedLaptopControls':[1]}}"]),
        ("admission leaves and returns",
            ["{}", "{'controlAccess':1}", "{}", "{'writesBlocked':true}", "{}", "{'deviceVerified':false}", "{}",
                "{'keyboardDriverModeActive':false}", "{'keyboardDriverModeActive':null}"]),
        ("reconnect", ["{}", "reconnect", "{}", "{}"]),
        ("status stream fails", ["{}", "fail"]),
    ];

    private static string RecordedPluggedIn =>
        "'profiles':{'pluggedIn':{'laptopBehavior':" + Behavior(mode: "1") + "}}";

    private static string Behavior(
        string startup = "null", string mode = "null", string gaming = "null", string policy = "null") =>
        "{'startupAnimationEnabled':" + startup + ",'functionKeyPrimary':" + mode + ",'gamingModeEnabled':" + gaming
        + ",'gamingModeKeyPolicy':" + policy + "}";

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
        string driverFrame = PatchedStatusFrame(baseFrame, (string)root["driverBase"]!);
        var failures = new List<string>();
        foreach (JsonNode? entry in root["rows"]!.AsArray().Concat(root["driverRows"]!.AsArray()))
        {
            JsonObject row = entry!.AsObject();
            bool driver = ReferenceEquals(row.Parent, root["driverRows"]);
            JsonArray observed = await RecordFnInputResetsAsync(
                driver ? driverFrame : baseFrame,
                row["steps"]!.AsArray().Select(step => (string)step!).ToArray(),
                driver ? ObserveDriverRow : ObserveReset);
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
                .Append("\n],\n\"driverBase\":")
                .Append(root["driverBase"]!.ToJsonString())
                .Append(",\n\"driverRows\":[\n")
                .AppendJoin(",\n", root["driverRows"]!.AsArray().Select(row => row!.ToJsonString()))
                .Append("\n]\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        Assert.Empty(failures);
    }

    private static string PatchedStatusFrame(string baseFrame, string patch)
    {
        JsonObject frame = JsonNode.Parse(baseFrame)!.AsObject();
        Merge(frame["status"]!.AsObject(), JsonNode.Parse(patch.Replace('\'', '"'))!.AsObject());
        return frame.ToJsonString();
    }

    private static JsonNode ObserveReset(RecordingSource source, bool reset) => reset;

    private static JsonNode ObserveDriverRow(RecordingSource source, bool reset) => new JsonObject
    {
        ["reset"] = reset,
        ["admitted"] = source.IsBlade18DriverFunctionRowAdmitted(),
        ["primary"] = (int?)source.ReadFunctionKeyPrimaryMode(),
    };

    private static async Task<JsonArray> RecordFnInputResetsAsync(
        string baseFrame,
        string[] steps,
        Func<RecordingSource, bool, JsonNode> observe)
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
                resets.Add(observe(source, Volatile.Read(ref source.FunctionPResetCount) != before));
                break;
            }

            if (steps[index] == "reconnect")
            {
                client.Reconnect();
            }
            else
            {
                client.Publish(await DecodeNativeStatusAsync(PatchedStatusFrame(baseFrame, steps[index])));
            }

            // The loop has applied the update once it asks for the next one.
            int delivered = index + 1;
            await WaitUntilAsync(() => client.DeliveryCount == delivered);
            resets.Add(observe(source, Volatile.Read(ref source.FunctionPResetCount) != before));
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
        string frame = PatchedStatusFrame(
            (string)JsonNode.Parse(subscription)!["frames"]![0]!["frame"]!,
            RecordedFnInputBase);
        return new JsonObject
        {
            ["comment"] = NativeFnInputResetComment,
            ["base"] = frame,
            ["rows"] = RowInputs(NativeFnInputResetRows),
            ["driverBase"] = RecordedDriverRowBase,
            ["driverRows"] = RowInputs(NativeDriverRowRows),
        };

        static JsonArray RowInputs((string Name, string[] Steps)[] rows) =>
            new(rows.Select(static row => (JsonNode)new JsonObject
            {
                ["name"] = row.Name,
                ["steps"] = new JsonArray(row.Steps.Select(static step => (JsonNode)step).ToArray()),
            }).ToArray());
    }

    private static JsonObject FnInputResetInputsOnly(JsonObject root)
    {
        var inputs = (JsonObject)root.DeepClone();
        inputs.Remove("comment");
        foreach (JsonNode? row in inputs["rows"]!.AsArray().Concat(inputs["driverRows"]!.AsArray()))
        {
            row!.AsObject().Remove("expect");
        }

        return inputs;
    }
}
