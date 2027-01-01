using System.Globalization;
using System.Text;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native driver worker's function-row context is pinned against the managed
// FunctionRowDriverContext, its action guard and stop outcome, the driver Fn reads of
// WindowsReactiveKeyboardSource, and the Windows hook's WindowsFunctionRowOwnershipTracker,
// whose claim the Razer-driver coordinator waits for, and the RZ09-0484's own Fn source,
// SynapseFnLayerInputState. Every row runs the real managed
// class or its static decision. openblade-windows-host replays the same file. Fields are
// space-separated; a described failure is the rest of its line.
public sealed class FunctionRowDriverContextNativeVectorTests
{
    private const string VectorFile = "function-row-driver-context-vectors.txt";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_FUNCTION_ROW_DRIVER_CONTEXT_VECTORS";
    // A zero bound times a running step out at once, as its 1 s bound does later.
    private static readonly TimeSpan Bound = TimeSpan.Zero;

    [Fact]
    public async Task NativeVectors_MatchManagedFunctionRowDriverContext()
    {
        string recorded = await RecordAsync();
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        if (!string.IsNullOrEmpty(output))
        {
            File.WriteAllText(Path.Combine(output, VectorFile), recorded, new UTF8Encoding(false));
            return;
        }
        string expected = File.ReadAllText(Path.Combine(AppContext.BaseDirectory, VectorFile)).ReplaceLineEndings("\n");
        Assert.Equal(expected, recorded);
    }

    private static async Task<string> RecordAsync()
    {
        var text = new StringBuilder();
        text.Append("# Recorded by FunctionRowDriverContextNativeVectorTests; regenerate with ")
            .Append(Regenerate).Append(" set to this directory.\n");
        await RecordGuardAsync(text);
        RecordStop(text);
        RecordFailed(text);
        RecordReady(text);
        RecordReads(text);
        await RecordDescribeAsync(text);
        RecordTracker(text);
        RecordBlade18Input(text);
        return text.ToString();
    }

    private static string Bit(bool value) => value ? "1" : "0";

    private static IEnumerable<string> Sequences(string alphabet, int length)
    {
        IEnumerable<string> current = [""];
        for (int i = 0; i < length; i++)
        {
            current = current.SelectMany(prefix => alphabet.Select(op => prefix + op)).ToArray();
            foreach (string sequence in current) { yield return sequence; }
        }
    }

    // "guard <ops> <trace> <describe>": FunctionRowDriverActionGuard. Ops: D, R and U
    // execute a press, repeat or release that succeeds; d, r and u one that throws; s is
    // a reset that succeeds and f one that throws. Each op traces whether the action or
    // reset ran, then Failed and ResetUncertain; the line ends with Describe of the first
    // cause.
    private static async Task RecordGuardAsync(StringBuilder text)
    {
        foreach (string ops in Sequences("DdRUusf", 3))
        {
            bool ran = false;
            bool fail = false;
            var guard = new FunctionRowDriverActionGuard(
                (_, _) =>
                {
                    ran = true;
                    return fail
                        ? throw new InvalidOperationException("action", new TimeoutException("inner"))
                        : Task.CompletedTask;
                },
                _ =>
                {
                    ran = true;
                    return fail ? throw new IOException("reset") : Task.CompletedTask;
                });
            var trace = new List<string>();
            foreach (char op in ops)
            {
                ran = false;
                fail = char.IsLower(op) && op != 's';
                try
                {
                    if (op is 's' or 'f')
                    {
                        await guard.ResetAsync(default);
                    }
                    else
                    {
                        FunctionRowInputPhase phase = char.ToUpperInvariant(op) switch
                        {
                            'D' => FunctionRowInputPhase.Down,
                            'R' => FunctionRowInputPhase.Repeat,
                            _ => FunctionRowInputPhase.Up,
                        };
                        await guard.ExecuteAsync(new(0x30, FunctionRowAction.VolumeUp, phase), default);
                    }
                }
                catch (Exception exception) when (exception is InvalidOperationException or IOException)
                {
                }
                trace.Add(Bit(ran) + Bit(guard.Failed) + Bit(guard.ResetUncertain));
            }
            text.Append(CultureInfo.InvariantCulture,
                $"guard {ops} {string.Join(",", trace)} {FunctionRowDriverActionGuard.Describe(guard.FailureException)}\n");
        }
    }

