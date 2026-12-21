using System.Globalization;
using System.Text;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native driver worker's function-row pump is pinned against the managed
// FunctionRowInputPump, FunctionRowActionExecutor and FunctionRowDriverActionGuard
// that FunctionRowDriverContext composes. Every row runs the real managed classes.
// openblade-windows-host replays the same file. Fields are space-separated.
public sealed class FunctionRowDriverPumpNativeVectorTests
{
    private const string VectorFile = "function-row-driver-pump-vectors.txt";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_FUNCTION_ROW_DRIVER_PUMP_VECTORS";
    // Small enough that four edges reach every overflow branch.
    private const int QueueCapacity = 2;
    private const uint ScanA = 0x41;
    private const uint ScanB = 0x42;
    private static readonly TimeSpan Wait = TimeSpan.FromSeconds(10);

    [Fact]
    public async Task NativeVectors_MatchManagedFunctionRowDriverPump()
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
        text.Append("# Recorded by FunctionRowDriverPumpNativeVectorTests; regenerate with ")
            .Append(Regenerate).Append(" set to this directory.\n");
        await RecordQueueAsync(text);
        await RecordMapAsync(text);
        await RecordExecAsync(text);
        return text.ToString();
    }

    private static IEnumerable<string> Sequences(string alphabet, int length)
    {
        IEnumerable<string> current = [""];
        for (int i = 0; i < length; i++)
        {
            current = current.SelectMany(prefix => alphabet.Select(op => prefix + op)).ToArray();
            foreach (string sequence in current) { yield return sequence; }
        }
    }

    // "queue <ops> <results> <log>": FunctionRowInputPump with capacity 2. Ops: D, R and U
    // enqueue a press, repeat or release of scan A, d, r and u of scan B; c completes the
    // work in flight; x is Reset and z DisposeAsync. Results hold the TryEnqueue result of
    // each enqueue (1 or 0) and - for every other op. The log lists the work the pump
    // started, in order, by the same letters, x for a reset; after | come the starts of
    // the final dispose and drain every row ends with.
    private static async Task RecordQueueAsync(StringBuilder text)
    {
        foreach (string ops in Sequences("DRUdrucxz", 4))
        {
            var harness = new QueueHarness();
            var results = new StringBuilder();
            ValueTask? disposing = null;
            foreach (char op in ops)
            {
                bool idle = harness.Idle;
                int before = harness.Starts;
                bool signals;
                switch (op)
                {
                    case 'c':
                        await harness.CompleteAsync();
                        results.Append('-');
                        signals = false;
                        break;
                    case 'x':
                        harness.Pump.Reset();
                        results.Append('-');
                        signals = disposing is null;
                        break;
                    case 'z':
                        signals = disposing is null;
                        disposing ??= harness.Pump.DisposeAsync();
                        results.Append('-');
                        break;
                    default:
                        bool accepted = harness.Pump.TryEnqueue(Event(op));
                        results.Append(accepted ? '1' : '0');
                        signals = accepted;
                        break;
                }
                // An idle worker that was signaled starts its next work on the pool;
                // a busy one picks it up when its work completes.
                if (idle && signals)
                {
                    await harness.StartedAfterAsync(before);
                }
            }
            harness.Log.Append('|');
            if (disposing is null)
            {
                bool idle = harness.Idle;
                int before = harness.Starts;
                disposing = harness.Pump.DisposeAsync();
                if (idle)
                {
                    await harness.StartedAfterAsync(before);
                }
            }
            while (!harness.Idle)
            {
                await harness.CompleteAsync();
            }
            try
            {
                await disposing.Value.AsTask().WaitAsync(Wait);
            }
            catch (TimeoutException exception)
            {
                throw new TimeoutException($"The pump did not stop after {ops}: {harness.Log}.", exception);
            }
            text.Append(CultureInfo.InvariantCulture, $"queue {ops} {results} {harness.Log}\n");
        }
    }

    private static FunctionRowInputEvent Event(char code) => new(
        char.IsUpper(code) ? ScanA : ScanB,
        FunctionRowAction.VolumeUp,
        char.ToUpperInvariant(code) switch
        {
            'D' => FunctionRowInputPhase.Down,
            'R' => FunctionRowInputPhase.Repeat,
            _ => FunctionRowInputPhase.Up,
        });

    private static char Code(FunctionRowInputEvent input)
    {
        char code = input.Phase switch
        {
            FunctionRowInputPhase.Down => 'D',
            FunctionRowInputPhase.Repeat => 'R',
            _ => 'U',
        };
        return input.ScanCode == ScanA ? code : char.ToLowerInvariant(code);
    }

    private sealed class QueueHarness
    {
        private readonly object sync = new();
        // Released at every start; a stale count only repeats the check.
        private readonly SemaphoreSlim started = new(0);
        private TaskCompletionSource? inFlight;
        private int starts;

        internal QueueHarness()
        {
            Pump = new FunctionRowInputPump(
                (input, _) => Begin(Code(input)),
                _ => Begin('x'),
                QueueCapacity);
        }

        internal FunctionRowInputPump Pump { get; }

        internal StringBuilder Log { get; } = new();

        internal int Starts => Volatile.Read(ref starts);

        internal bool Idle
        {
            get
            {
                lock (sync) { return inFlight is null; }
            }
        }

        // Completes the work in flight. The pump may continue on its own thread, so
        // when it has more work this waits for that start: no later op may race its
        // dequeue. Without work its next step does not depend on the next op.
        internal async Task CompleteAsync()
        {
            TaskCompletionSource? current;
            lock (sync)
            {
                current = inFlight;
                inFlight = null;
            }
            if (current is null)
            {
                return;
            }
            bool more = HasWork();
            int before = Starts;
            current.SetResult();
            if (more)
            {
                await StartedAfterAsync(before);
            }
        }

        // The pump's queued edges or pending reset, read under its own lock while its
        // worker waits on the work in flight.
        private bool HasWork()
        {
            const System.Reflection.BindingFlags Private =
                System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic;
            Type type = typeof(FunctionRowInputPump);
            object pumpSync = type.GetField("sync", Private)!.GetValue(Pump)!;
            lock (pumpSync)
            {
                var pending = (System.Collections.ICollection)type.GetField("pending", Private)!.GetValue(Pump)!;
                return pending.Count != 0 || (bool)type.GetField("resetPending", Private)!.GetValue(Pump)!;
            }
        }

        internal async Task StartedAfterAsync(int before)
        {
            while (Starts == before)
            {
                if (!await started.WaitAsync(Wait))
                {
                    throw new TimeoutException("The pump did not start its signaled work.");
                }
            }
        }

        private Task Begin(char code)
        {
            var started = new TaskCompletionSource();
            lock (sync)
            {
                Log.Append(code);
                inFlight = started;
            }
            Interlocked.Increment(ref starts);
            this.started.Release();
            return started.Task;
        }
    }

    // "map <action> <phase> <calls>": one edge on a fresh FunctionRowActionExecutor whose
    // Service applies every request and whose input takes every key. Calls: m<kind> a media
    // key, s<shortcut> a keyboard shortcut, k- and k+ a keyboard brightness step, u+, u- and
    // u0 the display-brightness usage Increment, Decrement and Released, w- and w+ a WMI
    // step, o<level> the OSD showing it; - for none.
    private static async Task RecordMapAsync(StringBuilder text)
    {
        FunctionRowAction[] actions =
        [
            FunctionRowAction.VolumeMute, FunctionRowAction.VolumeDown, FunctionRowAction.VolumeUp,
            FunctionRowAction.Project, FunctionRowAction.PreviousTrack, FunctionRowAction.PlayPause,
            FunctionRowAction.NextTrack, FunctionRowAction.DisplayBrightnessDown,
            FunctionRowAction.DisplayBrightnessUp, FunctionRowAction.KeyboardBrightnessDown,
            FunctionRowAction.KeyboardBrightnessUp, FunctionRowAction.PrintScreen,
        ];
        foreach (FunctionRowAction action in actions)
        {
            foreach (FunctionRowInputPhase phase in Enum.GetValues<FunctionRowInputPhase>())
            {
                var calls = new List<string>();
                FunctionRowActionExecutor executor = Executor(calls, new Queue<char>(), () => false);
                await executor.ExecuteAsync(new(ScanA, action, phase), default);
                text.Append(CultureInfo.InvariantCulture,
                    $"map {action} {phase} {Calls(calls)}\n");
            }
        }
    }

    private static string Calls(List<string> calls) => calls.Count == 0 ? "-" : string.Join(",", calls);

    // "exec <ops> <trace>": FunctionRowActionExecutor behind FunctionRowDriverActionGuard,
    // as the driver context runs them. Ops, separated by dots: D, R and U are a press,
    // repeat and release of display brightness up; K a press of keyboard brightness up; M a
    // press of volume up; s the reset. A press carries the Service's answer to its first
    // request: a Applied, s Stored, f Failed, b Blocked, x a thrown request; every other
    // request is applied. Mx is a media key whose input throws. Only answers the native
    // executor classifies as managed does are recorded: display presses are applied,
    // failed, blocked or thrown, display repeats and releases applied, and no press repeats
    // a held key. A blocked display press steps the panel through WMI, which changes it to
    // 60, and so does each of its repeats. Each op traces its calls, then whether it threw,
    // Failed and ResetUncertain.
    private static async Task RecordExecAsync(StringBuilder text)
    {
        string[] tokens = ["Da", "Df", "Db", "Dx", "R", "U", "Ka", "Ks", "Kf", "Kb", "Kx", "Ma", "Mx", "s"];
        IEnumerable<string[]> scripts = tokens.Select(token => new[] { token });
        IEnumerable<string[]> current = scripts;
        for (int length = 2; length <= 3; length++)
        {
            current = current.SelectMany(prefix => tokens.Select(token => prefix.Append(token).ToArray())).ToArray();
            scripts = scripts.Concat(current);
        }
        foreach (string[] script in scripts)
        {
            if (!ValidEdges(script))
            {
                continue;
            }
            var calls = new List<string>();
            var results = new Queue<char>();
            bool inputFails = false;
            FunctionRowActionExecutor executor = Executor(calls, results, () => inputFails);
            var guard = new FunctionRowDriverActionGuard(executor.ExecuteAsync, executor.ResetAsync);
            var trace = new List<string>();
            foreach (string token in script)
            {
                calls.Clear();
                results.Clear();
                if (token.Length > 1 && token[0] != 'M')
                {
                    results.Enqueue(token[1]);
                }
                inputFails = token == "Mx";
                bool threw = false;
                try
                {
                    if (token == "s")
                    {
                        await guard.ResetAsync(default);
                    }
                    else
                    {
                        await guard.ExecuteAsync(ExecEvent(token[0]), default);
                    }
                }
                catch (Exception exception) when (exception is InvalidOperationException or IOException)
                {
                    threw = true;
                }
                trace.Add($"{Calls(calls)}:{Bit(threw)}{Bit(guard.Failed)}{Bit(guard.ResetUncertain)}");
            }
            text.Append(CultureInfo.InvariantCulture,
                $"exec {string.Join(".", script)} {string.Join(" ", trace)}\n");
        }
    }

    // A press of the display key only after its release or a reset, as the input
    // processor publishes edges.
    private static bool ValidEdges(string[] script)
    {
        bool held = false;
        foreach (string token in script)
        {
            switch (token[0])
            {
                case 'D':
                    if (held) { return false; }
                    held = true;
                    break;
                case 'U':
                case 's':
                    held = false;
                    break;
            }
        }
        return true;
    }

    private static FunctionRowInputEvent ExecEvent(char op) => op switch
    {
        'D' => new(ScanA, FunctionRowAction.DisplayBrightnessUp, FunctionRowInputPhase.Down),
        'R' => new(ScanA, FunctionRowAction.DisplayBrightnessUp, FunctionRowInputPhase.Repeat),
        'U' => new(ScanA, FunctionRowAction.DisplayBrightnessUp, FunctionRowInputPhase.Up),
        'K' => new(ScanB, FunctionRowAction.KeyboardBrightnessUp, FunctionRowInputPhase.Down),
        _ => new(ScanB, FunctionRowAction.VolumeUp, FunctionRowInputPhase.Down),
    };

    private static string Bit(bool value) => value ? "1" : "0";

    private static FunctionRowActionExecutor Executor(List<string> calls, Queue<char> results,
        Func<bool> inputFails) => new(
            new ScriptedService(calls, results),
            new ScriptedInput(calls, inputFails),
            new ScriptedDisplay(calls),
            new RecordingOsd(calls));

    private sealed class ScriptedService(List<string> calls, Queue<char> results)
        : OpenBlade.Testing.UnavailableServiceClient
    {
        public override Task<ControlOperationResult> StepKeyboardBrightnessAsync(
            KeyboardBrightnessDirection direction,
            OverrideLifetime lifetime,
            CancellationToken token)
        {
            if (lifetime != OverrideLifetime.UntilPowerSourceChange)
            {
                throw new NotSupportedException();
            }
            calls.Add(direction == KeyboardBrightnessDirection.Decrease ? "k-" : "k+");
            return Answer();
        }

        public override Task<ControlOperationResult> SetDisplayBrightnessHidUsageAsync(
            DisplayBrightnessHidUsage usage,
            CancellationToken token)
        {
            calls.Add(usage switch
            {
                DisplayBrightnessHidUsage.Released => "u0",
                DisplayBrightnessHidUsage.Increment => "u+",
                _ => "u-",
            });
            return Answer();
        }

        private Task<ControlOperationResult> Answer() => (results.Count == 0 ? 'a' : results.Dequeue()) switch
        {
            'a' => Task.FromResult(new ControlOperationResult(ControlOperationStatus.Applied, "Applied.")),
            's' => Task.FromResult(new ControlOperationResult(ControlOperationStatus.Stored, "Stored.")),
            'f' => Task.FromResult(new ControlOperationResult(ControlOperationStatus.Failed, "Failed.")),
            'b' => Task.FromResult(new ControlOperationResult(ControlOperationStatus.Blocked, "Blocked.")),
            _ => Task.FromException<ControlOperationResult>(new IOException("request")),
        };
    }

    private sealed class ScriptedInput(List<string> calls, Func<bool> fails) : ISpecialKeyInputSender
    {
        public void SendKeyboardShortcut(string shortcut)
        {
            calls.Add("s" + shortcut);
            if (fails()) { throw new InvalidOperationException("input"); }
        }

        public void SendMediaAction(SpecialKeyActionKind action)
        {
            calls.Add("m" + action);
            if (fails()) { throw new InvalidOperationException("input"); }
        }

        public void SendText(string text) => throw new NotSupportedException();
        public void SendMouseAction(SpecialKeyActionKind action) => throw new NotSupportedException();
        public void ToggleMicrophoneMute() => throw new NotSupportedException();
        public void Launch(string target, bool requireWebAddress) => throw new NotSupportedException();
    }

    private sealed class ScriptedDisplay(List<string> calls) : IDisplayBrightnessController
    {
        public Task<byte?> AdjustAsync(int direction, CancellationToken cancellationToken)
        {
            calls.Add(direction < 0 ? "w-" : "w+");
            return Task.FromResult<byte?>(60);
        }
    }

    private sealed class RecordingOsd(List<string> calls) : IDisplayBrightnessOsd
    {
        public void Show(byte brightness) =>
            calls.Add("o" + brightness.ToString(CultureInfo.InvariantCulture));

        public void Dispose()
        {
        }
    }
}
