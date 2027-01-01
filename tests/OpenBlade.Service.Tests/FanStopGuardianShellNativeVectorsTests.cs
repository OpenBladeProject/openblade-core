using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.FanStop;

namespace OpenBlade.Service.Tests;

// The native guardian process shell (tools/openblade-windows-host/src/fan_stop_process
// and rust/crates/openblade-domain/src/fan_stop/guardian.rs) is pinned against the
// managed owner's wire and store: the snapshots Program.ExecuteOwner and RunOwnerAsync
// publish (built here with Program.cs's own expressions), the Service command frames
// RunOwnerAsync's serviceReader turns into signal bytes, So6120GuardianSignals' lease,
// FanStopGuardianStore.RecordOwnerResult and the proxy's owner identity frame. No row
// starts a process, opens a pipe or reads a device.
public sealed class FanStopGuardianShellNativeVectorsTests : IDisposable
{
    private const string Vectors = "fan-stop-guardian-shell-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_GUARDIAN_SHELL_VECTORS";
    private static readonly Guid Operation = new("6f1c2b6e-1d2a-4c55-9a3e-0f3c5a7b9d10");

    private const string Comment =
        "Recorded by FanStopGuardianShellNativeVectorsTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_GUARDIAN_SHELL_VECTORS set to this directory. The operation is "
        + "6f1c2b6e-1d2a-4c55-9a3e-0f3c5a7b9d10 unless a row names another. A snapshot row builds the status "
        + "Program.cs publishes for its kind (starting 205, stopped 265-269, returning 299-301, completed "
        + "314-321, refused 340-345, recovery 352-356, startupRefused 111-114) from its inputs and records "
        + "FanStopGuardianTransport's UTF-8 JSON as text. A command row decodes its text as RunOwnerAsync's "
        + "serviceReader does (141-144) and records the signal byte it feeds (1 heartbeat, 2 Auto) or null "
        + "where the reader disconnects. A signals row runs So6120GuardianSignals over a manual clock with "
        + "its lease and startup lease in milliseconds; each step advances the clock, receives a byte, "
        + "reports a disconnect or checks the deadline, and records Receive's result (null for other steps), "
        + "the stop reason (None 0, ExplicitAuto 1, CallerDisconnected 2, LeaseExpired 3) and whether the "
        + "first heartbeat arrived. An ownerResult row reserves the operation when reserved is true, then "
        + "records each snapshot step through FanStopGuardianStore.RecordOwnerResult and records whether it "
        + "was accepted (or the exception type) and the owner-result.json text after all steps. An identity "
        + "row records FanStopGuardianOwnerIdentity's JSON. The Service's side follows. A beat row records "
        + "the FanStopGuardianCommand WindowsFanStopGuardianClient.PumpAsync writes (232-234) for its kind, "
        + "power and continueStop. A status row decodes its text as RunAsync reads a status frame (166) and "
        + "applies RunAsync's shape checks without its operation and revision checks (167-170): it records "
        + "the accepted status as FanStopGuardianTransport's JSON, or the exception type. An identityRead "
        + "row decodes its text as RunAsync reads the proxy's identity frame (155) and records the identity "
        + "or the exception type.";

    private static readonly string[] Sections =
        ["snapshots", "commands", "signals", "ownerResult", "identity", "beats", "statuses", "identityReads"];
    private readonly string root = Path.Combine(Path.GetTempPath(), "OpenBlade.GuardianShellVectors", Guid.NewGuid().ToString("N"));

    public void Dispose()
    {
        if (Directory.Exists(root)) { Directory.Delete(root, recursive: true); }
    }