    // Every combination of one character from each alphabet, in order.
    private static IEnumerable<string> Product(params string[] alphabets)
    {
        IEnumerable<string> current = [""];
        foreach (string alphabet in alphabets)
        {
            current = current.SelectMany(prefix => alphabet.Select(item => prefix + item)).ToArray();
        }
        return current;
    }

    private static bool On(char code) => code == '1';

    // Devices: a RZ09-0581, b RZ09-0528, c RZ09-0484, u any other.
    private static RazerBladeInputDeviceKind Device(char code) => code switch
    {
        'a' => RazerBladeInputDeviceKind.Rz09_0581,
        'b' => RazerBladeInputDeviceKind.Rz09_0528,
        'c' => RazerBladeInputDeviceKind.Rz09_0484,
        _ => RazerBladeInputDeviceKind.Unsupported,
    };

    // Unknown (-), false (0) or true (1).
    private static bool? Tristate(char code) => code == '-' ? null : On(code);

    private static char Tristate(bool? value) => value is bool known ? (known ? '1' : '0') : '-';

    private static Func<Task> Step(char outcome) => outcome switch
    {
        'c' => () => Task.CompletedTask,
        't' => () => new TaskCompletionSource().Task,
        'f' => () => Task.FromException(new InvalidOperationException("step", new IOException("inner"))),
        'x' => () => Task.FromCanceled(new CancellationToken(true)),
        _ => throw new ArgumentOutOfRangeException(nameof(outcome)),
    };

    // "stop <pump><observation><observer><actionClient><statusClient> <outputCertain>
    // <failed> <actionClientRan> <stopCompleted, reset certain> <stopCompleted, reset
    // uncertain> <describe or ->": FunctionRowDriverContext.RunStop, as Stop runs it once
    // the lifetime is canceled. Each step completes (c), outlives its bound (t), throws
    // (f) or is canceled (x).
    private static void RecordStop(StringBuilder text)
    {
        foreach (string steps in Product("ctfx", "ctfx", "ctfx", "ctfx", "ctfx"))
        {
            bool actionRan = false;
            Func<Task> actionStep = Step(steps[3]);
            FunctionRowDriverStopOutcome outcome = FunctionRowDriverContext.RunStop(Bound,
                Step(steps[0]), Step(steps[1]), () => true, Step(steps[2]),
                () =>
                {
                    actionRan = true;
                    return actionStep();
                },
                Step(steps[4]));
            text.Append(CultureInfo.InvariantCulture,
                $"stop {steps} {Bit(outcome.OutputCertain)} {Bit(outcome.Failed)} {Bit(actionRan)} "
                + $"{Bit(FunctionRowDriverContext.IsStopCompleted(outcome, false))} "
                + $"{Bit(FunctionRowDriverContext.IsStopCompleted(outcome, true))} {outcome.Describe() ?? "-"}\n");
        }
    }

    // "failed <queueRejected><actionsFailed><observationFaulted><sourceCompleted> <failed>".
    private static void RecordFailed(StringBuilder text)
    {
        foreach (string code in Product("01", "01", "01", "01"))
        {
            bool failed = FunctionRowDriverContext.IsFailed(On(code[0]), On(code[1]), On(code[2]), On(code[3]));
            text.Append(CultureInfo.InvariantCulture, $"failed {code} {Bit(failed)}\n");
        }
    }

    // "ready <expected><hasSource><failed><blade18Admitted><driverMode><primary><verified>
    // <ready>": FunctionRowDriverContext.IsReady. Driver mode is U, I or A (Unknown,
    // Inactive, Active), primary - (none), F or M.
    private static void RecordReady(StringBuilder text)
    {
        foreach (string code in Product("abc", "01", "01", "01", "UIA", "-FM", "abcu"))
        {
            KeyboardDriverModeKnowledge mode = code[4] switch
            {
                'U' => KeyboardDriverModeKnowledge.Unknown,
                'I' => KeyboardDriverModeKnowledge.Inactive,
                _ => KeyboardDriverModeKnowledge.Active,
            };
            FunctionKeyPrimaryMode? primary = code[5] switch
            {
                '-' => null,
                'F' => FunctionKeyPrimaryMode.FunctionKeys,
                _ => FunctionKeyPrimaryMode.MultimediaKeys,
            };
            bool ready = FunctionRowDriverContext.IsReady(On(code[1]), code, static c => On(c[2]), Device(code[0]),
                static c => On(c[3]), _ => new KeyboardDriverModeObservation(mode, 0), _ => primary,
                static c => Device(c[6]));
            text.Append(CultureInfo.InvariantCulture, $"ready {code} {Bit(ready)}\n");
        }
    }

