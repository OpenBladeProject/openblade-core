using System.Diagnostics;
using System.Security.Principal;
using OpenBlade.Contracts;
using OpenBlade.Session;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent;

/// <summary>Exact Fn metadata and the existing typed action pump inside the sole driver worker.</summary>
internal sealed class FunctionRowDriverContext : IDisposable, IReactiveKeyboardSourceFactory
{
    private readonly CancellationTokenSource lifetime = new();
    private readonly ServiceClient statusClient = new();
    private readonly ServiceClient actionClient = new();
    private readonly IDisplayBrightnessOsd osd;
    private readonly ServiceReactiveLightingLoop observer;
    private readonly FunctionRowInputPump pump;
    private readonly FunctionRowDriverActionGuard actions;
    private readonly Task observation;
    private readonly RazerBladeInputDeviceKind expectedDevice;
    private ReactiveKeyboardSourceOptions? options;
    private WindowsReactiveKeyboardSource? source;
    private int failed;
    private int disposed;

    /// <summary>
    /// Keyboard packets seen by this process's Fn observer. A second Raw Input
    /// registration here would take keyboard packets away from that observer, so
    /// the delivery check shares them instead.
    /// </summary>
    internal SnapTapKeyboardFeed DeliveryFeed { get; } = new();

    internal FunctionRowDriverContext(RazerSnapTapDriverProfile profile)
    {
        expectedDevice = profile.ProductId switch
        {
            "02E0" => RazerBladeInputDeviceKind.Rz09_0581,
            "02C6" => RazerBladeInputDeviceKind.Rz09_0528,
            "02A0" => RazerBladeInputDeviceKind.Rz09_0484,
            _ => throw new ArgumentOutOfRangeException(nameof(profile)),
        };
        using WindowsIdentity identity = WindowsIdentity.GetCurrent();
        using Process process = Process.GetCurrentProcess();
        osd = WindowsTrayBrightnessOsdNotifier.CreateBestEffort(
            SessionAgentEventEndpoint.Create(identity.User!, process.SessionId), Log);
        var executor = new FunctionRowActionExecutor(actionClient, new WindowsSpecialKeyInputSender(),
            new WmiDisplayBrightnessController(), osd);
        actions = new(executor.ExecuteAsync, executor.ResetAsync);
        pump = new(actions.ExecuteAsync, actions.ResetAsync, errorHandler: Log);
        observer = new(statusClient, this, new ServiceReactiveLightingLoopOptions(ErrorHandler: Log,
            ReadFunctionRowBackend: () => KeyboardInputBackend.Unknown));
        observation = Task.Run(() => observer.RunAsync(lifetime.Token));
    }

    internal bool Failed => IsFailed(Volatile.Read(ref failed) != 0, actions.Failed,
        observation.IsFaulted, Volatile.Read(ref source)?.Completion.IsCompleted == true);

    // The decisions below are static so the native port's vectors record them from this class.
    internal static bool IsFailed(bool queueRejected, bool actionsFailed, bool observationFaulted,
        bool sourceCompleted) => queueRejected || actionsFailed || observationFaulted || sourceCompleted;

    /// <summary>
    /// True after <see cref="Stop"/> completed the pump's final native-brightness reset and no
    /// step faulted. A status observer or service client that only outlived its bound does not
    /// clear it: neither carries keyboard or brightness output. An earlier media action failure
    /// does not clear it either.
    /// </summary>
    internal bool StopCompleted { get; private set; }

    /// <summary>
    /// Which condition made <see cref="Failed"/> true, with exception type names only.
    /// The worker has no log, so this is the only record of the cause. Read it before
    /// <see cref="Stop"/>, which completes the Fn source.
    /// </summary>
    internal string? DescribeFailure() => DescribeFailure(Volatile.Read(ref failed) != 0, actions,
        observation, Volatile.Read(ref source)?.Completion);

