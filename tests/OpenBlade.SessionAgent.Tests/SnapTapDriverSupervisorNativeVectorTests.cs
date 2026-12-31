using System.Globalization;
using System.Text;
using System.Text.Json;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native Razer-driver supervisor's decisions are pinned against the managed
// SnapTapDriverSupervisor and RazerKeyboardOwnedHookEvidence they port: the
// heartbeat budgets, the rearm budget, backoff and wait, the wait for the
// session display, the proof of a killed worker's exit, the clean pauses and
// matching failures, the stop outcome, the journal discard, retry and start
// rules, the published failures, the journal and evidence bytes and latch, the
// evidence validation and the terminated-owner read. openblade-windows-host
// replays the same file. Fields are space-separated; ';' separates items and
// '|' stands for "; ".
public sealed class SnapTapDriverSupervisorNativeVectorTests
{
    private const string VectorFile = "snap-tap-driver-supervisor-vectors.txt";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_SNAP_TAP_DRIVER_SUPERVISOR_VECTORS";
    private const string Boot = "2026-01-01T00:00:00.0000000Z";
    private const string Earlier = "2025-12-31T23:59:59.9999990Z";
    private const string Later = "2026-02-01T00:00:00.0000000Z";
    private static readonly DateTimeOffset Started = new(2026, 1, 1, 0, 5, 0, TimeSpan.Zero);

    [Fact]
    public void NativeVectors_MatchManagedDriverSupervisor()
    {
        string recorded = Record();
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        if (!string.IsNullOrEmpty(output))
        {
            File.WriteAllText(Path.Combine(output, VectorFile), recorded, new UTF8Encoding(false));
            return;
        }
        string expected = File.ReadAllText(Path.Combine(AppContext.BaseDirectory, VectorFile)).ReplaceLineEndings("\n");
        Assert.Equal(expected, recorded);
    }

    private static string Record()
    {
        var text = new StringBuilder();
        text.Append("# Recorded by SnapTapDriverSupervisorNativeVectorTests; regenerate with ")
            .Append(Regenerate).Append(" set to this directory.\n");
        RecordHeartbeat(text);
        RecordRearm(text);
        RecordAwait(text);
        RecordDisplay(text);
        RecordKilled(text);
        RecordStop(text);
        RecordPause(text);
        RecordJournalRules(text);
        RecordFailures(text);
        RecordAdmission(text);
        WithDirectory(directory =>
        {
            RecordBytes(text, directory);
            RecordEvidence(text, directory);
            RecordTerminatedOwner(text, directory);
        });
        return text.ToString();
    }

    private static string Bit(bool value) => value ? "1" : "0";

    private static string Field(string? value)
    {
        if (value is null) { return "~"; }
        string field = value.Replace("; ", "|", StringComparison.Ordinal);
        Assert.DoesNotContain(' ', field);
        return field;
    }

    // "heartbeat <elapsed> <started> <progress window> <expired>"
    private static void RecordHeartbeat(StringBuilder text)
    {
        foreach (long elapsed in new long[] { 0, 1499, 1500, 1501, 9999, 10000, 10001 })
        {
            foreach (bool started in new[] { false, true })
            {
                foreach (bool progressWindow in new[] { false, true })
                {
                    text.Append(CultureInfo.InvariantCulture,
                        $"heartbeat {elapsed} {Bit(started)} {Bit(progressWindow)} {Bit(SnapTapDriverSupervisor.HeartbeatExpired(elapsed, started, progressWindow))}\n");
                }
            }
        }
    }

