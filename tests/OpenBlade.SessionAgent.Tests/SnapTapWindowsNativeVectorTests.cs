using System.Globalization;
using System.Text;
using System.Text.Json;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native Windows-hook SnapTap is pinned against the managed classes it
// ports: SnapTapWindowsHookLoop (InputState, AdmissionRejection, AllReleased
// and the repeat cadence), SnapTapPriorityCore, SnapTapKeyReleaseAdmission,
// SnapTapWindowsOwnershipJournal (Marker binding and CanDiscard) and
// SnapTapStatusStore.Write. Every row holds its inputs and the managed outputs;
// openblade-platform-windows (policy rows) and openblade-windows-host (marker
// and status rows) replay the same file.
public sealed class SnapTapWindowsNativeVectorTests
{
    private const string VectorFile = "snap-tap-windows-vectors.txt";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_SNAP_TAP_WINDOWS_VECTORS";
    private const ushort A = 0x1E;
    private const ushort D = 0x20;

    [Fact]
    public void NativeVectors_MatchManagedWindowsSnapTap()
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
        text.Append("# Recorded by SnapTapWindowsNativeVectorTests; regenerate with ")
            .Append(Regenerate).Append(" set to this directory.\n");
        RecordCadence(text);
        RecordRelease(text);
        RecordAdmission(text);
        RecordOrder(text);
        RecordRepeat(text);
        RecordMarkers(text);
        RecordStatus(text);
        return text.ToString();
    }

    private static void RecordCadence(StringBuilder text)
    {
        text.Append("# cadence|SPI_GETKEYBOARDSPEED|InputLoop repeat interval ticks\n");
        for (uint speed = 0; speed <= 31; speed++)
        {
            TimeSpan interval = TimeSpan.FromSeconds(1 / (2.5 + 27.5 * speed / 31));
            text.Append(CultureInfo.InvariantCulture, $"cadence|{speed}|{interval.Ticks}\n");
        }
    }

    private static void RecordRelease(StringBuilder text)
    {
        text.Append("# release|mapped A,D virtual keys (hex)|key states (hex vk; d down, t toggled)|AreReleased|AllReleased\n");
        (int, int, string)[] cases =
        [
            (0x41, 0x44, ""), (0x41, 0x44, "41d"), (0x41, 0x44, "44d"), (0x41, 0x44, "41t,44t"),
            (0x41, 0x44, "10d"), (0x41, 0x44, "1d"), (0x41, 0x44, "ffd"), (0x51, 0x44, "41d"),
            (0x51, 0x44, "51d"), (0, 0x44, ""), (0x41, 0, ""), (0x41, 0x41, ""), (0x100, 0x44, ""),
            (0x41, 0x1ff, ""), (0xff, 0x44, ""), (0xff, 0x44, "ffd"), (1, 0x44, ""), (0x41, 0x44, "44t,41d"),
        ];
        foreach ((int a, int d, string states) in cases)
        {
            var keys = states.Length == 0 ? new Dictionary<int, short>() : states.Split(',').ToDictionary(
                state => int.Parse(state[..^1], NumberStyles.HexNumber, CultureInfo.InvariantCulture),
                state => state[^1] == 'd' ? unchecked((short)0x8000) : (short)1);
            short Read(int key) => keys.TryGetValue(key, out short value) ? value : (short)0;
            bool pair = SnapTapKeyReleaseAdmission.AreReleased(
                scan => scan == A ? (uint)a : scan == D ? (uint)d : 0, Read);
            text.Append(CultureInfo.InvariantCulture,
                $"release|{a:x},{d:x}|{(states.Length == 0 ? "-" : states)}|{Bit(pair)}|{Bit(SnapTapWindowsHookLoop.AllReleased(Read))}\n");
        }
    }

    private static void RecordAdmission(StringBuilder text)
    {
        text.Append("# admit|BIOS manufacturer|BIOS product|system manufacturer|system product|console|controllers complete|competing|rejection (~ is null)\n");
        string[] products =
        [
            "Blade 16 - RZ09-0581", "Blade 16 - RZ09-0528", "Blade 16 - RZ09-0483", "Blade 14 - RZ09-0482",
            "Blade 14 - RZ09-0530", "Blade 15 Base Model (Early 2020) - RZ09-0328", "Blade 18 - RZ09-0484",
        ];
        var rows = new List<(string?, string?, string?, string?, bool, bool, bool)>();
        foreach (string product in products)
        {
            rows.Add(("Razer", product, "Razer", product, true, true, false));
        }
        const string Product = "Blade 16 - RZ09-0581";
        rows.AddRange(
        [
            ("razer", Product, "Razer", Product, true, true, false),
            ("Razer", Product, "Razer ", Product, true, true, false),
            ("Razer", Product, "Razer", "Blade 16 - RZ09-0528", true, true, false),
            ("Razer", "blade 16 - rz09-0581", "Razer", "blade 16 - rz09-0581", true, true, false),
            ("Razer", "Blade 16 - RZ09-0581 ", "Razer", "Blade 16 - RZ09-0581 ", true, true, false),
            ("Razer", "RZ09-0581", "Razer", "RZ09-0581", true, true, false),
            ("Razer", "Blade 16 - RZ09-0582", "Razer", "Blade 16 - RZ09-0582", true, true, false),
            ("Razer", "Blade 18 - RZ09-0509", "Razer", "Blade 18 - RZ09-0509", true, true, false),
            ("Razer", "Blade 15 - RZ09-0328", "Razer", "Blade 15 - RZ09-0328", true, true, false),
            (null, Product, "Razer", Product, true, true, false),
            ("Razer", null, "Razer", null, true, true, false),
            ("", "", "", "", true, true, false),
            ("Razer", Product, "Razer", Product, false, true, false),
            ("Razer", Product, "Razer", Product, true, false, false),
            ("Razer", Product, "Razer", Product, true, true, true),
            ("Razer", Product, "Razer", Product, false, false, true),
            ("Razer", Product, "Razer", Product, true, false, true),
            ("Razer", "Blade 16 - RZ09-0582", "Razer", "Blade 16 - RZ09-0582", false, false, true),
        ]);
        foreach ((string? bm, string? bp, string? sm, string? sp, bool console, bool complete, bool competing) in rows)
        {
            string? rejection = SnapTapWindowsHookLoop.AdmissionRejection(
                new(bm, bp, sm, sp, console, complete, competing));
            text.Append(CultureInfo.InvariantCulture,
                $"admit|{bm ?? "~"}|{bp ?? "~"}|{sm ?? "~"}|{sp ?? "~"}|{Bit(console)}|{Bit(complete)}|{Bit(competing)}|{rejection ?? "-"}\n");
        }
    }

    // Every sequence of A/D edges from an armed state in the target focus and
    // layout, then a stop in the same context: five edges with every send
    // accepted, and four edges with the first send short or throwing.
    private static void RecordOrder(StringBuilder text)
    {
        text.Append("# order|mode|edges|per edge decision:winner:batch|stop batch|final status|failure (! may have submitted)\n");
        (string Mode, int Length)[] modes = [("accept", 5), ("short", 4), ("throw", 4)];
        string[] edges = ["A+", "A-", "D+", "D-"];
        foreach ((string mode, int length) in modes)
        {
            int count = 1 << (2 * length);
            for (int code = 0; code < count; code++)
            {
                var sequence = new string[length];
                for (int index = 0; index < length; index++)
                {
                    sequence[index] = edges[(code >> (2 * (length - 1 - index))) & 3];
                }
                var batches = new List<string>();
                bool failed = false;
                var state = new SnapTapWindowsHookLoop.InputState(batch =>
                {
                    batches.Add(Batch(batch));
                    if (mode != "accept" && !failed)
                    {
                        failed = true;
                        return mode == "short" ? 0 : throw new InvalidOperationException("Scripted uncertain output");
                    }
                    return batch.Count;
                });
                state.Reconcile(1, 1, true);
                var results = new List<string>();
                foreach (string edge in sequence)
                {
                    batches.Clear();
                    SnapTapInputResult result = state.Handle(edge[0] == 'A' ? A : D, 0,
                        edge[1] == '+' ? 0x100u : 0x101u, 1, 1);
                    results.Add($"{Decision(result)}:{Key(state.Winner)}:{Batches(batches)}");
                }
                batches.Clear();
                state.Stop(1, 1, true);
                string status = state.Faulted ? state.Status.ToString() : "Off";
                string failure = state.Failure is { } f ? f.Reason + (f.MayHaveSubmitted ? "!" : "") : "-";
                text.Append(CultureInfo.InvariantCulture,
                    $"order|{mode}|{string.Join(' ', sequence)}|{string.Join(' ', results)}|{Batches(batches)}|{status}|{failure}\n");
            }
        }
    }

    // The restored-key repeat at three keyboard speeds over a manual clock in
    // 100 ns ticks: c is the cadence, steps are time:edge or time:T (timer).
    private static void RecordRepeat(StringBuilder text)
    {
        text.Append("# repeat|speed|steps (ticks:edge, T timer)|per step decision:winner:batch\n");
        string[] scripts =
        [
            "0:D+ 0:A+ 0:A- c-1:T c:T 3c+5:T 3c+6:D+ 5c:T 5c+1:D-",
            "0:D+ 0:A+ 0:A- h:D+ 2c:T 2c+1:D-",
            "0:A+ 0:D+ 0:D- 2c+h:T 3c:D+ 3c:D- 4c:T",
            "0:A+ 0:D+ 0:D- c:T c:A- 2c:T",
            "0:A+ 0:D+ 0:D- c:T 2c-1:T 2c:T 7c+h:T",
        ];
        foreach (uint speed in new uint[] { 0, 15, 31 })
        {
            TimeSpan interval = TimeSpan.FromSeconds(1 / (2.5 + 27.5 * speed / 31));
            long c = interval.Ticks;
            foreach (string script in scripts)
            {
                var time = new ManualTime();
                var batches = new List<string>();
                var core = new SnapTapPriorityCore(batch =>
                {
                    batches.Add(Batch(batch));
                    return batch.Count;
                }, time, interval);
                Assert.True(core.Enable());
                var steps = new List<string>();
                var results = new List<string>();
                foreach (string step in script.Split(' '))
                {
                    string[] parts = step.Split(':');
                    time.Timestamp = Ticks(parts[0], c);
                    batches.Clear();
                    string decision = "-";
                    if (parts[1] == "T")
                    {
                        core.RepeatRestoredWinner();
                    }
                    else
                    {
                        decision = Decision(core.Handle(new(parts[1][0] == 'A' ? A : D, parts[1][1] == '+')));
                    }
                    steps.Add($"{time.Timestamp}:{parts[1]}");
                    results.Add($"{decision}:{Key(core.Winner)}:{Batches(batches)}");
                }
                text.Append(CultureInfo.InvariantCulture,
                    $"repeat|{speed}|{string.Join(' ', steps)}|{string.Join(' ', results)}\n");
            }
        }
    }

    private static long Ticks(string expression, long c)
    {
        long half = c / 2;
        return expression switch
        {
            "0" => 0,
            "c" => c,
            "h" => half,
            "c-1" => c - 1,
            "2c" => 2 * c,
            "2c-1" => 2 * c - 1,
            "2c+1" => 2 * c + 1,
            "2c+h" => 2 * c + half,
            "3c" => 3 * c,
            "3c+5" => 3 * c + 5,
            "3c+6" => 3 * c + 6,
            "4c" => 4 * c,
            "5c" => 5 * c,
            "5c+1" => 5 * c + 1,
            "7c+h" => 7 * c + half,
            _ => throw new InvalidDataException(expression),
        };
    }

    // The marker as SnapTapWindowsOwnershipJournal.Read binds it, then
    // CanDiscard against the current boot: discard, keep, or error when the
    // bind throws. Every instant is in 2026, so the bounds against now hold,
    // and each carries an offset: an offset-less time binds as local time.
    private static void RecordMarkers(StringBuilder text)
    {
        text.Append("# marker|result|current boot|marker JSON\n");
        const string Boot = "2026-01-01T00:00:00.0000000Z";
        const string Later = "2026-02-01T00:00:00.0000000Z";
        const string Hash = "0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF";
        static string Marker(string version = "1", string boot = "\"" + Boot + "\"", string pid = "1234",
            string started = "\"2026-01-01T00:05:00+00:00\"", string helper = "\"0.62.1.0\"", string hash = "\"" + Hash + "\"") =>
            $"{{\"Version\":{version},\"BootIdentity\":{boot},\"HelperProcessId\":{pid},\"HelperStartedAt\":{started},"
            + $"\"HelperVersion\":{helper},\"ExecutablePathHash\":{hash}}}";
        (string Current, string Json)[] cases =
        [
            (Later, Marker()),
            (Boot, Marker()),
            ("2026-01-01T00:01:00.0000000Z", Marker()),
            ("2026-01-01T00:05:00.0000000Z", Marker()),
            ("2026-01-01T00:05:00.0000001Z", Marker()),
            (Later, Marker(version: "2")),
            (Later, Marker(version: "0")),
            (Later, Marker(pid: "0")),
            (Later, Marker(pid: "-5")),
            (Later, Marker(helper: "\"\"")),
            (Later, Marker(helper: "\" \"")),
            (Later, Marker(helper: "null")),
            (Later, Marker(helper: "\"" + new string('v', 128) + "\"")),
            (Later, Marker(helper: "\"" + new string('v', 129) + "\"")),
            (Later, Marker(hash: "\"" + Hash[..63] + "\"")),
            (Later, Marker(hash: "\"" + Hash.ToLowerInvariant() + "\"")),
            (Later, Marker(hash: "\"" + Hash[..63] + "G\"")),
            (Later, Marker(hash: "null")),
            (Later, Marker(boot: "\"2026-01-01T00:00:00.0000000+00:00\"")),
            (Later, Marker(boot: "\"2026-01-01T00:00:00Z\"")),
            (Later, Marker(boot: "\"2026-01-01T00:00:00.000Z\"")),
            (Later, Marker(boot: "\"2026-01-01 00:00:00.0000000Z\"")),
            (Later, Marker(boot: "\"1969-12-31T23:59:59.0000000Z\"")),
            (Later, Marker(boot: "null")),
            (Later, Marker(boot: "\"\"")),
            ("2026-01-01T00:00:00Z", Marker()),
            ("not a boot", Marker()),
            (Later, Marker(started: "\"2025-12-31T23:59:59+00:00\"")),
            (Later, Marker(started: "\"2026-01-01T00:00:00+00:00\"")),
            (Later, Marker(started: "\"2026-01-01T08:05:00+08:00\"")),
            (Later, Marker(started: "\"2026-01-01T00:05:00Z\"")),
            (Later, Marker(started: "\"2026-01-01T00:05:00.1234567Z\"")),
            (Later, Marker(started: "\"2026-01-01T00:05:00.1234567-01:30\"")),
            (Later, Marker(started: "\"2026-02-01T00:00:00+00:00\"")),
            (Later, Marker(started: "\"2026-01-31T23:59:59.9999999+00:00\"")),
            (Later, Marker(started: "\"2999-01-01T00:00:00+00:00\"")),
            (Later, Marker(started: "\"yesterday\"")),
            (Later, Marker(started: "null")),
            (Later, Marker(pid: "\"1234\"")),
            (Later, Marker(pid: "1234.0")),
            (Later, Marker(pid: "1e3")),
            (Later, Marker(pid: "4294967296")),
            (Later, Marker(version: "true")),
            (Later, Marker().Replace("\"Version\"", "\"version\"", StringComparison.Ordinal)),
            (Later, Marker().Replace("{", "{\"Extra\":[1,{\"x\":null}],", StringComparison.Ordinal)),
            (Later, Marker().Replace("{", "{\"Version\":2,", StringComparison.Ordinal)),
            (Later, Marker().Replace("}", ",\"Version\":2}", StringComparison.Ordinal)),
            (Later, " \n" + Marker() + " \n"),
            (Later, Marker() + "x"),
            (Later, Marker()[..^1]),
            (Later, "{}"),
            (Later, "null"),
            (Later, "[]"),
            (Later, "1"),
            (Later, ""),
            (Later, Marker().Replace("}", ",}", StringComparison.Ordinal)),
            (Later, "/*c*/" + Marker()),
        ];
        foreach ((string current, string json) in cases)
        {
            string result;
            try
            {
                SnapTapWindowsOwnershipJournal.Marker? marker =
                    JsonSerializer.Deserialize<SnapTapWindowsOwnershipJournal.Marker>(Encoding.UTF8.GetBytes(json));
                result = SnapTapWindowsOwnershipJournal.CanDiscard(marker, current) ? "discard" : "keep";
            }
            catch (JsonException)
            {
                result = "error";
            }
            Assert.DoesNotContain('|', json);
            text.Append(CultureInfo.InvariantCulture,
                $"marker|{result}|{current}|{json.Replace("\n", "\\n", StringComparison.Ordinal)}\n");
        }
    }

    // SnapTapStatusStore.Write's exact file for the states the Windows hook
    // publishes. A failure is Component,Operation,Stage,Reason,MayHaveSubmitted,
    // NativeErrorCode per node, outermost first, nodes joined by '>'.
    private static void RecordStatus(StringBuilder text)
    {
        text.Append("# status|state|updatedAt|processId|failure chain|file\n");
        (SnapTapRuntimeState State, string UpdatedAt, int ProcessId, string Failure)[] cases =
        [
            (SnapTapRuntimeState.Off, "2026-12-18T07:08:09+00:00", 0, "-"),
            (SnapTapRuntimeState.Starting, "2026-12-18T07:08:09.5+00:00", 4321, "-"),
            (SnapTapRuntimeState.WaitingForRelease, "2026-12-18T07:08:09.1234567+00:00", 4321, "-"),
            (SnapTapRuntimeState.Paused, "2026-12-18T07:08:09.1200000+00:00", 4321, "-"),
            (SnapTapRuntimeState.Armed, "2026-12-18T07:08:09.0000001+00:00", 4321, "-"),
            (SnapTapRuntimeState.Active, "2026-01-02T03:04:05.06+00:00", 2147483647, "-"),
            (SnapTapRuntimeState.Failed, "2026-12-18T07:08:09.25+00:00", 4321,
                "SnapTapWorker,WindowsHook,SendInput,OutputCountMismatch,1,-"),
            (SnapTapRuntimeState.Failed, "2026-12-18T07:08:09+00:00", 4321,
                "SnapTapWorker,WindowsHook,InputLoop,WindowsHookFailed,0,->SnapTapWorker,WindowsHook,HookSetup,NativeOperationFailed,0,5"),
            (SnapTapRuntimeState.Failed, "2026-12-18T07:08:09+00:00", 4321,
                "SnapTapWorker,WindowsHook,InputLoop,UnhookFailed,1,->SnapTapWorker,WindowsHook,Unhook,UnhookFailed,0,1404"),
            (SnapTapRuntimeState.RecoveryRequired, "2026-12-18T07:08:09+00:00", 4321,
                "SnapTapWorker,WindowsOwnershipJournal,OwnershipJournal,WindowsOwnershipRecoveryRequired,1,-"),
            (SnapTapRuntimeState.UnsupportedModel, "2026-12-18T07:08:09+00:00", 4321,
                "SnapTapWorker,WindowsHook,Admission,UnsupportedModel,0,-"),
            (SnapTapRuntimeState.Unavailable, "2026-12-18T07:08:09+00:00", 0,
                "SnapTapCoordinator,StopChild,WaitForExit,StopTimedOut,0,-"),
        ];
        string directory = Path.Combine(Path.GetTempPath(), "openblade-snap-tap-vectors-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(directory);
        try
        {
            string path = Path.Combine(directory, "status.json");
            foreach ((SnapTapRuntimeState state, string updatedAt, int processId, string failure) in cases)
            {
                var status = new SnapTapRuntimeStatus(state,
                    DateTimeOffset.Parse(updatedAt, CultureInfo.InvariantCulture), processId,
                    Failure: Failure(failure))
                {
                    Backend = KeyboardInputBackend.WindowsHook,
                };
                SnapTapStatusStore.Write(status, path);
                string file = File.ReadAllText(path, Encoding.UTF8);
                Assert.DoesNotContain('\n', file);
                text.Append(CultureInfo.InvariantCulture,
                    $"status|{state}|{updatedAt}|{processId}|{failure}|{file}\n");
            }
        }
        finally
        {
            Directory.Delete(directory, recursive: true);
        }
    }

    private static DiagnosticFailure? Failure(string chain)
    {
        if (chain == "-")
        {
            return null;
        }
        DiagnosticFailure? failure = null;
        foreach (string node in chain.Split('>').Reverse())
        {
            string[] part = node.Split(',');
            failure = new DiagnosticFailure(part[0], part[1], part[2], part[3], part[4] == "1",
                NativeErrorCode: part[5] == "-" ? null : int.Parse(part[5], CultureInfo.InvariantCulture),
                Cause: failure);
        }
        return failure;
    }

    private static string Bit(bool value) => value ? "1" : "0";

    private static string Decision(SnapTapInputResult result) => (result.Handled, result.Suppress) switch
    {
        (false, false) => "p",
        (true, false) => "f",
        (true, true) => "s",
        (false, true) => "b",
    };

    private static string Key(ushort scan) => scan switch { A => "A", D => "D", 0 => "-", _ => throw new InvalidDataException() };

    private static string Batch(SnapTapOutputBatch batch) => batch.Count == 1
        ? Stroke(batch.First) : Stroke(batch.First) + Stroke(batch.Second);

    private static string Batches(List<string> batches) => batches.Count == 0 ? "-" : string.Join(',', batches);

    private static string Stroke(SnapTapKeyStroke stroke) => Key(stroke.ScanCode) + (stroke.IsDown ? "+" : "-");

    private sealed class ManualTime : TimeProvider
    {
        internal long Timestamp;
        public override long TimestampFrequency => TimeSpan.TicksPerSecond;
        public override long GetTimestamp() => Timestamp;
    }
}
