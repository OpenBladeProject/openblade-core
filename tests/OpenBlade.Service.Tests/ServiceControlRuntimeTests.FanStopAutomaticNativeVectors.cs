using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;

namespace OpenBlade.Service.Tests;

// The native Fan Stop domain's cool timer (rust/crates/openblade-domain/src/fan_stop/automatic.rs)
// is pinned against managed MaintainAutomaticFanStopAsync. Each row drives the
// real runtime through the automatic Fan Stop harness (guardian backend, manual
// clock, scripted temperature source): every step is one MaintainFanCurveAsync
// pass, and the timer's private state after it is recorded. The Rust domain
// test replays the same file through fan_stop::automatic.
public sealed partial class ServiceControlRuntimeTests
{
    private const string FanStopAutomaticNativeVectors = "fan-stop-automatic-vectors.json";
    private const string RegenerateFanStopAutomaticNativeVectors =
        "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_AUTOMATIC_VECTORS";

    private const string FanStopAutomaticNativeComment =
        "Recorded by ServiceControlRuntimeTests.FanStopAutomaticNativeVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_AUTOMATIC_VECTORS set to this directory. Times are 100 ns "
        + "ticks. Each row builds the automatic Fan Stop harness (GuardianFanStopBackend, USB-C, Balanced, "
        + "Fan Stop evidence), saves its settings merged over the defaults (camelCase), which arms "
        + "automatic Stop and resets the timer, and sets the temperature source to its reading. A step "
        + "with advance moves the manual clock by its ticks and runs one MaintainFanCurveAsync pass: "
        + "reading, when present, replaces the source's reading from then on; latency advances the clock "
        + "inside the read; canceled holds the read until its two-second deadline fires; fail makes the "
        + "read throw. A rebind step replaces the eligibility with an armed one of the next generation, "
        + "without a pass. Each expect row, and initial before the first step, holds the timer after the "
        + "step: sampledAutomaticFanStopEpoch and the eligibility generation relative to the row's "
        + "starting generation, automaticFanStopCoolSince and automaticFanStopLastSample relative to the "
        + "row's starting clock, and the pass's tick: Due when it started Stop, else Reset when no last "
        + "sample remains, Warm when no cool interval remains, otherwise Cooling; null for a fail or "
        + "rebind step. Steps after the first Due are not run, so a row's steps end at it.";

    private const BindingFlags AutomaticTimerField = BindingFlags.Instance | BindingFlags.NonPublic;

    private static readonly string[] AutomaticPassOptions = ["reading", "latency", "canceled"];