    // "delay <attempt> <ms>" and "rearm <times> <outcomes>": each outcome is
    // "<admitted>:<count>:<delay>" for one TryAdmitRecoveryRearm on one queue.
    private static void RecordRearm(StringBuilder text)
    {
        for (int attempt = -1; attempt <= 8; attempt++)
        {
            text.Append(CultureInfo.InvariantCulture,
                $"delay {attempt} {SnapTapDriverSupervisor.RecoveryDelayMilliseconds(attempt)}\n");
        }
        long window = SnapTapDriverSupervisor.RecoveryRearmWindowMilliseconds;
        var rows = new List<long[]>
        {
            new long[] { 0, 1, 2, 3, 4, 5, 6 },
            new long[] { 0, 1, 2, 3, 4, window - 1, window, window + 1, window + 2 },
            new long[] { 0, window, 2 * window, 3 * window },
            new long[] { 5, 5, 5, 5, 5, 5, 5 + window },
        };
        var random = new Random(18);
        for (int row = 0; row < 12; row++)
        {
            long now = 0;
            var times = new long[random.Next(4, 14)];
            for (int index = 0; index < times.Length; index++)
            {
                now += random.Next(4) switch { 0 => 0, 1 => random.Next(1, 1000), 2 => random.Next(1000, 200_000), _ => random.Next(200_000, 700_000) };
                times[index] = now;
            }
            rows.Add(times);
        }
        foreach (long[] times in rows)
        {
            var recent = new Queue<long>();
            var outcomes = times.Select(time =>
            {
                bool admitted = SnapTapDriverSupervisor.TryAdmitRecoveryRearm(recent, time);
                return string.Create(CultureInfo.InvariantCulture,
                    $"{Bit(admitted)}:{recent.Count}:{SnapTapDriverSupervisor.RecoveryDelayMilliseconds(recent.Count)}");
            });
            text.Append(CultureInfo.InvariantCulture,
                $"rearm {string.Join(';', times)} {string.Join(';', outcomes)}\n");
        }
    }

    // "await <prior> <now> <minimum> <stop after sleeps> <ready after checks>
    // <result> <slept> <checks> <announced>": -1 never stops or never readies.
    private static void RecordAwait(StringBuilder text)
    {
        (string Prior, long Now, int Minimum, int StopAfter, int ReadyAfter)[] cases =
        [
            ("-", 0, 0, -1, 0),
            ("-", 0, 0, -1, 3),
            ("-", 0, 5000, -1, 0),
            ("-", 0, 5000, -1, 2),
            ("0", 1, 0, -1, 0),
            ("0;1", 2, 0, -1, 1),
            ("0;1;2", 3, 0, -1, 0),
            ("0;1;2;3", 4, 0, -1, 0),
            ("0;1;2;3", 4, 20000, -1, 0),
            ("0;1;2;3;4", 5, 0, -1, 0),
            ("0;1;2;3;4", 600000, 0, -1, 0),
            ("-", 0, 0, 0, 0),
            ("-", 0, 0, 10, 0),
            ("-", 0, 0, 20, -1),
            ("-", 0, 0, 25, -1),
            ("0;1", 2, 5000, 99, -1),
        ];
        foreach ((string prior, long now, int minimum, int stopAfter, int readyAfter) in cases)
        {
            var recent = new Queue<long>(prior == "-" ? [] : prior.Split(';').Select(long.Parse));
            int sleeps = 0;
            long slept = 0;
            int checks = 0;
            int announced = 0;
            string? result = SnapTapDriverSupervisor.AwaitRecovery(recent, now,
                () => stopAfter >= 0 && sleeps >= stopAfter,
                () => readyAfter >= 0 && checks++ >= readyAfter || readyAfter < 0 && ++checks < 0,
                ms => { sleeps++; slept += ms; }, minimum, () => announced++);
            text.Append(CultureInfo.InvariantCulture,
                $"await {prior} {now} {minimum} {stopAfter} {readyAfter} {result ?? "-"} {slept} {checks} {announced}\n");
        }
    }

    // "display <stop after sleeps> <on after checks> <launch> <slept> <checks>
    // <paused>": -1 never stops or never turns on.
    private static void RecordDisplay(StringBuilder text)
    {
        foreach (int stopAfter in new[] { -1, 0, 1, 3 })
        {
            foreach (int onAfter in new[] { -1, 0, 3 })
            {
                if (stopAfter < 0 && onAfter < 0) { continue; }
                int sleeps = 0;
                long slept = 0;
                int checks = 0;
                int paused = 0;
                bool launch = SnapTapDriverSupervisor.WaitForDisplay(
                    () => checks++ >= onAfter && onAfter >= 0,
                    () => stopAfter >= 0 && sleeps >= stopAfter,
                    ms => { sleeps++; slept += ms; }, () => paused++);
                text.Append(CultureInfo.InvariantCulture,
                    $"display {stopAfter} {onAfter} {Bit(launch)} {slept} {checks} {paused}\n");
            }
        }
    }

