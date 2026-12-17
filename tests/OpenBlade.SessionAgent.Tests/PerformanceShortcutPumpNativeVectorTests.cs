using System.Diagnostics;
using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native Session Agent's performance-shortcut coalescing is pinned
// against managed PerformanceShortcutTriggerPump. Each schedule runs on a
// real pump with the vector's quiet period; every event is at least 120 ms
// from any wake the pump can make, so the recorded sends do not depend on
// timer jitter, even on a loaded runner. The schedules run at once to keep
// the test short; each waits only on its own timers.
// The Rust pump tests replay the same schedules on a scripted clock.
public sealed class PerformanceShortcutPumpNativeVectorTests
{
    private const string VectorFile = "performance-shortcut-pump-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_PERFORMANCE_SHORTCUT_PUMP_VECTORS";
    private const int QuietPeriodMilliseconds = 400;

    private const string Comment =
        "Recorded by PerformanceShortcutPumpNativeVectorTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_PERFORMANCE_SHORTCUT_PUMP_VECTORS set to this directory. Each "
        + "schedule drives a fresh PerformanceShortcutTriggerPump with quietMs: at its time in "
        + "milliseconds an event is press (TryEnqueue of the press numbered id), clear "
        + "(ClearPending) or release (the send in progress returns). With hold false every send "
        + "returns at once. expect lists the ids the pump sent, in order.";

    private static readonly (string Name, bool Hold, string[] Events)[] Schedules =
    [
        ("one press", false, ["0:press:1"]),
        ("a burst sends its last press", false, ["0:press:1", "120:press:2", "240:press:3"]),
        ("a press in the second quiet period", false, ["0:press:1", "240:press:2", "660:press:3"]),
        ("separate presses", false, ["0:press:1", "1000:press:2"]),
        ("a press after the take", false, ["0:press:1", "600:press:2"]),
        ("presses during a send", true, ["0:press:1", "600:press:2", "720:press:3", "1000:release", "1800:release"]),
        ("a cleared press", false, ["0:press:1", "200:clear", "800:press:2"]),
        ("a press after a clear", false, ["0:press:1", "120:clear", "240:press:2"]),
        ("a clear during a send", true, ["0:press:1", "600:press:2", "720:clear", "1000:release"]),
    ];

    [Fact]
    public async Task NativeVectors_MatchManagedPerformanceShortcutTriggerPump()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, VectorFile)
            : Path.Combine(output, VectorFile);
        var expected = new JsonObject
        {
            ["comment"] = Comment,
            ["quietMs"] = QuietPeriodMilliseconds,
            ["schedules"] = ScheduleInputs(),
        };
        JsonObject root = string.IsNullOrEmpty(output)
            ? JsonNode.Parse(File.ReadAllText(path))!.AsObject()
            : expected;

        // The file holds exactly the reviewed schedules.
        Assert.True(JsonNode.DeepEquals(InputsOnly(root), InputsOnly(expected)));

        JsonObject[] rows = root["schedules"]!.AsArray().Select(row => row!.AsObject()).ToArray();
        JsonArray[] observed = await Task.WhenAll(rows.Select(row => ReplayAsync(
            (bool)row["hold"]!,
            row["events"]!.AsArray().Select(step => (string)step!).ToArray())));
        var failures = new List<string>();
        for (int index = 0; index < rows.Length; index++)
        {
            if (!string.IsNullOrEmpty(output))
            {
                rows[index]["expect"] = observed[index];
            }
            else if (!JsonNode.DeepEquals(rows[index]["expect"], observed[index]))
            {
                failures.Add($"{rows[index]["name"]}: {observed[index].ToJsonString()}");
            }
        }

        if (!string.IsNullOrEmpty(output))
        {
            var text = new StringBuilder("{\n\"comment\":")
                .Append(root["comment"]!.ToJsonString())
                .Append(",\n\"quietMs\":")
                .Append(QuietPeriodMilliseconds)
                .Append(",\n\"schedules\":[\n")
                .AppendJoin(",\n", rows.Select(row => row.ToJsonString()))
                .Append("\n]\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        Assert.Empty(failures);
    }

    private static async Task<JsonArray> ReplayAsync(bool hold, string[] events)
    {
        var sent = new List<long>();
        var sync = new object();
        TaskCompletionSource? inFlight = null;
        var pump = new PerformanceShortcutTriggerPump(
            async (intent, cancellationToken) =>
            {
                TaskCompletionSource? release = null;
                lock (sync)
                {
                    sent.Add(intent.Generation);
                    if (hold)
                    {
                        release = inFlight = new TaskCompletionSource(
                            TaskCreationOptions.RunContinuationsAsynchronously);
                    }
                }

                if (release is not null)
                {
                    await release.Task.WaitAsync(cancellationToken);
                }
            },
            TimeSpan.FromMilliseconds(QuietPeriodMilliseconds));
        Stopwatch clock = Stopwatch.StartNew();
        foreach (string item in events)
        {
            string[] parts = item.Split(':');
            int at = int.Parse(parts[0]);
            TimeSpan wait = TimeSpan.FromMilliseconds(at) - clock.Elapsed;
            if (wait > TimeSpan.Zero)
            {
                await Task.Delay(wait);
            }

            switch (parts[1])
            {
                case "press":
                    Assert.True(pump.TryEnqueue(new PerformanceShortcutIntent(
                        PerformanceShortcutSource.FunctionP, null, null, long.Parse(parts[2]))));
                    break;
                case "clear":
                    _ = pump.ClearPending();
                    break;
                case "release":
                    lock (sync)
                    {
                        inFlight?.TrySetResult();
                        inFlight = null;
                    }

                    break;
            }
        }

        // Long enough for any pending press to be taken.
        await Task.Delay(TimeSpan.FromMilliseconds(3 * QuietPeriodMilliseconds));
        await pump.DisposeAsync();
        lock (sync)
        {
            return new JsonArray(sent.Select(id => (JsonNode)id).ToArray());
        }
    }

    private static JsonObject InputsOnly(JsonObject root)
    {
        var inputs = (JsonObject)root.DeepClone();
        inputs.Remove("comment");
        foreach (JsonNode? row in inputs["schedules"]!.AsArray())
        {
            row!.AsObject().Remove("expect");
        }

        return inputs;
    }

    private static JsonArray ScheduleInputs()
    {
        var rows = new JsonArray();
        foreach ((string name, bool hold, string[] events) in Schedules)
        {
            rows.Add(new JsonObject
            {
                ["name"] = name,
                ["hold"] = hold,
                ["events"] = new JsonArray(events.Select(item => (JsonNode)item).ToArray()),
            });
        }

        return rows;
    }
}
