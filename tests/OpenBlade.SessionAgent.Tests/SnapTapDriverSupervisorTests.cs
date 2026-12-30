using OpenBlade.Contracts;
using OpenBlade.SessionAgent;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

public sealed class SnapTapDriverSupervisorTests
{
    [Theory]
    [InlineData(false, false, 10000, false)]
    [InlineData(false, false, 10001, true)]
    [InlineData(true, false, 1500, false)]
    [InlineData(true, false, 1501, true)]
    // A per-mutation admission measured 1.7 s under boot load; it must not end the worker.
    [InlineData(true, true, 1700, false)]
    [InlineData(true, true, 10000, false)]
    [InlineData(true, true, 10001, true)]
    public void HeartbeatBudgetExtendsOnlyForSignalledWork(bool started, bool progressWindow, long elapsed, bool expired)
    {
        Assert.Equal(expired, SnapTapDriverSupervisor.HeartbeatExpired(elapsed, started, progressWindow));
    }

    [Fact]
    public void WorkerWaitsForItsOwnDisplayNotificationAndFreshReleasedInput()
    {
        int checks = 0;
        bool InputReady() => ++checks == 2;
        Assert.Equal(SnapTapDriverLoop.HookSetupDecision.Wait, SnapTapDriverLoop.DecideHookSetup(null, InputReady));
        Assert.Equal(SnapTapDriverLoop.HookSetupDecision.Pause, SnapTapDriverLoop.DecideHookSetup(false, InputReady));
        Assert.Equal(0, checks);
        Assert.Equal(SnapTapDriverLoop.HookSetupDecision.Wait, SnapTapDriverLoop.DecideHookSetup(true, InputReady));
        Assert.Equal(SnapTapDriverLoop.HookSetupDecision.Start, SnapTapDriverLoop.DecideHookSetup(true, InputReady));
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void DarkDisplayDefersLaunchUntilWakeOrStopWithoutWorkerTimeouts(bool wake)
    {
        int paused = 0;
        int elapsed = 0;
        bool launch = SnapTapDriverSupervisor.WaitForDisplay(
            () => wake && elapsed >= 30000, () => !wake && elapsed >= 30000,
            delay => { elapsed += delay; Assert.True(elapsed <= 30000); }, () => paused++);
        Assert.Equal(wake, launch);
        Assert.Equal(30000, elapsed);
        Assert.Equal(1, paused);
        Assert.True(SnapTapDriverSupervisor.WaitForDisplay(() => true, () => false,
            _ => Assert.Fail("No delay when active."), () => Assert.Fail("No pause when active.")));
    }

    [Theory]
    [InlineData(6400, true, false, true, 6500)]
    [InlineData(8000, true, false, false, 7500)]
    [InlineData(6400, false, false, false, 1500)]
    [InlineData(6400, true, true, false, 1750)]
    [InlineData(900, false, false, true, 1500)]
    public void OnlyConfirmedExitMayReachReconciliation(int exitAt, bool stalled, bool stopDuringWait,
        bool confirmed, int expectedWait)
    {
        int elapsed = 0;
        bool exited = SnapTapDriverSupervisor.ConfirmKilledWorkerExit(
            delay => (elapsed += delay) >= exitAt, () => stopDuringWait && elapsed >= 1750, stalled);
        Assert.Equal(confirmed, exited);
        Assert.Equal(expectedWait, elapsed);
    }

    [Fact]
    public void AdmissionWindowSignalsProgressBeforeOpeningAndBeforeClosing()
    {
        using var window = new EventWaitHandle(false, EventResetMode.ManualReset);
        var events = new List<string>();
        void Progress() => events.Add(window.WaitOne(0) ? "progress:open" : "progress:closed");

        bool admitted = SnapTapDriverLoop.AdmitWithProgress(() =>
        {
            events.Add(window.WaitOne(0) ? "admit:open" : "admit:closed");
            return true;
        }, Progress, window);

        Assert.True(admitted);
        // The closing heartbeat precedes the reset, so the supervisor never sees a
        // closed window paired with the stale pre-admission heartbeat.
        Assert.Equal(["progress:closed", "admit:open", "progress:open"], events);
        Assert.False(window.WaitOne(0));
    }

    [Fact]
    public void AdmissionWindowClosesWhenAdmissionThrowsOrRejects()
    {
        using var window = new EventWaitHandle(false, EventResetMode.ManualReset);
        int progress = 0;
        Assert.Throws<InvalidOperationException>(() => SnapTapDriverLoop.AdmitWithProgress(
            () => throw new InvalidOperationException(), () => progress++, window));
        Assert.False(window.WaitOne(0));
        Assert.False(SnapTapDriverLoop.AdmitWithProgress(() => false, () => progress++, window));
        Assert.False(window.WaitOne(0));
        Assert.Equal(4, progress);
    }

    [Fact]
    public void CleanupWrappingRetainsBothNativeFailuresAndSubmissionUncertainty()
    {
        var original = new OpenBlade.Contracts.DiagnosticFailure(
            "SnapTapWorker", "HookSession", "HookMutation", "WriteFailed",
            MayHaveSubmitted: true, NativeErrorCode: 31);
        var cleanup = new IOException(
            @"cleanup failed at C:\Users\Alice\private.txt",
            new System.ComponentModel.Win32Exception(5));
        var wrapped = SnapTapDiagnosticFailure.FromException(
            "SnapTapSupervisor", "Cleanup", "Reconciliation", "CleanupFailed", cleanup, cause: original);
        Assert.True(wrapped.IsValid());
        Assert.True(wrapped.MayHaveSubmitted);
        Assert.Equal(5, wrapped.NativeErrorCode);
        Assert.Equal(original, wrapped.Cause);
        Assert.True(SnapTapDiagnosticFailure.Create(
            "SnapTapCoordinator", "StopChild", "Cleanup", "StopFailed", cause: original).MayHaveSubmitted);
        Assert.Contains("cleanup failed", wrapped.Message, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("Alice", wrapped.ToString(), StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public void CleanupWrappingRetainsCurrentAggregateBranchesBesideOriginalCause()
    {
        var original = new DiagnosticFailure(
            "SnapTapWorker", "HookSession", "HookMutation", "WriteFailed",
            MayHaveSubmitted: true);
        var cleanup = new AggregateException(
            "cleanup failed",
            new IOException("close failed"),
            new System.ComponentModel.Win32Exception(5, "release failed"));

        DiagnosticFailure wrapped = SnapTapDiagnosticFailure.FromException(
            "SnapTapSupervisor",
            "Cleanup",
            "Reconciliation",
            "CleanupFailed",
            cleanup,
            cause: original);

        Assert.Equal(original, wrapped.Cause);
        Assert.Equal(2, wrapped.Related?.Count);
        Assert.Equal(nameof(IOException), wrapped.Related?[0].ExceptionType);
        Assert.Equal(nameof(System.ComponentModel.Win32Exception),
            wrapped.Related?[1].ExceptionType);
        Assert.True(wrapped.IsValid());
    }

    [Fact]
    public void CreateMarksTruncationWhenPriorFailureExceedsSharedDepth()
    {
        DiagnosticFailure cause = new("SnapTapWorker", "Run", "Failure", "Leaf");
        for (int index = 0; index < DiagnosticFailure.MaximumDepth + 2; index++)
        {
            cause = new DiagnosticFailure(
                "SnapTapWorker", "Run", "Failure", "Wrapped", Cause: cause);
        }

        DiagnosticFailure wrapped = SnapTapDiagnosticFailure.Create(
            "SnapTapCoordinator", "StopChild", "Cleanup", "StopFailed", cause: cause);

        Assert.True(wrapped.DetailsTruncated);
        Assert.True(wrapped.IsValid());
    }

    [Fact]
    public void GuardianAllowsOnlyCanonicalAdditionsToItsBaseline()
    {
        byte[] unrelated = new byte[292];
        unrelated[4] = 2;
        byte[][] baseline = [unrelated];
        byte[][] current = [RazerSnapTapDriverProtocol.EncodeHook(0x1E), unrelated,
            RazerSnapTapDriverProtocol.EncodeHook(0x20)];
        Assert.True(SnapTapDriverSupervisor.SameUnownedHooks(baseline, current));
        Assert.False(SnapTapDriverSupervisor.SameUnownedHooks(baseline, current.Skip(1).Skip(1).ToArray()));
        byte[] changed = (byte[])unrelated.Clone();
        changed[20] = 1;
        Assert.False(SnapTapDriverSupervisor.SameUnownedHooks(baseline, [changed]));
        Assert.False(SnapTapDriverSupervisor.SameUnownedHooks(baseline, [unrelated, unrelated]));
    }

    [Fact]
    public void GuardianRejectsAnAdRecordThatDiffersFromItsOwnBytes()
    {
        byte[] foreign = RazerSnapTapDriverProtocol.EncodeHook(0x1E);
        foreign[16] = 1;
        Assert.False(SnapTapDriverSupervisor.SameUnownedHooks([], [foreign]));
    }

    [Fact]
    public void AmbiguousOutputJournalRequiresAnotherBootAndNoAdHooks()
    {
        string previous = DateTime.UtcNow.AddDays(-4).ToString("O");
        string current = DateTime.UtcNow.AddDays(-1).ToString("O");
        Assert.False(SnapTapDriverSupervisor.CanDiscardJournal(previous, previous, []));
        Assert.False(SnapTapDriverSupervisor.CanDiscardJournal(null, current, []));
        Assert.False(SnapTapDriverSupervisor.CanDiscardJournal(previous, "", []));
        Assert.False(SnapTapDriverSupervisor.CanDiscardJournal(previous, current,
            [RazerSnapTapDriverProtocol.EncodeHook(0x1E)]));
        Assert.True(SnapTapDriverSupervisor.CanDiscardJournal(previous, current, []));
        Assert.False(SnapTapDriverSupervisor.CanDiscardJournal(current, previous, []));
    }

    [Fact]
    public void WorkerFailureMustMatchFreshTerminalWorkerStatus()
    {
        DateTimeOffset startedAt = DateTimeOffset.UtcNow;
        var failure = new DiagnosticFailure("SnapTapWorker", "Run", "InputLoop", "OutputFailed", true);
        var matching = new SnapTapRuntimeStatus(
            SnapTapRuntimeState.Failed, startedAt.AddMilliseconds(1), 123, Failure: failure);

        Assert.Same(failure, SnapTapDriverSupervisor.MatchingTerminalFailure(matching, 123, startedAt));
        Assert.Null(SnapTapDriverSupervisor.MatchingTerminalFailure(matching, 124, startedAt));
        Assert.Null(SnapTapDriverSupervisor.MatchingTerminalFailure(
            matching with { UpdatedAt = startedAt.AddMilliseconds(-1) }, 123, startedAt));
        Assert.Null(SnapTapDriverSupervisor.MatchingTerminalFailure(
            matching with { State = SnapTapRuntimeState.Active, Failure = null }, 123, startedAt));
    }

    [Fact]
    public void RecoveryRequiredKeepsTheWorkerExitAndItsOwnReasonBesideTheObservedCause()
    {
        var heartbeat = new DiagnosticFailure("SnapTapSupervisor", "Run", "InputLoop", "HeartbeatTimeout", false);
        var reported = new DiagnosticFailure("SnapTapWorker", "Run", "InputLoop", "OutputCountMismatch", false)
        {
            Context = new string('x', 20_000),
        };

        DiagnosticFailure failure = SnapTapDriverSupervisor.RecoveryRequiredFailure("InputLoop", heartbeat, 1, reported);

        Assert.Equal("RecoveryRequired", failure.Reason);
        Assert.Equal(1, failure.ProcessExitCode);
        Assert.Equal("HeartbeatTimeout", failure.Cause?.Reason);
        Assert.False(failure.MayHaveSubmitted);
        Assert.StartsWith("WorkerReason=OutputCountMismatch; WorkerStage=InputLoop; WorkerException=None; "
            + "WorkerInnerException=None; WorkerNativeError=None; WorkerMayHaveSubmitted=False; WorkerContext=x", failure.Context);
        Assert.True(failure.Context!.Length <= 8192);

        DiagnosticFailure unreported = SnapTapDriverSupervisor.RecoveryRequiredFailure("InputLoop", null, 4, null);
        Assert.Equal("WorkerReason=None; WorkerStage=None; WorkerException=None; WorkerInnerException=None; "
            + "WorkerNativeError=None; WorkerMayHaveSubmitted=None; WorkerContext=None", unreported.Context);
    }

    [Fact]
    public void RecoveryRequiredKeepsTheWorkersExceptionTypesWithoutItsMessage()
    {
        var timeout = new IOException("Keyboard driver submission timed out.",
            new System.ComponentModel.Win32Exception(995, "secret detail"));
        DiagnosticFailure reported = SnapTapDiagnosticFailure.FromException(
            SnapTapDiagnosticFailure.Worker, "ProcessInput", "InputLoop", "InputFailed", timeout, true);
        var heartbeat = new DiagnosticFailure("SnapTapSupervisor", "Run", "InputLoop", "HeartbeatTimeout", true);

        DiagnosticFailure failure = SnapTapDriverSupervisor.RecoveryRequiredFailure("Reconciliation", heartbeat, 1, reported);

        Assert.Equal("WorkerReason=InputFailed; WorkerStage=InputLoop; WorkerException=IOException; "
            + "WorkerInnerException=Win32Exception; WorkerNativeError=995; WorkerMayHaveSubmitted=True; WorkerContext=None",
            failure.Context);
        Assert.DoesNotContain("secret", failure.Context);
        Assert.DoesNotContain("timed out", failure.Context);

        // A heartbeat timeout published after the worker's own exit 0 keeps the worker's summary.
        DiagnosticFailure observed = SnapTapDriverSupervisor.HeartbeatTimeoutFailure(started: true);
        DiagnosticFailure published = SnapTapDriverSupervisor.WithWorkerSummary(observed, reported);
        Assert.Equal("HeartbeatTimeout", published.Reason);
        Assert.StartsWith("WorkerReason=InputFailed; WorkerStage=InputLoop; WorkerException=IOException;", published.Context);
        Assert.Same(observed, SnapTapDriverSupervisor.WithWorkerSummary(observed, null));
        Assert.Same(reported, SnapTapDriverSupervisor.WithWorkerSummary(reported, reported));

        DiagnosticFailure native = SnapTapDriverSupervisor.RecoveryRequiredFailure("Reconciliation", null, 1,
            SnapTapDiagnosticFailure.FromException(SnapTapDiagnosticFailure.Worker, "ProcessInput", "InputLoop",
                "InputFailed", new System.ComponentModel.Win32Exception(31)));
        Assert.Contains("WorkerException=Win32Exception; WorkerInnerException=None; WorkerNativeError=31; "
            + "WorkerMayHaveSubmitted=False;", native.Context);
    }

    [Fact]
    public void FunctionRowContextPauseRequiresItsOwnExitAndTheWorkersFreshCertainStatus()
    {
        DateTimeOffset start = DateTimeOffset.UtcNow;
        // The worker's own record, so producer and consumer cannot drift apart.
        DiagnosticFailure produced = SnapTapDriverLoop.FunctionRowContextFailure(
            "Condition=ActionFailed; ExceptionType=InvalidOperationException; InnerExceptionType=TimeoutException", false);
        var status = new SnapTapRuntimeStatus(SnapTapRuntimeState.Paused, start.AddMilliseconds(1), 123, Failure: produced);
        bool Eligible(int code, SnapTapRuntimeStatus? value) =>
            SnapTapDriverSupervisor.IsFunctionRowContextPause(code, value, 123, start);

        Assert.Equal(9, SnapTapDriverLoop.FunctionRowContextPauseExitCode);
        Assert.True(Eligible(SnapTapDriverLoop.FunctionRowContextPauseExitCode, status));
        foreach (int code in new[] { 0, 1, 3, 4, SnapTapDriverLoop.CleanPauseExitCode, -1 })
        {
            Assert.False(Eligible(code, status));
        }
        Assert.False(Eligible(9, null));
        Assert.False(Eligible(9, status with { ProcessId = 124 }));
        Assert.False(Eligible(9, status with { UpdatedAt = start.AddMilliseconds(-1) }));
        Assert.False(Eligible(9, status with { State = SnapTapRuntimeState.Failed }));
        Assert.False(Eligible(9, status with { Failure = null }));
        // The same failure with uncertain output is published as Failed, but must not match either way.
        Assert.False(Eligible(9, status with { Failure = SnapTapDriverLoop.FunctionRowContextFailure("Condition=ActionFailed", true) }));
        Assert.False(Eligible(9, status with { Failure = produced with { Reason = "CleanupFailed" } }));
        Assert.False(Eligible(9, status with { Failure = produced with { Stage = "Cleanup" } }));
        Assert.False(Eligible(9, status with { Failure = produced with { Component = SnapTapDiagnosticFailure.Supervisor } }));
        Assert.False(Eligible(9, status with { Failure = produced with { Cause = produced } }));
        Assert.False(Eligible(9, status with { Failure = produced with { Related = [produced] } }));
        // A clean pause and a context pause never share an exit.
        Assert.False(SnapTapDriverSupervisor.IsCleanPause(9, status, 123, start));
        Assert.False(SnapTapDriverSupervisor.IsCleanPause(SnapTapDriverLoop.CleanPauseExitCode, status, 123, start));
    }

    [Fact]
    public void FunctionRowStopOutcomeKeepsOutputCertainOnlyForSlowNonOutputSteps()
    {
        TimeSpan bound = TimeSpan.FromMilliseconds(20);
        var never = new TaskCompletionSource();

        // The 2026-12-02 shape: the observer outlives its bound, every later step still runs.
        var slowObserver = new FunctionRowDriverStopOutcome(bound);
        bool pumpRan = false;
        slowObserver.Run("Observer", output: false, () => never.Task);
        slowObserver.Run("Pump", output: true, () => { pumpRan = true; return Task.CompletedTask; });
        slowObserver.Run("StatusClient", output: false, () => never.Task);
        Assert.True(pumpRan);
        Assert.True(slowObserver.Failed);
        Assert.True(slowObserver.OutputCertain);
        Assert.Equal("Condition=StopFailed; Step=Observer; Outcome=TimedOut; FailedSteps=2; "
            + "ExceptionType=TimeoutException; InnerExceptionType=None", slowObserver.Describe());

        // The pump's final native-brightness reset may still be in flight.
        var slowPump = new FunctionRowDriverStopOutcome(bound);
        slowPump.Run("Pump", output: true, () => never.Task);
        Assert.False(slowPump.OutputCertain);

        // A step's own exception is a fault, even a TimeoutException, and never certain.
        var faulted = new FunctionRowDriverStopOutcome(bound);
        faulted.Run("Observer", output: false, () => Task.FromException(new TimeoutException()));
        Assert.False(faulted.OutputCertain);
        Assert.StartsWith("Condition=StopFailed; Step=Observer; Outcome=Faulted; FailedSteps=1", faulted.Describe());
        var thrown = new FunctionRowDriverStopOutcome(bound);
        thrown.Run("ActionClient", output: false, () => throw new IOException());
        Assert.False(thrown.OutputCertain);

        // Cancellation of the observation during its own stop is expected, not a failure.
        var canceled = new FunctionRowDriverStopOutcome(bound);
        canceled.Run("Observation", output: false, () => Task.FromCanceled(new CancellationToken(true)), () => true);
        Assert.False(canceled.Failed);
        Assert.Null(canceled.Describe());
        var unexpected = new FunctionRowDriverStopOutcome(bound);
        unexpected.Run("Observation", output: false, () => Task.FromCanceled(new CancellationToken(true)), () => false);
        Assert.False(unexpected.OutputCertain);
    }

    [Fact]
    public void FunctionRowContextPauseNeedsCertainOutputAndACompletedStop()
    {
        bool Eligible(bool processorFaulted = false, bool sessionClosed = true, bool statusFailed = false,
            bool functionFaulted = false, bool functionOutputUncertain = false, bool releaseUncertain = false,
            int deliveredKeysHeld = 0, bool contextStopCompleted = true) =>
            SnapTapDriverLoop.CanPauseForFunctionRowContext(processorFaulted, sessionClosed, statusFailed,
                functionFaulted, functionOutputUncertain, releaseUncertain, deliveredKeysHeld,
                contextStopCompleted);

        Assert.True(Eligible());
        // A forwarded F-key still down, released or not attempted, could lose its key-up to the close.
        Assert.False(Eligible(deliveredKeysHeld: 1));
        Assert.False(Eligible(processorFaulted: true));
        Assert.False(Eligible(sessionClosed: false));
        Assert.False(Eligible(statusFailed: true));
        Assert.False(Eligible(functionFaulted: true));
        Assert.False(Eligible(functionOutputUncertain: true));
        Assert.False(Eligible(releaseUncertain: true));
        // A failed final native-brightness reset may leave a key pressed in the service.
        Assert.False(Eligible(contextStopCompleted: false));
    }

    [Fact]
    public void DesktopPauseRequiresDedicatedExitAndFreshUnambiguousStatus()
    {
        DateTimeOffset start = DateTimeOffset.UtcNow;
        var status = new SnapTapRuntimeStatus(SnapTapRuntimeState.Paused, start.AddMilliseconds(1), 123,
            Failure: SnapTapDriverLoop.InputDesktopUnavailableFailure(true));
        bool Eligible(int code, SnapTapRuntimeStatus? value) =>
            SnapTapDriverSupervisor.IsCleanPause(code, value, 123, start);

        Assert.True(Eligible(SnapTapDriverLoop.CleanPauseExitCode, status));
        // A focus loss on this desktop no longer ends the worker, so its old reason rearms nothing.
        Assert.False(Eligible(8, status with { Failure = status.Failure! with { Reason = "ForegroundUnavailable" } }));
        Assert.False(Eligible(8, status with { Failure = status.Failure! with { Stage = "HookSetup" } }));
        foreach (int code in new[] { 0, 1, 2, 3, 4, 5, 6, 7, 9 })
        {
            Assert.False(Eligible(code, status));
        }
        Assert.False(Eligible(8, null));
        Assert.False(Eligible(8, status with { ProcessId = 124 }));
        Assert.False(Eligible(8, status with { UpdatedAt = start.AddMilliseconds(-1) }));
        Assert.False(Eligible(8, status with { State = SnapTapRuntimeState.Failed }));
        Assert.False(Eligible(8, status with { Failure = null }));
        Assert.False(Eligible(8, status with { Failure = status.Failure! with { MayHaveSubmitted = true } }));
        Assert.False(Eligible(8, status with { Failure = status.Failure! with { Reason = "ForegroundChanged" } }));
        Assert.False(Eligible(8, status with { Failure = status.Failure! with { Operation = "HookSession" } }));
        Assert.False(Eligible(8, status with { Failure = status.Failure! with { Cause = status.Failure } }));
        Assert.False(Eligible(8, status with { Failure = status.Failure! with { Related = [status.Failure!] } }));
    }

    [Fact]
    public void WorkerSummaryReadsAnyNonCleanFailureThisWorkerPublished()
    {
        DateTimeOffset start = DateTimeOffset.UtcNow;
        var paused = new SnapTapRuntimeStatus(SnapTapRuntimeState.Paused, start.AddMilliseconds(1), 123,
            Failure: SnapTapDriverLoop.SubscriptionDeferredFailure());
        DiagnosticFailure? Matching(SnapTapRuntimeStatus? status) =>
            SnapTapDriverSupervisor.MatchingWorkerFailure(status, 123, start);
        // The fixed clean-pause failure and a status without failure are not claims.
        Assert.Null(Matching(paused));
        Assert.Null(Matching(paused with { Failure = null }));
        Assert.Null(Matching(null));
        // A non-terminal status whose failure is not a clean pause still counts.
        DiagnosticFailure unclean = paused.Failure! with { MayHaveSubmitted = true };
        Assert.Equal(unclean, Matching(paused with { Failure = unclean }));
        DiagnosticFailure failed = SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Worker, "Run", "InputLoop", "SendTimedOut", true);
        Assert.Equal(failed, Matching(paused with { State = SnapTapRuntimeState.Failed, Failure = failed }));
        // Another worker or an earlier status is not this worker's claim.
        Assert.Null(Matching(paused with { Failure = unclean, ProcessId = 124 }));
        Assert.Null(Matching(paused with { Failure = unclean, UpdatedAt = start.AddMilliseconds(-1) }));
    }

    [Fact]
    public void RecoveryRearmIsBoundedWithinItsWindow()
    {
        var recent = new Queue<long>();
        long window = SnapTapDriverSupervisor.RecoveryRearmWindowMilliseconds;
        for (int index = 0; index < SnapTapDriverSupervisor.RecoveryRearmLimit; index++)
        {
            Assert.True(SnapTapDriverSupervisor.TryAdmitRecoveryRearm(recent, 1000 + index));
        }
        Assert.False(SnapTapDriverSupervisor.TryAdmitRecoveryRearm(recent, 1000 + window - 1));
        // A refused attempt does not consume budget; the oldest rearm ages out exactly.
        Assert.True(SnapTapDriverSupervisor.TryAdmitRecoveryRearm(recent, 1000 + window));
        Assert.False(SnapTapDriverSupervisor.TryAdmitRecoveryRearm(recent, 1001 + window - 1));
        Assert.Equal(SnapTapDriverSupervisor.RecoveryRearmLimit, recent.Count);
    }

    [Fact]
    public void RecoveryBacksOffEachAttemptUpToItsCap()
    {
        Assert.Equal([1000, 2000, 4000, 8000, 16000, 16000],
            Enumerable.Range(1, 6).Select(SnapTapDriverSupervisor.RecoveryDelayMilliseconds));
        Assert.Equal(1000, SnapTapDriverSupervisor.RecoveryDelayMilliseconds(0));
    }

    [Fact]
    public void RecoveryWaitsOutTheBackoffThenForReadyInputWithoutATimeLimit()
    {
        // Backoff and wait as after the 2026-12-12 input-loop stall and the replacement killed before its
        // first heartbeat. Both recover after the backoff once input is released.
        var recent = new Queue<long>();
        long slept = 0;
        int readyChecks = 0;
        string? Await(long now, Func<bool> ready, Func<bool>? stop = null) =>
            SnapTapDriverSupervisor.AwaitRecovery(recent, now, stop ?? (() => false), ready, ms => slept += ms);

        // Readiness is not read until the backoff has elapsed.
        Assert.Null(Await(0, () => { readyChecks++; Assert.Equal(1000, slept); return true; }));
        Assert.Equal(1, readyChecks);

        // A key held, or the lock screen, keeps it waiting past any fixed budget.
        slept = 0;
        int polls = 0;
        Assert.Null(Await(1, () => ++polls > 1000));
        Assert.Equal(2000 + 1000 * 50, slept);

        // A stop during the backoff or the wait ends it without starting a worker.
        slept = 0;
        Assert.Equal("Stopped", Await(2, () => true, () => slept >= 500));
        Assert.Equal(500, slept);
        Assert.Equal("Stopped", Await(3, () => false, () => slept >= 20_000));
    }

    [Fact]
    public void RecoveryRefusesOnceTheBudgetIsSpentWithoutWaiting()
    {
        var recent = new Queue<long>();
        for (int index = 0; index < SnapTapDriverSupervisor.RecoveryRearmLimit; index++)
        {
            Assert.True(SnapTapDriverSupervisor.TryAdmitRecoveryRearm(recent, index));
        }
        bool slept = false;
        Assert.Equal("BudgetExhausted", SnapTapDriverSupervisor.AwaitRecovery(recent, 10, () => false,
            () => throw new InvalidOperationException("Readiness must not be read."), _ => slept = true));
        Assert.False(slept);

        DiagnosticFailure failure = SnapTapDriverSupervisor.RecoveryRequiredFailure("Reconciliation",
            SnapTapDriverSupervisor.HeartbeatTimeoutFailure(started: false), -1, null, "BudgetExhausted");
        Assert.Equal("WorkerStartup", failure.Cause?.Stage);
        Assert.StartsWith("Recovery=BudgetExhausted; WorkerReason=None;", failure.Context);
    }

    [Fact]
    public void RecoveryWaitsLongerAfterUncertainOutputAndAnnouncesTheInputWaitOnce()
    {
        var recent = new Queue<long>();
        long slept = 0;
        int announced = 0;
        int polls = 0;
        Assert.Null(SnapTapDriverSupervisor.AwaitRecovery(recent, 0, () => false,
            () => { Assert.Equal(SnapTapDriverSupervisor.UncertainOutputQuietMilliseconds, slept - 50 * polls); return ++polls > 3; },
            ms => slept += ms, SnapTapDriverSupervisor.UncertainOutputQuietMilliseconds, () => announced++));
        Assert.Equal(1, announced);
        Assert.Equal(SnapTapDriverSupervisor.UncertainOutputQuietMilliseconds + 3 * 50, slept);

        // Ready at once: nothing to announce.
        announced = 0;
        Assert.Null(SnapTapDriverSupervisor.AwaitRecovery(recent, 1, () => false, () => true, _ => { }, 0, () => announced++));
        Assert.Equal(0, announced);
    }

    [Fact]
    public void StopAfterReconciliationClosesOnlyWithCertainOutputOrReleasedInput()
    {
        DiagnosticFailure inputStall = SnapTapDriverSupervisor.HeartbeatTimeoutFailure(started: true);
        DiagnosticFailure startupStall = SnapTapDriverSupervisor.HeartbeatTimeoutFailure(started: false);
        DiagnosticFailure unrequested = SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Supervisor,
            "SuperviseWorker", "WorkerExit", "UnrequestedExit", processExitCode: 0);
        DiagnosticFailure workerFailed = SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Worker, "Run", "InputLoop", "SendTimedOut", true);
        SnapTapDriverSupervisor.StopOutcome Decide(bool clean, int code, DiagnosticFailure? observed,
            DiagnosticFailure? reported = null, bool pause = false, bool released = false) =>
            SnapTapDriverSupervisor.DecideStop(clean, code, observed, reported, pause, released);
        var close = SnapTapDriverSupervisor.StopOutcome.Close;
        var report = SnapTapDriverSupervisor.StopOutcome.Report;
        var latch = SnapTapDriverSupervisor.StopOutcome.Latch;

        // An uncertain exit, killed or faulted, closes only once Windows reports nothing down.
        Assert.Equal(latch, Decide(false, -1, startupStall));
        Assert.Equal(close, Decide(false, -1, startupStall, released: true));
        Assert.Equal(latch, Decide(false, 1, workerFailed, workerFailed));
        Assert.Equal(close, Decide(false, 1, workerFailed, workerFailed, released: true));
        // A stall that ended in the clean-pause exit with its own fresh Paused status is certain.
        Assert.Equal(close, Decide(false, SnapTapDriverLoop.CleanPauseExitCode, inputStall, pause: true));

        // Clean exits close silently unless the worker or its admission has something to report.
        Assert.Equal(close, Decide(true, 0, null));
        Assert.Equal(close, Decide(true, 0, inputStall));
        Assert.Equal(close, Decide(true, 0, startupStall));
        Assert.Equal(close, Decide(true, 0, unrequested));
        Assert.Equal(report, Decide(true, 0, inputStall, workerFailed));
        Assert.Equal(report, Decide(true, 0, workerFailed, workerFailed));
        Assert.Equal(report, Decide(true, 3, SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Supervisor,
            "SuperviseWorker", "WorkerExit", "WorkerAdmissionUnavailable", processExitCode: 3)));
        Assert.Equal(report, Decide(true, 0, inputStall with { Component = SnapTapDiagnosticFailure.Worker }));
    }