    // "killed <exit after waits> <stop after waits> <stalled> <proven> <waits>
    // <first> <waited>": -1 never exits or never stops.
    private static void RecordKilled(StringBuilder text)
    {
        foreach (int exitAfter in new[] { -1, 1, 2, 4, 25, 26 })
        {
            foreach (int stopAfter in new[] { -1, 0, 1, 3 })
            {
                foreach (bool stalled in new[] { false, true })
                {
                    var waits = new List<int>();
                    bool proven = SnapTapDriverSupervisor.ConfirmKilledWorkerExit(
                        ms => { waits.Add(ms); return exitAfter >= 0 && waits.Count >= exitAfter; },
                        () => stopAfter >= 0 && waits.Count >= stopAfter, stalled);
                    text.Append(CultureInfo.InvariantCulture,
                        $"killed {exitAfter} {stopAfter} {Bit(stalled)} {Bit(proven)} {waits.Count} {waits[0]} {waits.Sum()}\n");
                }
            }
        }
    }

    private static readonly (string Code, DiagnosticFailure? Failure)[] Observed =
    [
        ("-", null),
        ("startup", SnapTapDriverSupervisor.HeartbeatTimeoutFailure(started: false)),
        ("input", SnapTapDriverSupervisor.HeartbeatTimeoutFailure(started: true)),
        ("unrequested", SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Supervisor, "SuperviseWorker", "WorkerExit", "UnrequestedExit", processExitCode: 0)),
        ("unexpected", SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Supervisor, "SuperviseWorker", "WorkerExit", "UnexpectedExit", processExitCode: 1)),
        ("worker", SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Worker, "Run", "InputLoop", "SendTimedOut", true)),
        ("certain", SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Worker, "Run", "InputLoop", "FocusChanged")),
    ];

    // "stop <clean> <exit> <observed> <reported> <pause> <released> <outcome>"
    private static void RecordStop(StringBuilder text)
    {
        foreach (bool clean in new[] { false, true })
        {
            foreach (int code in new[] { 0, 1, 3, 8, -1 })
            {
                foreach ((string observedCode, DiagnosticFailure? observed) in Observed)
                {
                    foreach ((string reportedCode, DiagnosticFailure? reported) in Observed.Where(item => item.Code is "-" or "worker" or "certain"))
                    {
                        foreach (bool pause in new[] { false, true })
                        {
                            foreach (bool released in new[] { false, true })
                            {
                                var outcome = SnapTapDriverSupervisor.DecideStop(clean, code, observed, reported, pause, released);
                                text.Append(CultureInfo.InvariantCulture,
                                    $"stop {Bit(clean)} {code} {observedCode} {reportedCode} {Bit(pause)} {Bit(released)} {outcome}\n");
                            }
                        }
                    }
                }
            }
        }
    }

    // A failure spec: component:operation:stage:reason:may:cause, with "W" and
    // "S" for the worker and supervisor components.
    private static readonly string[] FailureSpecs =
    [
        "W:Run:InputLoop:InputDesktopUnavailable:0:0",
        "W:Run:HookSetup:SubscriptionDeferred:0:0",
        "W:Run:InputLoop:FunctionRowContextFailed:0:0",
        "W:Run:InputLoop:InputDesktopUnavailable:1:0",
        "W:Run:InputLoop:InputDesktopUnavailable:0:1",
        "W:Run:HookSetup:InputDesktopUnavailable:0:0",
        "W:Run:InputLoop:SubscriptionDeferred:0:0",
        "W:Loop:InputLoop:InputDesktopUnavailable:0:0",
        "S:Run:InputLoop:InputDesktopUnavailable:0:0",
        "W:Run:InputLoop:SendTimedOut:1:0",
    ];

    private static DiagnosticFailure? ParseFailure(string spec)
    {
        if (spec == "-") { return null; }
        string[] parts = spec.Split(':');
        string component = parts[0] == "W" ? SnapTapDiagnosticFailure.Worker : SnapTapDiagnosticFailure.Supervisor;
        DiagnosticFailure? cause = parts[5] == "1"
            ? new DiagnosticFailure("SnapTapDriverTransport", "Send", "Request", "Failed")
            : null;
        return new DiagnosticFailure(component, parts[1], parts[2], parts[3], parts[4] == "1", Cause: cause);
    }

    // "pause <exit> <state> <own pid> <fresh> <failure> <clean pause>
    // <context pause> <terminal> <worker>": the last two name the matched
    // failure's reason, or "-".
    private static void RecordPause(StringBuilder text)
    {
        foreach (int code in new[] { 0, 1, 8, 9 })
        {
            foreach (SnapTapRuntimeState state in new[] { SnapTapRuntimeState.Paused, SnapTapRuntimeState.Failed, SnapTapRuntimeState.Active, SnapTapRuntimeState.RecoveryRequired })
            {
                foreach (bool ownPid in new[] { true, false })
                {
                    foreach (bool fresh in new[] { true, false })
                    {
                        foreach (string spec in FailureSpecs.Prepend("-"))
                        {
                            var status = new SnapTapRuntimeStatus(state, fresh ? Started : Started.AddTicks(-1),
                                ownPid ? 4321 : 4322, Failure: ParseFailure(spec));
                            bool clean = SnapTapDriverSupervisor.IsCleanPause(code, status, 4321, Started);
                            bool context = SnapTapDriverSupervisor.IsFunctionRowContextPause(code, status, 4321, Started);
                            string terminal = SnapTapDriverSupervisor.MatchingTerminalFailure(status, 4321, Started)?.Reason ?? "-";
                            string worker = SnapTapDriverSupervisor.MatchingWorkerFailure(status, 4321, Started)?.Reason ?? "-";
                            text.Append(CultureInfo.InvariantCulture,
                                $"pause {code} {(int)state} {Bit(ownPid)} {Bit(fresh)} {spec} {Bit(clean)} {Bit(context)} {terminal} {worker}\n");
                        }
                    }
                }
            }
        }
        text.Append(CultureInfo.InvariantCulture,
            $"pause 8 4 1 1 none {Bit(SnapTapDriverSupervisor.IsCleanPause(8, null, 4321, Started))} {Bit(SnapTapDriverSupervisor.IsFunctionRowContextPause(9, null, 4321, Started))} {SnapTapDriverSupervisor.MatchingTerminalFailure(null, 4321, Started)?.Reason ?? "-"} {SnapTapDriverSupervisor.MatchingWorkerFailure(null, 4321, Started)?.Reason ?? "-"}\n");
    }

    private static readonly (string Code, byte[][] Hooks)[] HookSets =
    [
        ("none", []),
        ("foreign", [Foreign()]),
        ("snap", [RazerSnapTapDriverProtocol.EncodeHook(0x1E, RazerKeyboardHookPurpose.SnapTap)]),
        ("row", [RazerSnapTapDriverProtocol.EncodeHook(0x3B, RazerKeyboardHookPurpose.FunctionRow)]),
        ("combined", [RazerSnapTapDriverProtocol.EncodeHook(0x20, RazerKeyboardHookPurpose.Combined)]),
        ("foreign-snap", [Foreign(), RazerSnapTapDriverProtocol.EncodeHook(0x20, RazerKeyboardHookPurpose.SnapTap)]),
    ];

    private static byte[] Foreign()
    {
        byte[] record = new byte[RazerSnapTapDriverProtocol.HookRecordLength];
        record[0] = 1;
        record[40] = 7;
        return record;
    }

    // "rules <previous boot> <current boot> <hooks> <retry> <released>
    // <discard> <retry same boot> <start>"
    private static void RecordJournalRules(StringBuilder text)
    {
        foreach (string previous in new[] { Boot, Earlier, Later, "bad" })
        {
            foreach (string current in new[] { Boot, Later })
            {
                foreach ((string code, byte[][] hooks) in HookSets)
                {
                    foreach (bool retry in new[] { false, true })
                    {
                        foreach (bool released in new[] { false, true })
                        {
                            text.Append(CultureInfo.InvariantCulture,
                                $"rules {previous} {current} {code} {Bit(retry)} {Bit(released)} {Bit(SnapTapDriverSupervisor.CanDiscardJournal(previous, current, hooks))} {Bit(SnapTapDriverSupervisor.CanRetrySameBootJournal(retry, previous, current, hooks, released))} {Bit(SnapTapDriverSupervisor.CanStartWithHooks(hooks))}\n");
                        }
                    }
                }
            }
        }
    }

    private static string Describe(DiagnosticFailure failure) => string.Create(CultureInfo.InvariantCulture,
        $"{failure.Component} {failure.Operation} {failure.Stage} {failure.Reason} {Bit(failure.MayHaveSubmitted)} {failure.ProcessExitCode?.ToString(CultureInfo.InvariantCulture) ?? "~"} {failure.Cause?.Reason ?? "~"} {Field(failure.Context)}");

    // "recovery <stage> <observed> <exit> <reported> <recovery> <failure>" and
    // "summary <observed> <reported> <recovery> <failure>", the failure as
    // component operation stage reason may exit cause context.
    private static void RecordFailures(StringBuilder text)
    {
        DiagnosticFailure native = new DiagnosticFailure(SnapTapDiagnosticFailure.Worker, "Run", "HookSetup", "HookSetupFailed",
            Cause: new DiagnosticFailure("SnapTapDriverTransport", "Set", "Request", "Failed", NativeErrorCode: 31))
        {
            Context = "Hooks=2",
        };
        (string Code, DiagnosticFailure? Failure)[] reported =
        [
            ("-", null),
            ("worker", Observed[5].Failure),
            ("certain", Observed[6].Failure),
            ("native", native),
        ];
        DiagnosticFailure withContext = SnapTapDriverSupervisor.HeartbeatTimeoutFailure(started: true) with { Context = "Seen=1" };
        (string Code, DiagnosticFailure? Failure)[] observed = [.. Observed, ("context", withContext)];
        foreach ((string observedCode, DiagnosticFailure? observedFailure) in observed)
        {
            foreach ((string reportedCode, DiagnosticFailure? reportedFailure) in reported)
            {
                foreach (string? recovery in new[] { null, "BudgetExhausted", "Stopped", "JournalUnavailable" })
                {
                    foreach (int code in new[] { 1, -1 })
                    {
                        DiagnosticFailure failure = SnapTapDriverSupervisor.RecoveryRequiredFailure(
                            "Reconciliation", observedFailure, code, reportedFailure, recovery);
                        text.Append(CultureInfo.InvariantCulture,
                            $"recovery {observedCode} {code} {reportedCode} {recovery ?? "-"} {Describe(failure)}\n");
                    }
                    if (observedFailure is not null)
                    {
                        DiagnosticFailure summary = SnapTapDriverSupervisor.WithRecovery(
                            SnapTapDriverSupervisor.WithWorkerSummary(observedFailure, reportedFailure), recovery);
                        text.Append(CultureInfo.InvariantCulture,
                            $"summary {observedCode} {reportedCode} {recovery ?? "-"} {Describe(summary)}\n");
                    }
                }
            }
        }
    }

    // "admission <failure> <exit> <state>"
    private static void RecordAdmission(StringBuilder text)
    {
        foreach (RazerSnapTapAdmissionFailure failure in Enum.GetValues<RazerSnapTapAdmissionFailure>())
        {
            if (failure is RazerSnapTapAdmissionFailure.None or RazerSnapTapAdmissionFailure.DriverMissing) { continue; }
            int code = SnapTapDriverSupervisor.AdmissionExitCode(failure);
            text.Append(CultureInfo.InvariantCulture, $"admission {failure} {code} {(int)AdmissionState(code)}\n");
        }
    }

    private static SnapTapRuntimeState AdmissionState(int exitCode) => exitCode switch
    {
        4 => SnapTapRuntimeState.RecoveryRequired,
        5 => SnapTapRuntimeState.DriverMissing,
        6 => SnapTapRuntimeState.UnsupportedModel,
        7 => SnapTapRuntimeState.ManualDriverSetupRequired,
        _ => SnapTapRuntimeState.Unavailable,
    };

    // "journal <features> <pid> <created ticks> <hooks> <latched> <bytes>",
    // "latch <before> <operation> <result> <after or ->" and
    // "evidence-bytes <pid> <updated ticks> <hooks> <bytes>".
    private static void RecordBytes(StringBuilder text, string directory)
    {
        DateTimeOffset created = new(2026, 1, 1, 0, 5, 0, TimeSpan.Zero);
        (KeyboardDriverFeatures Features, int? Pid, DateTimeOffset? Created, string Hooks, bool Latched)[] journals =
        [
            (KeyboardDriverFeatures.SnapTap, 1234, created, "none", false),
            (KeyboardDriverFeatures.SnapTap | KeyboardDriverFeatures.FunctionRow, 1234, created.AddTicks(1234567), "foreign", true),
            (KeyboardDriverFeatures.FunctionRow, 2147483647, created.AddTicks(1200000), "foreign-snap", false),
            (KeyboardDriverFeatures.SnapTap, null, null, "none", false),
        ];
        foreach ((KeyboardDriverFeatures features, int? pid, DateTimeOffset? at, string hooks, bool latched) in journals)
        {
            var journal = new SnapTapDriverSupervisor.OwnershipJournal(Boot,
                HookSets.Single(set => set.Code == hooks).Hooks, features, pid, at, latched);
            string bytes = JsonSerializer.Serialize(journal);
            text.Append(CultureInfo.InvariantCulture,
                $"journal {(int)features} {pid?.ToString(CultureInfo.InvariantCulture) ?? "~"} {at?.UtcTicks.ToString(CultureInfo.InvariantCulture) ?? "~"} {hooks} {Bit(latched)} {bytes}\n");
            foreach (bool mark in new[] { true, false })
            {
                string path = Path.Combine(directory, features.HasFlag(KeyboardDriverFeatures.SnapTap)
                    ? "snaptap-driver-ownership.json" : "function-row-driver-ownership.json");
                File.WriteAllText(path, bytes, new UTF8Encoding(false));
                bool result = mark
                    ? SnapTapDriverSupervisor.MarkJournalLatched(path, Path.Combine(directory, "evidence.json"))
                    : SnapTapDriverSupervisor.ClearJournalLatch(path);
                text.Append(CultureInfo.InvariantCulture,
                    $"latch {Path.GetFileName(path)} {bytes} {(mark ? "mark" : "clear")} {Bit(result)} {(File.Exists(path) ? File.ReadAllText(path) : "-")}\n");
                File.Delete(path);
            }
        }
        foreach (bool mark in new[] { true, false })
        {
            string missing = Path.Combine(directory, "snaptap-driver-ownership.json");
            bool result = mark
                ? SnapTapDriverSupervisor.MarkJournalLatched(missing, Path.Combine(directory, "evidence.json"))
                : SnapTapDriverSupervisor.ClearJournalLatch(missing);
            text.Append(CultureInfo.InvariantCulture,
                $"latch snaptap-driver-ownership.json - {(mark ? "mark" : "clear")} {Bit(result)} {(File.Exists(missing) ? File.ReadAllText(missing) : "-")}\n");
        }
        (int Pid, long Ticks, byte[][] Hooks, string Code)[] evidence =
        [
            (4321, created.UtcTicks, [], "none"),
            (4321, created.AddTicks(1).UtcTicks, [RazerSnapTapDriverProtocol.EncodeHook(0x1E, RazerKeyboardHookPurpose.SnapTap)], "snap"),
            (0, created.AddTicks(5_000_000).UtcTicks, [], "refusal"),
        ];
        foreach ((int pid, long ticks, byte[][] hooks, string code) in evidence)
        {
            string bytes = Encoding.UTF8.GetString(JsonSerializer.SerializeToUtf8Bytes(
                new RazerKeyboardOwnedHookEvidence.Evidence(pid, new DateTimeOffset(ticks, TimeSpan.Zero), hooks)));
            text.Append(CultureInfo.InvariantCulture, $"evidence-bytes {pid} {ticks} {code} {bytes}\n");
        }
    }

    // "valid <pid> <updated> <hooks> <child> <purpose> <valid>" with updated
    // relative to Started in ticks, and "terminated-evidence <case> <json>
    // <outcome>" for ReadTerminatedOwner: none, error, or ok:pid:hooks.
    private static void RecordEvidence(StringBuilder text, string directory)
    {
        byte[] snapA = RazerSnapTapDriverProtocol.EncodeHook(0x1E, RazerKeyboardHookPurpose.SnapTap);
        byte[] snapD = RazerSnapTapDriverProtocol.EncodeHook(0x20, RazerKeyboardHookPurpose.SnapTap);
        byte[] rowF1 = RazerSnapTapDriverProtocol.EncodeHook(0x3B, RazerKeyboardHookPurpose.FunctionRow);
        byte[] combinedA = RazerSnapTapDriverProtocol.EncodeHook(0x1E, RazerKeyboardHookPurpose.Combined);
        (string Code, byte[][] Hooks)[] sets =
        [
            ("none", []), ("a", [snapA]), ("a-d", [snapA, snapD]), ("a-a", [snapA, snapA]),
            ("a-d-a", [snapA, snapD, snapA]), ("f1", [rowF1]), ("combined-a", [combinedA]), ("foreign", [Foreign()]),
            ("short", [new byte[4]]),
        ];
        foreach ((string code, byte[][] hooks) in sets)
        {
            foreach (RazerKeyboardHookPurpose purpose in new[] { RazerKeyboardHookPurpose.SnapTap, RazerKeyboardHookPurpose.FunctionRow, RazerKeyboardHookPurpose.Combined })
            {
                foreach ((int pid, long offset) in new[] { (4321, 0L), (4321, -1L), (4322, 0L), (4321, 1L) })
                {
                    bool valid = RazerKeyboardOwnedHookEvidence.IsValid(pid, Started.AddTicks(offset), hooks, 4321, Started, purpose);
                    text.Append(CultureInfo.InvariantCulture, $"valid {pid} {offset} {code} 4321 {purpose} {Bit(valid)}\n");
                }
            }
        }
        string a = Convert.ToBase64String(snapA);
        (string Case, string Json)[] documents =
        [
            ("one", $"{{\"ProcessId\":77,\"UpdatedAt\":\"2026-01-01T00:05:00+00:00\",\"Hooks\":[\"{a}\"]}}"),
            ("empty", "{\"ProcessId\":77,\"UpdatedAt\":\"2026-01-01T00:05:01Z\",\"Hooks\":[]}"),
            ("older", "{\"ProcessId\":77,\"UpdatedAt\":\"2026-01-01T00:04:59.9999999+00:00\",\"Hooks\":[]}"),
            ("refusal", "{\"ProcessId\":0,\"UpdatedAt\":\"2026-01-01T00:05:01+00:00\",\"Hooks\":[]}"),
            ("negative", "{\"ProcessId\":-5,\"UpdatedAt\":\"2026-01-01T00:05:01+00:00\",\"Hooks\":[]}"),
            ("hooks-null", "{\"ProcessId\":77,\"UpdatedAt\":\"2026-01-01T00:05:01+00:00\",\"Hooks\":null}"),
            ("row-hook", $"{{\"ProcessId\":77,\"UpdatedAt\":\"2026-01-01T00:05:01+00:00\",\"Hooks\":[\"{Convert.ToBase64String(rowF1)}\"]}}"),
            ("repeated", $"{{\"ProcessId\":77,\"UpdatedAt\":\"2026-01-01T00:05:01+00:00\",\"Hooks\":[\"{a}\",\"{a}\"]}}"),
            ("text", "garbage"),
            ("null", "null"),
        ];
        foreach ((string label, string json) in documents)
        {
            string path = Path.Combine(directory, "keyboard-driver-owned-1.json");
            File.WriteAllText(path, json, new UTF8Encoding(false));
            string outcome;
            try
            {
                var evidence = RazerKeyboardOwnedHookEvidence.ReadTerminatedOwner(path, Started, RazerKeyboardHookPurpose.SnapTap);
                outcome = evidence is null ? "none" : string.Create(CultureInfo.InvariantCulture, $"ok:{evidence.ProcessId}:{evidence.Hooks.Length}");
            }
            catch (Exception exception) when (exception is IOException or InvalidDataException or JsonException)
            {
                outcome = "error";
            }
            File.Delete(path);
            text.Append(CultureInfo.InvariantCulture, $"terminated-evidence {label} {json} {outcome}\n");
        }
        text.Append(CultureInfo.InvariantCulture,
            $"terminated-evidence missing - {(RazerKeyboardOwnedHookEvidence.ReadTerminatedOwner(Path.Combine(directory, "absent.json"), Started, RazerKeyboardHookPurpose.SnapTap) is null ? "none" : "ok")}\n");
    }

    // "owner <case> <outcome>": TryReadTerminatedOwner over journal and evidence
    // variants, with process 50 live since the journal and worker 77 live
    // since its evidence in the "live" cases; outcome "-" or
    // "ok:<worker>:<hooks>:<evidence file>".
    private static void RecordTerminatedOwner(StringBuilder text, string directory)
    {
        string a = Convert.ToBase64String(RazerSnapTapDriverProtocol.EncodeHook(0x1E, RazerKeyboardHookPurpose.SnapTap));
        string valid = $"{{\"ProcessId\":77,\"UpdatedAt\":\"2026-01-01T00:05:01+00:00\",\"Hooks\":[\"{a}\"]}}";
        (string Case, SnapTapDriverSupervisor.OwnershipJournal Journal, string? Evidence, bool OwnerLive, bool WorkerLive)[] cases =
        [
            ("evidence", Journal(50), valid, false, false),
            ("no-evidence", Journal(50), null, false, false),
            ("latched", Journal(50) with { Latched = true }, valid, false, false),
            ("legacy", Journal(null), valid, false, false),
            ("own-pid", Journal(9), valid, false, false),
            ("zero-pid", Journal(0), valid, false, false),
            ("owner-live", Journal(50), valid, true, false),
            ("worker-live", Journal(50), valid, false, true),
            ("bad-evidence", Journal(50), "garbage", false, false),
            ("refusal", Journal(50), "{\"ProcessId\":0,\"UpdatedAt\":\"2026-01-01T00:05:01+00:00\",\"Hooks\":[]}", false, false),
            ("row-journal", Journal(50) with { Features = KeyboardDriverFeatures.FunctionRow }, valid, false, false),
        ];
        foreach ((string label, SnapTapDriverSupervisor.OwnershipJournal journal, string? evidence, bool ownerLive, bool workerLive) in cases)
        {
            string Evidence(int owner) => Path.Combine(directory, $"keyboard-driver-owned-{owner}.json");
            if (evidence is not null) { File.WriteAllText(Evidence(50), evidence, new UTF8Encoding(false)); }
            bool found = SnapTapDriverSupervisor.TryReadTerminatedOwner(journal, 9,
                (process, notAfter) => process == 50 ? ownerLive && notAfter == Started : process == 77 && workerLive,
                Evidence, out string? path, out IReadOnlyList<byte[]>? hooks, out int worker);
            File.Delete(Evidence(50));
            text.Append(CultureInfo.InvariantCulture,
                $"owner {label} {(found ? $"ok:{worker}:{hooks!.Count}:{Path.GetFileName(path)}" : "-")}\n");
        }

        static SnapTapDriverSupervisor.OwnershipJournal Journal(int? owner) => new(Boot, [],
            KeyboardDriverFeatures.SnapTap, owner, owner is null ? null : Started);
    }

    private static void WithDirectory(Action<string> action)
    {
        string directory = Path.Combine(Path.GetTempPath(), "openblade-driver-supervisor-vectors-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(directory);
        try { action(directory); }
        finally { Directory.Delete(directory, recursive: true); }
    }
}
