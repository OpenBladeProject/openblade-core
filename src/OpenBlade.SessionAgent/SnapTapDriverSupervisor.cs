using System.Diagnostics;
using System.Globalization;
using System.Management;
using System.Text.Json;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent;

/// <summary>Owns worker lifetime without sharing its subscribed driver file object.</summary>
internal static class SnapTapDriverSupervisor
{
    internal const string WorkerMode = OpenBlade.ProcessArguments.InputHelperCommandLine.WorkerMode;
    internal static string HeartbeatName(int parent) => $"Local\\OpenBlade.SnapTap.Heartbeat.{parent}";
    internal static string StartGateName(int parent) => $"Local\\OpenBlade.SnapTap.Start.{parent}";
    internal static string ProgressWindowName(int parent) => $"Local\\OpenBlade.SnapTap.Admission.{parent}";

    internal const int StartupHeartbeatBudgetMilliseconds = 10000;
    internal const int InputHeartbeatBudgetMilliseconds = 1500;
    // Every driver mutation repeats full exact-device/controller admission on the
    // input thread. That user-mode check measured 1.7 s under boot load, above the
    // input budget. Durable ownership recording after readback can also block
    // during standby. Both get the startup bound, never the driver requests.
    internal const int ExtendedHeartbeatBudgetMilliseconds = 10000;

    internal static bool HeartbeatExpired(long elapsedMilliseconds, bool started, bool progressWindow) =>
        elapsedMilliseconds > (!started ? StartupHeartbeatBudgetMilliseconds
            : progressWindow ? ExtendedHeartbeatBudgetMilliseconds : InputHeartbeatBudgetMilliseconds);

    // An explicit retry waits this long for the user to release the keys and mouse
    // button used to change the setting before it refuses a same-boot journal.
    internal const int RetryReleaseBudgetMilliseconds = 5000;