    internal static string? DescribeFailure(bool queueRejected, FunctionRowDriverActionGuard actions,
        Task observation, Task? sourceCompletion)
    {
        if (queueRejected) { return "Condition=QueueRejected"; }
        if (actions.ResetUncertain) { return "Condition=ResetFailed; " + FunctionRowDriverActionGuard.Describe(actions.FailureException); }
        if (actions.Failed) { return "Condition=ActionFailed; " + FunctionRowDriverActionGuard.Describe(actions.FailureException); }
        if (observation.IsFaulted) { return "Condition=ObservationFaulted; " + FunctionRowDriverActionGuard.Describe(observation.Exception?.InnerException); }
        if (sourceCompletion is { IsCompleted: true } completion)
        {
            return "Condition=SourceCompleted; " + FunctionRowDriverActionGuard.Describe(completion.Exception?.InnerException);
        }
        return null;
    }
    internal bool FunctionKeyPressed => FunctionKeyState == true;
    internal bool FunctionKeyKnown =>
        Volatile.Read(ref source)?.IsDriverFunctionKeyKnown(expectedDevice) == true;
    internal bool? FunctionKeyState => Volatile.Read(ref source)?.ReadDriverFunctionKeyState(expectedDevice);
    internal FunctionKeyPrimaryMode? PrimaryMode => Volatile.Read(ref options)?.ReadFunctionKeyPrimaryMode();
    internal KeyboardDriverModeObservation DriverMode =>
        Volatile.Read(ref options)?.ReadDriverModeObservation() ?? KeyboardDriverModeObservation.Unknown;
    internal RazerBladeInputDeviceKind DeviceKind =>
        Volatile.Read(ref options)?.ReadVerifiedInputDeviceKind() ?? default;
    // Read on every stroke: static lambdas over this context allocate nothing.
    internal bool Ready => IsReady(Volatile.Read(ref source) is not null, this, static context => context.Failed,
        expectedDevice, static context => Volatile.Read(ref context.options)?.IsBlade18DriverFunctionRowAdmitted() == true,
        static context => context.DriverMode, static context => context.PrimaryMode, static context => context.DeviceKind);

    internal static bool IsReady<TState>(bool hasSource, TState state, Func<TState, bool> failed,
        RazerBladeInputDeviceKind expectedDevice, Func<TState, bool> blade18Admitted,
        Func<TState, KeyboardDriverModeObservation> driverMode, Func<TState, FunctionKeyPrimaryMode?> primaryMode,
        Func<TState, RazerBladeInputDeviceKind> deviceKind) =>
        hasSource && !failed(state) && (expectedDevice == RazerBladeInputDeviceKind.Rz09_0484
            ? blade18Admitted(state)
            : driverMode(state).AllowsFunctionRowInterception)
        && primaryMode(state) is not null && deviceKind(state) == expectedDevice;

    public IReactiveKeyboardSource Create(ReactiveKeyboardSourceOptions value)
    {
        Volatile.Write(ref options, value);
        // This process observes exact Fn reports only. Main-agent lighting,
        // shortcuts, gaming mode and the Windows F-row hook keep their own owner.
        var metadata = new WindowsReactiveKeyboardSource(value with
        {
            ObserveOnly = true,
            PublishPulse = _ => { },
            PublishPerformanceShortcut = _ => { },
            PublishSpecialKey = _ => { },
            ShouldOverrideSpecialKey = _ => false,
            PublishDefaultLaptopKey = _ => { },
            PublishFunctionRowInput = _ => { },
            ReadFunctionRowBackend = () => KeyboardInputBackend.Unknown,
            ReadGamingModeKeyPolicy = () => new(false, false),
            IsSpecialKeyInputAdmitted = _ => false,
            PublishBlade18FnShortcut = _ => { },
            IsBlade18FnInputAdmitted = value.IsBlade18DriverFunctionRowAdmitted,
            ResetFunctionRowInput = pump.Reset,
            ObserveKeyboardInput = DeliveryFeed.Post,
            ObserveKeyboardInputCaughtUp = DeliveryFeed.MarkCaughtUp,
        });
        Volatile.Write(ref source, metadata);
        return metadata;
    }

