using System.Reflection;
using System.Runtime.CompilerServices;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

// Runs the instance members of FunctionRowDriverContext and the driver Fn reads of
// WindowsReactiveKeyboardSource, built without their constructors (no pipe, no WMI), against
// the expressions they had before their decisions moved into the static helpers the native
// vectors record, over every combination of the state each member reads, the order of its lazy
// reads included. Two decisions need a live context and are not compared offline: Stop treating
// the lifetime cancellation as the observation's expected end, and the RZ09-0484 Fn read's
// revalidation of the local session.
public sealed class FunctionRowDriverContextDifferentialTests
{
    private const BindingFlags All = BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;

    private static IEnumerable<string> Product(params string[] alphabets)
    {
        IEnumerable<string> current = [""];
        foreach (string alphabet in alphabets)
        {
            current = current.SelectMany(prefix => alphabet.Select(c => prefix + c)).ToArray();
        }
        return current;
    }

    private static RazerBladeInputDeviceKind Device(char code) => code switch
    {
        'a' => RazerBladeInputDeviceKind.Rz09_0581,
        'b' => RazerBladeInputDeviceKind.Rz09_0528,
        'c' => RazerBladeInputDeviceKind.Rz09_0484,
        _ => default,
    };

    private static void Set(object target, string name, object? value) =>
        (target.GetType().GetField(name, All) ?? throw new InvalidOperationException(name)).SetValue(target, value);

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

    private static WindowsReactiveKeyboardSource? Source(char state)
    {
        if (state == '-')
        {
            return null;
        }
        var source = (WindowsReactiveKeyboardSource)RuntimeHelpers.GetUninitializedObject(typeof(WindowsReactiveKeyboardSource));
        var completion = new TaskCompletionSource();
        if (state == 'o')
        {
            completion.SetResult();
        }
        if (state == 'f')
        {
            completion.SetException(new InvalidOperationException("source", new IOException("inner")));
        }
        Set(source, "completion", completion);
        return source;
    }

    private static Task Observation(char state) => state switch
    {
        'p' => new TaskCompletionSource().Task,
        'o' => Task.CompletedTask,
        _ => Task.FromException(new IOException("observation", new TimeoutException("inner"))),
    };

    private static ReactiveKeyboardSourceOptions? Options(char mode, char primary, RazerBladeInputDeviceKind device, bool admitted, List<string> trace)
    {
        if (mode == '-')
        {
            return null;
        }
        KeyboardDriverModeKnowledge knowledge = mode switch
        {
            'U' => KeyboardDriverModeKnowledge.Unknown,
            'I' => KeyboardDriverModeKnowledge.Inactive,
            _ => KeyboardDriverModeKnowledge.Active,
        };
        FunctionKeyPrimaryMode? primaryMode = primary switch
        {
            '-' => null,
            'F' => FunctionKeyPrimaryMode.FunctionKeys,
            _ => FunctionKeyPrimaryMode.MultimediaKeys,
        };
        return new ReactiveKeyboardSourceOptions(_ => { }, _ => { }, _ => { }, _ => false, _ => { }, _ => { },
            () =>
            {
                trace.Add("primary");
                return primaryMode;
            },
            () =>
            {
                trace.Add("mode");
                return new KeyboardDriverModeObservation(knowledge, 0);
            },
            () => new(false, false),
            () =>
            {
                trace.Add("device");
                return device;
            },
            _ => false)
        {
            IsBlade18DriverFunctionRowAdmitted = () =>
            {
                trace.Add("admitted");
                return admitted;
            },
        };
    }

    private static FunctionRowDriverContext Context(int queue, FunctionRowDriverActionGuard actions, Task observation,
        WindowsReactiveKeyboardSource? source, ReactiveKeyboardSourceOptions? options, RazerBladeInputDeviceKind expected,
        FunctionRowDriverStopOutcome? stop)
    {
        var context = (FunctionRowDriverContext)RuntimeHelpers.GetUninitializedObject(typeof(FunctionRowDriverContext));
        Set(context, "failed", queue);
        Set(context, "actions", actions);
        Set(context, "observation", observation);
        Set(context, "source", source);
        Set(context, "options", options);
        Set(context, "expectedDevice", expected);
        Set(context, "stopOutcome", stop);
        return context;
    }

    // The expressions before the decisions moved into the static helpers.
    private static bool OldFailed(int queue, FunctionRowDriverActionGuard actions, Task observation,
        WindowsReactiveKeyboardSource? source) =>
        queue != 0 || actions.Failed || observation.IsFaulted || source?.Completion.IsCompleted == true;