    internal static int Run(Func<bool> shouldStop, KeyboardDriverFeatures features = KeyboardDriverFeatures.SnapTap,
        bool retryRequested = false)
    {
        KeyboardDriverStatusStore.ConfigureScope(features);
        KeyboardDriverFeatures requestedFeatures = features;
        // Helpers bypass the main agent's logging setup. Use a separate file
        // that the diagnostic exporter already includes, without logging from
        // the input loop or contending with the agent's active log.
        using IDisposable logging = PersistentTraceLog.RegisterDefault(
            "OpenBlade.SnapTap", OpenBladeProductVersion.Read(typeof(SnapTapDriverSupervisor).Assembly));
        string stage = "Admission";
        RazerSnapTapDriverEndpoint? endpoint = null;
        bool reconciliationMayHaveSubmitted = false;
        DiagnosticFailure? observedWorkerFailure = null;
        try
        {
            var admission = new RazerSnapTapDriverAdmission();
            if (!admission.TryGetEndpointWithFailure(
                    out endpoint, out var admissionFailure, out DiagnosticFailure? admissionDetail))
            {
                int exitCode = AdmissionExitCode(admissionFailure);
                SnapTapRuntimeState state = AdmissionState(exitCode);
                PublishTerminal(endpoint?.Profile, state, admissionDetail
                    ?? SnapTapDiagnosticFailure.Create(
                        SnapTapDiagnosticFailure.Supervisor, "Admission", stage,
                        "AdmissionRejected"), exitCode);
                return exitCode;
            }
            features = AdmitFeatures(features, endpoint.Profile);
            if (features == KeyboardDriverFeatures.None)
            {
                return PublishTerminal(endpoint.Profile, SnapTapRuntimeState.UnsupportedModel,
                    SnapTapDiagnosticFailure.Create("FunctionRowDriver", "Admission", "Model", "UnsupportedModel"), 6);
            }
            KeyboardDriverStatusStore.ConfigureScope(features);
            RazerKeyboardHookPurpose purpose = RazerKeyboardHookScope.Purpose(features);
            Trace.TraceInformation("SnapTap driver admitted: {0}; PID={1}; provenance={2}.",
                endpoint.Profile.ProductName, endpoint.Profile.ProductId,
                endpoint.Profile.PhysicallyValidated ? "PhysicallyValidated" : "SourceReviewedExperimental");
            // This independent CreateFile remains unsubscribed. Duplicating the
            // worker's handle would retain its subscription after worker death.
            stage = "GuardianOpen";
            using var guardian = new RazerSnapTapDriverTransport(endpoint!.Path, () => admission.IsCurrent(endpoint), purpose: purpose);
            stage = "BaselineEnumeration";
            IReadOnlyList<byte[]> baseline = guardian.ReadHooks();
            stage = "OwnershipJournal";
            string journal = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "OpenBlade", features.HasFlag(KeyboardDriverFeatures.SnapTap)
                    ? "snaptap-driver-ownership.json" : "function-row-driver-ownership.json");
            string boot = ReadBootIdentity();
            // An interrupted supervisor cannot establish ownership from coincidentally
            // matching global records. Only its own durable journal and worker evidence
            // can release that case automatically; otherwise it waits for explicit recovery.
            foreach (string previousPath in new[] { "snaptap-driver-ownership.json", "function-row-driver-ownership.json" }
                .Select(name => Path.Combine(Path.GetDirectoryName(journal)!, name)))
            {
                OwnershipJournal? previous = DriverOwnershipJournalReader.Read(previousPath);
                if (previous is null) { continue; }
                if (!CanDiscardJournal(previous.BootIdentity, boot, baseline))
                {
                    // A same-boot journal stays closed unless one of two read-only-checked
                    // paths releases it: an explicit preference change, or durable evidence
                    // that its owner was terminated before its own reconciliation (Task
                    // Manager, a forced process-tree stop). The exclusive helper mutex
                    // excludes a live owner; fresh enumeration must then show no OpenBlade
                    // hook and Windows must report no key or button down.
                    bool sameBoot = string.Equals(previous.BootIdentity, boot, StringComparison.Ordinal);
                    bool terminatedOwner = false;
                    if (sameBoot && TryReadTerminatedOwner(previous, out string? evidencePath,
                            out IReadOnlyList<byte[]>? evidencedHooks, out int evidenceWorkerId))
                    {
                        // The dead worker wrote this after each independent hook readback.
                        // Clear exactly those records with the normal post-exit transaction;
                        // any other OpenBlade or foreign change refuses before mutation.
                        stage = "TerminatedOwnerReconciliation";
                        RazerKeyboardHookPurpose previousPurpose = RazerKeyboardHookScope.Purpose(previous.Features);
                        using var recovery = previousPurpose == purpose ? null
                            : new RazerSnapTapDriverTransport(endpoint.Path, () => admission.IsCurrent(endpoint),
                                purpose: previousPurpose);
                        // The evidence shrinks before each clear (see TryReconcileHooks), so a
                        // kill here stays recoverable and never replays an in-flight clear.
                        bool reconciled;
                        string? orphanReason;
                        try
                        {
                            reconciled = TryReconcileHooks(recovery ?? guardian, previous.BaselineHooks,
                                pending => reconciliationMayHaveSubmitted = pending, out orphanReason,
                                previousPurpose, evidencedHooks,
                                RazerKeyboardOwnedHookEvidence.Recorder(evidencePath!, evidenceWorkerId));
                        }
                        catch when (reconciliationMayHaveSubmitted)
                        {
                            MarkJournalLatched(previousPath, evidencePath!);
                            throw;
                        }
                        if (reconciled)
                        {
                            terminatedOwner = true;
                            File.Delete(evidencePath!);
                            baseline = guardian.ReadHooks();
                        }
                        else if (orphanReason != "HookOwnershipChanged")
                        {
                            // Latch, as the owner itself would have after a failed cleanup.
                            MarkJournalLatched(previousPath, evidencePath!);
                            return PublishTerminal(endpoint.Profile, SnapTapRuntimeState.Failed,
                                SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Supervisor,
                                    "ReconcileTerminatedOwner", stage, orphanReason!, true), 1);
                        }
                        stage = "OwnershipJournal";
                    }
                    bool ownedHooks = baseline.Any(record => IsPurposeHook(record, RazerKeyboardHookPurpose.Combined));
                    bool released = (retryRequested || terminatedOwner) && sameBoot && !ownedHooks
                        && WaitForReleasedInput(SnapTapDriverLoop.AllReleased, shouldStop, RetryReleaseBudgetMilliseconds);
                    if (!CanRetrySameBootJournal(retryRequested || terminatedOwner, previous.BootIdentity, boot, baseline, released))
                    {
                        return PublishTerminal(endpoint.Profile, SnapTapRuntimeState.RecoveryRequired,
                            SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Supervisor,
                                "OwnershipJournal", stage, "RecoveryRequired") with
                            {
                                Context = $"RetryRequested={retryRequested}; SameBoot={sameBoot}; OwnedHooks={ownedHooks}; "
                                    + $"InputReleased={released}; TerminatedOwner={terminatedOwner}",
                            }, 4);
                    }
                    Trace.TraceInformation(terminatedOwner
                            ? "Released same-boot driver ownership journal {0} after clearing a terminated owner's evidenced hooks."
                            : "Released same-boot driver ownership journal {0} after an explicit retry.",
                        Path.GetFileName(previousPath));
                }
                File.Delete(previousPath);
                // A released or discarded journal's owner evidence can never be used again.
                if (previous.SupervisorProcessId is int previousOwner && previousOwner > 0
                    && previousOwner != Environment.ProcessId)
                {
                    File.Delete(RazerKeyboardOwnedHookEvidence.PathFor(previousOwner));
                }
            }
            if (!CanStartWithHooks(baseline))
            {
                // RzCommon fans every matched global record to the subscribed
                // file. We cannot forward an unknown owner's keyboard/mouse
                // packets, and must not enable a subscriber that consumes them.
                // Preserve every foreign record; no mutation has occurred here.
                bool orphanFeature = baseline.Any(record => IsPurposeHook(record, RazerKeyboardHookPurpose.Combined));
                return PublishTerminal(endpoint.Profile,
                    orphanFeature ? SnapTapRuntimeState.RecoveryRequired : SnapTapRuntimeState.Unavailable,
                    SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Supervisor,
                        "GuardHooks", stage, "ExistingHooks"), orphanFeature ? 4 : 3);
            }
            stage = "SessionDisplay";
            using var display = new WindowsSessionDisplayStateSource.NativeSubscription();
            stage = "OwnershipJournal";
            Directory.CreateDirectory(Path.GetDirectoryName(journal)!);
            // Evidence left by an earlier process with this reused id must not
            // outlive the journal this process is about to own.
            File.Delete(RazerKeyboardOwnedHookEvidence.PathFor(Environment.ProcessId));
            using (var stream = new FileStream(journal, FileMode.CreateNew, FileAccess.Write, FileShare.Read,
                       4096, FileOptions.WriteThrough))
            {
                JsonSerializer.Serialize(stream, new OwnershipJournal(boot, baseline.ToArray(), features,
                    Environment.ProcessId, DateTimeOffset.UtcNow));
                stream.Flush(true);
            }
            stage = "WorkerInfrastructure";
            using var heartbeat = new EventWaitHandle(false, EventResetMode.AutoReset, HeartbeatName(Environment.ProcessId));
            using var progressWindow = new EventWaitHandle(false, EventResetMode.ManualReset, ProgressWindowName(Environment.ProcessId));
            using var startGate = new EventWaitHandle(false, EventResetMode.ManualReset, StartGateName(Environment.ProcessId));
            startGate.Reset();
            using var job = new SnapTapWorkerJob();
            using var stop = new EventWaitHandle(false, EventResetMode.ManualReset,
                SnapTapInputProcess.StopEventName(Environment.ProcessId));
            stop.Reset();
            using SnapTapWorkerProgress? progress = TryCreateProgress();
            string executable = Environment.ProcessPath!;
            var start = new ProcessStartInfo(executable)
            {
                UseShellExecute = false,
                CreateNoWindow = true,
                WindowStyle = ProcessWindowStyle.Hidden,
                WorkingDirectory = Path.GetDirectoryName(executable)!,
            };
            start.ArgumentList.Add(WorkerMode);
            start.ArgumentList.Add(Environment.ProcessId.ToString(CultureInfo.InvariantCulture));
            start.ArgumentList.Add(SnapTapInputHost.FeaturesArgument(requestedFeatures));
            var recoveryRearms = new Queue<long>();
            while (true)
            {
                Process? worker = null;
                bool clean = false;
                bool rearming = false;
                bool killIssued = false;
                try
                {
                    startGate.Reset();
                    stop.Reset();
                    heartbeat.Reset();
                    progressWindow.Reset();
                    observedWorkerFailure = null;
                    bool interrupted = false;
                    stage = "WorkerLaunch";
                    File.Delete(RazerKeyboardOwnedHookEvidence.PathFor(Environment.ProcessId));
                    progress?.Reset();
                    try
                    {
                        worker = StartWorker(start, job, shouldStop,
                            () => WaitForDisplay(() => display.DisplayOn == true, shouldStop, Thread.Sleep,
                                () => PublishStatus(endpoint.Profile, SnapTapRuntimeState.Paused, null)));
                        if (worker is null)
                        {
                            // Stopped before launch. No worker passed the gate and
                            // every earlier worker's hooks are already reconciled.
                            clean = true;
                            return 0;
                        }
                    }
                    catch (Exception exception) when (exception is System.ComponentModel.Win32Exception
                        or InvalidOperationException && !shouldStop())
                    {
                        // No worker ran, and every earlier worker's hooks are already
                        // reconciled, so only the shared budget and backoff apply.
                        DiagnosticTrace.TraceException("OpenBlade.SessionAgent.SnapTapDriverSupervisor", "LaunchWorker", exception);
                        if (AwaitRecovery(recoveryRearms, Environment.TickCount64, shouldStop, () => true, Thread.Sleep) is null)
                        {
                            rearming = true;
                            continue;
                        }
                        throw;
                    }
                    DateTimeOffset workerStartedAt = DateTimeOffset.UtcNow;
                    startGate.Set();
                    long lastHeartbeat = Environment.TickCount64;
                    bool started = false;
                    while (!worker.HasExited)
                    {
                        // Read the window flag before consuming the heartbeat. The worker
                        // signals before clearing it, so a just-finished operation is
                        // always followed by a heartbeat consumed in this same pass.
                        bool extendedWindow = progressWindow.WaitOne(0);
                        if (heartbeat.WaitOne(50))
                        {
                            lastHeartbeat = Environment.TickCount64;
                            started = true;
                        }
                        bool requestedStop = shouldStop();
                        bool timedOut = HeartbeatExpired(Environment.TickCount64 - lastHeartbeat, started, extendedWindow);
                        if (requestedStop || timedOut)
                        {
                            interrupted = true;
                            // Read the worker's step before the stop changes it.
                            string? stallContext = null;
                            if (timedOut)
                            {
                                observedWorkerFailure = HeartbeatTimeoutFailure(started);
                                stallContext = string.Create(CultureInfo.InvariantCulture,
                                    $"Started={started}; ExtendedWindow={extendedWindow}; SinceHeartbeatMs={Environment.TickCount64 - lastHeartbeat}; {progress?.Read().ToString() ?? "WorkerStage=Unavailable"}");
                            }
                            stop.Set();
                            if (!worker.WaitForExit(6000))
                            {
                                worker.Kill();
                                killIssued = true;
                                if (!ConfirmKilledWorkerExit(worker.WaitForExit, shouldStop, timedOut && !requestedStop))
                                {
                                    TraceStall(stallContext, "DidNotExit", progress);
                                    return PublishTerminal(endpoint.Profile, SnapTapRuntimeState.Failed,
                                        observedWorkerFailure ?? SnapTapDiagnosticFailure.Create(
                                            SnapTapDiagnosticFailure.Supervisor, "SuperviseWorker",
                                            "WorkerExit", "WorkerDidNotExit", started), 1);
                                }
                            }
                            TraceStall(stallContext, killIssued ? "Killed" : "Exited", progress);
                            break;
                        }
                    }
                    // Prove the exact child exited before touching global hook records.
                    if (!worker.HasExited)
                    {
                        return PublishTerminal(endpoint.Profile, SnapTapRuntimeState.Failed,
                            SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Supervisor,
                                "SuperviseWorker", "WorkerExit", "WorkerDidNotExit"), 1);
                    }
                    SnapTapRuntimeStatus? finalStatus = KeyboardDriverStatusStore.Read();
                    observedWorkerFailure ??= MatchingTerminalFailure(finalStatus, worker.Id, workerStartedAt);
                    bool cleanPause = IsCleanPause(worker.ExitCode, finalStatus, worker.Id, workerStartedAt)
                        && observedWorkerFailure is null;
                    // Not clean: the journal still latches before cleanup below.
                    bool contextPause = IsFunctionRowContextPause(worker.ExitCode, finalStatus, worker.Id, workerStartedAt);
                    if (worker.ExitCode != 0 && !cleanPause && !contextPause && observedWorkerFailure is null)
                    {
                        observedWorkerFailure = SnapTapDiagnosticFailure.Create(
                            SnapTapDiagnosticFailure.Supervisor, "SuperviseWorker",
                            "WorkerExit", worker.ExitCode == 3 ? "WorkerAdmissionUnavailable" : "UnexpectedExit",
                            processExitCode: worker.ExitCode);
                    }
                    stage = "Reconciliation";
                    string ownEvidence = RazerKeyboardOwnedHookEvidence.PathFor(Environment.ProcessId);
                    IReadOnlyList<byte[]> workerOwned =
                        RazerKeyboardOwnedHookEvidence.Read(Environment.ProcessId, worker.Id, workerStartedAt, purpose);
                    if (!(worker.ExitCode is 0 or 3 || cleanPause))
                    {
                        // An uncertain exit always latches. Mark it before cleanup so a kill
                        // during cleanup cannot look like a terminated owner.
                        MarkJournalLatched(journal, ownEvidence);
                    }
                    // The evidence shrinks before each clear: if this supervisor dies during
                    // its own cleanup, a later start can finish it without replaying a clear.
                    if (!TryReconcileHooks(guardian, baseline,
                        pending => reconciliationMayHaveSubmitted = pending, out string? cleanupReason, purpose,
                        workerOwned, RazerKeyboardOwnedHookEvidence.Recorder(ownEvidence, worker.Id)))
                    {
                        return PublishTerminal(endpoint.Profile, SnapTapRuntimeState.Failed,
                            SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Supervisor,
                                "ReconcileHooks", stage, cleanupReason!, true,
                                observedWorkerFailure ?? (contextPause ? finalStatus!.Failure : null)), 1);
                    }
                    clean = worker.ExitCode is 0 or 3 || cleanPause;
                    if (clean)
                    {
                        // Verified cleanup after a clean exit leaves nothing to recover.
                        File.Delete(ownEvidence);
                    }
                    if (cleanPause)
                    {
                        Trace.TraceInformation("SnapTap clean pause reconciled; waiting to rearm: {0}", finalStatus?.Failure);
                        if (interrupted || shouldStop())
                        {
                            return 0;
                        }
                        // Keep the original baseline and durable journal across workers.
                        // A new process must pass fresh admission, input-desktop and all-release gates.
                        clean = false;
                        rearming = true;
                        continue;
                    }
                    DiagnosticFailure? workerReported = contextPause ? finalStatus!.Failure
                        : MatchingWorkerFailure(finalStatus, worker.Id, workerStartedAt);
                    if (contextPause)
                    {
                        Trace.TraceWarning("SnapTap function-row context failed: {0}", workerReported);
                        // Keep an observed stall as the cause; the worker's own reason stays in the context.
                        observedWorkerFailure ??= workerReported;
                    }
                    // Every worker exit that reaches this point is proven: the process is gone,
                    // so none of its requests is still in flight, and reconciliation has cleared
                    // and read back exactly the hooks it evidenced. What can stay uncertain is
                    // only a key it may have sent as pressed. Rearm without the user once Windows
                    // reports no key or button down, within the bounded recovery budget, whatever
                    // ended the worker: a stall at startup or in the input loop, a kill, a lost
                    // final status, a function-row context failure, a fault or an admission miss.
                    string? recovery = null;
                    if (!shouldStop())
                    {
                        if (worker.ExitCode == 0 && observedWorkerFailure is null)
                        {
                            // Only the worker's own stop condition, an inactive console session,
                            // ends it with exit 0 unasked. Recovery waits for the session.
                            observedWorkerFailure = SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Supervisor,
                                "SuperviseWorker", "WorkerExit", "UnrequestedExit", processExitCode: 0);
                        }
                        // Every exit has a cause by now: the exit-code check after the worker
                        // exited, the context pause, or the unrequested-exit record above.
                        Trace.TraceInformation("SnapTap worker exit reconciled; recovering: {0}",
                            WithWorkerSummary(observedWorkerFailure!, workerReported));
                        PublishStatus(endpoint.Profile, SnapTapRuntimeState.Starting, null);
                        bool uncertainOutput = observedWorkerFailure!.MayHaveSubmitted || workerReported?.MayHaveSubmitted == true;
                        recovery = AwaitRecovery(recoveryRearms, Environment.TickCount64, shouldStop,
                            () => display.DisplayOn == true && WindowsRazerSnapTapDriverDiscovery.HasActiveConsoleSession()
                                && SnapTapDriverLoop.AllReleased(),
                            Thread.Sleep, uncertainOutput ? UncertainOutputQuietMilliseconds : 0,
                            () => PublishStatus(endpoint.Profile, SnapTapRuntimeState.WaitingForRelease, null));
                        if (recovery is null)
                        {
                            if (ClearJournalLatch(journal))
                            {
                                // The next launch deletes this supervisor's evidence file before it starts.
                                Trace.TraceInformation("SnapTap worker exit recovered; rearming.");
                                clean = false;
                                rearming = true;
                                continue;
                            }
                            recovery = "JournalUnavailable";
                        }
                    }
                    if (shouldStop())
                    {
                        switch (DecideStop(clean, worker.ExitCode, observedWorkerFailure, workerReported,
                            IsCleanPause(worker.ExitCode, finalStatus, worker.Id, workerStartedAt),
                            !clean && SnapTapDriverLoop.AllReleased()))
                        {
                            case StopOutcome.Close:
                                clean = true;
                                File.Delete(ownEvidence);
                                return 0;
                            case StopOutcome.Latch:
                                recovery ??= "Stopped";
                                break;
                        }
                    }
                    if (recovery is not null)
                    {
                        Trace.TraceWarning("SnapTap worker recovery refused: Recovery={0}", recovery);
                    }
                    int exitCode = clean ? worker.ExitCode : 4;
                    if (!clean)
                    {
                        DiagnosticFailure cleanupFailure = RecoveryRequiredFailure(stage, observedWorkerFailure,
                            worker.ExitCode, workerReported, recovery);
                        return PublishTerminal(endpoint.Profile, SnapTapRuntimeState.RecoveryRequired,
                            cleanupFailure, exitCode);
                    }
                    if (observedWorkerFailure is not null)
                    {
                        return PublishTerminal(endpoint.Profile,
                            exitCode == 3 ? SnapTapRuntimeState.Unavailable : SnapTapRuntimeState.Failed,
                            WithRecovery(WithWorkerSummary(observedWorkerFailure, workerReported), recovery), exitCode);
                    }
                    return exitCode;
                }
                finally
                {
                    try
                    {
                        // Exceptions in admission, enumeration or recovery must also close
                        // the mutator. Do not leave it alive behind a failed supervisor.
                        if (worker is not null)
                        {
                            if (!killIssued && !worker.HasExited)
                            {
                                stop.Set();
                                if (!worker.WaitForExit(6000))
                                {
                                    worker.Kill();
                                    worker.WaitForExit(1500);
                                }
                            }
                            worker.Dispose();
                        }
                    }
                    finally
                    {
                        if (clean)
                        {
                            File.Delete(journal);
                            File.Delete(RazerKeyboardOwnedHookEvidence.PathFor(Environment.ProcessId));
                        }
                        else if (!rearming)
                        {
                            // This supervisor is leaving its journal for explicit recovery.
                            // Mark that decision so a later start cannot mistake it for an
                            // owner that was terminated before reaching this point.
                            MarkJournalLatched(journal, RazerKeyboardOwnedHookEvidence.PathFor(Environment.ProcessId));
                        }
                    }
                }
            }
        }
        catch (Exception exception)
        {
            DiagnosticFailure failure = SnapTapDiagnosticFailure.FromException(
                SnapTapDiagnosticFailure.Supervisor, "Run", stage, "UnexpectedFailure",
                exception, reconciliationMayHaveSubmitted
                    || observedWorkerFailure?.MayHaveSubmitted == true,
                observedWorkerFailure);
            return PublishTerminal(endpoint?.Profile, SnapTapRuntimeState.Failed, failure, 1);
        }
    }

    // An automatic resume can arrive in Modern Standby with the screen still
    // off. Wait outside the worker watchdog and recovery budget. Display-off
    // alone never tears down a working subscription.
    internal static bool WaitForDisplay(Func<bool> displayOn, Func<bool> shouldStop, Action<int> sleep, Action paused)
    {
        if (!displayOn())
        {
            paused();
            while (!shouldStop() && !displayOn())
            {
                sleep(250);
            }
        }
        return !shouldStop();
    }

    // A killed worker can still be finishing a write-through ownership record.
    // Use the old finally wait here, where proof of exit still leads to verified
    // cleanup. Never spend this extra time on a requested shutdown.
    internal static bool ConfirmKilledWorkerExit(Func<int, bool> waitForExit, Func<bool> shouldStop, bool stalled)
    {
        if (waitForExit(1500)) { return true; }
        if (stalled)
        {
            for (int waited = 0; waited < 6000 && !shouldStop(); waited += 250)
            {
                if (waitForExit(250)) { return true; }
            }
        }
        return false;
    }

    // Two worker pauses are clean: an input-desktop loss in the input loop, as at the lock
    // screen, and a hook or subscription enable refused before submission during hook setup.
    // Neither leaves output uncertain: the desktop pause may follow drained function keys,
    // but only after they were released and nothing the worker delivered is still down
    // (CanTakeDesktopPause). A focus loss on this desktop does not end the worker; it only
    // turns SnapTap priority off (SnapTapDriverLoop.ShouldSuspendPriority).
    internal static bool IsCleanPause(
        int exitCode, SnapTapRuntimeStatus? status, int processId, DateTimeOffset startedAt) =>
        exitCode == SnapTapDriverLoop.CleanPauseExitCode
        && status is { State: SnapTapRuntimeState.Paused, Failure: { } failure }
        && status.ProcessId == processId && status.UpdatedAt >= startedAt
        && failure is
        {
            Component: SnapTapDiagnosticFailure.Worker,
            Operation: "Run",
            MayHaveSubmitted: false,
            Cause: null,
            Related: null,
        }
        && failure is { Stage: "InputLoop", Reason: "InputDesktopUnavailable" }
            or { Stage: "HookSetup", Reason: "SubscriptionDeferred" };

    // The worker's own pause after a function-row context failure with certain output
    // (SnapTapDriverLoop.CanPauseForFunctionRowContext). Only its dedicated exit with
    // its own fresh, unambiguous Paused status qualifies.
    internal static bool IsFunctionRowContextPause(
        int exitCode, SnapTapRuntimeStatus? status, int processId, DateTimeOffset startedAt) =>
        exitCode == SnapTapDriverLoop.FunctionRowContextPauseExitCode
        && status is { State: SnapTapRuntimeState.Paused, Failure: { } failure }
        && status.ProcessId == processId && status.UpdatedAt >= startedAt
        && failure is
        {
            Component: SnapTapDiagnosticFailure.Worker,
            Operation: "Run",
            Stage: "InputLoop",
            Reason: "FunctionRowContextFailed",
            MayHaveSubmitted: false,
            Cause: null,
            Related: null,
        };

    // Stall diagnostics never decide recovery.
    private static void TraceStall(string? stallContext, string outcome, SnapTapWorkerProgress? progress)
    {
        if (stallContext is null) { return; }
        Trace.TraceWarning("SnapTap worker heartbeat timeout: {0}; Outcome={1}; AtExit {2}", stallContext, outcome,
            progress?.Read().ToString() ?? "WorkerStage=Unavailable");
    }

    private static SnapTapWorkerProgress? TryCreateProgress()
    {
        try
        {
            return SnapTapWorkerProgress.Create(Environment.ProcessId);
        }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
        {
            DiagnosticTrace.TraceException("OpenBlade.SessionAgent.SnapTapDriverSupervisor", "CreateWorkerProgress", exception);
            return null;
        }
    }

    internal static DiagnosticFailure HeartbeatTimeoutFailure(bool started) => SnapTapDiagnosticFailure.Create(
        SnapTapDiagnosticFailure.Supervisor, "SuperviseWorker",
        started ? "InputLoop" : "WorkerStartup", "HeartbeatTimeout", started);

    // Bounds automatic recovery so a worker that keeps failing still latches a visible
    // failure instead of restarting indefinitely. Failures cluster around one system
    // stall (an input-loop timeout, then a replacement that cannot start in time), so
    // the budget leaves room for several, and each attempt waits longer than the last.
    internal const int RecoveryRearmLimit = 5;
    internal const long RecoveryRearmWindowMilliseconds = 10 * 60 * 1000;
    internal const int RecoveryDelayCapMilliseconds = 16000;

    internal static bool TryAdmitRecoveryRearm(Queue<long> recent, long now)
    {
        while (recent.Count != 0 && now - recent.Peek() >= RecoveryRearmWindowMilliseconds)
        {
            recent.Dequeue();
        }
        if (recent.Count >= RecoveryRearmLimit)
        {
            return false;
        }
        recent.Enqueue(now);
        return true;
    }

    // 1 s before the first rearm in the window, doubling up to the cap.
    internal static int RecoveryDelayMilliseconds(int attempt) =>
        Math.Min(1000 << Math.Clamp(attempt - 1, 0, 4), RecoveryDelayCapMilliseconds);

    // Returns null when the next worker may start, otherwise why it may not. After the
    // backoff it waits, without a time limit, until ready() reports an active console
    // session and no key or button down: no OpenBlade hook exists meanwhile, so the
    // keyboard works normally, and a key left pressed clears when the user presses it.
    // waiting runs once, when the backoff is over but input is not yet ready.
    internal static string? AwaitRecovery(Queue<long> recent, long now, Func<bool> shouldStop, Func<bool> ready,
        Action<int> sleep, int minimumDelayMilliseconds = 0, Action? waiting = null)
    {
        if (!TryAdmitRecoveryRearm(recent, now))
        {
            return "BudgetExhausted";
        }
        const int Poll = 50;
        int delay = Math.Max(RecoveryDelayMilliseconds(recent.Count), minimumDelayMilliseconds);
        for (int waited = 0; waited < delay; waited += Poll)
        {
            if (shouldStop()) { return "Stopped"; }
            sleep(Poll);
        }
        bool announced = false;
        while (!shouldStop())
        {
            if (ready()) { return null; }
            if (!announced)
            {
                announced = true;
                waiting?.Invoke();
            }
            sleep(Poll);
        }
        return "Stopped";
    }

    // After a worker that may have submitted output, wait at least this long before the
    // released-input check, so any key event already queued behind it lands first.
    internal const int UncertainOutputQuietMilliseconds = 5000;

    internal enum StopOutcome { Close, Report, Latch }

    // A stop after verified reconciliation. Close: close the journal and report nothing.
    // Report: publish the worker's failure; the journal closes because the exit was clean.
    // Latch: an uncertain exit with a key or button still down, or off this desktop.
    internal static StopOutcome DecideStop(bool clean, int exitCode, DiagnosticFailure? observed,
        DiagnosticFailure? workerReported, bool cleanPauseStatus, bool released)
    {
        if (!clean)
        {
            // A clean-pause exit with its own fresh Paused status is certain even after a
            // stall made the supervisor mark it uncertain.
            return cleanPauseStatus || released ? StopOutcome.Close : StopOutcome.Latch;
        }
        if (exitCode == 3) { return StopOutcome.Report; }
        return observed is null
            || (observed.Component == SnapTapDiagnosticFailure.Supervisor
                && observed.Reason is "HeartbeatTimeout" or "UnrequestedExit" && workerReported is null)
            ? StopOutcome.Close : StopOutcome.Report;
    }

    // A starved system can fail process creation or job assignment, as in the stalls that
    // end workers. The child waits on the start gate before any other work, so one that
    // started but could not be contained is ended before it can act.
    internal const int LaunchAttempts = 3;

    private static Process? StartWorker(ProcessStartInfo start, SnapTapWorkerJob job, Func<bool> shouldStop,
        Func<bool> waitForDisplay)
    {
        for (int attempt = 1; ; attempt++)
        {
            // The session can go dark during the retry backoff too.
            if (!waitForDisplay()) { return null; }
            Process? child = null;
            try
            {
                child = Process.Start(start) ?? throw new InvalidOperationException("The keyboard worker could not start.");
                job.Assign(child);
                return child;
            }
            catch (Exception exception) when (exception is System.ComponentModel.Win32Exception or InvalidOperationException)
            {
                if (child is not null)
                {
                    try
                    {
                        child.Kill();
                        child.WaitForExit(1500);
                    }
                    catch (Exception killFailure) when (killFailure is System.ComponentModel.Win32Exception
                        or InvalidOperationException or NotSupportedException)
                    {
                        DiagnosticTrace.TraceException("OpenBlade.SessionAgent.SnapTapDriverSupervisor", "EndUncontainedWorker", killFailure);
                    }
                    child.Dispose();
                }
                if (attempt >= LaunchAttempts || shouldStop()) { throw; }
                DiagnosticTrace.TraceException("OpenBlade.SessionAgent.SnapTapDriverSupervisor", "StartWorker", exception);
                Thread.Sleep(1000);
            }
        }
    }

    // A refusal reason goes first so LimitDetails never cuts it.
    internal static DiagnosticFailure WithRecovery(DiagnosticFailure failure, string? recovery) =>
        recovery is null ? failure
            : (failure with { Context = $"Recovery={recovery}" + (failure.Context is null ? "" : "; " + failure.Context) }).LimitDetails();

    // A supervisor-observed cause, such as a heartbeat timeout, hides why the
    // worker itself exited; keep both for diagnostics.
    internal static DiagnosticFailure RecoveryRequiredFailure(
        string stage, DiagnosticFailure? observedWorkerFailure, int workerExitCode, DiagnosticFailure? workerReported,
        string? recovery = null) =>
        (SnapTapDiagnosticFailure.Create(
            SnapTapDiagnosticFailure.Supervisor, "ReconcileHooks", stage, "RecoveryRequired",
            observedWorkerFailure?.MayHaveSubmitted == true, observedWorkerFailure,
            processExitCode: workerExitCode) with
        {
            // The refusal reason goes first so LimitDetails never cuts it.
            Context = (recovery is null ? "" : $"Recovery={recovery}; ") + WorkerSummary(workerReported),
        }).LimitDetails();

    // The worker has no log and the supervisor's terminal status replaces the worker's,
    // so keep its reason and exception type names (never messages) ahead of its own
    // context, which LimitDetails may cut. The native error is the first in its cause chain.
    internal static string WorkerSummary(DiagnosticFailure? workerReported) =>
        $"WorkerReason={workerReported?.Reason ?? "None"}; "
        + $"WorkerStage={workerReported?.Stage ?? "None"}; "
        + $"WorkerException={workerReported?.ExceptionType ?? "None"}; "
        + $"WorkerInnerException={workerReported?.Cause?.ExceptionType ?? "None"}; "
        + $"WorkerNativeError={FirstNativeError(workerReported)?.ToString(CultureInfo.InvariantCulture) ?? "None"}; "
        + $"WorkerMayHaveSubmitted={(workerReported is null ? "None" : workerReported.MayHaveSubmitted ? "True" : "False")}; "
        + $"WorkerContext={workerReported?.Context ?? "None"}";

    private static int? FirstNativeError(DiagnosticFailure? failure)
    {
        for (int depth = 0; failure is not null && depth < 8; depth++, failure = failure.Cause)
        {
            if (failure.NativeErrorCode is { } code) { return code; }
        }
        return null;
    }

    // A supervisor-observed failure published after a worker exit that needs no recovery,
    // such as a heartbeat timeout followed by the worker's own exit 0 with Failed, would
    // otherwise hide the worker's reason. An observed failure that is the worker's own
    // already carries it.
    internal static DiagnosticFailure WithWorkerSummary(DiagnosticFailure observed, DiagnosticFailure? workerReported) =>
        observed.Component != SnapTapDiagnosticFailure.Supervisor || workerReported is null || observed.Context is not null
            ? observed
            : (observed with { Context = WorkerSummary(workerReported) }).LimitDetails();

    internal static bool TryReconcileHooks(
        IRazerSnapTapHookTransport guardian,
        IReadOnlyList<byte[]> baseline,
        Action<bool> setSubmissionPending,
        out string? failureReason,
        RazerKeyboardHookPurpose purpose = RazerKeyboardHookPurpose.SnapTap,
        IReadOnlyList<byte[]>? confirmedOwned = null,
        Action<IReadOnlyList<byte[]>>? recordRemaining = null)
    {
        using var mutation = RazerKeyboardHookMutationGate.Enter();
        failureReason = null;
        IReadOnlyList<byte[]> hooks = guardian.ReadHooks();
        if (baseline.Any(record => IsPurposeHook(record, purpose))
            || !SameUnownedHooks(baseline, hooks, purpose)
            || RazerSnapTapDriverProtocol.ScanCodes(purpose).Any(scan =>
                hooks.Count(record => record.AsSpan().SequenceEqual(
                    RazerSnapTapDriverProtocol.EncodeHook(scan, purpose))) > 1)
            || (confirmedOwned is not null && hooks.Where(record => IsPurposeHook(record, purpose))
                .Any(record => !confirmedOwned.Any(owned => owned.AsSpan().SequenceEqual(record)))))
        {
            failureReason = "HookOwnershipChanged";
            return false;
        }
        // Preserve the independently observed current disjoint feature records,
        // which may have changed since our own session started. During this
        // bounded transaction, every unrelated byte must remain unchanged.
        IReadOnlyList<byte[]> currentUnowned = hooks.Where(record => !IsPurposeHook(record, purpose)).ToArray();
        var remaining = hooks.Where(record => IsPurposeHook(record, purpose)).ToList();
        foreach (ushort scan in RazerSnapTapDriverProtocol.ScanCodes(purpose))
        {
            byte[] owned = RazerSnapTapDriverProtocol.EncodeHook(scan, purpose);
            if (hooks.Any(record => record.AsSpan().SequenceEqual(owned)))
            {
                // Before each submission, durable evidence shrinks to the hooks still
                // to clear, without this one: a process ended mid-cleanup stays
                // recoverable, and an in-flight clear is never replayed.
                remaining.RemoveAll(record => record.AsSpan().SequenceEqual(owned));
                recordRemaining?.Invoke(remaining.ToArray());
                // The caller must prove child exit before this independent read/clear.
                // Never synthesize a guessed key release or reset the driver.
                setSubmissionPending(true);
                guardian.ClearHook(RazerSnapTapDriverProtocol.EncodeClearHook(scan, purpose));
                hooks = guardian.ReadHooks();
                setSubmissionPending(false);
                if (hooks.Any(record => record.AsSpan().SequenceEqual(owned))
                    || !SameRecords(currentUnowned, hooks.Where(record => !IsCanonical(record, purpose)))
                    || hooks.Any(record => IsPurposeHook(record, purpose) && !IsCanonical(record, purpose)))
                {
                    failureReason = "HookCleanupUnconfirmed";
                    return false;
                }
            }
        }
        if (!SameRecords(currentUnowned, hooks))
        {
            failureReason = "RecoveryRequired";
            return false;
        }
        return true;
    }

    // Diagnostics and the stop decision treat any failure this worker published, terminal
    // or not, as its own claim, except the two fixed clean-pause failures IsCleanPause admits.
    internal static DiagnosticFailure? MatchingWorkerFailure(
        SnapTapRuntimeStatus? status, int processId, DateTimeOffset startedAt) =>
        MatchingTerminalFailure(status, processId, startedAt)
        ?? (status is { Failure: { } failure } && status.ProcessId == processId && status.UpdatedAt >= startedAt
            && !IsCleanPause(SnapTapDriverLoop.CleanPauseExitCode, status, processId, startedAt) ? failure : null);

    internal static DiagnosticFailure? MatchingTerminalFailure(
        SnapTapRuntimeStatus? status,
        int processId,
        DateTimeOffset startedAt) => status is not null
            && status.ProcessId == processId
            && status.UpdatedAt >= startedAt
            && SnapTapStatusStore.IsTerminalState(status.State)
                ? status.Failure : null;

    private static int PublishTerminal(
        RazerSnapTapDriverProfile? profile,
        SnapTapRuntimeState state,
        DiagnosticFailure failure,
        int exitCode)
    {
        TraceTerminalFailure(failure, exitCode);
        PublishStatus(profile, state, failure);
        return exitCode;
    }

    private static void PublishStatus(RazerSnapTapDriverProfile? profile, SnapTapRuntimeState state, DiagnosticFailure? failure)
    {
        try
        {
            KeyboardDriverStatusStore.Write(new(
                state,
                DateTimeOffset.UtcNow,
                Environment.ProcessId,
                profile?.ProductName,
                profile is { PhysicallyValidated: false },
                failure));
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.SessionAgent.SnapTapDriverSupervisor",
                "PublishStatus",
                exception);
        }
    }

    private static void TraceTerminalFailure(DiagnosticFailure failure, int exitCode)
        => Trace.TraceWarning(
            "SnapTap terminal failure: {0}",
            failure with { ProcessExitCode = failure.ProcessExitCode ?? exitCode });

    private static SnapTapRuntimeState AdmissionState(int exitCode) => exitCode switch
    {
        4 => SnapTapRuntimeState.RecoveryRequired,
        5 => SnapTapRuntimeState.DriverMissing,
        6 => SnapTapRuntimeState.UnsupportedModel,
        7 => SnapTapRuntimeState.ManualDriverSetupRequired,
        _ => SnapTapRuntimeState.Unavailable,
    };

    internal static bool CanDiscardJournal(string? previousBoot, string currentBoot, IReadOnlyList<byte[]> hooks) =>
        DriverOwnershipJournalReader.IsLaterBoot(previousBoot, currentBoot)
        && !hooks.Any(record => IsPurposeHook(record, RazerKeyboardHookPurpose.Combined));

    // The residual risk is a key an earlier worker sent as pressed that Windows does
    // not report as down; the user accepts it by explicitly retrying.
    internal static bool CanRetrySameBootJournal(bool retryRequested, string? previousBoot, string currentBoot,
        IReadOnlyList<byte[]> hooks, bool inputReleased) =>
        retryRequested && inputReleased
        && string.Equals(previousBoot, currentBoot, StringComparison.Ordinal)
        && !hooks.Any(record => IsPurposeHook(record, RazerKeyboardHookPurpose.Combined));

    internal static bool WaitForReleasedInput(Func<bool> released, Func<bool> shouldStop, int budgetMilliseconds)
    {
        long started = Environment.TickCount64;
        while (!shouldStop())
        {
            if (released()) { return true; }
            if (Environment.TickCount64 - started >= budgetMilliseconds) { return false; }
            Thread.Sleep(50);
        }
        return false;
    }

    internal static bool CanStartWithHooks(IReadOnlyList<byte[]> hooks) => hooks.Count == 0;

    internal static KeyboardDriverFeatures AdmitFeatures(KeyboardDriverFeatures features, RazerSnapTapDriverProfile profile)
    {
        if (features.HasFlag(KeyboardDriverFeatures.FunctionRow) && profile.ProductId is not ("02E0" or "02C6" or "02A0"))
        {
            FunctionRowBackendStatusStore.Write(new(SnapTapRuntimeState.UnsupportedModel, DateTimeOffset.UtcNow,
                Environment.ProcessId, profile.ProductName, true,
                SnapTapDiagnosticFailure.Create("FunctionRowDriver", "Admission", "Model", "UnsupportedModel"))
            { Backend = KeyboardInputBackend.RazerDriver });
            return features & ~KeyboardDriverFeatures.FunctionRow;
        }
        return features;
    }

    internal static int AdmissionExitCode(RazerSnapTapAdmissionFailure failure) => failure switch
    {
        RazerSnapTapAdmissionFailure.None => 0,
        RazerSnapTapAdmissionFailure.DriverMissing => 5,
        RazerSnapTapAdmissionFailure.UnsupportedModel => 6,
        RazerSnapTapAdmissionFailure.ManualDriverSetupRequired => 7,
        _ => 3,
    };

    internal static string ReadBootIdentity()
    {
        using var query = new ManagementObjectSearcher("SELECT LastBootUpTime FROM Win32_OperatingSystem");
        query.Options.Timeout = TimeSpan.FromSeconds(2);
        using ManagementObjectCollection results = query.Get();
        foreach (ManagementBaseObject result in results)
        {
            using (result)
            {
                if (result["LastBootUpTime"] is string value && !string.IsNullOrWhiteSpace(value))
                {
                    return ManagementDateTimeConverter.ToDateTime(value).ToUniversalTime().ToString("O", CultureInfo.InvariantCulture);
                }
            }
        }
        throw new InvalidOperationException("Windows boot identity is unavailable.");
    }

    // SupervisorProcessId and CreatedAt identify the writer; journals from earlier
    // builds lack them and keep the explicit-retry-only behavior. Latched records a
    // supervisor that deliberately left the journal for explicit recovery.
    internal sealed record OwnershipJournal(string BootIdentity, byte[][] BaselineHooks,
        KeyboardDriverFeatures Features = KeyboardDriverFeatures.SnapTap,
        int? SupervisorProcessId = null, DateTimeOffset? CreatedAt = null, bool Latched = false);

    // A same-boot, unlatched journal whose supervisor no longer runs was left by an
    // owner terminated before its own reconciliation. Its hooks come only from that
    // owner's worker evidence; none is needed when no OpenBlade hook remains, and the
    // caller's reconciliation refuses any OpenBlade hook the evidence does not name.
    internal static bool TryReadTerminatedOwner(OwnershipJournal previous, out string? evidencePath,
        out IReadOnlyList<byte[]>? hooks, out int workerId) => TryReadTerminatedOwner(previous, Environment.ProcessId,
            IsLiveSince, RazerKeyboardOwnedHookEvidence.PathFor, out evidencePath, out hooks, out workerId);

    internal static bool TryReadTerminatedOwner(OwnershipJournal previous, int currentProcessId,
        Func<int, DateTimeOffset, bool> isLiveSince, Func<int, string> evidencePathFor,
        out string? evidencePath, out IReadOnlyList<byte[]>? hooks, out int workerId)
    {
        evidencePath = null;
        hooks = null;
        workerId = 0;
        if (previous.Latched || previous.SupervisorProcessId is not int owner || owner <= 0
            || owner == currentProcessId || previous.CreatedAt is not DateTimeOffset createdAt
            || isLiveSince(owner, createdAt))
        {
            return false;
        }
        string path = evidencePathFor(owner);
        RazerKeyboardOwnedHookEvidence.Evidence? evidence;
        try
        {
            evidence = RazerKeyboardOwnedHookEvidence.ReadTerminatedOwner(path, createdAt,
                RazerKeyboardHookScope.Purpose(previous.Features));
        }
        catch (Exception exception) when (exception is IOException or InvalidDataException or JsonException
            or UnauthorizedAccessException or ArgumentException)
        {
            DiagnosticTrace.TraceException("OpenBlade.SessionAgent.SnapTapDriverSupervisor",
                "ReadTerminatedOwnerEvidence", exception);
            return false;
        }
        if (evidence is not null && isLiveSince(evidence.ProcessId, evidence.UpdatedAt))
        {
            return false;
        }
        evidencePath = path;
        hooks = evidence?.Hooks ?? [];
        workerId = evidence?.ProcessId ?? 0;
        return true;
    }

    // True when a running process with this id started no later than notAfter, so it
    // may be the recorded owner. A later start is a reused id. An unreadable process
    // cannot be ruled out.
    internal static bool IsLiveSince(int processId, DateTimeOffset notAfter)
    {
        Process process;
        try { process = Process.GetProcessById(processId); }
        catch (ArgumentException) { return false; }
        using (process)
        {
            try { return !process.HasExited && process.StartTime.ToUniversalTime() <= notAfter.UtcDateTime; }
            catch (InvalidOperationException) { return false; }
            catch (System.ComponentModel.Win32Exception) { return true; }
        }
    }

    internal const int LatchMarkAttempts = 3;

    // Marks the journal latched. A concurrent reader or I/O error can block the
    // replace, so it retries briefly and then fails closed: a refusal marker in the
    // owner's evidence path makes a later start treat the journal as not terminated.
    internal static bool MarkJournalLatched(string path, string evidencePath)
    {
        if (TryWriteJournalLatch(path, latched: true, "MarkJournalLatched")) { return true; }
        try { RazerKeyboardOwnedHookEvidence.WriteRefusal(evidencePath); }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
        {
            DiagnosticTrace.TraceException("OpenBlade.SessionAgent.SnapTapDriverSupervisor",
                "WriteLatchRefusal", exception);
            // Last resort: without evidence, any remaining OpenBlade hook still refuses.
            try { File.Delete(evidencePath + ".tmp"); File.Delete(evidencePath); }
            catch (Exception deleteException) when (deleteException is IOException or UnauthorizedAccessException)
            {
                DiagnosticTrace.TraceException("OpenBlade.SessionAgent.SnapTapDriverSupervisor",
                    "DeleteLatchEvidence", deleteException);
            }
        }
        return false;
    }

    // Reopens a journal this supervisor latched before an uncertain cleanup that then
    // passed every resume check. Failure leaves it latched, so the caller stays latched.
    internal static bool ClearJournalLatch(string path) =>
        TryWriteJournalLatch(path, latched: false, "ClearJournalLatch");

    private static bool TryWriteJournalLatch(string path, bool latched, string operation)
    {
        Exception? last = null;
        for (int attempt = 0; attempt < LatchMarkAttempts; attempt++)
        {
            try
            {
                OwnershipJournal? journal = DriverOwnershipJournalReader.Read(path);
                if (journal is null) { return latched; }
                if (journal.Latched == latched) { return true; }
                string temporary = path + ".tmp";
                using (var stream = new FileStream(temporary, FileMode.Create, FileAccess.Write, FileShare.None,
                           4096, FileOptions.WriteThrough))
                {
                    JsonSerializer.Serialize(stream, journal with { Latched = latched });
                    stream.Flush(true);
                }
                File.Move(temporary, path, overwrite: true);
                return true;
            }
            catch (Exception exception) when (exception is IOException or InvalidDataException or JsonException
                or UnauthorizedAccessException)
            {
                last = exception;
                if (attempt + 1 < LatchMarkAttempts) { Thread.Sleep(50); }
            }
        }
        DiagnosticTrace.TraceException("OpenBlade.SessionAgent.SnapTapDriverSupervisor", operation, last!);
        try { File.Delete(path + ".tmp"); }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException) { }
        return false;
    }

    internal static bool IsValidOwnershipJournalScope(string fileName, KeyboardDriverFeatures features) => fileName switch
    {
        "snaptap-driver-ownership.json" => features is KeyboardDriverFeatures.SnapTap
            or (KeyboardDriverFeatures.SnapTap | KeyboardDriverFeatures.FunctionRow),
        "function-row-driver-ownership.json" => features == KeyboardDriverFeatures.FunctionRow,
        _ => false,
    };

    private static bool IsAdHook(byte[] record) =>
        RazerSnapTapDriverProtocol.TryDecodeHook(record, record.Length, out var hook)
        && hook is not null && RazerSnapTapDriverProtocol.IsAdHook(hook);

    internal static bool SameUnownedHooks(IReadOnlyList<byte[]> baseline, IReadOnlyList<byte[]> current,
        RazerKeyboardHookPurpose purpose = RazerKeyboardHookPurpose.SnapTap)
    {
        RazerKeyboardHookPurpose other = purpose == RazerKeyboardHookPurpose.SnapTap
            ? RazerKeyboardHookPurpose.FunctionRow : RazerKeyboardHookPurpose.SnapTap;
        return SameRecords(baseline.Where(record => !IsCanonical(record, other)),
            current.Where(record => !IsCanonical(record, purpose) && !IsCanonical(record, other)));
    }

    private static bool SameRecords(IEnumerable<byte[]> baseline, IEnumerable<byte[]> current)
    {
        var remaining = current.ToList();
        foreach (byte[] record in baseline)
        {
            int index = remaining.FindIndex(candidate => candidate.AsSpan().SequenceEqual(record));
            if (index < 0)
            {
                return false;
            }
            remaining.RemoveAt(index);
        }
        return remaining.Count == 0;
    }

    private static bool IsCanonical(byte[] record, RazerKeyboardHookPurpose purpose) =>
        RazerSnapTapDriverProtocol.TryDecodeHook(record, record.Length, out var hook)
        && hook is not null && RazerSnapTapDriverProtocol.IsOwnedHook(hook, purpose);

    private static bool IsPurposeHook(byte[] record, RazerKeyboardHookPurpose purpose) =>
        RazerSnapTapDriverProtocol.TryDecodeHook(record, record.Length, out var hook)
        && hook is not null && RazerSnapTapDriverProtocol.IsPurposeHook(hook, purpose);
}