    internal void Publish(FunctionRowInputEvent input)
    {
        if (!pump.TryEnqueue(input))
        {
            Volatile.Write(ref failed, 1);
            throw new InvalidOperationException("The function-row input queue cannot accept this edge.");
        }
    }

    internal void Reset() => pump.Reset();

    internal bool Stop()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0) { return Stopped; }
        lifetime.Cancel();
        // Every step runs even after an earlier one fails. The pump goes first, so a
        // status observer that is slow to cancel, as during a display or power
        // transition, cannot delay or skip its final native-brightness reset. The
        // observer only reads status; its source's reset edge is release-only and the
        // stopped pump ignores it.
        FunctionRowDriverStopOutcome outcome = RunStop(StopStepBound,
            () => pump.DisposeAsync().AsTask(),
            () => observation,
            () => lifetime.IsCancellationRequested,
            () => observer.DisposeAsync().AsTask(),
            () => actionClient.DisposeAsync().AsTask(),
            () => statusClient.DisposeAsync().AsTask());
        if (outcome.Exception is { } exception) { Log(exception); }
        stopOutcome = outcome;
        StopCompleted = IsStopCompleted(outcome, actions.ResetUncertain);
        osd.Dispose();
        lifetime.Dispose();
        return Stopped;
    }

    /// <summary>Every step of <see cref="Stop"/> after the lifetime's cancellation, in its order.</summary>
    internal static FunctionRowDriverStopOutcome RunStop(TimeSpan bound, Func<Task> pump, Func<Task> observation,
        Func<bool> canceled, Func<Task> observer, Func<Task> actionClient, Func<Task> statusClient)
    {
        var outcome = new FunctionRowDriverStopOutcome(bound);
        // Dispose waits for the pump's final typed native-brightness reset.
        // Errors latch recovery instead of treating queue closure as restoration.
        outcome.Run("Pump", output: true, pump);
        bool pumpStopped = outcome.OutputCertain;
        outcome.Run("Observation", output: false, observation, canceled);
        outcome.Run("Observer", output: false, observer);
        if (pumpStopped)
        {
            // A pump still running may yet send its final Released request; keep its client.
            outcome.Run("ActionClient", output: false, actionClient);
        }
        outcome.Run("StatusClient", output: false, statusClient);
        return outcome;
    }

    internal static bool IsStopCompleted(FunctionRowDriverStopOutcome outcome, bool resetUncertain) =>
        outcome.OutputCertain && !resetUncertain;

    private static readonly TimeSpan StopStepBound = TimeSpan.FromSeconds(1);
    private FunctionRowDriverStopOutcome? stopOutcome;

    private bool Stopped => IsStopped(Volatile.Read(ref failed) != 0, actions.Failed, stopOutcome);

    internal static bool IsStopped(bool queueRejected, bool actionsFailed, FunctionRowDriverStopOutcome? outcome) =>
        !queueRejected && !actionsFailed && outcome?.Failed != true;

    /// <summary>
    /// Why <see cref="Stop"/> returned false, with exception type names only. A step that
    /// only outlived its bound is reported as TimedOut; it leaves <see cref="StopCompleted"/>
    /// set unless it was the pump, whose final reset may still be in flight.
    /// </summary>
    internal string DescribeStopFailure() =>
        DescribeStopFailure(stopOutcome, actions, Volatile.Read(ref failed) != 0);

    internal static string DescribeStopFailure(FunctionRowDriverStopOutcome? outcome,
        FunctionRowDriverActionGuard actions, bool queueRejected)
    {
        if (outcome?.Describe() is { } step) { return step; }
        if (actions.ResetUncertain) { return "Condition=ResetFailed; " + FunctionRowDriverActionGuard.Describe(actions.FailureException); }
        if (actions.Failed) { return "Condition=ActionFailed; " + FunctionRowDriverActionGuard.Describe(actions.FailureException); }
        return queueRejected ? "Condition=QueueRejected" : "Condition=Unknown";
    }

    public void Dispose() => Stop();

    private static void Log(Exception exception) => DiagnosticTrace.TraceException(
        "OpenBlade.SessionAgent.FunctionRowDriverContext", "Observe", exception);
}