    private static string? OldDescribeFailure(int queue, FunctionRowDriverActionGuard actions, Task observation,
        WindowsReactiveKeyboardSource? source)
    {
        if (queue != 0) { return "Condition=QueueRejected"; }
        if (actions.ResetUncertain) { return "Condition=ResetFailed; " + FunctionRowDriverActionGuard.Describe(actions.FailureException); }
        if (actions.Failed) { return "Condition=ActionFailed; " + FunctionRowDriverActionGuard.Describe(actions.FailureException); }
        if (observation.IsFaulted) { return "Condition=ObservationFaulted; " + FunctionRowDriverActionGuard.Describe(observation.Exception?.InnerException); }
        if (source?.Completion is { IsCompleted: true } completion)
        {
            return "Condition=SourceCompleted; " + FunctionRowDriverActionGuard.Describe(completion.Exception?.InnerException);
        }
        return null;
    }

    private static bool OldReady(int queue, FunctionRowDriverActionGuard actions, Task observation,
        WindowsReactiveKeyboardSource? source, ReactiveKeyboardSourceOptions? options, RazerBladeInputDeviceKind expected) =>
        source is not null && !OldFailed(queue, actions, observation, source) && (expected == RazerBladeInputDeviceKind.Rz09_0484
            ? options?.IsBlade18DriverFunctionRowAdmitted() == true
            : (options?.ReadDriverModeObservation() ?? KeyboardDriverModeObservation.Unknown).AllowsFunctionRowInterception)
        && options?.ReadFunctionKeyPrimaryMode() is not null
        && (options?.ReadVerifiedInputDeviceKind() ?? default) == expected;

    private static bool OldStopped(int queue, FunctionRowDriverActionGuard actions, FunctionRowDriverStopOutcome? stop) =>
        queue == 0 && !actions.Failed && stop?.Failed != true;

    private static string OldDescribeStopFailure(int queue, FunctionRowDriverActionGuard actions, FunctionRowDriverStopOutcome? stop)
    {
        if (stop?.Describe() is { } step) { return step; }
        if (actions.ResetUncertain) { return "Condition=ResetFailed; " + FunctionRowDriverActionGuard.Describe(actions.FailureException); }
        if (actions.Failed) { return "Condition=ActionFailed; " + FunctionRowDriverActionGuard.Describe(actions.FailureException); }
        return queue != 0 ? "Condition=QueueRejected" : "Condition=Unknown";
    }

    private static FunctionRowDriverStopOutcome? Stop(char state)
    {
        if (state == '-')
        {
            return null;
        }
        var outcome = new FunctionRowDriverStopOutcome(TimeSpan.Zero);
        if (state == 'o')
        {
            outcome.Run("Pump", output: true, () => Task.CompletedTask);
        }
        if (state == 'f')
        {
            outcome.Run("Pump", output: true, () => Task.FromException(new IOException("pump")));
        }
        if (state == 't')
        {
            outcome.Run("StatusClient", output: false, () => new TaskCompletionSource().Task);
        }
        return outcome;
    }

    [Fact]
    public async Task FailedAndDescribeFailure_MatchTheOriginalExpressions()
    {
        int compared = 0;
        foreach (string code in Product("01", "narb", "pof", "-pof"))
        {
            int queue = code[0] - '0';
            FunctionRowDriverActionGuard actions = await GuardAsync(code[1]);
            Task observation = Observation(code[2]);
            WindowsReactiveKeyboardSource? source = Source(code[3]);
            FunctionRowDriverContext context = Context(queue, actions, observation, source, null,
                RazerBladeInputDeviceKind.Rz09_0581, null);
            Assert.True(OldFailed(queue, actions, observation, source) == context.Failed, "Failed " + code);
            Assert.True(OldDescribeFailure(queue, actions, observation, source) == context.DescribeFailure(), "DescribeFailure " + code);
            compared++;
        }
        Assert.Equal(2 * 4 * 3 * 4, compared);
    }

    [Fact]
    public async Task Ready_MatchesTheOriginalExpression()
    {
        int compared = 0;
        int ready = 0;
        foreach (string code in Product("01", "na", "of", "-po", "abc", "-UIA", "-FM", "abcu", "01"))
        {
            int queue = code[0] - '0';
            FunctionRowDriverActionGuard actions = await GuardAsync(code[1]);
            Task observation = Observation(code[2]);
            WindowsReactiveKeyboardSource? source = Source(code[3]);
            RazerBladeInputDeviceKind expected = Device(code[4]);
            var trace = new List<string>();
            ReactiveKeyboardSourceOptions? options = Options(code[5], code[6], Device(code[7]), code[8] == '1', trace);
            FunctionRowDriverContext context = Context(queue, actions, observation, source, options, expected, null);
            bool old = OldReady(queue, actions, observation, source, options, expected);
            string[] oldTrace = trace.ToArray();
            trace.Clear();
            Assert.True(old == context.Ready, "Ready " + code);
            Assert.True(oldTrace.SequenceEqual(trace), "Ready order " + code + " old=" + string.Join(",", oldTrace) + " new=" + string.Join(",", trace));
            compared++;
            if (old)
            {
                ready++;
            }
        }
        Assert.Equal(14, ready);
        Assert.Equal(6912, compared);
    }

