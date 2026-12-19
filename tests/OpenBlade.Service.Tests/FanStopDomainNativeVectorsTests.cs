using System.Globalization;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.FanStop;

namespace OpenBlade.Service.Tests;

// The native Fan Stop domain (rust/crates/openblade-domain/src/fan_stop) is
// pinned against managed. The thermal rows replay FanStopThermalPolicy over a
// tick clock; the eligibility rows drive ServiceControlRuntime's own
// eligibility transitions and projection. The Rust domain tests read the same
// file.
public sealed class FanStopDomainNativeVectorsTests
{
    private const string NativeFanStopDomainVectors = "fan-stop-domain-vectors.json";
    private const string RegenerateNativeFanStopDomainVectors =
        "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_DOMAIN_VECTORS";

    private const string NativeFanStopDomainComment =
        "Recorded by FanStopDomainNativeVectorsTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_DOMAIN_VECTORS set to this directory. Times and ages "
        + "are 100 ns ticks. A validSamples row records FanStopThermalPolicy.IsValidSample. A thermal "
        + "row merges its settings over the defaults (camelCase, as the Web serializer reads them) and "
        + "records whether the policy admits them; an entry step calls AdmitsEntry and an observe step "
        + "advances the clock by its ticks and calls Observe. Each expect row holds the step's result, "
        + "EndReason, TerminalThermalDecision and EntryThermalDecision (celsius in invariant decimal). "
        + "An eligibility row drives the runtime's private PauseAutomaticFanStop (pause), "
        + "PauseAutomaticFanStopIfArmed (ifArmed), DisableAutomaticFanStop (disable), "
        + "ArmAutomaticFanStop with the record the last capture step read (arm), "
        + "PauseAutomaticFanStopForPowerIncrease's FanStopPowerStrength rule (power: from, to), "
        + "the PauseAutomaticFanStopIfArmed call of the session boundaries with SessionChanged (session) "
        + "and of the desired-mode boundaries with ModeChanged (mode) and "
        + "ProjectAutomaticFanStop for AutomaticEnabled and a FanStopState (project). Each expect row "
        + "holds the eligibility generation, mode (Disabled 0, Paused 1, Armed 2) and pause reason "
        + "after the step, and the arm result or the projected automation state and pause reason.";

    private static readonly string[] Sections = ["validSamples", "thermal", "eligibility"];

    private static readonly JsonSerializerOptions WebOptions = new(JsonSerializerDefaults.Web);