    [Fact]
    public void NativeFanStopGuardianShellVectors_MatchManagedOwner()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, Vectors)
            : Path.Combine(output, Vectors);
        JsonObject vectors = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        Assert.Equal(["comment", .. Sections], vectors.Select(member => member.Key).ToArray());
        if (!string.IsNullOrEmpty(output)) { vectors["comment"] = Comment; }
        Assert.Equal(Comment, (string)vectors["comment"]!);
        var failures = new List<string>();
        var names = new HashSet<string>();

        foreach (JsonObject row in Rows("snapshots"))
        {
            Record(row, "json", Text(Snapshot(row)));
        }

        foreach (JsonObject row in Rows("commands"))
        {
            Record(row, "byte", Command((string)row["text"]!));
        }

        foreach (JsonObject row in Rows("signals"))
        {
            Record(row, "expect", Signals(row));
        }

        foreach (JsonObject row in Rows("ownerResult"))
        {
            string machineData = Path.Combine(root, ((string)row["name"]!).Replace('/', '_'));
            Directory.CreateDirectory(machineData);
            var store = new FanStopGuardianStore(machineData, (_, _) => { });
            if ((bool)row["reserved"]!) { store.Reserve(new(Operation, 42, DateTime.UnixEpoch.Ticks)); }
            var steps = new JsonArray();
            foreach (JsonNode? step in row["steps"]!.AsArray())
            {
                string outcome = "accepted";
                try { store.RecordOwnerResult(Snapshot(step!.AsObject())); }
                catch (Exception exception) when (exception is IOException or InvalidDataException or JsonException)
                {
                    outcome = exception.GetType().Name;
                }
                steps.Add(outcome);
            }

            Record(row, "outcomes", steps);
            string result = Path.Combine(store.RunRoot(Operation), "owner-result.json");
            Record(row, "file", File.Exists(result) ? File.ReadAllText(result, Encoding.UTF8) : null);
        }

        foreach (JsonObject row in Rows("identity"))
        {
            Record(row, "json", Text(new FanStopGuardianOwnerIdentity((int)row["pid"]!, (long)row["startUtcTicks"]!)));
        }

        foreach (JsonObject row in Rows("beats"))
        {
            var power = (int?)row["power"] is int value ? (PowerSource?)value : null;
            Record(row, "json", Text(new FanStopGuardianCommand(Operation, (FanStopGuardianCommandKind)(int)row["kind"]!,
                power, (bool)row["continueStop"]!)));
        }

        foreach (JsonObject row in Rows("statuses"))
        {
            (string? status, string? error) = Status((string)row["text"]!);
            Record(row, "status", status);
            Record(row, "error", error);
        }

        foreach (JsonObject row in Rows("identityReads"))
        {
            (FanStopGuardianOwnerIdentity? identity, string? error) = Read<FanStopGuardianOwnerIdentity>((string)row["text"]!);
            Record(row, "identity", identity is null ? null
                : new JsonObject { ["pid"] = identity.Pid, ["startUtcTicks"] = identity.StartUtcTicks });
            Record(row, "error", error);
        }

        if (!string.IsNullOrEmpty(output))
        {
            var text = new StringBuilder("{\n\"comment\":").Append(vectors["comment"]!.ToJsonString());
            foreach (string section in Sections)
            {
                text.Append(",\n\"").Append(section).Append("\":[\n")
                    .AppendJoin(",\n", vectors[section]!.AsArray().Select(row => row!.ToJsonString()))
                    .Append("\n]");
            }

            text.Append("\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        Assert.Empty(failures);

        IEnumerable<JsonObject> Rows(string section)
        {
            foreach (JsonNode? entry in vectors[section]!.AsArray())
            {
                JsonObject row = entry!.AsObject();
                Assert.True(names.Add((string)row["name"]!), (string?)row["name"]);
                yield return row;
            }
        }

        void Record(JsonObject row, string member, JsonNode? observed)
        {
            if (!string.IsNullOrEmpty(output)) { row[member] = observed; }
            else if (!JsonNode.DeepEquals(row[member], observed))
            {
                failures.Add($"{row["name"]} {member}: {observed?.ToJsonString() ?? "null"}");
            }
        }
    }

    private static string Text<T>(T value) =>
        Encoding.UTF8.GetString(JsonSerializer.SerializeToUtf8Bytes(value, FanStopGuardianTransport.Json));

    // Program.cs's own expressions for each status it publishes.
    private static FanStopGuardianSnapshot Snapshot(JsonObject row)
    {
        Guid operation = row["operation"] is { } id ? Guid.Parse((string)id!) : Operation;
        long revision = (long?)row["revision"] ?? 1;
        bool stopConfirmed = (bool?)row["stopConfirmed"] ?? false;
        var endReason = (FanStopEndReason)((int?)row["endReason"] ?? 0);
        string? reason = (string?)row["reason"];
        FanStopGuardianSnapshot Status(FanStopGuardianPhase phase, string? text = null) =>
            new(operation, revision, phase, StopConfirmed: stopConfirmed, Reason: text) { EndReason = endReason };
        FanStopGuardianSnapshot value = (string)row["kind"]! switch
        {
            "starting" => Status(FanStopGuardianPhase.Starting) with { CommandPending = true },
            "stopped" => Status(FanStopGuardianPhase.Stopped) with
            {
                ConfirmedState = FanStopObservedState.Stopped,
                ObservedPowerSource = (PowerSource)(int)row["power"]!,
            },
            "returning" => Status(FanStopGuardianPhase.ReturningToAutomatic, reason) with
            {
                CommandPending = true,
                ConfirmedState = (bool)row["stoppedObserved"]! ? FanStopObservedState.Stopped : FanStopObservedState.Unknown,
            },
            "completed" => Status(FanStopGuardianPhase.Completed, reason) with
            {
                ConfirmedState = FanStopObservedState.Automatic,
                AutoConfirmed = true,
                CleanupConfirmed = true,
                JournalComplete = true,
                NativeReleased = true,
            },
            "refused" => Status(FanStopGuardianPhase.Refused, reason) with
            {
                KnownNotSubmitted = true,
                ConfirmedState = FanStopObservedState.Ordinary,
                NativeReleased = true,
            },
            "recovery" => Status(FanStopGuardianPhase.RecoveryRequired, reason) with
            {
                Unresolved = true,
                Failure = (string?)row["failure"],
            },
            "startupRefused" => new FanStopGuardianSnapshot(operation, 1, FanStopGuardianPhase.Refused,
                NativeReleased: true, ConfirmedState: FanStopObservedState.Ordinary,
                Reason: $"Guardian startup refused before acquisition ({(string)row["error"]!}).")
            { KnownNotSubmitted = true },
            var kind => throw new InvalidDataException($"unknown snapshot kind {kind}"),
        };
        return (bool?)row["ownerExited"] == true ? value with { OwnerExited = true } : value;
    }

    // RunOwnerAsync's serviceReader for one frame payload.
    private static JsonNode? Command(string text)
    {
        FanStopGuardianCommand command;
        try
        {
            command = JsonSerializer.Deserialize<FanStopGuardianCommand>(Encoding.UTF8.GetBytes(text), FanStopGuardianTransport.Json)
                ?? throw new InvalidDataException("Empty guardian frame.");
        }
        catch (Exception) { return null; }
        if (command.OperationId != Operation || !Enum.IsDefined(command.Kind)) { return null; }
        return command.Kind == FanStopGuardianCommandKind.Heartbeat && command.ContinueStop ? 1 : 2;
    }

    // FanStopGuardianTransport.ReadAsync's decode of one frame payload: the value, or
    // the exception type, an empty (null) frame included.
    private static (T? Value, string? Error) Read<T>(string text) where T : class
    {
        try
        {
            return JsonSerializer.Deserialize<T>(Encoding.UTF8.GetBytes(text), FanStopGuardianTransport.Json) is { } value
                ? (value, null) : (null, nameof(InvalidDataException));
        }
        catch (Exception exception) { return (null, exception.GetType().Name); }
    }

    // RunAsync's status frame and its shape checks (167-170). The operation and
    // the rising revision are the caller's checks and stay out of these rows.
    private static (string? Status, string? Error) Status(string text)
    {
        (FanStopGuardianSnapshot? next, string? error) = Read<FanStopGuardianSnapshot>(text);
        if (next is null) { return (null, error); }
        if (next.OwnerExited || !Enum.IsDefined(next.Phase) || !Enum.IsDefined(next.ConfirmedState)
            || !Enum.IsDefined(next.EndReason) || next.Reason?.Length > 1024 || next.Failure?.Length > 1024)
        { return (null, nameof(InvalidDataException)); }
        return (Text(next), null);
    }

    private static JsonArray Signals(JsonObject row)
    {
        var clock = new ManualClock();
        var signals = new So6120GuardianSignals(clock, TimeSpan.FromMilliseconds((int)row["leaseMs"]!),
            TimeSpan.FromMilliseconds((int)row["startupLeaseMs"]!));
        var observed = new JsonArray();
        try
        {
            foreach (JsonNode? item in row["steps"]!.AsArray())
            {
                (string kind, JsonNode? value) = item!.AsObject().Single();
                JsonNode? returned = null;
                switch (kind)
                {
                    case "advanceMs": clock.Advance(TimeSpan.FromMilliseconds((int)value!)); break;
                    case "receive": returned = signals.Receive((byte)(int)value!); break;
                    case "disconnect": signals.CallerDisconnected(); break;
                    case "check": signals.CheckDeadline(); break;
                    default: throw new InvalidDataException($"unknown signal step {kind}");
                }

                observed.Add(new JsonObject
                {
                    ["returned"] = returned,
                    ["reason"] = (int)signals.StopReason,
                    ["first"] = signals.FirstHeartbeat.IsCompleted,
                });
            }
        }
        finally { signals.DisposeAsync().AsTask().GetAwaiter().GetResult(); }
        return observed;
    }

    // Timestamps in TimeSpan ticks; the 50 ms timer never fires, so each row
    // checks the deadline explicitly.
    private sealed class ManualClock : TimeProvider
    {
        private long now = TimeSpan.TicksPerDay;

        public override long TimestampFrequency => TimeSpan.TicksPerSecond;
        public override long GetTimestamp() => now;
        public void Advance(TimeSpan by) => now += by.Ticks;
        public override ITimer CreateTimer(TimerCallback callback, object? state, TimeSpan dueTime, TimeSpan period) => new Idle();

        private sealed class Idle : ITimer
        {
            public bool Change(TimeSpan dueTime, TimeSpan period) => true;
            public void Dispose() { }
            public ValueTask DisposeAsync() => ValueTask.CompletedTask;
        }
    }
}