    [Fact]
    public async Task StoppedAndDescribeStopFailure_MatchTheOriginalExpressions()
    {
        PropertyInfo stopped = typeof(FunctionRowDriverContext).GetProperty("Stopped", All)!;
        int compared = 0;
        foreach (string code in Product("01", "narb", "-oft"))
        {
            int queue = code[0] - '0';
            FunctionRowDriverActionGuard actions = await GuardAsync(code[1]);
            FunctionRowDriverStopOutcome? outcome = Stop(code[2]);
            FunctionRowDriverContext context = Context(queue, actions, Task.CompletedTask, null, null,
                RazerBladeInputDeviceKind.Rz09_0581, outcome);
            Assert.True(OldStopped(queue, actions, outcome) == (bool)stopped.GetValue(context)!, "Stopped " + code);
            Assert.True(OldDescribeStopFailure(queue, actions, outcome) == context.DescribeStopFailure(), "DescribeStopFailure " + code);
            compared++;
        }
        Assert.Equal(2 * 4 * 4, compared);
    }

    [Fact]
    public void DriverFnReads_MatchTheOriginalExpressions()
    {
        MethodInfo canRead = typeof(WindowsReactiveKeyboardSource).GetMethod("CanReadDriverFunctionKeyState", All, [typeof(RazerBladeInputDeviceKind)])!;
        int compared = 0;
        int known = 0;
        foreach (string code in Product("01", "01", "01", "abcu", "abc", "01", "-01"))
        {
            int disposed = code[0] - '0';
            var completion = new TaskCompletionSource();
            if (code[1] == '1')
            {
                completion.SetResult();
            }
            int reset = code[2] - '0';
            RazerBladeInputDeviceKind verified = Device(code[3]);
            RazerBladeInputDeviceKind expected = Device(code[4]);
            bool admitted = code[5] == '1';
            var trace = new List<string>();
            Func<RazerBladeInputDeviceKind> verifiedDevice = () =>
            {
                trace.Add("device");
                return verified;
            };
            Func<bool> admission = () =>
            {
                trace.Add("admitted");
                return admitted;
            };
            var functionKey = new FunctionKeyObservation();
            Set(functionKey, "state", code[6] switch { '0' => 0, '1' => 1, _ => 2 });
            var source = (WindowsReactiveKeyboardSource)RuntimeHelpers.GetUninitializedObject(typeof(WindowsReactiveKeyboardSource));
            Set(source, "disposed", disposed);
            Set(source, "completion", completion);
            Set(source, "blade18ResetRequested", reset);
            Set(source, "readVerifiedInputDeviceKind", verifiedDevice);
            Set(source, "isBlade18FnInputAdmitted", admission);
            Set(source, "blade18Fn", new SynapseFnLayerInputState());
            Set(source, "functionKeyObservation", functionKey);

            bool OldCanRead() => disposed == 0 && !completion.Task.IsCompleted
                && (expected != RazerBladeInputDeviceKind.Rz09_0484 || reset == 0)
                && verifiedDevice() == expected;

            bool oldCanRead = OldCanRead();
            string[] oldCanReadTrace = trace.ToArray();
            trace.Clear();
            Assert.True(oldCanRead == (bool)canRead.Invoke(source, [expected])!, "CanRead " + code);
            Assert.True(oldCanReadTrace.SequenceEqual(trace), "CanRead order " + code);
            trace.Clear();

            bool oldKnown = OldCanRead() && (expected == RazerBladeInputDeviceKind.Rz09_0484 ? admission() && false : functionKey.Known);
            string[] oldKnownTrace = trace.ToArray();
            trace.Clear();
            Assert.True(oldKnown == source.IsDriverFunctionKeyKnown(expected), "Known " + code);
            Assert.True(oldKnownTrace.SequenceEqual(trace), "Known order " + code + " old=" + string.Join(",", oldKnownTrace) + " new=" + string.Join(",", trace));
            trace.Clear();

            bool? oldRead = !OldCanRead() ? null : expected != RazerBladeInputDeviceKind.Rz09_0484 ? functionKey.Read() : null;
            string[] oldReadTrace = trace.ToArray();
            trace.Clear();
            Assert.True(oldRead == source.ReadDriverFunctionKeyState(expected), "Read " + code);
            Assert.True(oldReadTrace.SequenceEqual(trace), "Read order " + code);
            compared++;
            if (oldKnown)
            {
                known++;
            }
        }
        Assert.Equal(2 * 2 * 2 * 4 * 3 * 2 * 3, compared);
        Assert.True(known > 0, known.ToString());
    }
}
