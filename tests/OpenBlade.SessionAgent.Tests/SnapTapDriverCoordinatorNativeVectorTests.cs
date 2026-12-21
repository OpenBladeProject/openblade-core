using System.Collections.Concurrent;
using System.Globalization;
using System.Text;
using OpenBlade.Contracts;
using OpenBlade.ProcessArguments;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// The native Agent's Razer-driver coordinator is pinned against the managed
// SnapTapProcessCoordinator as Program wires it with
// RazerKeyboardDriverPreferenceSource: the SnapTap and function-row union, the
// Off generation a union change raises, the terminal status match by process
// id and start time, the helper's argument grammar, and whole scripted runs of
// the real coordinator (its latches, the admission-only latch, the explicit
// retry, the stop timeout and the InputOwner flags). openblade-windows-host
// replays the same file. Fields are space-separated.
public sealed class SnapTapDriverCoordinatorNativeVectorTests
{
    private const string VectorFile = "snap-tap-driver-coordinator-vectors.txt";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_SNAP_TAP_DRIVER_COORDINATOR_VECTORS";
    private const int ChildId = 123;
    private static readonly TimeSpan StopTimeout = TimeSpan.FromMilliseconds(100);
    private static readonly TimeSpan Quiet = TimeSpan.FromMilliseconds(300);