    [Fact]
    public async Task FanStopAutomaticNativeVectors_MatchManagedRuntime()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateFanStopAutomaticNativeVectors);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, FanStopAutomaticNativeVectors)
            : Path.Combine(output, FanStopAutomaticNativeVectors);
        JsonObject root = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        Assert.Equal(["comment", "timer"], root.Select(member => member.Key).ToArray());
        if (!string.IsNullOrEmpty(output))
        {
            root["comment"] = FanStopAutomaticNativeComment;
        }

        Assert.Equal(FanStopAutomaticNativeComment, (string)root["comment"]!);
        var failures = new List<string>();
        var names = new HashSet<string>();
        foreach (JsonNode? entry in root["timer"]!.AsArray())
        {
            JsonObject row = entry!.AsObject();
            Assert.True(names.Add((string)row["name"]!), (string?)row["name"]);
            // Each row gets its own configuration directory, so one row's
            // saved settings cannot decide whether the next row's save arms.
            using var isolated = new ServiceControlRuntimeTests();
            (JsonObject initial, JsonArray expect) = await isolated.FanStopAutomaticTimerRowAsync(row);
            Record(row, "initial", initial);
            Record(row, "expect", expect);
        }

        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":").Append(root["comment"]!.ToJsonString())
                .Append(",\n\"timer\":[\n")
                .AppendJoin(",\n", root["timer"]!.AsArray().Select(row => row!.ToJsonString()))
                .Append("\n]\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        Assert.Empty(failures);

        void Record(JsonObject row, string member, JsonNode? observed)
        {
            if (!string.IsNullOrEmpty(output))
            {
                row[member] = observed;
            }
            else if (!JsonNode.DeepEquals(row[member], observed))
            {
                failures.Add($"{row["name"]} {member}: {observed?.ToJsonString() ?? "null"}");
            }
        }
    }

    private async Task<(JsonObject Initial, JsonArray Expect)> FanStopAutomaticTimerRowAsync(JsonObject row)
    {
        Assert.Equal(
            ["name", "settings", "reading", "steps"],
            row.Select(member => member.Key).Where(key => key is not ("initial" or "expect")).ToArray());
        FanStopSettings settings = JsonSerializer.Deserialize<FanStopSettings>(
            row["settings"]!.ToJsonString(), JsonSerializerOptions.Web)!;
        var (context, owner, clock, temperatures) = await CreateAutomaticFanStopContextAsync(settings);
        temperatures.Readings = AutomaticReadingFrom(row["reading"]);
        ServiceControlRuntime runtime = context.Runtime;
        FieldInfo eligibilityField = typeof(ServiceControlRuntime).GetField("automaticFanStopEligibility", AutomaticTimerField)!;
        Type eligibilityType = eligibilityField.FieldType;
        long startTime = clock.GetTimestamp();
        long startGeneration = Generation();
        JsonObject initial = State(null);
        var expect = new JsonArray();
        bool due = false;
        foreach (JsonNode? entry in row["steps"]!.AsArray())
        {
            // Due starts Stop, so later passes would test the owned path, not
            // the timer. They are not run; the shorter expect row shows in the
            // diff list beside every other row's.
            if (due)
            {
                break;
            }

            JsonObject step = entry!.AsObject();
            string[] keys = step.Select(member => member.Key).ToArray();
            if (keys is ["rebind"])
            {
                Assert.True((bool)step["rebind"]!);
                // Managed resets the timer whenever it arms, so only a
                // generation that changes without a reset reaches the epoch
                // check; this stands in for one.
                object armed = eligibilityType.GetProperty("Mode")!.GetValue(eligibilityField.GetValue(runtime))!;
                Assert.Equal("Armed", armed.ToString());
                eligibilityField.SetValue(runtime, Activator.CreateInstance(eligibilityType,
                    Generation() + 1, armed, FanStopAutomationPauseReason.None));
                expect.Add(State(null));
                continue;
            }

            // A pass step: advance, then any of reading, latency or canceled
            // in that order (latency and canceled exclude each other), or fail alone.
            bool fail = keys is ["advance", "fail"];
            bool canceled = step.ContainsKey("canceled");
            Assert.True(
                keys[0] == "advance"
                    && (fail || keys.Skip(1).SequenceEqual(AutomaticPassOptions.Where(step.ContainsKey)))
                    && !(canceled && step.ContainsKey("latency"))
                    && (!fail || (bool)step["fail"]!)
                    && (!canceled || (bool)step["canceled"]!),
                $"{row["name"]}: unknown step {step.ToJsonString()}");
            clock.Advance(TimeSpan.FromTicks((long)step["advance"]!));
            if (step["reading"] is { } reading)
            {
                temperatures.Readings = AutomaticReadingFrom(reading);
            }

            long latency = (long?)step["latency"] ?? 0;
            temperatures.Read = fail
                ? _ => ValueTask.FromException<FanTemperatureReadings>(new IOException("Recorded read failure"))
                : canceled
                    ? token => AfterDeadlineAsync(temperatures.Readings, token)
                    : _ =>
                    {
                        clock.Advance(TimeSpan.FromTicks(latency));
                        return ValueTask.FromResult(temperatures.Readings);
                    };
            int reads = temperatures.ReadCalls;
            int starts = owner.StartCalls;
            await runtime.MaintainFanCurveAsync(default);
            temperatures.Read = null;
            // Exactly one automatic sample per pass: the step's read.
            Assert.True(reads + 1 == temperatures.ReadCalls,
                $"{row["name"]} step {expect.Count}: {temperatures.ReadCalls - reads} reads");
            due = owner.StartCalls != starts;
            expect.Add(State(fail ? null : due ? "Due" : Field("automaticFanStopLastSample") is null ? "Reset"
                : Field("automaticFanStopCoolSince") is null ? "Warm" : "Cooling"));
        }

        return (initial, expect);

        long Generation() =>
            (long)eligibilityType.GetProperty("Generation")!.GetValue(eligibilityField.GetValue(runtime))!;

        object? Field(string name) => typeof(ServiceControlRuntime).GetField(name, AutomaticTimerField)!.GetValue(runtime);

        JsonObject State(string? tick) => new()
        {
            ["tick"] = tick,
            ["generation"] = Generation() - startGeneration,
            ["epoch"] = (long)Field("sampledAutomaticFanStopEpoch")! - startGeneration,
            ["coolSince"] = (long?)Field("automaticFanStopCoolSince") - startTime,
            ["last"] = (long?)Field("automaticFanStopLastSample") - startTime,
        };
    }

    // Every member is required, so a dropped field cannot default silently.
    private static FanTemperatureReadings AutomaticReadingFrom(JsonNode? node)
    {
        JsonObject reading = node!.AsObject();
        Assert.Equal(
            ["cpu", "gpu", "gpuInactive", "gpuPoweredDown"],
            reading.Select(member => member.Key).ToArray());
        return new(
            (int?)reading["cpu"],
            (int?)reading["gpu"],
            (bool)reading["gpuInactive"]!,
            (bool)reading["gpuPoweredDown"]!);
    }

    // Holds the read until managed's own sample deadline cancels it, then
    // returns the reading, which managed then refuses as canceled.
    private static async ValueTask<FanTemperatureReadings> AfterDeadlineAsync(
        FanTemperatureReadings readings, CancellationToken token)
    {
        try
        {
            await Task.Delay(TimeSpan.FromSeconds(30), token);
        }
        catch (OperationCanceledException)
        {
        }

        Assert.True(token.IsCancellationRequested);
        return readings;
    }
}