    // "canread <expected><disposed><completed><blade18ResetRequested><verified> <canRead>",
    // "known <expected><canRead><blade18Admitted><blade18Known><functionKeyKnown> <known>"
    // and "fnstate <expected><canRead><functionKey><blade18FunctionKey> <state>":
    // WindowsReactiveKeyboardSource's driver Fn reads.
    private static void RecordReads(StringBuilder text)
    {
        foreach (string code in Product("abc", "01", "01", "01", "abcu"))
        {
            bool canRead = WindowsReactiveKeyboardSource.CanReadDriverFunctionKeyState(On(code[1]), On(code[2]),
                Device(code[0]), code, static c => On(c[3]), static c => Device(c[4]));
            text.Append(CultureInfo.InvariantCulture, $"canread {code} {Bit(canRead)}\n");
        }
        foreach (string code in Product("abc", "01", "01", "01", "01"))
        {
            bool known = WindowsReactiveKeyboardSource.IsDriverFunctionKeyKnown(On(code[1]), Device(code[0]), code,
                static c => On(c[2]), static c => On(c[3]), static c => On(c[4]));
            text.Append(CultureInfo.InvariantCulture, $"known {code} {Bit(known)}\n");
        }
        foreach (string code in Product("abc", "01", "-01", "-01"))
        {
            bool? state = WindowsReactiveKeyboardSource.ReadDriverFunctionKeyState(On(code[1]), Device(code[0]), code,
                static c => Tristate(c[2]), static c => Tristate(c[3]));
            text.Append(CultureInfo.InvariantCulture, $"fnstate {code} {Tristate(state)}\n");
        }
    }

    // "blade18 <ops> <trace>": SynapseFnLayerInputState for the RZ09-0484's keyboard. Ops: a
    // and A are a report 4 with Fn released and held from one collection, b and B from a
    // second one, o another report ID from the first; x is Reset, i Invalidate, r a
    // ReadAdmitted whose place still holds and n one whose place does not. Every op traces
    // Fn after it: what r and n returned, and Read after any other.
    private static void RecordBlade18Input(StringBuilder text)
    {
        SynapseDefaultFnLayerProfile profile = SynapseDefaultFnLayerCatalog.Find("RZ09-0484")!;
        var device = new SynapseFnLayerDevice(profile);
        foreach (string ops in Sequences("aAbBoxirn", 4).Where(static ops => ops[^1] is 'r' or 'n'))
        {
            var state = new SynapseFnLayerInputState();
            var trace = new StringBuilder();
            foreach (char op in ops)
            {
                bool? read = null;
                switch (op)
                {
                    case 'x':
                        state.Reset();
                        break;
                    case 'i':
                        state.Invalidate();
                        break;
                    case 'r' or 'n':
                        read = state.ReadAdmitted(_ => op == 'r');
                        break;
                    default:
                        byte[] report = new byte[16];
                        report[0] = op == 'o' ? (byte)5 : SynapseRazerKeyReport.ReportId;
                        report[1] = op is 'A' or 'B' ? (byte)0x0A : (byte)0;
                        state.ObserveHid(device, op is 'b' or 'B' ? 2 : 1, report, admitted: true);
                        break;
                }
                trace.Append(Tristate(op is 'r' or 'n' ? read : state.Read()));
            }
            text.Append(CultureInfo.InvariantCulture, $"blade18 {ops} {trace}\n");
        }
    }

    // A guard in one of four states: n (never failed), a (an action threw), r (a reset
    // threw) and b (an action, then a reset, threw: the action stays the cause).
    private static async Task<FunctionRowDriverActionGuard> GuardAsync(char state)
    {
        var guard = new FunctionRowDriverActionGuard(
            (_, _) => throw new InvalidOperationException("action", new TimeoutException("inner")),
            _ => throw new IOException("reset"));
        if (state is 'a' or 'b')
        {
            await Assert.ThrowsAsync<InvalidOperationException>(() =>
                guard.ExecuteAsync(new(0x30, FunctionRowAction.VolumeUp, FunctionRowInputPhase.Down), default));
        }
        if (state is 'r' or 'b')
        {
            await Assert.ThrowsAsync<IOException>(() => guard.ResetAsync(default));
        }
        return guard;
    }