    [Fact]
    public void NativeFanStopDomainVectors_MatchManagedPolicy()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeFanStopDomainVectors);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, NativeFanStopDomainVectors)
            : Path.Combine(output, NativeFanStopDomainVectors);
        JsonObject root = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        Assert.Equal(["comment", .. Sections], root.Select(member => member.Key).ToArray());
        if (!string.IsNullOrEmpty(output))
        {
            root["comment"] = NativeFanStopDomainComment;
        }

        Assert.Equal(NativeFanStopDomainComment, (string)root["comment"]!);
        var failures = new List<string>();
        var names = new HashSet<string>();
        foreach (JsonNode? entry in root["validSamples"]!.AsArray())
        {
            JsonObject row = Named(entry, names);
            Sample sample = SampleFrom(row["sample"]);
            Record(row, "valid", FanStopThermalPolicy.IsValidSample(
                sample.Cpu, sample.Gpu, sample.GpuPoweredDown, sample.Age, sample.Canceled));
        }

        foreach (JsonNode? entry in root["thermal"]!.AsArray())
        {
            JsonObject row = Named(entry, names);
            (bool wellFormed, JsonArray? steps) = ReplayThermal(row);
            Record(row, "wellFormed", wellFormed);
            Record(row, "expect", steps);
        }

        foreach (JsonNode? entry in root["eligibility"]!.AsArray())
        {
            JsonObject row = Named(entry, names);
            Record(row, "expect", ReplayEligibility(row));
        }

        if (!string.IsNullOrEmpty(output))
        {
            // One row per line keeps the shared file reviewable in a diff.
            var text = new StringBuilder("{\n\"comment\":").Append(root["comment"]!.ToJsonString());
            foreach (string section in Sections)
            {
                text.Append(",\n\"").Append(section).Append("\":[\n")
                    .AppendJoin(",\n", root[section]!.AsArray().Select(row => row!.ToJsonString()))
                    .Append("\n]");
            }

            text.Append("\n}\n");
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

    private static JsonObject Named(JsonNode? entry, HashSet<string> names)
    {
        JsonObject row = entry!.AsObject();
        Assert.True(names.Add((string)row["name"]!), (string?)row["name"]);
        return row;
    }

    private sealed record Sample(int? Cpu, int? Gpu, bool GpuInactive, bool GpuPoweredDown, TimeSpan Age, bool Canceled);

    // Every member is required, so a dropped field cannot default silently.
    private static Sample SampleFrom(JsonNode? node)
    {
        JsonObject sample = node!.AsObject();
        Assert.Equal(
            ["cpu", "gpu", "gpuInactive", "gpuPoweredDown", "age", "canceled"],
            sample.Select(member => member.Key).ToArray());
        return new(
            (int?)sample["cpu"],
            (int?)sample["gpu"],
            (bool)sample["gpuInactive"]!,
            (bool)sample["gpuPoweredDown"]!,
            TimeSpan.FromTicks((long)sample["age"]!),
            (bool)sample["canceled"]!);
    }

    private static FanStopSettings SettingsFrom(JsonNode? members) => members is null
        ? FanStopSettings.Default
        : JsonSerializer.Deserialize<FanStopSettings>(members.ToJsonString(), WebOptions)!;

    private static (bool WellFormed, JsonArray? Steps) ReplayThermal(JsonObject row)
    {
        FanStopSettings settings = SettingsFrom(row["settings"]);
        if (!FanStopSettings.IsWellFormed(settings))
        {
            Assert.Throws<ArgumentException>(() => new FanStopThermalPolicy(settings, new Clock()));
            Assert.Null(row["steps"]);
            return (false, null);
        }

        var clock = new Clock();
        var policy = new FanStopThermalPolicy(settings, clock);
        var steps = new JsonArray();
        foreach (JsonNode? entry in row["steps"]!.AsArray())
        {
            JsonObject step = entry!.AsObject();
            bool result;
            if (step["entry"] is { } entrySample)
            {
                Assert.Single(step);
                Sample sample = SampleFrom(entrySample);
                result = policy.AdmitsEntry(sample.Cpu, sample.Gpu, sample.GpuInactive, sample.GpuPoweredDown,
                    sample.Age, sample.Canceled);
            }
            else
            {
                Assert.Equal(["advance", "observe"], step.Select(member => member.Key).ToArray());
                clock.Advance((long)step["advance"]!);
                Sample sample = SampleFrom(step["observe"]);
                result = policy.Observe(sample.Cpu, sample.Gpu, sample.GpuInactive, sample.GpuPoweredDown,
                    sample.Age, sample.Canceled);
            }

            steps.Add(new JsonObject
            {
                ["result"] = result,
                ["end"] = (int)policy.EndReason,
                ["terminal"] = Decision(policy.TerminalThermalDecision),
                ["entry"] = Decision(policy.EntryThermalDecision),
            });
        }

        return (true, steps);
    }

    private static JsonObject? Decision(FanStopThermalDecision? decision) => decision is null ? null : new()
    {
        ["rule"] = decision.Rule,
        ["cpu"] = Trigger(decision.Cpu),
        ["gpu"] = Trigger(decision.Gpu),
        ["window"] = decision.WindowTicks,
        ["coverage"] = decision.CoverageTicks,
    };

    private static JsonObject? Trigger(FanStopThermalTrigger? trigger) => trigger is null ? null : new()
    {
        ["celsius"] = trigger.Celsius.ToString(CultureInfo.InvariantCulture),
        ["limit"] = trigger.LimitCelsius,
    };

    private const BindingFlags Private = BindingFlags.Instance | BindingFlags.Static | BindingFlags.NonPublic;

    // The eligibility transitions touch only their own fields and the saved
    // preferences, so an uninitialised runtime carries exactly that state.
    private static JsonArray ReplayEligibility(JsonObject row)
    {
        Type runtimeType = typeof(ServiceControlRuntime);
        var runtime = (ServiceControlRuntime)RuntimeHelpers.GetUninitializedObject(runtimeType);
        FieldInfo eligibilityField = runtimeType.GetField("automaticFanStopEligibility", Private)!;
        FieldInfo preferencesField = runtimeType.GetField("preferences", Private)!;
        Type eligibilityType = eligibilityField.FieldType;
        Type modeType = runtimeType.GetNestedType("AutomaticFanStopEligibilityMode", BindingFlags.NonPublic)!;
        eligibilityField.SetValue(runtime, Activator.CreateInstance(eligibilityType,
            0L, Enum.ToObject(modeType, 1), FanStopAutomationPauseReason.Restarted));
        object? captured = null;
        var steps = new JsonArray();
        foreach (JsonNode? entry in row["steps"]!.AsArray())
        {
            JsonObject step = entry!.AsObject();
            Assert.Single(step);
            (string kind, JsonNode? value) = step.Single();
            JsonNode? result = null;
            switch (kind)
            {
                case "pause":
                    Invoke("PauseAutomaticFanStop", (FanStopAutomationPauseReason)(int)value!);
                    break;
                case "ifArmed":
                    Invoke("PauseAutomaticFanStopIfArmed", (FanStopAutomationPauseReason)(int)value!);
                    break;
                case "disable":
                    Invoke("DisableAutomaticFanStop");
                    break;
                case "capture":
                    captured = eligibilityField.GetValue(runtime);
                    break;
                case "arm":
                    result = (bool)Invoke("ArmAutomaticFanStop", captured)!;
                    break;
                case "session":
                    // BeginSessionAdmission (ServiceControlRuntime.cs) and
                    // ReleaseFanStopForLifecycleAsync (ServiceControlRuntime.FanStop.cs)
                    // pause only an armed record.
                    Invoke("PauseAutomaticFanStopIfArmed", FanStopAutomationPauseReason.SessionChanged);
                    break;
                case "mode":
                    // Every ModeChanged site, the profile, application-context and
                    // scoped-mutation boundaries, pauses only an armed record.
                    Invoke("PauseAutomaticFanStopIfArmed", FanStopAutomationPauseReason.ModeChanged);
                    break;
                case "power":
                    // PauseAutomaticFanStopForPowerIncrease reads the previous
                    // source from GetStatus(); its rule over the two strengths
                    // is replayed here (ServiceControlRuntime.FanStop.cs).
                    int from = Strength((PowerSource)(int)value![0]!);
                    int to = Strength((PowerSource)(int)value[1]!);
                    if (from > 0 && to > from)
                    {
                        Invoke("PauseAutomaticFanStopIfArmed", FanStopAutomationPauseReason.PowerChanged);
                    }

                    break;
                case "project":
                    preferencesField.SetValue(runtime, new BatteryAutomationPreferences
                    {
                        FanStopSettings = FanStopSettings.Default with
                        {
                            AutomaticEnabled = (bool)value!["automatic"]!,
                        },
                    });
                    var projected = (FanStopStatus)Invoke("ProjectAutomaticFanStop",
                        new FanStopStatus(State: (FanStopState)(int)value["state"]!))!;
                    result = new JsonArray((int)projected.AutomationState, (int)projected.AutomationPauseReason);
                    break;
                default:
                    Assert.Fail($"{row["name"]}: unknown step {kind}");
                    break;
            }

            object current = eligibilityField.GetValue(runtime)!;
            steps.Add(new JsonObject
            {
                ["generation"] = (long)eligibilityType.GetProperty("Generation")!.GetValue(current)!,
                ["mode"] = Convert.ToInt32(eligibilityType.GetProperty("Mode")!.GetValue(current),
                    CultureInfo.InvariantCulture),
                ["reason"] = (int)(FanStopAutomationPauseReason)eligibilityType.GetProperty("PauseReason")!
                    .GetValue(current)!,
                ["result"] = result,
            });
        }

        return steps;

        object? Invoke(string method, params object?[] arguments) =>
            runtimeType.GetMethod(method, Private)!.Invoke(runtime, arguments);

        static int Strength(PowerSource source) => (int)typeof(ServiceControlRuntime)
            .GetMethod("FanStopPowerStrength", Private)!.Invoke(null, [source])!;
    }

    private sealed class Clock : TimeProvider
    {
        private long now;
        public override long TimestampFrequency => TimeSpan.TicksPerSecond;
        public override long GetTimestamp() => now;
        internal void Advance(long ticks) => now += ticks;
    }
}
