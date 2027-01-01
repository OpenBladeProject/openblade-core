using System.IO.MemoryMappedFiles;
using System.Text;
using OpenBlade.Contracts;

namespace OpenBlade.SessionAgent.Tests;

// The native Razer-driver worker's pure parts are pinned against the managed
// classes they port: SnapTapDriverInputProcessor over SnapTapPriorityCore,
// SnapTapDeliveryTracker with SnapTapKeyboardFeed, DriverKeyboardOutput,
// SnapTapWorkerProgress, StopRefusalExit and the SnapTapDriverLoop setup,
// pause and output decisions. Operation rows are seeded random sequences plus fixed
// edges; each records its operations, every callback and result in order,
// and the final state. The platform crate replays the processor, delivery,
// output and progress rows and openblade-windows-host the decision rows.
// Fields are space-separated; ';' separates items and '|' stands for "; ".
public sealed class SnapTapDriverWorkerNativeVectorTests
{
    private const string VectorFile = "snap-tap-driver-worker-vectors.txt";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_SNAP_TAP_DRIVER_WORKER_VECTORS";
    private const long TicksPerMs = TimeSpan.TicksPerMillisecond;

    [Fact]
    public void NativeVectors_MatchManagedDriverWorker()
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
        text.Append("# Recorded by SnapTapDriverWorkerNativeVectorTests; regenerate with ")
            .Append(Regenerate).Append(" set to this directory.\n");
        RecordProcessor(text);
        RecordDelivery(text);
        RecordOutput(text);
        RecordProgress(text);
        RecordDecisions(text);
        RecordStopRefusal(text);
        return text.ToString();
    }

    private static string Bit(bool value) => value ? "1" : "0";

    private static string Stroke(SnapTapKeyStroke stroke) => $"{stroke.ScanCode:X2}{(stroke.IsDown ? '+' : '-')}";

    private static SnapTapKeyStroke ParseStroke(string token) =>
        new(Convert.ToUInt16(token[..2], 16), token[2] == '+');

    private static string Batch(SnapTapOutputBatch batch) => batch.Count == 1
        ? Stroke(batch.First) : $"{Stroke(batch.First)},{Stroke(batch.Second)}";

    private static string Reason(DiagnosticFailure? failure) =>
        failure is null ? "-" : $"{failure.Reason}:{Bit(failure.MayHaveSubmitted)}";

    // Processor rows: "processor <speed|default> <cadence ticks> <ops> <log> <final>".
    private static void RecordProcessor(StringBuilder text)
    {
        string[] fixedRows =
        [
            "e;A+;D+;D-;A-",
            "e;A+;D+;t40;r;t40;r;D-;t40;r;A-",
            "A+;e;A-;e;D+;D-",
            "e;A+;D+;A-;t400;r;D-",
            "e;A+;x;D+;D-;A-",
            "e;D+;p;D-;A+",
            "e;F+;A+",
            "A+;D+;A-;D-;e;A+;A-",
        ];
        foreach (string row in fixedRows)
        {
            RecordProcessorRow(text, null, row.Split(';'), new Random(0), failures: false);
        }
        var random = new Random(51_7);
        string[] alphabet = ["A+", "A-", "D+", "D-", "e", "x", "p", "r", "t", "A+", "D+", "A-", "D-", "r", "e"];
        for (int row = 0; row < 240; row++)
        {
            int? speed = row % 4 == 0 ? null : random.Next(0, 32);
            int length = random.Next(4, 28);
            var ops = new List<string>();
            for (int index = 0; index < length; index++)
            {
                string op = alphabet[random.Next(alphabet.Length)];
                ops.Add(op == "t" ? $"t{random.Next(1, 700)}" : op);
            }
            if (row % 37 == 5) { ops.Insert(random.Next(ops.Count), "F+"); }
            RecordProcessorRow(text, speed, ops, random, failures: row % 3 != 0);
        }
    }

    private static void RecordProcessorRow(StringBuilder text, int? speed, IReadOnlyList<string> ops, Random random,
        bool failures)
    {
        var time = new ManualTime();
        var log = new List<string>();
        Func<SnapTapOutputBatch, int> Sender(char route) => batch =>
        {
            int roll = failures ? random.Next(20) : 19;
            string result = roll == 0 ? "!" : roll == 1 ? "0" : roll == 2 ? (batch.Count - 1).ToString(null, null)
                : batch.Count.ToString(null, null);
            log.Add($"{route}:{Batch(batch)}={result}");
            return result == "!" ? throw new IOException("Scripted.") : int.Parse(result, null);
        };
        TimeSpan? cadence = speed is { } value ? TimeSpan.FromSeconds(1 / (2.5 + 27.5 * value / 31)) : null;
        var processor = new SnapTapDriverInputProcessor(Sender('P'), time, cadence, Sender('T'));
        foreach (string op in ops)
        {
            switch (op[0])
            {
                case 'e': log.Add("e" + Bit(processor.Enable())); break;
                case 'x': processor.Disable(); log.Add("x"); break;
                case 'p': processor.Poison(); log.Add("p"); break;
                case 'r': processor.RepeatRestoredWinner(); log.Add("r"); break;
                case 't': time.Timestamp += long.Parse(op[1..], null) * TicksPerMs; log.Add(op); break;
                default:
                    var stroke = new SnapTapKeyStroke(op[0] switch { 'A' => 0x1E, 'D' => 0x20, _ => 0x3B }, op[1] == '+');
                    log.Add($"h{Stroke(stroke)}={Bit(processor.Handle(stroke))}");
                    break;
            }
        }
        text.Append("processor ").Append(speed?.ToString(null, null) ?? "default").Append(' ')
            .Append(cadence?.Ticks.ToString(null, null) ?? "-").Append(' ')
            .Append(string.Join(';', ops)).Append(' ').Append(string.Join(';', log)).Append(' ')
            .Append($"en={Bit(processor.Enabled)},fa={Bit(processor.Faulted)},re={Bit(processor.ArePhysicallyReleased)},")
            .Append($"wi={processor.Winner:X2},fl={Reason(processor.Failure)},")
            .Append($"su={Bit(SnapTapDriverLoop.ShouldSuspendPriority(processor))},")
            .Append($"dp={Bit(SnapTapDriverLoop.CanPauseForDesktopLoss(processor))}\n");
    }

    // Delivery rows: "delivery <ops> <log>", the tracker and the shared feed.
    private static void RecordDelivery(StringBuilder text)
    {
        var random = new Random(52_1);
        string[] scans = ["1E", "20", "3B"];
        List<List<string>> rows =
        [
            ["x1E+", "k", "t2000", "u", "u", "u", "u", "k", "u", "k"],
            ["x1E+", "t1999", "u", "u", "u", "u", "u", "k", "t1", "k"],
            ["x1E+", "x1E-", "o1E+", "k", "u", "u", "u", "u", "u", "t3000", "k"],
            ["x1E+", "t2500", "b", "u", "u", "u", "u", "u", "k", "t2000", "k"],
            ["x20+", "c", "t5000", "u", "u", "u", "u", "u", "k"],
            ["x1E+", "f1E,0", "d", "n", "m", "d", "n"],
            ["x1E+", "F4097", "d", "n", "m", "d", "k"],
        ];
        for (int index = 0; index < 300; index++) { rows.Add([]); }
        for (int row = 0; row < 257; row++) { rows[^1].Add("x1E+"); }
        rows[^1].AddRange(["k", "t1", "k"]);
        foreach (List<string> ops in rows)
        {
            if (ops.Count == 0)
            {
                int length = random.Next(6, 40);
                for (int index = 0; index < length; index++)
                {
                    string scan = scans[random.Next(scans.Length)];
                    string sign = random.Next(2) == 0 ? "+" : "-";
                    ops.Add(random.Next(13) switch
                    {
                        0 or 1 => $"x{scan}{sign}",
                        2 => $"o{scan}{sign}",
                        3 or 4 => "u",
                        5 => $"t{random.Next(0, 1200)}",
                        6 => "b",
                        7 => random.Next(4) == 0 ? "c" : "k",
                        8 => $"f{scan},{random.Next(4)}",
                        9 => "m",
                        10 => "d",
                        11 => "n",
                        _ => "k",
                    });
                }
            }
            RecordDeliveryRow(text, ops);
        }
    }

    private static void RecordDeliveryRow(StringBuilder text, IReadOnlyList<string> ops)
    {
        var tracker = new SnapTapDeliveryTracker();
        var feed = new SnapTapKeyboardFeed();
        long now = 0;
        var log = new List<string>();
        foreach (string op in ops)
        {
            TimeSpan at = TimeSpan.FromTicks(now);
            switch (op[0])
            {
                case 'x': tracker.Expect(ParseStroke(op[1..]), at); break;
                case 'o': tracker.Observe(Convert.ToUInt16(op[1..3], 16), op[3] == '-'); break;
                case 'u': tracker.Pumped(); break;
                case 't': now += long.Parse(op[1..], null) * TicksPerMs; break;
                case 'b': tracker.Rebase(at); break;
                case 'c': tracker.Clear(); break;
                case 'k':
                    log.Add(tracker.Check(at)?.Context?.Replace("; ", "|", StringComparison.Ordinal) ?? "ok");
                    break;
                case 'f':
                    string[] parts = op[1..].Split(',');
                    feed.Post(Convert.ToUInt16(parts[0], 16), ushort.Parse(parts[1], null));
                    break;
                case 'F':
                    for (int index = int.Parse(op[1..], null); index > 0; index--) { feed.Post(0x1E, 0); }
                    break;
                case 'm': feed.MarkCaughtUp(); break;
                case 'd': feed.Drain(tracker); break;
                case 'n': log.Add("n" + tracker.PendingCount.ToString(null, null)); break;
            }
        }
        text.Append("delivery ").Append(string.Join(';', ops)).Append(' ')
            .Append(log.Count == 0 ? "-" : string.Join(';', log)).Append('\n');
    }

    // Output rows: "output <ops> <log> <final>". P and Q set the priority and
    // focus-free decisions (A, T or S); s sets the submission (ok, def, err).
    private static void RecordOutput(StringBuilder text)
    {
        var random = new Random(53_9);
        string[] scans = ["1E", "20", "3B", "3C"];
        List<List<string>> rows =
        [
            ["b1E+", "f3B+", "PS", "b20+", "r", "PA", "r"],
            ["QS", "f3B+", "f3B-", "QA", "f3C+", "QS", "r"],
            ["b1E+,20-", "sdef", "PT", "b20+,1E-", "PA", "b20+", "serr", "r"],
            ["t1E+", "PT", "r", "QT", "r"],
            ["sdef", "QS", "f3B+", "QA", "f3B+"],
            ["b1E+", "PS", "b20+,1E-", "b20+"],
        ];
        for (int row = 0; row < 240; row++)
        {
            var ops = new List<string>();
            int length = random.Next(3, 24);
            for (int index = 0; index < length; index++)
            {
                string Pick() => scans[random.Next(scans.Length)] + (random.Next(2) == 0 ? "+" : "-");
                string decision = "ATS"[random.Next(3)].ToString();
                ops.Add(random.Next(12) switch
                {
                    0 or 1 => "b" + Pick(),
                    2 => $"b{Pick()},{Pick()}",
                    3 => "t" + Pick(),
                    4 or 5 => "f" + Pick(),
                    6 => "P" + decision,
                    7 => "Q" + decision,
                    8 => random.Next(5) switch { 0 => "serr", 1 or 2 => "sdef", _ => "sok" },
                    9 => "r",
                    _ => "b" + Pick(),
                });
            }
            rows.Add(ops);
        }
        foreach (List<string> ops in rows)
        {
            RecordOutputRow(text, ops);
        }
    }

    private static void RecordOutputRow(StringBuilder text, IReadOnlyList<string> ops)
    {
        var decision = DriverOutputDecision.Allowed;
        var focusFree = DriverOutputDecision.Allowed;
        string submission = "ok";
        var log = new List<string>();
        Action<SnapTapKeyStroke> Submit(char route) => stroke =>
        {
            log.Add($"s{route}{Stroke(stroke)}");
            if (submission == "def") { throw new KeyboardSubmissionDeferredException(); }
            if (submission == "err") { throw new IOException("Scripted."); }
        };
        var output = new DriverKeyboardOutput(() => decision, Submit('P'), () => focusFree, Submit('Q'));
        static DriverOutputDecision Decision(char code) => code switch
        {
            'A' => DriverOutputDecision.Allowed,
            'T' => DriverOutputDecision.TargetChanged,
            _ => DriverOutputDecision.StopRequested,
        };
        foreach (string op in ops)
        {
            switch (op[0])
            {
                case 'P': decision = Decision(op[1]); break;
                case 'Q': focusFree = Decision(op[1]); break;
                case 's': submission = op[1..]; break;
                case 'b':
                case 't':
                    SnapTapKeyStroke[] strokes = op[1..].Split(',').Select(ParseStroke).ToArray();
                    var batch = new SnapTapOutputBatch(strokes[0], strokes.Length > 1 ? strokes[1] : default, strokes.Length);
                    try
                    {
                        int sent = op[0] == 'b' ? output.SendBatch(batch) : output.SendPassThrough(batch);
                        log.Add("=" + sent.ToString(null, null));
                    }
                    catch (IOException) { log.Add("=!"); }
                    break;
                case 'f':
                    try
                    {
                        output.SendFunctionRow(ParseStroke(op[1..]));
                        log.Add("=ok");
                    }
                    catch (KeyboardSubmissionDeferredException) { log.Add("=refused"); }
                    catch (IOException) { log.Add("=!"); }
                    break;
                case 'r': log.Add("r" + Bit(output.TryReleaseDelivered())); break;
            }
        }
        string delivered = string.Join(',', new[] { 0x1E, 0x20, 0x3B, 0x3C }
            .Where(scan => output.IsDelivered((ushort)scan)).Select(scan => scan.ToString("X2", null)));
        text.Append("output ").Append(string.Join(';', ops)).Append(' ')
            .Append(log.Count == 0 ? "-" : string.Join(';', log)).Append(' ')
            .Append($"dc={output.DeliveredCount},del={(delivered.Length == 0 ? "-" : delivered)},")
            .Append($"ru={Bit(output.ReleaseUncertain)},ss={Bit(output.SnapStopRefused)},")
            .Append($"fs={Bit(output.FunctionStopRefused)},fd={output.FunctionRefusedDown?.ToString("X2", null) ?? "-"}\n");
    }

    // Progress rows: "progress <ops> <log>"; c sets the clock in milliseconds,
    // B logs the record's 40 bytes.
    private static void RecordProgress(StringBuilder text)
    {
        string[][] rows =
        [
            ["R", "B"],
            ["c100", "EAdmission", "c160", "R", "ETransportOpen", "c400", "R", "B"],
            ["c5", "EAdmission", "H3", "A42", "c90", "EHookSetup", "c95", "EInputLoop", "c2000", "R", "B"],
            ["c0", "ENone", "EUnknown", "R", "EAdmission", "c10", "EAdmission", "c11", "R", "Z", "R", "B"],
            ["c-50", "EWaitingForRelease", "c-10", "ECleanup", "c30", "R", "H-1", "A-7", "B"],
        ];
        int parent = -1_700_000;
        foreach (string[] ops in rows)
        {
            long clock = 0;
            using var progress = SnapTapWorkerProgress.Create(parent--, () => clock);
            using var map = MemoryMappedFile.OpenExisting(SnapTapWorkerProgress.Name(parent + 1));
            using var view = map.CreateViewAccessor(0, 40, MemoryMappedFileAccess.Read);
            var log = new List<string>();
            foreach (string op in ops)
            {
                switch (op[0])
                {
                    case 'c': clock = long.Parse(op[1..], null); break;
                    case 'E': progress.Enter(op[1..]); break;
                    case 'H': progress.HooksSet(int.Parse(op[1..], null)); break;
                    case 'A': progress.Admission(long.Parse(op[1..], null)); break;
                    case 'Z': progress.Reset(); break;
                    case 'R': log.Add(progress.Read().ToString().Replace("; ", "|", StringComparison.Ordinal)); break;
                    case 'B':
                        var bytes = new byte[40];
                        view.ReadArray(0, bytes, 0, bytes.Length);
                        log.Add(Convert.ToHexString(bytes));
                        break;
                }
            }
            text.Append("progress ").Append(string.Join(';', ops)).Append(' ').Append(string.Join(';', log)).Append('\n');
        }
    }

    // Decision rows: each SnapTapDriverLoop helper over its whole small domain.
    private static void RecordDecisions(StringBuilder text)
    {
        int[] values = [0, 1, 2];
        foreach (int tw in values)
        {
            foreach (int tl in values)
            {
                foreach (int cw in values)
                {
                    foreach (int cl in values)
                    {
                        foreach (bool stopping in new[] { false, true })
                        {
                            foreach (bool stop in new[] { false, true })
                            {
                                text.Append($"outdec {tw} {tl} {cw} {cl} {Bit(stopping)} {Bit(stop)} ")
                                    .Append(SnapTapDriverLoop.OutputDecision(tw, tl, cw, cl, stopping, stop)).Append('\n');
                            }
                        }
                    }
                }
            }
        }

        foreach (bool stopping in new[] { false, true })
        {
            foreach (bool stop in new[] { false, true })
            {
                text.Append($"frdec {Bit(stopping)} {Bit(stop)} ")
                    .Append(SnapTapDriverLoop.FunctionRowOutputDecision(stopping, stop)).Append('\n');
            }
        }

        foreach (bool target in new[] { false, true })
        {
            foreach (bool receives in new[] { false, true })
            {
                foreach (bool suspend in new[] { false, true })
                {
                    bool read = false;
                    var action = SnapTapDriverLoop.DecideFocusLoss(target, () => { read = true; return receives; }, suspend);
                    text.Append($"focus {Bit(target)} {Bit(receives)} {Bit(suspend)} {action} {Bit(read)}\n");
                }
            }
        }

        foreach (bool? display in new bool?[] { null, false, true })
        {
            foreach (bool ready in new[] { false, true })
            {
                bool read = false;
                var decision = SnapTapDriverLoop.DecideHookSetup(display, () => { read = true; return ready; });
                text.Append($"setup {(display is { } on ? Bit(on) : "~")} {Bit(ready)} {decision} {Bit(read)}\n");
            }
        }

        for (int mask = 0; mask < 64; mask++)
        {
            bool B(int bit) => (mask & (1 << bit)) != 0;
            DiagnosticFailure? F(int bit) => B(bit) ? SnapTapDiagnosticFailure.Create("x", "x", "x", "x") : null;
            int delivered = B(5) ? 2 : 0;
            text.Append($"desktop {Bit(B(0))} {Bit(B(1))} {Bit(B(2))} {Bit(B(3))} {Bit(B(4))} {delivered} ")
                .Append(Bit(SnapTapDriverLoop.CanTakeDesktopPause(B(0), B(1), F(2), F(3), F(4), delivered))).Append('\n');
        }
        for (int mask = 0; mask < 256; mask++)
        {
            bool B(int bit) => (mask & (1 << bit)) != 0;
            int held = B(6) ? 1 : 0;
            text.Append($"frpause {Bit(B(0))} {Bit(B(1))} {Bit(B(2))} {Bit(B(3))} {Bit(B(4))} {Bit(B(5))} {held} {Bit(B(7))} ")
                .Append(Bit(SnapTapDriverLoop.CanPauseForFunctionRowContext(B(0), B(1), B(2), B(3), B(4), B(5), held, B(7))))
                .Append('\n');
        }
        for (int mask = 0; mask < 16; mask++)
        {
            bool B(int bit) => (mask & (1 << bit)) != 0;
            text.Append($"loopstate {Bit(B(0))} {Bit(B(1))} {Bit(B(2))} {Bit(B(3))} ")
                .Append(SnapTapDriverLoop.LoopState(B(0), B(1), B(2), B(3))).Append('\n');
        }
        int[] downKeys = [0, 1, 0x10, 0x41, 0xFF];
        foreach (int down in downKeys)
        {
            foreach (bool before in new[] { false, true })
            {
                foreach (bool after in new[] { false, true })
                {
                    foreach (bool ad in new[] { false, true })
                    {
                        int desktopReads = 0;
                        int keyReads = 0;
                        bool adRead = false;
                        bool released = SnapTapDriverLoop.AllReleased(
                            key => { keyReads++; return key == down ? unchecked((short)0x8000) : (short)1; },
                            () => desktopReads++ == 0 ? before : after,
                            () => { adRead = true; return ad; });
                        text.Append($"released {down:X2} {Bit(before)} {Bit(after)} {Bit(ad)} {Bit(released)} {desktopReads} {keyReads} {Bit(adRead)}\n");
                    }
                }
            }
        }

        text.Append("failure lost ").Append(Describe(LostFailure())).Append('\n');
        foreach (bool released in new[] { false, true })
        {
            text.Append("failure desktop ").Append(Bit(released)).Append(' ')
                .Append(Describe(SnapTapDriverLoop.InputDesktopUnavailableFailure(released))).Append('\n');
        }
        text.Append("failure deferred ").Append(Describe(SnapTapDriverLoop.SubscriptionDeferredFailure())).Append('\n');
        foreach (bool submitted in new[] { false, true })
        {
            text.Append("failure context ").Append(Bit(submitted)).Append(' ')
                .Append(Describe(SnapTapDriverLoop.FunctionRowContextFailure("Condition=Pump", submitted))).Append('\n');
        }
    }

    private static DiagnosticFailure LostFailure()
    {
        var tracker = new SnapTapDeliveryTracker();
        tracker.Expect(new(0x1E, true), TimeSpan.Zero);
        tracker.Expect(new(0x20, true), TimeSpan.FromMilliseconds(3));
        tracker.Observe(0x20, false);
        for (int pump = 0; pump < 7; pump++) { tracker.Pumped(); }
        return tracker.Check(TimeSpan.FromTicks(20_004_999))!;
    }

    private static string Describe(DiagnosticFailure failure) =>
        $"{failure.Component};{failure.Operation};{failure.Stage};{failure.Reason};{Bit(failure.MayHaveSubmitted)};"
        + (failure.Context?.Replace("; ", "|", StringComparison.Ordinal).Replace(' ', '_') ?? "-");

    // Stop-refusal rows: "stop <inputs> <may release> <clean for keys,closed,stopped 000..111>".
    private static void RecordStopRefusal(StringBuilder text)
    {
        var random = new Random(54_3);
        string[] snapFailures = ["-", "m0", "m1", "s"];
        string[] loops = ["-", "snap", "function", "other"];
        for (int row = 0; row < 600; row++)
        {
            bool snapRefused = random.Next(3) != 0;
            bool functionRefused = random.Next(3) == 0;
            bool publishFailed = random.Next(8) == 0;
            bool sessionFailed = random.Next(8) == 0;
            bool snapFaulted = random.Next(2) == 0;
            string snapFailure = snapFailures[random.Next(snapFailures.Length)];
            bool functionFaulted = random.Next(4) == 0;
            bool functionFailed = random.Next(4) == 0;
            string loop = loops[random.Next(loops.Length)];
            bool settled = random.Next(6) != 0;
            DiagnosticFailure? snap = snapFailure switch
            {
                "m0" => SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Worker, "SendOutput", "InputLoop", "OutputCountMismatch", false),
                "m1" => SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Worker, "SendOutput", "InputLoop", "OutputCountMismatch", true),
                "s" => SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Worker, "SendOutput", "InputLoop", "OutputSubmissionFailed", true),
                _ => null,
            };
            DiagnosticFailure? function = functionFailed
                ? SnapTapDiagnosticFailure.Create("FunctionRowDriver", "ProcessInput", "InputLoop", "InputFailed") : null;
            DiagnosticFailure? other = SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Worker, "Run", "InputLoop", "Other");
            DiagnosticFailure? loopFailure = loop switch
            {
                "snap" => snap ?? other,
                "function" => function ?? other,
                "other" => other,
                _ => null,
            };
            var exit = new StopRefusalExit(snapRefused, functionRefused, publishFailed,
                sessionFailed ? other : null, snapFaulted, snap, functionFaulted, function, loopFailure, settled);
            var clean = new StringBuilder();
            for (int mask = 0; mask < 8; mask++)
            {
                clean.Append(Bit(exit.IsClean((mask & 4) != 0, (mask & 2) != 0, (mask & 1) != 0)));
            }
            text.Append($"stop {Bit(snapRefused)} {Bit(functionRefused)} {Bit(publishFailed)} {Bit(sessionFailed)} ")
                .Append($"{Bit(snapFaulted)} {snapFailure} {Bit(functionFaulted)} {Bit(functionFailed)} {loop} {Bit(settled)} ")
                .Append(Bit(exit.MayRelease)).Append(' ').Append(clean).Append('\n');
        }
    }

    private sealed class ManualTime : TimeProvider
    {
        internal long Timestamp;
        public override long TimestampFrequency => TimeSpan.TicksPerSecond;
        public override long GetTimestamp() => Timestamp;
    }
}