    private static Task? Source(char state) => state switch
    {
        'n' => null,
        'r' => new TaskCompletionSource().Task,
        'c' => Task.CompletedTask,
        _ => Task.FromException(new IOException("source", new TimeoutException("inner"))),
    };

    // "describe <queueRejected><guard><observation><source> <describe or ->":
    // FunctionRowDriverContext.DescribeFailure; the observation completed (c) or faulted
    // (f), the source is none (n), running (r), completed (c) or faulted (f).
    // "stopdescribe <outcome><guard><queueRejected> <describe>" and "stopped
    // <outcome><guard><queueRejected> <stopped>": DescribeStopFailure and IsStopped, with
    // no outcome (-), a clean one (n), a timed-out pump (t) or a faulted observer (f).
    private static async Task RecordDescribeAsync(StringBuilder text)
    {
        Task faultedObservation = Task.FromException(new InvalidDataException("observe", new IOException("inner")));
        foreach (string code in Product("01", "narb", "cf", "nrcf"))
        {
            FunctionRowDriverActionGuard guard = await GuardAsync(code[1]);
            string? described = FunctionRowDriverContext.DescribeFailure(On(code[0]), guard,
                code[2] == 'f' ? faultedObservation : Task.CompletedTask, Source(code[3]));
            text.Append(CultureInfo.InvariantCulture, $"describe {code} {described ?? "-"}\n");
        }
        foreach (string code in Product("-ntf", "narb", "01"))
        {
            FunctionRowDriverStopOutcome? outcome = code[0] switch
            {
                '-' => null,
                'n' => FunctionRowDriverContext.RunStop(Bound, Step('c'), Step('c'), () => true, Step('c'), Step('c'), Step('c')),
                't' => FunctionRowDriverContext.RunStop(Bound, Step('t'), Step('c'), () => true, Step('c'), Step('c'), Step('c')),
                _ => FunctionRowDriverContext.RunStop(Bound, Step('c'), Step('c'), () => true, Step('f'), Step('c'), Step('c')),
            };
            FunctionRowDriverActionGuard guard = await GuardAsync(code[1]);
            bool queue = On(code[2]);
            text.Append(CultureInfo.InvariantCulture,
                $"stopdescribe {code} {FunctionRowDriverContext.DescribeStopFailure(outcome, guard, queue)}\n");
            text.Append(CultureInfo.InvariantCulture,
                $"stopped {code} {Bit(FunctionRowDriverContext.IsStopped(queue, guard.Failed, outcome))}\n");
        }
    }

    // "tracker <ops> <trace>": WindowsFunctionRowOwnershipTracker with registrations A
    // and B. Ops: bX begins X, aX confirms it active, cXck completes it with cleanup
    // confirmed c and active keys k. The trace is HasNoOutstandingSources before the ops
    // and after each.
    private static void RecordTracker(StringBuilder text)
    {
        string[] alphabet = ["bA", "aA", "cA10", "cA00", "cA11", "cA01", "bB", "cB10", "cB01"];
        IEnumerable<string[]> scripts = [[]];
        var all = new List<string[]>();
        for (int length = 0; length < 4; length++)
        {
            scripts = scripts.SelectMany(prefix => alphabet.Select(op => prefix.Append(op).ToArray()))
                .Where(Valid).ToArray();
            all.AddRange(scripts);
        }
        foreach (string[] ops in all)
        {
            var tracker = new WindowsFunctionRowOwnershipTracker();
            var registrations = new Dictionary<char, WindowsFunctionRowOwnershipTracker.Registration>();
            var trace = new StringBuilder(Bit(tracker.HasNoOutstandingSources));
            foreach (string op in ops)
            {
                char name = op[1];
                switch (op[0])
                {
                    case 'b':
                        registrations[name] = tracker.Begin();
                        break;
                    case 'a':
                        registrations[name].ConfirmActive();
                        break;
                    default:
                        registrations[name].Complete(op[2] == '1', op[3] == '1');
                        break;
                }
                trace.Append(Bit(tracker.HasNoOutstandingSources));
            }
            text.Append(CultureInfo.InvariantCulture, $"tracker {string.Join(",", ops)} {trace}\n");
        }
    }

    // Each registration begins once, before anything else is done with it.
    private static bool Valid(string[] ops)
    {
        var begun = new HashSet<char>();
        foreach (string op in ops)
        {
            if (op[0] == 'b' ? !begun.Add(op[1]) : !begun.Contains(op[1])) { return false; }
        }
        return true;
    }
}