    [Fact]
    public async Task NativeVectors_MatchManagedDriverCoordinator()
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
        text.Append("# Recorded by SnapTapDriverCoordinatorNativeVectorTests; regenerate with ")
            .Append(Regenerate).Append(" set to this directory.\n");
        RecordSelect(text);
        RecordGeneration(text);
        RecordMatch(text);
        RecordArguments(text);
        foreach (string script in Scripts())
        {
            text.Append("trace ").Append(script).Append(' ').Append(await TraceAsync(script)).Append('\n');
        }
        return text.ToString();
    }

    private static string Bit(bool value) => value ? "1" : "0";

    private static readonly (string Code, KeyboardInputBackend Backend)[] Backends =
    [
        ("W", KeyboardInputBackend.WindowsHook),
        ("R", KeyboardInputBackend.RazerDriver),
        ("U", KeyboardInputBackend.Unknown),
    ];

    private static KeyboardInputBackend Backend(string code) => Backends.Single(entry => entry.Code == code).Backend;

    // "select <snapTapEnabled> <snapTapBackend> <functionRowBackend> <features>"
    private static void RecordSelect(StringBuilder text)
    {
        foreach (bool enabled in new[] { false, true })
        {
            foreach ((string snapCode, KeyboardInputBackend snap) in Backends)
            {
                foreach ((string rowCode, KeyboardInputBackend row) in Backends)
                {
                    int features = (int)RazerKeyboardDriverPreferenceSource.SelectFeatures(enabled, snap, row);
                    text.Append(CultureInfo.InvariantCulture, $"select {Bit(enabled)} {snapCode} {rowCode} {features}\n");
                }
            }
        }
    }

    // "generation <from> <to> <events>": the enabled events SetFeatures raises.
    private static void RecordGeneration(StringBuilder text)
    {
        for (int from = 0; from <= 3; from++)
        {
            for (int to = 0; to <= 3; to++)
            {
                using var source = new RazerKeyboardDriverPreferenceSource();
                source.SetFeatures((KeyboardDriverFeatures)from);
                var events = new List<string>();
                source.SnapTapEnabledChanged += value => events.Add(value ? "T" : "F");
                source.SetFeatures((KeyboardDriverFeatures)to);
                text.Append(CultureInfo.InvariantCulture,
                    $"generation {from} {to} {(events.Count == 0 ? "-" : string.Join(",", events))} {Bit(source.SnapTapEnabled)}\n");
            }
        }
    }

    // "match <state> <pid> <time> <failure> <matched>": MatchingTerminalStatus of a
    // status of that state, process (same or other) and update time (before, at
    // or after the start), with or without a failure, for process 123.
    private static void RecordMatch(StringBuilder text)
    {
        var started = new DateTimeOffset(2026, 1, 1, 0, 5, 0, TimeSpan.Zero);
        text.Append(CultureInfo.InvariantCulture,
            $"match - - - - {Bit(SnapTapProcessCoordinator.MatchingTerminalStatus(null, ChildId, started) is not null)}\n");
        foreach (SnapTapRuntimeState state in Enum.GetValues<SnapTapRuntimeState>())
        {
            foreach (bool same in new[] { true, false })
            {
                foreach (int time in new[] { -1, 0, 1 })
                {
                    foreach (bool failure in new[] { false, true })
                    {
                        var status = new SnapTapRuntimeStatus(state, started.AddTicks(time), same ? ChildId : ChildId + 1,
                            Failure: failure ? new DiagnosticFailure("C", "O", "S", "R") : null);
                        bool matched = SnapTapProcessCoordinator.MatchingTerminalStatus(status, ChildId, started) is not null;
                        text.Append(CultureInfo.InvariantCulture,
                            $"match {(int)state} {Bit(same)} {time} {Bit(failure)} {Bit(matched)}\n");
                    }
                }
            }
        }
    }

    // "args <arguments joined by ^> <outcome>": InputHelperCommandLine.TryParse,
    // outcome "-" or "<mode>:<parent>:<backend>:<features>:<retry>".
    private static void RecordArguments(StringBuilder text)
    {
        string[][] cases =
        [
            ["--snap-tap-input", "42"],
            ["--snap-tap-input", "42", "razer-driver"],
            ["--snap-tap-input", "42", "windows-hook"],
            ["--snap-tap-input", "42", "razer-driver", "snap-tap"],
            ["--snap-tap-input", "42", "razer-driver", "function-row"],
            ["--snap-tap-input", "42", "razer-driver", "snap-tap-and-function-row"],
            ["--snap-tap-input", "42", "razer-driver", "snap-tap-and-function-row", "explicit-retry"],
            ["--snap-tap-input", "42", "razer-driver", "snap-tap", "explicit-retry"],
            ["--snap-tap-input", "42", "razer-driver", "snap-tap", "retry"],
            ["--snap-tap-input", "42", "razer-driver", "none"],
            ["--snap-tap-input", "42", "razer-driver", "Snap-Tap"],
            ["--snap-tap-input", "42", "windows-hook", "snap-tap"],
            ["--snap-tap-input", "42", "Razer-Driver"],
            ["--snap-tap-input", "42", "razer-driver", "snap-tap", "explicit-retry", "x"],
            ["--snap-tap-input"],
            ["--snap-tap-input", "0"],
            ["--snap-tap-input", "-1"],
            ["--snap-tap-input", "+42"],
            ["--snap-tap-input", "042"],
            ["--snap-tap-input", "4x"],
            ["--snap-tap-input", "2147483647"],
            ["--snap-tap-input", "2147483648"],
            ["--snap-tap-driver-worker", "42"],
            ["--snap-tap-driver-worker", "42", "snap-tap"],
            ["--snap-tap-driver-worker", "42", "function-row"],
            ["--snap-tap-driver-worker", "42", "snap-tap-and-function-row"],
            ["--snap-tap-driver-worker", "42", "razer-driver"],
            ["--snap-tap-driver-worker", "42", "snap-tap", "explicit-retry"],
            ["--snap-tap-worker", "42"],
            ["--SNAP-TAP-INPUT", "42"],
            ["--thx-helper", "42"],
        ];
        foreach (string[] arguments in cases)
        {
            string outcome = InputHelperCommandLine.TryParse(arguments, out InputHelperArguments parsed)
                ? string.Create(CultureInfo.InvariantCulture,
                    $"{(parsed.Mode == InputHelperMode.Input ? "input" : "worker")}:{parsed.ParentProcessId}:"
                    + $"{InputHelperCommandLine.BackendArgument(parsed.Backend)}:{(int)parsed.Features}:{Bit(parsed.RetryRequested)}")
                : "-";
            text.Append(CultureInfo.InvariantCulture, $"args {string.Join("^", arguments)} {outcome}\n");
        }
    }

    // A script starts "init:<enabled>:<snap>:<row>:<rowGate>:<snapGate>" and
    // continues with ';'-separated actions:
    // - "pref:<enabled>:<snap>:<row>": the preferences the union is selected from;
    // - "gate:<row>:<snap>": whether the function row and the Windows-hook
    //   SnapTap can transfer their keys (managed canStartChild);
    // - "exit:<code>:<terminal>": the running helper exits unasked;
    // - "stop:<code>:<terminal>" or "stop:hang": how a helper answers a stop;
    // - "release": a hung helper exits with code 0;
    // - "startfail", "publishfail", "publishok": the next launch throws, and
    //   status writes fail or succeed;
    // - "cancel": the Agent stops; it ends the script.
    // A terminal is "-" (none), "n" or "y" (a matching failure that did not or
    // may have submitted), "s" (stale: updated before the start) or "p" (another
    // process's).
    private static IEnumerable<string> Scripts()
    {
        yield return "init:0:W:W:1:1";
        yield return "init:0:R:W:1:1";
        yield return "init:0:W:R:1:1";
        yield return "init:1:U:U:1:1";
        yield return "init:1:R:W:1:1;pref:0:R:W";
        yield return "init:0:W:R:1:1;pref:0:W:W";
        yield return "init:1:R:R:1:1;pref:0:W:W;pref:1:R:R";
        yield return "init:1:R:W:1:1;pref:1:R:R";
        yield return "init:1:R:R:1:1;pref:0:R:R";
        yield return "init:1:R:W:1:1;pref:1:W:W";
        yield return "init:1:R:W:1:1;pref:1:R:W;pref:1:U:W";
        foreach (int code in new[] { 0, 1, 3, 4, 5, 6, 7, 8 })
        {
            foreach (string terminal in new[] { "-", "n", "y" })
            {
                yield return $"init:1:R:R:1:1;exit:{code}:{terminal};pref:1:R:R;pref:0:R:R;pref:1:R:R;pref:0:R:R";
            }
        }
        foreach (int code in new[] { 1, 3 })
        {
            foreach (string terminal in new[] { "s", "p" })
            {
                yield return $"init:1:R:W:1:1;exit:{code}:{terminal};pref:0:R:W";
            }
        }
        yield return "init:1:R:W:1:1;exit:3:n;pref:1:R:R";
        yield return "init:0:W:R:1:1;exit:6:n;pref:1:R:R";
        foreach (int code in new[] { 0, 1, 3, 4, 5 })
        {
            foreach (string terminal in new[] { "-", "n", "y" })
            {
                yield return $"init:0:W:R:1:1;stop:{code}:{terminal};pref:0:W:W";
            }
        }
        yield return "init:1:R:W:1:1;stop:0:-;exit:4:y;pref:0:R:W;pref:1:R:W;pref:0:R:W";
        yield return "init:1:R:R:1:1;exit:1:y;pref:0:R:R;stop:1:-;pref:1:R:R;pref:0:R:R";
        // A helper launched by an explicit retry clears the recovery barrier only
        // when it stops on request, cleanly and without a possible submission.
        yield return "init:1:R:W:1:1;stop:0:-;exit:4:y;pref:0:R:W;pref:1:R:W;exit:0:-";
        yield return "init:1:R:W:1:1;exit:4:y;pref:0:R:W;pref:1:R:W;stop:0:y;pref:0:R:W";
        yield return "init:1:R:W:1:1;exit:4:y;pref:0:R:W;pref:1:R:W;stop:0:-;pref:0:R:W";
        yield return "init:1:R:W:1:1;stop:hang;pref:0:R:W;release;pref:1:R:W";
        yield return "init:1:R:W:1:1;stop:hang;pref:1:R:R;release";
        yield return "init:1:R:W:1:0;gate:0:1";
        yield return "init:1:R:R:0:1;gate:1:0;gate:1:1";
        yield return "init:0:W:R:0:0;gate:1:1";
        yield return "init:1:R:W:1:0;pref:0:R:W";
        yield return "init:0:R:W:1:1;startfail;pref:1:R:W;pref:0:R:W;pref:1:R:W";
        yield return "init:0:R:W:1:1;publishfail;pref:1:R:W;publishok;pref:1:R:R;pref:0:R:W;pref:1:R:W";
        yield return "init:1:R:W:1:1;publishfail;exit:1:n;publishok;pref:0:R:W";
        yield return "init:1:R:R:1:1;cancel";
        yield return "init:1:R:R:1:1;stop:1:y;cancel";
        // A clean exit whose status may have submitted does not confirm the cleanup.
        yield return "init:1:R:R:1:1;stop:0:y;cancel";
        yield return "init:1:R:R:1:1;stop:3:n;cancel";
        yield return "init:1:R:R:1:1;stop:1:-;cancel";
        yield return "init:1:R:W:1:1;stop:hang;cancel";
        yield return "init:1:R:W:1:1;stop:hang;pref:0:R:W;cancel";
        yield return "init:0:R:W:1:1;cancel";
        // The function row's union changes: each stops the running helper and
        // announces its exit before the next union starts.
        yield return "init:0:W:R:1:1;pref:1:R:R;pref:1:R:W;pref:0:W:W;pref:0:W:R";
        yield return "init:0:W:R:0:1;pref:1:R:R;gate:1:1;pref:0:W:R";
        yield return "init:1:R:R:1:1;stop:0:y;pref:1:R:W;stop:0:-;pref:0:W:R";
        yield return "init:1:R:R:1:1;stop:hang;pref:0:W:R;release;pref:1:R:R";
        yield return "init:0:W:R:1:1;stop:1:n;pref:1:R:R;pref:0:W:R;pref:0:W:W";
        yield return "init:0:W:R:1:1;exit:0:-;pref:0:W:W;pref:0:W:R;cancel";
    }

    private sealed class Run
    {
        // Held while a script changes the preferences. The change raises Off and
        // then On, and the coordinator may wake between them: it would publish an
        // Off that the On overtakes, or not, by thread timing. The calls it makes
        // after an Off wait for the whole change, so each script has one trace.
        private readonly Lock preferenceChange = new();
        internal void ChangePreferences(Action change) { lock (preferenceChange) { change(); } }
        internal void AwaitPreferences() { lock (preferenceChange) { } }

        internal readonly ConcurrentQueue<string> Events = new();
        internal volatile bool RowGate;
        internal volatile bool SnapGate;
        internal volatile bool StartFails;
        internal volatile bool PublishFails;
        internal int StopCode;
        internal string StopTerminal = "-";
        internal bool StopHangs;
        internal SnapTapRuntimeStatus? File;
        internal Child? Current;
    }

    private static async Task<string> TraceAsync(string script)
    {
        string[] actions = script.Split(';');
        string[] init = actions[0].Split(':');
        Assert.Equal("init", init[0]);
        var run = new Run { RowGate = init[4] == "1", SnapGate = init[5] == "1" };
        bool snapEnabled = init[1] == "1";
        KeyboardInputBackend snapBackend = Backend(init[2]);
        KeyboardInputBackend rowBackend = Backend(init[3]);
        using var driverDemand = new RazerKeyboardDriverPreferenceSource();
        driverDemand.SetFeatures(RazerKeyboardDriverPreferenceSource.SelectFeatures(snapEnabled, snapBackend, rowBackend));
        // Program's driver wiring, with scripted processes, gates and files.
        KeyboardDriverFeatures driverPublicationFeatures = driverDemand.RequestedFeatures;
        KeyboardDriverFeatures driverLaunchFeatures = driverDemand.RequestedFeatures;
        SnapTapProcessCoordinator? keyboardDriver = null;
        ISnapTapChildProcess Start(KeyboardDriverFeatures features, bool retry)
        {
            run.Events.Enqueue(string.Create(CultureInfo.InvariantCulture, $"L{(int)features}/{Bit(retry)}"));
            if (run.StartFails)
            {
                run.StartFails = false;
                throw new InvalidOperationException("scripted start failure");
            }
            var child = new Child(run);
            run.Current = child;
            return child;
        }
        keyboardDriver = new SnapTapProcessCoordinator(
            driverDemand,
            () => Start(driverLaunchFeatures, keyboardDriver?.LaunchIsExplicitRetry == true),
            status =>
            {
                if (run.PublishFails) { throw new IOException("scripted status write failure"); }
                run.Events.Enqueue(Publication(status, driverPublicationFeatures));
            },
            () => run.File,
            startBackendChild: backend =>
            {
                Assert.Equal(KeyboardInputBackend.RazerDriver, backend);
                KeyboardDriverFeatures features = driverLaunchFeatures;
                driverPublicationFeatures = features;
                return Start(features, keyboardDriver?.LaunchIsExplicitRetry == true);
            },
            canStartChild: () => ((driverLaunchFeatures & KeyboardDriverFeatures.FunctionRow) == 0 || run.RowGate)
                && ((driverLaunchFeatures & KeyboardDriverFeatures.SnapTap) == 0 || run.SnapGate),
            stopTimeout: StopTimeout,
            ownsSharedInput: () => (driverLaunchFeatures & KeyboardDriverFeatures.SnapTap) != 0,
            ownsFunctionRowInput: () => (driverLaunchFeatures & KeyboardDriverFeatures.FunctionRow) != 0,
            prepareChild: () => driverPublicationFeatures = driverLaunchFeatures = driverDemand.RequestedFeatures,
            publicationFeatures: () => driverPublicationFeatures,
            canPublishIdleStatus: () =>
            {
                run.AwaitPreferences();
                if (driverDemand.SnapTapEnabled) { return false; }
                driverPublicationFeatures = RazerKeyboardDriverPreferenceSource.SelectFeatures(true,
                    snapBackend, rowBackend);
                return driverPublicationFeatures != KeyboardDriverFeatures.None;
            });
        // Program's OwnershipChanged subscribers refresh the function-row guard and status.
        keyboardDriver.OwnershipChanged += cleanupConfirmed => run.Events.Enqueue(cleanupConfirmed ? "O1" : "O0");
        using var cancel = new CancellationTokenSource();
        Task running = keyboardDriver.RunAsync(cancel.Token);
        var trace = new StringBuilder();
        void Flags() => trace.Append(CultureInfo.InvariantCulture,
            $"F{Bit(keyboardDriver.HasChild)}{Bit(keyboardDriver.CanTransferOwnership)}"
            + $"{Bit(keyboardDriver.CanTransferFunctionRowOwnership)}{Bit(keyboardDriver.FunctionRowRecoveryRequired)}");
        void Drain()
        {
            while (run.Events.TryDequeue(out string? item)) { trace.Append(item).Append(','); }
        }
        try
        {
            await SettleAsync(run);
            Drain();
            Flags();
            foreach (string action in actions.Skip(1))
            {
                string[] parts = action.Split(':');
                trace.Append('|');
                switch (parts[0])
                {
                    case "pref":
                        snapEnabled = parts[1] == "1";
                        snapBackend = Backend(parts[2]);
                        rowBackend = Backend(parts[3]);
                        run.ChangePreferences(() => driverDemand.SetFeatures(
                            RazerKeyboardDriverPreferenceSource.SelectFeatures(snapEnabled, snapBackend, rowBackend)));
                        break;
                    case "gate":
                        run.RowGate = parts[1] == "1";
                        run.SnapGate = parts[2] == "1";
                        break;
                    case "exit":
                        run.Current!.ExitWith(int.Parse(parts[1], CultureInfo.InvariantCulture), parts[2]);
                        break;
                    case "stop":
                        run.StopHangs = parts[1] == "hang";
                        if (!run.StopHangs)
                        {
                            run.StopCode = int.Parse(parts[1], CultureInfo.InvariantCulture);
                            run.StopTerminal = parts[2];
                        }
                        break;
                    case "release":
                        run.Current!.ExitWith(0, "-");
                        break;
                    case "startfail":
                        run.StartFails = true;
                        break;
                    case "publishfail":
                        run.PublishFails = true;
                        break;
                    case "publishok":
                        run.PublishFails = false;
                        break;
                    case "cancel":
                        cancel.Cancel();
                        await running;
                        break;
                    default:
                        throw new InvalidOperationException(action);
                }
                await SettleAsync(run);
                Drain();
                Flags();
            }
        }
        finally
        {
            cancel.Cancel();
            run.Current?.ExitWith(0, "-");
            await running;
        }
        return trace.ToString();
    }

    // The coordinator has handled an action once nothing new happened for longer
    // than its stop timeout and its blocked-launch poll.
    private static async Task SettleAsync(Run run)
    {
        int seen = -1;
        while (run.Events.Count != seen)
        {
            seen = run.Events.Count;
            await Task.Delay(Quiet);
        }
    }

    private static string Publication(SnapTapRuntimeStatus status, KeyboardDriverFeatures features)
    {
        string process = status.ProcessId == Environment.ProcessId ? "self"
            : status.ProcessId.ToString(CultureInfo.InvariantCulture);
        return string.Create(CultureInfo.InvariantCulture,
            $"P{(int)status.State}/{process}/{(int)features}/{Failure(status.Failure)}");
    }

    private static string Failure(DiagnosticFailure? failure) => failure is null ? "-"
        : string.Create(CultureInfo.InvariantCulture,
            $"{failure.Component}.{failure.Operation}.{failure.Stage}.{failure.Reason}.{Bit(failure.MayHaveSubmitted)}"
            + $".{(failure.ProcessExitCode is int code ? code.ToString(CultureInfo.InvariantCulture) : "~")}");

    private static SnapTapRuntimeState TerminalState(int code) => code switch
    {
        3 => SnapTapRuntimeState.Unavailable,
        4 => SnapTapRuntimeState.RecoveryRequired,
        5 => SnapTapRuntimeState.DriverMissing,
        6 => SnapTapRuntimeState.UnsupportedModel,
        7 => SnapTapRuntimeState.ManualDriverSetupRequired,
        _ => SnapTapRuntimeState.Failed,
    };

    private sealed class Child(Run run) : ISnapTapChildProcess
    {
        private readonly TaskCompletionSource completion = new(TaskCreationOptions.RunContinuationsAsynchronously);
        private readonly DateTimeOffset launched = DateTimeOffset.UtcNow;
        public int Id => ChildId;
        public bool HasExited => completion.Task.IsCompleted;
        public int ExitCode { get; private set; }

        public Task WaitForExitAsync(CancellationToken cancellationToken) => completion.Task.WaitAsync(cancellationToken);

        public void RequestStop()
        {
            run.AwaitPreferences();
            run.Events.Enqueue("S");
            if (!run.StopHangs) { ExitWith(run.StopCode, run.StopTerminal); }
        }

        internal void ExitWith(int code, string terminal)
        {
            if (completion.Task.IsCompleted) { return; }
            run.File = terminal switch
            {
                "-" => null,
                _ => new SnapTapRuntimeStatus(TerminalState(code),
                    terminal == "s" ? launched.AddDays(-1) : DateTimeOffset.UtcNow,
                    terminal == "p" ? ChildId + 1 : ChildId,
                    Failure: new DiagnosticFailure("SnapTapSupervisor", "Run", "Stage",
                        string.Create(CultureInfo.InvariantCulture, $"Exit{code}"), terminal == "y"))
                { Backend = KeyboardInputBackend.RazerDriver },
            };
            ExitCode = code;
            completion.TrySetResult();
        }

        public void Dispose() { }
    }
}