/// <summary>
/// Runs each bounded step of a function-row context stop and records its first failure.
/// A step that outlives its bound is TimedOut; any exception the step itself raises is
/// Faulted. Only a fault, or any failure of the output step, makes output uncertain.
/// </summary>
internal sealed class FunctionRowDriverStopOutcome(TimeSpan bound)
{
    private string? firstStep;
    private bool firstTimedOut;
    private int failedSteps;

    internal bool Failed => failedSteps != 0;

    internal bool OutputCertain { get; private set; } = true;

    /// <summary>The first failure, for the session log only.</summary>
    internal Exception? Exception { get; private set; }

    internal void Run(string step, bool output, Func<Task> start, Func<bool>? canceled = null)
    {
        Task? running = null;
        try
        {
            running = start();
            running.WaitAsync(bound).GetAwaiter().GetResult();
        }
        catch (OperationCanceledException) when (canceled?.Invoke() == true)
        {
        }
        catch (Exception exception)
        {
            // WaitAsync reports its own bound with a TimeoutException while the step still runs.
            bool timedOut = exception is TimeoutException && running is { IsCompleted: false };
            if (output || !timedOut) { OutputCertain = false; }
            if (failedSteps++ == 0)
            {
                firstStep = step;
                firstTimedOut = timedOut;
                Exception = exception;
            }
        }
    }

    // Type names only, like the other function-row context conditions.
    internal string? Describe() => firstStep is null ? null
        : $"Condition=StopFailed; Step={firstStep}; Outcome={(firstTimedOut ? "TimedOut" : "Faulted")}; "
            + $"FailedSteps={failedSteps}; {FunctionRowDriverActionGuard.Describe(Exception)}";
}

/// <summary>Latches action failure before the shared queue can execute another new press.</summary>
internal sealed class FunctionRowDriverActionGuard(
    Func<FunctionRowInputEvent, CancellationToken, Task> execute,
    Func<CancellationToken, Task> reset)
{
    private int failed;
    private int resetUncertain;
    private Exception? failure;
    internal bool Failed => Volatile.Read(ref failed) != 0;

    /// <summary>True while the most recent reset failed: a native brightness key may still be pressed.</summary>
    internal bool ResetUncertain => Volatile.Read(ref resetUncertain) != 0;

    /// <summary>The first exception that latched this guard.</summary>
    internal Exception? FailureException => Volatile.Read(ref failure);

    internal async Task ExecuteAsync(FunctionRowInputEvent input, CancellationToken cancellationToken)
    {
        if (Failed && input.Phase != FunctionRowInputPhase.Up) { return; }
        try { await execute(input, cancellationToken).ConfigureAwait(false); }
        catch (Exception exception)
        {
            Latch(exception);
            throw;
        }
    }

    internal async Task ResetAsync(CancellationToken cancellationToken)
    {
        try
        {
            await reset(cancellationToken).ConfigureAwait(false);
            // A later successful reset releases whatever an earlier failed one left pressed.
            Volatile.Write(ref resetUncertain, 0);
        }
        catch (Exception exception)
        {
            Volatile.Write(ref resetUncertain, 1);
            Latch(exception);
            throw;
        }
    }

    // Type names only: action messages name the media key.
    internal static string Describe(Exception? exception) => exception is null
        ? "ExceptionType=None"
        : $"ExceptionType={exception.GetType().Name}; InnerExceptionType={exception.InnerException?.GetType().Name ?? "None"}";

    private void Latch(Exception exception)
    {
        Interlocked.CompareExchange(ref failure, exception, null);
        Volatile.Write(ref failed, 1);
    }
}
