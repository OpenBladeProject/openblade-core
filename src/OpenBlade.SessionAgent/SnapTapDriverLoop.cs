using System.Diagnostics;
using System.Runtime.InteropServices;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent;

internal static class SnapTapDriverLoop
{
    // A clean pause after an input-desktop loss or a deferred subscription. The supervisor
    // rearms only with this code and the matching fresh unambiguous Paused status.
    internal const int CleanPauseExitCode = 8;

    // The function-row context failed with keyboard output still certain. The supervisor
    // latches before cleanup as for any failure, then recovers under the shared recovery budget.
    internal const int FunctionRowContextPauseExitCode = 9;

    internal static int Run(int parentId, Func<bool> shouldStop,
        KeyboardDriverFeatures features = KeyboardDriverFeatures.SnapTap)
    {
        KeyboardDriverStatusStore.ConfigureScope(features);
        var admission = new RazerSnapTapDriverAdmission();
        using var publisher = new SnapTapStatusPublisher();
        RazerSnapTapDriverEndpoint? endpoint = null;
        nint targetWindow = 0;
        nint targetLayout = 0;
        bool stopping = false;
        DriverKeyboardOutput? output = null;
        bool confirmedInput = false;
        string stage = "Admission";
        RazerSnapTapDriverTransport? transport = null;
        RazerSnapTapHookSession? session = null;
        SnapTapDriverInputProcessor? processor = null;
        FunctionRowDriverContext? functionContext = null;
        FunctionRowDriverInputProcessor? functionProcessor = null;
        SnapTapDeliveryMonitor? delivery = null;
        SnapTapWorkerProgress? progress = null;
        var deliveryTracker = new SnapTapDeliveryTracker();
        var deliveryClock = Stopwatch.StartNew();
        bool deliveryObservable = false;
        TimeSpan lastDeliveryPass = TimeSpan.Zero;
        try
        {
            if (!admission.TryGetEndpointWithFailure(out endpoint, out _, out DiagnosticFailure? admissionFailure))
            {
                publisher.Publish(SnapTapRuntimeState.Unavailable, admissionFailure
                    ?? SnapTapDiagnosticFailure.Create(
                        SnapTapDiagnosticFailure.Worker, "Admission", stage, "AdmissionRejected"));
                return 3;
            }
            publisher.SetProfile(endpoint.Profile);
            features = SnapTapDriverSupervisor.AdmitFeatures(features, endpoint.Profile);
            if (features == KeyboardDriverFeatures.None) { return 3; }
            KeyboardDriverStatusStore.ConfigureScope(features);
            RazerKeyboardHookPurpose purpose = RazerKeyboardHookScope.Purpose(features);
            bool snapEnabled = features.HasFlag(KeyboardDriverFeatures.SnapTap);
            if (features.HasFlag(KeyboardDriverFeatures.FunctionRow))
            {
                stage = "FunctionRowMetadata";
                functionContext = new(endpoint.Profile);
            }
            stage = "HeartbeatOpen";
            using EventWaitHandle heartbeat = EventWaitHandle.OpenExisting(
                SnapTapDriverSupervisor.HeartbeatName(parentId));
            using EventWaitHandle progressWindow = EventWaitHandle.OpenExisting(
                SnapTapDriverSupervisor.ProgressWindowName(parentId));
            progress = SnapTapWorkerProgress.TryOpen(parentId);
            // The display can go dark between the supervisor's launch check and
            // the worker's final pre-submission check, including during admission.
            stage = "SessionDisplay";
            using var display = new WindowsSessionDisplayStateSource.NativeSubscription();
            bool CanInstallHook() => !shouldStop() && display.DisplayOn == true;
            stage = "TransportOpen";
            transport = new RazerSnapTapDriverTransport(endpoint!.Path,
                () => AdmitWithProgress(() => TimedAdmission(() => admission.IsCurrent(endpoint), progress),
                    () => heartbeat.Set(), progressWindow),
                () => CanInstallHook() && AllReleased() && (functionContext is null || functionContext.Ready),
                CanOutput, purpose, CanInstallHook);
            output = CreateOutput(DecideOutput, () => stopping, shouldStop, SendDriverOutput);
            if (functionContext is not null)
            {
                functionProcessor = new(output.SendFunctionRow, functionContext.Publish, functionContext.Reset);
            }
            stage = "InputConfiguration";
            if (!Native.SystemParametersInfo(0x000A, 0, out uint speed, 0) || speed > 31)
            {
                publisher.Publish(SnapTapRuntimeState.Failed, SnapTapDiagnosticFailure.Create(
                    SnapTapDiagnosticFailure.Worker, "Run", stage, "KeyboardSpeedUnavailable"));
                return 1;
            }
            processor = new SnapTapDriverInputProcessor(output.SendBatch,
                repeatInterval: TimeSpan.FromSeconds(1 / (2.5 + 27.5 * speed / 31)),
                passThrough: output.SendPassThrough);
            // Before any hook exists, so a helper that cannot confirm delivery never consumes keys.
            stage = "DeliveryMonitor";
            delivery = new SnapTapDeliveryMonitor(functionContext?.DeliveryFeed);
            publisher.Publish(SnapTapRuntimeState.WaitingForRelease);
            stage = "WaitingForRelease";
            progress?.Enter("WaitingForRelease");
            // Do not hook an in-flight hold whose initial down we did not see. That needs
            // this session's desktop to have the input, not a focused window: SnapTap
            // priority starts only once one exists.
            while (!shouldStop())
            {
                if (functionContext?.Failed == true)
                {
                    throw new InvalidOperationException("Function-row metadata observation failed.");
                }
                HookSetupDecision decision = DecideHookSetup(display.DisplayOn,
                    () => AllReleased() && (functionContext is null || functionContext.Ready));
                if (decision == HookSetupDecision.Pause)
                {
                    publisher.Publish(SnapTapRuntimeState.Paused, SubscriptionDeferredFailure());
                    return CleanPauseExitCode;
                }
                if (decision == HookSetupDecision.Start)
                {
                    break;
                }
                publisher.Publish(WindowsInputDesktop.ReceivesInput()
                    ? SnapTapRuntimeState.WaitingForRelease : SnapTapRuntimeState.Paused);
                delivery.Pump(deliveryTracker);
                heartbeat.Set();
                Thread.Sleep(10);
            }
            if (shouldStop())
            {
                // No hook or output exists yet; report the clean stop for this worker.
                publisher.Publish(SnapTapRuntimeState.Off);
                return 0;
            }
            stage = "HookSetup";
            session = CreateHookSession(transport, purpose, CanInstallHook,
                owned => RazerKeyboardOwnedHookEvidence.Write(parentId, owned),
                () => heartbeat.Set(), progressWindow, progress);
            if (!session.Start())
            {
                if (session.SubscriptionDeferred)
                {
                    // A stop before the next hook, or a key, mouse button or metadata change
                    // before the idle-only enable, refused before submission. Exit like a desktop pause: the
                    // guardian clears and reads back the owned hooks, then rearms.
                    publisher.Publish(SnapTapRuntimeState.Paused, SubscriptionDeferredFailure());
                    return CleanPauseExitCode;
                }
                publisher.Publish(SnapTapRuntimeState.Failed, session.Failure
                    ?? SnapTapDiagnosticFailure.Create(
                        SnapTapDiagnosticFailure.Worker, "HookSession", stage, "HookSetupFailed",
                        session.FailureMayHaveSubmitted));
                return 1;
            }
            stage = "InputLoop";
            progress?.Enter("InputLoop");
            DiagnosticFailure? loopFailure = null;
            bool desktopPause = false;
            while (!shouldStop() && !processor.Faulted && !publisher.Failed
                && functionProcessor?.Faulted != true && functionContext?.Failed != true)
            {
                nint foreground = Native.GetForegroundWindow();
                nint layout = KeyboardLayout(foreground);
                if (processor.Winner != 0 && (foreground != targetWindow || layout != targetLayout))
                {
                    processor.Poison();
                    loopFailure = SnapTapDiagnosticFailure.Create(
                        SnapTapDiagnosticFailure.Worker, "Run", stage, "ForegroundChanged", true);
                    break;
                }
                if (processor.Winner == 0)
                {
                    targetWindow = foreground;
                    targetLayout = layout;
                    switch (DecideFocusLoss(foreground != 0 && layout != 0,
                        () => WindowsInputDesktop.ReceivesInput(), ShouldSuspendPriority(processor)))
                    {
                        case FocusLossAction.DesktopPause:
                            // The lock screen, a UAC prompt or another secure desktop has the
                            // input. Media actions fail there and the guardian could not clear
                            // the hooks after a later session switch, so close without reading
                            // queued input and give the keys back to Windows. Only the guardian
                            // may rearm a fresh worker after verified cleanup of this
                            // subscription. A function key still held is drained below; the
                            // pause is decided after it.
                            desktopPause = CanPauseForDesktopLoss(processor);
                            loopFailure = InputDesktopUnavailableFailure(processor.ArePhysicallyReleased);
                            break;
                        case FocusLossAction.SuspendPriority:
                            // This desktop has the input but no window has focus, as after a
                            // window closes, at a display transition, or briefly during
                            // activation. Only SnapTap priority needs a target, so turn it off
                            // and keep the subscription: A/D and function-row keys pass through,
                            // and media actions still reach Windows, until a window has focus and
                            // priority resumes below. Closing the subscription here left the
                            // media keys dead until the user clicked a window.
                            processor.Disable();
                            break;
                    }
                    if (loopFailure is not null)
                    {
                        break;
                    }
                }
                if (snapEnabled && !processor.Enabled && foreground != 0 && layout != 0 && processor.ArePhysicallyReleased && Released())
                {
                    processor.Enable();
                }
                deliveryObservable = delivery.CanObserve(targetWindow);
                if (!deliveryObservable)
                {
                    deliveryTracker.Clear();
                }
                if (transport.TryRead(out SnapTapKeyStroke stroke))
                {
                    if (!Handle(stroke))
                    {
                        loopFailure = functionProcessor?.Failure ?? processor.Failure ?? SnapTapDiagnosticFailure.Create(
                            SnapTapDiagnosticFailure.Worker, "Run", stage, "InputProcessingFailed");
                        break;
                    }
                    confirmedInput = true;
                }
                processor.RepeatRestoredWinner();
                TimeSpan deliveryPass = deliveryClock.Elapsed;
                if (deliveryPass - lastDeliveryPass > SnapTapDeliveryTracker.FreezeGap)
                {
                    deliveryTracker.Rebase(deliveryPass);
                }
                lastDeliveryPass = deliveryPass;
                delivery.Pump(deliveryTracker);
                if (deliveryTracker.Check(deliveryPass) is { } lost)
                {
                    // The driver accepted a key that Windows never received. Stop all
                    // output and let the guardian clear the hooks so Windows gets the
                    // keys directly; the lost keys may still arrive late.
                    processor.Poison();
                    loopFailure = lost;
                    break;
                }
                KeyboardDriverStatusStore.SetFunctionKeyKnown(functionContext?.FunctionKeyKnown ?? true);
                publisher.Publish(LoopState(snapEnabled, processor.Enabled, foreground != 0, confirmedInput));
                // Only the actual input loop can report progress. A blocked
                // driver request cannot be masked by a heartbeat timer thread.
                heartbeat.Set();
            }
            if (processor.Faulted && loopFailure is null)
            {
                loopFailure = processor.Failure ?? SnapTapDiagnosticFailure.Create(
                    SnapTapDiagnosticFailure.Worker, "Run", stage, "ProcessorFaulted");
            }
            else if (publisher.Failed && loopFailure is null)
            {
                loopFailure = SnapTapDiagnosticFailure.Create(
                    SnapTapDiagnosticFailure.Worker, "PublishStatus", stage, "StatusWriteFailed");
            }
            // The loop also ends when the function-row context fails (a media action,
            // its reset, the status observer or the Fn source). Name it before Stop()
            // completes the source; otherwise only a generic CleanupFailed remains.
            string? functionContextFailure = loopFailure is null && functionContext?.Failed == true
                ? functionContext.DescribeFailure() ?? "Condition=Unknown" : null;
            stopping = true;
            if (!processor.Faulted && Native.GetForegroundWindow() == targetWindow
                && KeyboardLayout(targetWindow) == targetLayout)
            {
                processor.Disable();
            }
            else if (processor.Winner != 0)
            {
                processor.Poison();
            }
            bool functionDrained = functionProcessor?.HasTrackedKeys != true;
            if (!functionDrained && !processor.Faulted && functionProcessor?.Faulted != true
                && functionContext?.Failed != true)
            {
                functionDrained = FunctionRowDriverLoop.Pump(functionProcessor!, () =>
                {
                    heartbeat.Set();
                    if (!transport.TryRead(out var stroke)) { return null; }
                    if (stroke.ScanCode is 0x1E or 0x20)
                    {
                        if (!processor.Handle(stroke)) { throw new IOException("Keyboard output became uncertain during drain."); }
                        return null;
                    }
                    return stroke;
                }, () => true, () => functionContext!.FunctionKeyPressed,
                    () => functionContext!.PrimaryMode, () => functionContext!.DriverMode,
                    () => functionContext!.DeviceKind, functionContext!.DeviceKind);
            }
            // On ambiguous output, close the subscription without more writes.
            // The guardian reconciles only owned hook configuration after exit.
            stage = "Cleanup";
            progress?.Enter("Cleanup");
            var stopExit = new StopRefusalExit(output!.SnapStopRefused, output.FunctionStopRefused, publisher.Failed,
                session.Failure, processor.Faulted, processor.Failure, functionProcessor?.Faulted == true,
                functionProcessor?.Failure, loopFailure,
                functionProcessor?.TracksOnly(code => output.IsDelivered(code) || code == output.FunctionRefusedDown) ?? true);
            // Release every key this worker delivered and Windows still holds down: after
            // a stop refused output before submission with nothing else failed, or after
            // an ordinary stop whose drain passed later A/D keys through. Never after
            // uncertain output. Release before media cleanup, which can throw.
            // A function-row fault without uncertain output, such as a rejected media edge,
            // still releases keys the drain delivered.
            bool ordinaryClean = !processor.Faulted && functionDrained && functionProcessor?.OutputUncertain != true
                && session.Failure is null && !publisher.Failed;
            bool releaseAttempted = stopExit.MayRelease || ordinaryClean;
            bool keysReleased = releaseAttempted && output.TryReleaseDelivered();
            functionProcessor?.ReleaseMedia();
            bool closed = session.Stop();
            bool functionStopped = functionContext?.Stop() ?? true;
            if (stopExit.IsClean(keysReleased, closed, functionStopped))
            {
                publisher.Publish(SnapTapRuntimeState.Off);
                return publisher.Failed ? 1 : 0;
            }
            // A context stop can fail after the loop ended for another reason, such as
            // the supervisor's stop after a missed heartbeat. Name its step instead of a
            // generic CleanupFailed; the pause below still needs certain output.
            if (!functionStopped)
            {
                functionContextFailure ??= functionContext!.DescribeStopFailure();
            }
            bool stopped = !processor.Faulted && closed && functionDrained && functionStopped
                && functionProcessor?.OutputUncertain != true && (!releaseAttempted || keysReleased);
            // Counts only: diagnostics never record which keys were held.
            DiagnosticFailure? releaseFailure = output.ReleaseUncertain
                ? SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Worker, "Run", stage, "StopReleaseFailed", true)
                : releaseAttempted && !keysReleased
                    ? SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Worker, "Run", stage, "KeysNotReleased") with
                    {
                        Context = $"Held={output.DeliveredCount}",
                    }
                    : null;
            DiagnosticFailure? terminalFailure = session.Failure ?? releaseFailure ?? functionProcessor?.Failure ?? processor.Failure ?? loopFailure;
            bool failed = !stopped || publisher.Failed;
            if (CanTakeDesktopPause(desktopPause, failed, session.Failure, processor.Failure,
                functionProcessor?.Failure, output.DeliveredCount))
            {
                publisher.Publish(SnapTapRuntimeState.Paused, loopFailure);
                return CleanPauseExitCode;
            }
            // A desktop pause, as at the lock screen, whose only other failure is the
            // context stop above takes this pause too, under the same certain-output gate.
            bool desktopOnly = desktopPause && ReferenceEquals(terminalFailure, loopFailure);
            if (functionContextFailure is not null && (terminalFailure is null || desktopOnly)
                && CanPauseForFunctionRowContext(processor.Faulted, closed, publisher.Failed,
                    functionProcessor?.Faulted == true, functionProcessor?.OutputUncertain == true,
                    output.ReleaseUncertain, output.DeliveredCount, functionContext!.StopCompleted))
            {
                publisher.Publish(SnapTapRuntimeState.Paused, FunctionRowContextFailure(functionContextFailure, false));
                return FunctionRowContextPauseExitCode;
            }
            if (functionContextFailure is not null)
            {
                terminalFailure ??= FunctionRowContextFailure(functionContextFailure,
                    functionProcessor?.OutputUncertain == true || output.ReleaseUncertain);
            }
            if (failed || terminalFailure is not null)
            {
                terminalFailure ??= SnapTapDiagnosticFailure.Create(
                    SnapTapDiagnosticFailure.Worker, "Run", stage,
                    publisher.Failed ? "StatusWriteFailed" : "CleanupFailed",
                    session.FailureMayHaveSubmitted || processor.Failure?.MayHaveSubmitted == true);
                publisher.Publish(SnapTapRuntimeState.Failed, terminalFailure);
            }
            else
            {
                publisher.Publish(SnapTapRuntimeState.Off);
            }
            return failed ? 1 : 0;
        }
        catch (Exception exception)
        {
            bool mayHaveSubmitted = session?.FailureMayHaveSubmitted == true
                || processor?.Failure?.MayHaveSubmitted == true || functionProcessor?.OutputUncertain == true
                || functionProcessor?.HasTrackedKeys == true;
            DiagnosticFailure failure = session?.Failure ?? functionProcessor?.Failure ?? processor?.Failure ?? SnapTapDiagnosticFailure.FromException(
                SnapTapDiagnosticFailure.Worker,
                "Run",
                stage,
                "UnexpectedFailure",
                exception,
                mayHaveSubmitted);
            processor?.Poison();
            publisher.Publish(SnapTapRuntimeState.Failed, failure);
            return 1;
        }
        finally
        {
            transport?.Dispose();
            functionProcessor?.ReleaseMedia();
            functionContext?.Dispose();
            delivery?.Dispose();
            progress?.Dispose();
        }

        void SendDriverOutput(SnapTapKeyStroke stroke, Func<bool>? canSubmit = null)
        {
            transport!.Send(stroke, canSubmit);
            // Start the deadline once the driver has accepted the key: each send first
            // repeats full admission, which can take over a second under load. Only
            // this thread's Pump hands observed keys to the tracker, so a key that
            // arrives during the send is still matched.
            if (deliveryObservable)
            {
                deliveryTracker.Expect(stroke, deliveryClock.Elapsed);
            }
        }

        DriverOutputDecision DecideOutput() => OutputDecision(targetWindow, targetLayout,
            Native.GetForegroundWindow(), KeyboardLayout(targetWindow), stopping, shouldStop());

        bool CanOutput() => DecideOutput() == DriverOutputDecision.Allowed;

        bool Handle(SnapTapKeyStroke stroke)
        {
            if (stroke.ScanCode is 0x1E or 0x20) { return processor!.Handle(stroke); }
            if (functionProcessor is null || functionContext is null) { return false; }
            // Known/pressed are one metadata observation. Reading them separately
            // could combine an earlier false value with a newly known held Fn.
            bool? functionKey = functionContext.FunctionKeyState;
            return functionProcessor.Handle(stroke, functionContext.DeviceKind,
                functionKey == true, functionContext.PrimaryMode,
                functionContext.Ready && functionKey.HasValue);
        }
    }

    internal static DriverOutputDecision OutputDecision(nint targetWindow, nint targetLayout,
        nint currentWindow, nint currentLayout, bool stopping, bool stopRequested) =>
        !IsOutputTargetCurrent(targetWindow, targetLayout, currentWindow, currentLayout, true)
            ? DriverOutputDecision.TargetChanged
            : !stopping && stopRequested ? DriverOutputDecision.StopRequested : DriverOutputDecision.Allowed;

    // A forwarded function-row key replaces the physical key, which Windows delivers to
    // whatever window has focus. Binding it to the SnapTap target refused it whenever
    // focus moved during its send, such as the F4 release after Alt+F4 closed the
    // window, and that refusal latched the worker as uncertain output. Only the stop
    // refuses it now; a refusal is still decided before submission.
    internal static DriverOutputDecision FunctionRowOutputDecision(bool stopping, bool stopRequested) =>
        !stopping && stopRequested ? DriverOutputDecision.StopRequested : DriverOutputDecision.Allowed;

    // The worker's output wiring: A/D strokes use the target-bound decision and the
    // transport's construction-time check; function-row strokes use the stop-only
    // decision for both the first check and the transport's final pre-submission check.
    internal static DriverKeyboardOutput CreateOutput(Func<DriverOutputDecision> decideAd, Func<bool> stopping,
        Func<bool> stopRequested, Action<SnapTapKeyStroke, Func<bool>?> send)
    {
        DriverOutputDecision DecideFunctionRow() => FunctionRowOutputDecision(stopping(), stopRequested());
        return new(decideAd, stroke => send(stroke, null), DecideFunctionRow,
            stroke => send(stroke, () => DecideFunctionRow() == DriverOutputDecision.Allowed));
    }

    // Records how long the last per-mutation admission took, for stall diagnostics.
    internal static bool TimedAdmission(Func<bool> admit, SnapTapWorkerProgress? progress)
    {
        long started = Environment.TickCount64;
        try
        {
            return admit();
        }
        finally
        {
            progress?.Admission(Environment.TickCount64 - started);
        }
    }

    internal enum HookSetupDecision { Wait, Pause, Start }

    // The worker registers independently of its supervisor. Keep pumping and
    // heartbeating until its first notification; treating unknown as off would
    // repeatedly restart a worker whose supervisor already sees an active screen.
    internal static HookSetupDecision DecideHookSetup(bool? displayOn, Func<bool> inputReady) =>
        displayOn switch
        {
            false => HookSetupDecision.Pause,
            true when inputReady() => HookSetupDecision.Start,
            _ => HookSetupDecision.Wait,
        };

    internal static RazerSnapTapHookSession CreateHookSession(IRazerSnapTapHookTransport transport,
        RazerKeyboardHookPurpose purpose, Func<bool> canInstallHook, Action<IReadOnlyList<byte[]>> recordOwnership,
        Action signalProgress, EventWaitHandle window, SnapTapWorkerProgress? progress) =>
        new(transport, purpose, owned =>
        {
            // After independent readback, before subscription. A write-through
            // flush can outlast the input deadline during a power transition.
            using var recording = new ProgressWindow(signalProgress, window);
            recordOwnership(owned);
            progress?.HooksSet(owned.Count);
        }, step => progress?.Enter(step), () => !canInstallHook());

    internal static bool AdmitWithProgress(Func<bool> admit, Action signalProgress, EventWaitHandle window)
    {
        using var admission = new ProgressWindow(signalProgress, window);
        return admit();
    }

    // Bracket only admission and durable setup evidence, never driver I/O.
    // Signal before reset so a closed window cannot have a stale heartbeat.
    private readonly ref struct ProgressWindow
    {
        private readonly Action signalProgress;
        private readonly EventWaitHandle window;

        internal ProgressWindow(Action signalProgress, EventWaitHandle window)
        {
            this.signalProgress = signalProgress;
            this.window = window;
            signalProgress();
            window.Set();
        }

        public void Dispose()
        {
            signalProgress();
            window.Reset();
        }
    }

    internal static DiagnosticFailure SubscriptionDeferredFailure() =>
        SnapTapDiagnosticFailure.Create(
            SnapTapDiagnosticFailure.Worker, "Run", "HookSetup", "SubscriptionDeferred");

    internal static DiagnosticFailure FunctionRowContextFailure(string condition, bool mayHaveSubmitted) =>
        SnapTapDiagnosticFailure.Create(
            SnapTapDiagnosticFailure.Worker, "Run", "InputLoop", "FunctionRowContextFailed", mayHaveSubmitted) with
        {
            Context = condition,
        };

    // A failed media action, its reset or the Fn source ends the worker but says
    // nothing about keyboard output. The worker may pause for a rearm only when that
    // output stayed certain: nothing faulted or was left uncertain, the subscription
    // closed, no key this worker delivered is still down in Windows (a key-up consumed
    // before the close would otherwise strand it), and the context's final stop,
    // including its native-brightness reset, completed. A faulted status observer makes
    // that stop fail, so it is diagnosed but never paused.
    internal static bool CanPauseForFunctionRowContext(bool processorFaulted, bool sessionClosed,
        bool statusFailed, bool functionFaulted, bool functionOutputUncertain, bool releaseUncertain,
        int deliveredKeysHeld, bool contextStopCompleted) =>
        !processorFaulted && sessionClosed && !statusFailed && !functionFaulted && !functionOutputUncertain
        && !releaseUncertain && deliveredKeysHeld == 0 && contextStopCompleted;

    internal static DiagnosticFailure InputDesktopUnavailableFailure(bool physicallyReleased) =>
        SnapTapDiagnosticFailure.Create(
            SnapTapDiagnosticFailure.Worker, "Run", "InputLoop", "InputDesktopUnavailable") with
        {
            Context = $"PhysicallyReleased={physicallyReleased}",
        };

    // An idle input-desktop loss pauses only after the stop proved certain output: every
    // function key held at the loss was drained and released, nothing faulted, and no
    // key this worker delivered is still down in Windows.
    internal static bool CanTakeDesktopPause(bool desktopLoss, bool failed, DiagnosticFailure? sessionFailure,
        DiagnosticFailure? snapFailure, DiagnosticFailure? functionFailure, int deliveredCount) =>
        desktopLoss && !failed && sessionFailure is null && snapFailure is null && functionFailure is null
        && deliveredCount == 0;

    // Winner zero alone does not prove idle: disabled processing tracks physical holds,
    // and Poison clears the winner.
    internal static bool CanPauseForDesktopLoss(SnapTapDriverInputProcessor processor) =>
        !processor.Faulted && processor.Winner == 0 && processor.ArePhysicallyReleased;

    internal enum FocusLossAction
    {
        Keep,
        SuspendPriority,
        DesktopPause,
    }

    // Called only with no winner held. Losing the input desktop pauses the worker; losing
    // only the focused window keeps it and turns SnapTap priority off. The desktop is read
    // only when no window has focus.
    internal static FocusLossAction DecideFocusLoss(bool hasTarget, Func<bool> receivesInput, bool canSuspend) =>
        hasTarget ? FocusLossAction.Keep
            : !receivesInput() ? FocusLossAction.DesktopPause
            : canSuspend ? FocusLossAction.SuspendPriority
            : FocusLossAction.Keep;

    // Only SnapTap priority output is bound to the focused window and its keyboard
    // layout. Without one, priority turns off at an idle A/D, which emits nothing: no
    // winner is held to release. A held winner keeps the ForegroundChanged path.
    internal static bool ShouldSuspendPriority(SnapTapDriverInputProcessor processor) =>
        processor.Enabled && !processor.Faulted && processor.Winner == 0 && processor.ArePhysicallyReleased;

    // The one status both features share. While this desktop has the input but no
    // window has focus, every key passes through and the function row keeps working.
    internal static SnapTapRuntimeState LoopState(bool snapEnabled, bool priorityOn, bool hasFocus,
        bool confirmedInput)
    {
        SnapTapRuntimeState working = confirmedInput ? SnapTapRuntimeState.Active : SnapTapRuntimeState.Armed;
        return !snapEnabled || priorityOn || !hasFocus ? working : SnapTapRuntimeState.WaitingForRelease;
    }

    internal static bool IsOutputTargetCurrent(nint targetWindow, nint targetLayout,
        nint currentWindow, nint currentLayout, bool outputAllowed) =>
        targetWindow != 0 && targetLayout != 0 && currentWindow == targetWindow
            && currentLayout == targetLayout && outputAllowed;

    private static nint KeyboardLayout(nint window)
    {
        uint thread = Native.GetWindowThreadProcessId(window, out _);
        return thread == 0 ? 0 : Native.GetKeyboardLayout(thread);
    }

    private static bool Released()
    {
        // Without a focused window, map A/D through this thread's own layout.
        nint layout = KeyboardLayout(Native.GetForegroundWindow());
        if (layout == 0)
        {
            layout = Native.GetKeyboardLayout(0);
        }
        return layout != 0 && SnapTapKeyReleaseAdmission.AreReleased(
            scan => Native.MapVirtualKeyEx(scan, 3, layout), Native.GetAsyncKeyState);
    }

    internal static bool AllReleased() =>
        AllReleased(Native.GetAsyncKeyState, WindowsInputDesktop.ReceivesInput, Released);

    // First aggregate enable can run RzCommon's pressed-key handoff. Admit that transition
    // only at an idle keyboard, including modifier keys and mouse buttons. This thread's
    // desktop must receive the input: on another desktop, such as the lock screen or a UAC
    // prompt, GetAsyncKeyState reports every key up. It is checked before the scan, which
    // is skipped while locked, and again after it, so a switch during the scan cannot pass.
    // A focused window is not needed, so a worker that starts while nothing has focus
    // still subscribes.
    internal static bool AllReleased(Func<int, short> keyState, Func<bool> inputDesktop, Func<bool> adReleased)
    {
        if (!inputDesktop())
        {
            return false;
        }
        for (int key = 1; key <= 255; key++)
        {
            if ((keyState(key) & 0x8000) != 0)
            {
                return false;
            }
        }
        return inputDesktop() && adReleased();
    }

    private static class Native
    {
        [DllImport("user32.dll")]
        internal static extern nint GetForegroundWindow();
        [DllImport("user32.dll", EntryPoint = "SystemParametersInfoW", ExactSpelling = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        internal static extern bool SystemParametersInfo(uint action, uint parameter, out uint value, uint flags);
        [DllImport("user32.dll")]
        internal static extern short GetAsyncKeyState(int key);
        [DllImport("user32.dll")]
        internal static extern uint GetWindowThreadProcessId(nint window, out uint process);
        [DllImport("user32.dll")]
        internal static extern nint GetKeyboardLayout(uint thread);
        [DllImport("user32.dll", EntryPoint = "MapVirtualKeyExW", ExactSpelling = true)]
        internal static extern uint MapVirtualKeyEx(uint code, uint mapType, nint layout);
    }
}