    [Fact]
    public void RecoveryReasonLeadsTheReportedContext()
    {
        DiagnosticFailure failure = SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Supervisor,
            "SuperviseWorker", "WorkerExit", "WorkerAdmissionUnavailable", processExitCode: 3);
        Assert.Same(failure, SnapTapDriverSupervisor.WithRecovery(failure, null));
        Assert.Equal("Recovery=BudgetExhausted", SnapTapDriverSupervisor.WithRecovery(failure, "BudgetExhausted").Context);
        DiagnosticFailure summarized = SnapTapDriverSupervisor.WithRecovery(failure with { Context = new string('x', 20_000) }, "Stopped");
        Assert.StartsWith("Recovery=Stopped; xxx", summarized.Context);
        Assert.True(summarized.Context!.Length <= 8192);
    }

    [Fact]
    public void DeferredSubscriptionIsACleanPauseOnlyInHookSetup()
    {
        DateTimeOffset start = DateTimeOffset.UtcNow;
        var status = new SnapTapRuntimeStatus(SnapTapRuntimeState.Paused, start.AddMilliseconds(1), 123,
            Failure: SnapTapDriverLoop.SubscriptionDeferredFailure());
        bool Eligible(int code, SnapTapRuntimeStatus? value) =>
            SnapTapDriverSupervisor.IsCleanPause(code, value, 123, start);

        Assert.True(Eligible(SnapTapDriverLoop.CleanPauseExitCode, status));
        Assert.False(Eligible(1, status));
        Assert.False(Eligible(8, status with { State = SnapTapRuntimeState.Failed }));
        Assert.False(Eligible(8, status with { Failure = status.Failure! with { MayHaveSubmitted = true } }));
        // Each reason is admitted only at the stage that produces it.
        Assert.False(Eligible(8, status with { Failure = status.Failure! with { Stage = "InputLoop" } }));
        Assert.False(Eligible(8, status with { Failure = status.Failure! with { Reason = "InputDesktopUnavailable" } }));
        Assert.False(Eligible(8, status with { Failure = status.Failure! with { Reason = "EnableFailed" } }));
        Assert.False(Eligible(8, status with { Failure = status.Failure! with { Component = "SnapTapSupervisor" } }));
    }

    [Fact]
    public void ReconciliationConfirmsEachOwnedRemovalAndPreservesOriginalBaseline()
    {
        byte[] baseline = new byte[292];
        baseline[4] = 2;
        var transport = new ReconciliationTransport(baseline,
            RazerSnapTapDriverProtocol.EncodeHook(0x1E), RazerSnapTapDriverProtocol.EncodeHook(0x20));
        List<bool> pending = [];
        Assert.True(SnapTapDriverSupervisor.TryReconcileHooks(transport, [baseline], pending.Add, out var failure));
        Assert.Null(failure);
        Assert.Equal(baseline, Assert.Single(transport.Hooks));
        Assert.Equal(new[] { "read", "clear:30", "read", "clear:32", "read" }, transport.Calls);
        Assert.Equal(new[] { true, false, true, false }, pending);
        transport.Calls.Clear();
        Assert.True(SnapTapDriverSupervisor.TryReconcileHooks(transport, [baseline], pending.Add, out _));
        Assert.Equal(new[] { "read" }, transport.Calls);
    }

    [Fact]
    public void ChangedOwnershipPreventsAnyCleanupMutation()
    {
        byte[] foreign = RazerSnapTapDriverProtocol.EncodeHook(0x1E);
        foreign[16] = 1;
        var transport = new ReconciliationTransport(foreign, RazerSnapTapDriverProtocol.EncodeHook(0x20));
        Assert.False(SnapTapDriverSupervisor.TryReconcileHooks(transport, [], _ => Assert.Fail(), out var failure));
        Assert.Equal("HookOwnershipChanged", failure);
        Assert.Equal(new[] { "read" }, transport.Calls);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void UncertainClearOrReadbackStopsBeforeSecondRemoval(bool failDuringClear)
    {
        var transport = new ReconciliationTransport(
            RazerSnapTapDriverProtocol.EncodeHook(0x1E), RazerSnapTapDriverProtocol.EncodeHook(0x20))
        { FailDuringClear = failDuringClear, FailReadback = !failDuringClear };
        bool pending = false;
        Assert.Throws<IOException>(() => SnapTapDriverSupervisor.TryReconcileHooks(
            transport, [], value => pending = value, out _));
        Assert.True(pending);
        Assert.DoesNotContain("clear:32", transport.Calls);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void UnconfirmedOrForeignReadbackCannotRearm(bool ignoreClear)
    {
        var transport = new ReconciliationTransport(
            RazerSnapTapDriverProtocol.EncodeHook(0x1E), RazerSnapTapDriverProtocol.EncodeHook(0x20))
        { IgnoreClear = ignoreClear, ChangeReadback = !ignoreClear };
        Assert.False(SnapTapDriverSupervisor.TryReconcileHooks(transport, [], _ => { }, out var failure));
        Assert.Equal("HookCleanupUnconfirmed", failure);
        Assert.DoesNotContain("clear:32", transport.Calls);
    }

    private sealed class ReconciliationTransport(params byte[][] hooks) : IRazerSnapTapHookTransport
    {
        internal List<byte[]> Hooks { get; } = hooks.ToList();
        internal List<string> Calls { get; } = [];
        internal bool FailDuringClear { get; init; }
        internal bool FailReadback { get; init; }
        internal bool IgnoreClear { get; init; }
        internal bool ChangeReadback { get; init; }
        private bool cleared;

        public IReadOnlyList<byte[]> ReadHooks()
        {
            Calls.Add("read");
            if (cleared && FailReadback) { throw new IOException("readback failed"); }
            if (cleared && ChangeReadback) { Hooks[0][16] = 4; }
            return Hooks.Select(value => (byte[])value.Clone()).ToArray();
        }

        public void ClearHook(byte[] hook)
        {
            ushort scan = System.Buffers.Binary.BinaryPrimitives.ReadUInt16LittleEndian(hook.AsSpan(0x0A));
            Calls.Add($"clear:{scan}");
            if (FailDuringClear) { throw new IOException("clear failed after possible submission"); }
            cleared = true;
            if (!IgnoreClear)
            {
                Hooks.RemoveAll(value => value.AsSpan().SequenceEqual(RazerSnapTapDriverProtocol.EncodeHook(scan)));
            }
        }

        public void SetHook(byte[] hook) => Assert.Fail("Reconciliation must not install hooks.");
        public void SetHookEnabled(bool enabled) => Assert.Fail("Reconciliation must not reset aggregate input.");
        public void CloseSubscription() => Assert.Fail("The guardian must never subscribe.");
    }

}
