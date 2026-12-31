using System.ComponentModel;
using System.Diagnostics;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;

namespace OpenBlade.Setup;

// What this reads and changes on the computer, apart from its own request.
internal sealed record SetupRecordsAsideParts(
    SetupPaths Paths,
    SetAsideServiceSwitch Service,
    ISetupServiceControl ServiceControl,
    ISetupProcessOperations Processes,
    ISetupGuardianQuiescenceGuard Guardian,
    ISetupRestartSigns Restart,
    // Setup's reader of the native store, and of any other folder of OpenBlade.
    Func<WindowsNativeEpochFiles> OpenStore,
    Func<string, WindowsNativeEpochFiles> OpenFolder,
    // Creates OpenBlade's own folder, or gives it its rights again.
    Func<CancellationToken, Task> ProtectMachineData,
    // Asks every Tray and Session Agent of this installation to end, also those
    // of a native version, and waits for that.
    Func<CancellationToken, Task> EndTrayAndAgent,
    // Every version that Windows has registered for OpenBlade.
    Func<IEnumerable<string>> RegisteredVersions,
    // The keys of released packages, or null in a Setup that has none.
    INativePackageAuthenticator? ReleaseTrust,
    // The graphical installer's page.
    ISetupProgressReporter Progress,
    string OwnVersion,
    TimeProvider Clock);

// This run did not set the records aside. Its message is a complete next step.
// MayPass: the same request can still succeed later.
internal sealed class SetupRecordsAsideException(string message, bool mayPass = false, Exception? cause = null) : InvalidOperationException(message, cause)
{
    internal bool MayPass { get; } = mayPass;
}

// How far the user's request to move damaged records is, for the page that
// offers the next step. The graphical installer knows these names.
internal enum SetupRecordsState { NotAsked, WaitsForRestart, Restarted }

// Sets damaged records aside in two steps with a restart between them. Each step
// starts with a question to the user. WindowsNativeSetAside moves the records;
// this decides whether it may, and keeps OpenBlade off meanwhile.
//
// 1. The request is saved and marked, and the Service is turned off.
// 2. After the restart, everything is asked again and the records move. From
//    then on the first note in the store is the user's yes, and any later Setup
//    run finishes the move.
//
// Every change can stop between two of its parts, and the next run goes on from
// there or takes the request back.
internal sealed class SetupRecordsAside(SetupRecordsAsideParts parts)
{
    internal const int RestartNeeded = 3010, AnswerNeeded = 4, Cancelled = 1223;
    internal const string ServiceConfigurationName = "removed-service.txt";
    // Every program of OpenBlade that can use the laptop or its records.
    private static readonly string[] Programs = [.. NativePackageRecipe.KnownImages.Select(image => Path.GetFileNameWithoutExtension(image.File))
        .Append("OpenBlade.Tray").Append(SetupGuardianQuiescenceGuard.ProcessName).Distinct(StringComparer.OrdinalIgnoreCase)];
    private readonly SetAsideRequestFile requests = new(parts.Paths.MachineDataDirectory, parts.OpenFolder);
    private readonly SetAsideServiceSwitch service = parts.Service;
    // The kept folder, once this install or uninstall has finished a begun move.
    // No later failure may say that nothing was changed.
    private string? movedHere;

    // The user asked for it. Every change waits for an answer in a window.
    internal async Task<int> RunAsync(IRecordsAsideWindow window, CancellationToken token)
    {
        if (!window.CanAsk)
        {
            Console.Error.WriteLine("Nothing was changed. This command asks its questions in a window, so start it while you are signed in to Windows.");
            return AnswerNeeded;
        }
        if (await FinishBegunAsync(token) is { } finished)
        {
            return await ShowMovedAsync(finished, window, token);
        }
        if (requests.Exists)
        {
            // Without a readable request, or with a Service that was turned on
            // since, there is no yes. The user is asked again from the start.
            if (requests.Read() is not { } request) { await TakeBackAsync(null, token); }
            else if (!parts.Restart.HasRestartedSince(request.Boot)) { return await WaitForRestartAsync(request, window, token); }
            else if (await service.ReadAsync(token) is { StartType: not SetAsideServiceSwitch.Disabled }) { await TakeBackAsync(request, token); }
            else { return await MoveAsync(request, window, token); }
        }
        return await RequestAsync(window, token);
    }

    // For an install, which asks the user nothing: it finishes a move that was
    // begun. A request stays until the install may change something.
    internal async Task PrepareInstallAsync(CancellationToken token)
    {
        try
        {
            _ = await FinishBegunAsync(token);
        }
        catch (Exception failure) when (failure is not OperationCanceledException)
        {
            DiagnosticTrace.TraceException(nameof(SetupRecordsAside), nameof(PrepareInstallAsync), failure);
            throw new SetupNativeRecordsRefusedException(failure is SetupRecordsAsideException ? failure.Message : WindowsSetupPlatform.SetAsideUnfinishedText, failure);
        }
    }

    // For an uninstall, before its first change: it removes folders that a begun
    // move still needs. True when the move is over, which can have removed the
    // Service.
    internal async Task<bool> FinishBeforeUninstallAsync(CancellationToken token)
    {
        try { return await FinishBegunAsync(token) is not null; }
        catch (Exception failure) when (failure is not OperationCanceledException)
        {
            DiagnosticTrace.TraceException(nameof(SetupRecordsAside), nameof(FinishBeforeUninstallAsync), failure);
            throw new SetupNativeRecordsRefusedException(SetupStrings.Format("OpenBlade was not removed, because Setup has not finished moving its damaged records. {0}",
                failure is SetupRecordsAsideException ? failure.Message : SetupStrings.Get("Restart Windows and try again.")), failure);
        }
    }

    internal async Task TakeBackRequestAsync(CancellationToken token)
    {
        if (requests.Exists) { await TakeBackAsync(requests.Read(), token); }
    }

    // Why OpenBlade is off or cannot start, and what the user can do, for an
    // install or uninstall that failed. Any other failure comes back as it is.
    // refusedRecords: this Setup stopped because of the native records.
    internal async Task<Exception> ExplainAsync(Exception failure, bool refusedRecords, CancellationToken token)
    {
        if (movedHere is { } moved) { return ExplainMoved(moved, failure); }
        try
        {
            // The next install finishes a move that was begun, and says so itself.
            if (ReadNotes().Kept is not null) { return failure; }
            if (await IsWaitingAsync(token))
            {
                var state = requests.Read() is { } request && !parts.Restart.HasRestartedSince(request.Boot) ? SetupRecordsState.WaitsForRestart : SetupRecordsState.Restarted;
                string ways = SetupStrings.Get(state == SetupRecordsState.WaitsForRestart
                    ? "OpenBlade is off, because its damaged records are waiting to be moved. To continue, restart Windows. Use Restart, not Shut down. Then choose \"Move damaged records\" in the newest OpenBlade installer. To leave the records where they are and turn OpenBlade on again, choose \"Move damaged records\" now, then Cancel."
                    : "OpenBlade is off, because its damaged records are waiting to be moved. To continue, choose \"Move damaged records\" in the newest OpenBlade installer. To leave the records where they are and turn OpenBlade on again, choose \"Move damaged records\", then No.");
                return refusedRecords ? Refused(ways, state) : Refused(SetupStrings.Format("{0} Reason: {1}", ways, failure.Message), state, failure);
            }
            if (refusedRecords && parts.ReleaseTrust is { } trust && await ExamineAsync(trust, token) is { Verdict: NativeStoreVerdict.Damaged })
            {
                return Refused(SetupStrings.Get("This version of OpenBlade cannot start on this computer, because the records that another version left here are damaged. Nothing was changed. If a newer OpenBlade version exists, install that. Otherwise choose \"Move damaged records\" in the window of the OpenBlade installer."), SetupRecordsState.NotAsked);
            }
        }
        catch (Exception unread) when (unread is not OperationCanceledException) { DiagnosticTrace.TraceException(nameof(SetupRecordsAside), nameof(ExplainAsync), unread); }
        return failure;
    }

    // The refusals about the records were written for a Setup that changed nothing.
    private static SetupNativeRecordsRefusedException ExplainMoved(string kept, Exception failure)
    {
        if (failure is NativeVersionAfterSetAsideException)
        { return new(SetupStrings.Format("Setup moved the damaged records of OpenBlade to this folder: {0}. Nothing was deleted. OpenBlade is off now. This version of OpenBlade cannot be installed after such a move. Install the newest OpenBlade version. If this is already the newest version, report a problem on GitHub.", kept), failure); }
        string moved = SetupStrings.Format("Setup moved the damaged records of OpenBlade to this folder: {0}. Nothing was deleted. OpenBlade is off now, because Setup could not finish after that. Try again.", kept);
        return new(failure is SetupNativeRecordsRefusedException ? moved : SetupStrings.Format("{0} Reason: {1}", moved, failure.Message), failure);
    }

    // Only a Setup with Release trust can go on, so only that one offers it.
    private SetupNativeRecordsRefusedException Refused(string message, SetupRecordsState state, Exception? cause = null) =>
        new(message, cause) { Records = parts.ReleaseTrust is null ? null : state };

    // A Service that somebody turned on again ends the request.
    private async Task<bool> IsWaitingAsync(CancellationToken token) => requests.Exists && await IsOffAsync(token);

    private async Task<bool> IsOffAsync(CancellationToken token) =>
        await service.ReadAsync(token) is null or { StartType: SetAsideServiceSwitch.Disabled };

    private async Task<int> RequestAsync(IRecordsAsideWindow window, CancellationToken token)
    {
        string damaged = await RequireOfferAsync(null, token);
        uint startType = (await service.ReadAsync(token))?.StartType ?? SetAsideServiceSwitch.Automatic;
        if (!SetAsideServiceSwitch.IsKnown(startType)) { throw new SetupRecordsAsideException(SetupStrings.Get("Setup does not know the start type of the OpenBlade service. Nothing was changed. Run an OpenBlade installer first.")); }
        if (!window.AskToRequest(damaged)) { return Cancelled; }
        await parts.ProtectMachineData(token);
        var request = new SetAsideRequest(Guid.NewGuid().ToString("N"), parts.Restart.ReadBoot(), startType, damaged);
        requests.Write(request);
        return await WaitForRestartAsync(request, window, token);
    }

    private async Task<int> WaitForRestartAsync(SetAsideRequest request, IRecordsAsideWindow window, CancellationToken token)
    {
        try
        {
            if (parts.Restart.ReadMark() != request.Id)
            {
                parts.Restart.SetMark(request.Id);
                if (parts.Restart.ReadMark() != request.Id) { throw new InvalidOperationException("Windows did not keep the mark for the restart."); }
            }
            await service.DisableAsync(token);
        }
        catch (Exception failure) when (failure is not OperationCanceledException)
        {
            await TakeBackAsync(request, token);
            throw new SetupRecordsAsideException(SetupStrings.Get("Setup could not turn OpenBlade off, so it did not move the records. Nothing was changed. Restart Windows and try again."), cause: failure);
        }
        await service.StopIfItStopsAsync(token);
        return window.AskToRestart() ? RestartNeeded : await CancelAsync(request, window, token);
    }

    private async Task<int> MoveAsync(SetAsideRequest request, IRecordsAsideWindow window, CancellationToken token)
    {
        string? kept;
        try { kept = await MoveIfAgreedAsync(request, window, token); }
        // Nothing was moved, and this request can never succeed.
        catch (SetupRecordsAsideException refused) when (!refused.MayPass)
        {
            await TakeBackAsync(request, token);
            throw new SetupRecordsAsideException(SetupStrings.Format("{0} OpenBlade starts with Windows as before.", refused.Message), cause: refused);
        }
        catch (SetupRecordsAsideException refused) when (ReadNotes().Begun)
        { throw new SetupRecordsAsideException(SetupStrings.Format("{0} OpenBlade stays off until then.", refused.Message), mayPass: true, refused); }
        // Something is in the way, maybe for longer. The user can also give up.
        catch (SetupRecordsAsideException refused)
        {
            DiagnosticTrace.TraceException(nameof(SetupRecordsAside), nameof(MoveAsync), refused);
            if (window.AskToWait(refused.Message)) { return RestartNeeded; }
            kept = null;
        }
        if (kept is null) { return await CancelAsync(request, window, token); }
        await CompleteAsync(kept, token);
        return await ShowMovedAsync(kept, window, token);
    }

    // The kept folder, or null when the user says no.
    private async Task<string?> MoveIfAgreedAsync(SetAsideRequest request, IRecordsAsideWindow window, CancellationToken token)
    {
        await RequireOfferAsync(request.File, token);
        if (!window.AskToMove()) { return null; }
        await RequireNothingRunsAsync(token);
        return Move(files => WindowsNativeSetAside.Begin(files, parts.ReleaseTrust!, request.File, parts.Clock.GetUtcNow()), request.File);
    }

    private async Task<int> CancelAsync(SetAsideRequest request, IRecordsAsideWindow window, CancellationToken token)
    {
        await TakeBackAsync(request, token);
        window.ShowCancelled();
        return Cancelled;
    }

    // A later run finds the move over, and OpenBlade may be on again.
    private async Task<int> ShowMovedAsync(string kept, IRecordsAsideWindow window, CancellationToken token)
    {
        bool off = await IsOffAsync(token);
        parts.Progress.Report(SetupProgressCode.RecordsMoved, kept);
        window.ShowMoved(kept, off);
        return 0;
    }

    // The kept folder of a move that was begun, also of one that is over. Null
    // when there is none.
    private async Task<string?> FinishBegunAsync(CancellationToken token)
    {
        var (begun, kept) = ReadNotes();
        if (kept is null) { return null; }
        // The request goes last. While it is there, OpenBlade is still off.
        bool finishes = begun || requests.Exists;
        if (begun)
        {
            await RequireNothingRunsAsync(token);
            // An uninstall by an older Setup can have removed it, with the records in
            // it. One that is there but cannot be opened stops the move.
            if (!WindowsNativeEpochFiles.IsPresentDirectory(parts.Paths.MachineDataDirectory)) { await parts.ProtectMachineData(token); }
            kept = Move(WindowsNativeSetAside.Finish, null);
        }
        if (finishes) { Report(SetupStrings.Format("The damaged records of OpenBlade are now in this folder: {0}. Nothing was deleted.", kept)); }
        await CompleteAsync(kept, token);
        if (finishes) { movedHere = kept; }
        return kept;
    }

    // Begun: the first note alone. Notes that are damaged, or that stand beside
    // anything else, are left to the check that every install makes.
    private (bool Begun, string? Kept) ReadNotes()
    {
        if (!WindowsNativeEpochFiles.Present(Path.Combine(parts.Paths.NativeStoreDirectory, NativeSetAsideNote.FileName))) { return default; }
        try
        {
            using var files = parts.OpenStore();
            return NativeSetAsideNote.ReadUnfinished(files) is { } begun ? (true, files.SetAside(begun.Id))
                : NativeSetAsideNote.Read(files) is { } done ? (false, files.SetAside(done.Id)) : default;
        }
        catch (Exception failure) when (failure is IOException or InvalidDataException or UnauthorizedAccessException or Win32Exception)
        {
            DiagnosticTrace.TraceException(nameof(SetupRecordsAside), nameof(ReadNotes), failure);
            return default;
        }
    }

    private string Move(Func<WindowsNativeEpochFiles, string> move, string? agreed)
    {
        try
        {
            using var files = parts.OpenStore();
            return move(files);
        }
        catch (NativeSetAsideRefusedException refused) { throw Refusal(refused.Answer, agreed) ?? Later(refused); }
        catch (NativeSetAsideStoppedException stopped)
        { throw new SetupRecordsAsideException(SetupStrings.Format("Setup could not move this record: {0}. The records that were moved already are safe. Restart Windows and try again.", stopped.Entry), mayPass: true, stopped); }
        catch (Exception failure) when (failure is IOException or InvalidDataException or UnauthorizedAccessException or Win32Exception) { throw Later(failure); }
    }

    private static SetupRecordsAsideException Later(Exception? cause = null) =>
        new(SetupStrings.Get("Setup could not move the records now, because a program is using them. Restart Windows and try again."), mayPass: true, cause);

    // After the move. A Service whose program was in the store can never start
    // again. A managed one stays off until an installer configures it.
    private async Task CompleteAsync(string kept, CancellationToken token)
    {
        try
        {
            await RemoveServiceOfTheStoreAsync(kept, token);
            if (requests.Exists) { CloseRequest(); }
        }
        catch (Exception failure) when (failure is not (SetupRecordsAsideException or OperationCanceledException))
        { throw new SetupRecordsAsideException(SetupStrings.Get("The records were moved, but Setup could not finish. Restart Windows and try again."), mayPass: true, failure); }
    }

    private async Task RemoveServiceOfTheStoreAsync(string kept, CancellationToken token)
    {
        if (await service.ReadAsync(token) is { } installed && WindowsNativeEpochFiles.RunsFromStore(parts.Paths.NativeStoreDirectory, installed.CommandLine))
        {
            if (installed.Running || installed.ProcessId != 0) { throw StillRuns(); }
            using (var file = new FileStream(Path.Combine(kept, ServiceConfigurationName), FileMode.Create, FileAccess.Write, FileShare.None))
            {
                file.Write(System.Text.Encoding.UTF8.GetBytes(SetAsideServiceSwitch.Describe(installed, (requests.Exists ? requests.Read()?.StartType : null) ?? installed.StartType)));
                file.Flush(flushToDisk: true);
            }
            await service.RemoveAsync(token);
        }
    }

    // OpenBlade is as it was before the first question.
    private async Task TakeBackAsync(SetAsideRequest? request, CancellationToken token)
    {
        try { await service.RestoreAsync(request?.StartType ?? SetAsideServiceSwitch.Automatic, token); }
        catch (Exception failure) when (failure is not OperationCanceledException)
        {
            throw new SetupRecordsAsideException(SetupStrings.Get("The records were not moved, but Setup could not turn OpenBlade on again. Run this installer again. If this message returns, open Windows Services and set the startup type of \"OpenBlade Service\" to Automatic."), mayPass: true, failure);
        }
        CloseRequest();
    }

    // The request goes last, so that a run which stops here is repeated.
    private void CloseRequest()
    {
        parts.Restart.ClearMark();
        requests.Delete();
    }

    // The damaged record, when this Setup may offer to set the records aside.
    private async Task<string> RequireOfferAsync(string? agreed, CancellationToken token)
    {
        if (parts.ReleaseTrust is not { } trust) { throw new SetupRecordsAsideException(SetupStrings.Get("This installer cannot set damaged records aside. Nothing was changed. Use the newest OpenBlade installer.")); }
        var answer = await ExamineAsync(trust, token);
        if (Refusal(answer, agreed) is { } refusal) { throw refusal; }
        try { parts.Guardian.EnsureClear(); }
        catch (InvalidOperationException failure) { throw new SetupRecordsAsideException(failure.Message, mayPass: true, failure); }
        RequireNoNewerVersion();
        return answer.File!;
    }

    private static Task<NativeStoreAnswer> ExamineAsync(INativePackageAuthenticator trust, CancellationToken token) =>
        Task.Run(() => WindowsNativeStoreExamination.Examine(trust, NativeStoreDeniedOwner.Setup), token);

    private static SetupRecordsAsideException? Refusal(NativeStoreAnswer answer, string? agreed) => answer switch
    {
        { Verdict: NativeStoreVerdict.AnotherVersion } => new(SetupStrings.Get("These records belong to another OpenBlade version, which may still read them. Setup did not move them. Install the newest OpenBlade version.")),
        { Verdict: NativeStoreVerdict.UnknownRelease } => new(SetupStrings.Get("These records belong to an OpenBlade version that this installer does not know. Setup did not move them. Install the newest OpenBlade version. A development version needs its own tools.")),
        { Verdict: NativeStoreVerdict.Held } => Later(answer.Error),
        { Verdict: NativeStoreVerdict.DamagedNote } => new(WindowsSetupPlatform.SetAsideNoteDamagedText),
        { Verdict: NativeStoreVerdict.Unreadable } => new(SetupStrings.Get("Windows could not read the records, so Setup cannot tell whether they are damaged. Setup did not move them. Restart Windows. If this message returns, check the disk for errors."), cause: answer.Error),
        { Verdict: not NativeStoreVerdict.Damaged } => new(SetupStrings.Get("Setup found no damaged records and did not move anything.")),
        { FanStop: not NativeFanStopReservation.None } => new(SetupStrings.Get("The Stop fans feature has not finished, so Setup did not move the records. Restart Windows. If this message returns, report it on GitHub.")),
        _ when agreed is not null && answer.File != agreed => new(SetupStrings.Get("The records changed since you agreed, so Setup did not move them. Start again if you still want to move them.")),
        _ => null,
    };

    // Damage is proven for every version. This only keeps an older installer from
    // deciding about the records of a newer one.
    private void RequireNoNewerVersion()
    {
        List<string> versions;
        try
        {
            using var files = parts.OpenStore();
            versions = [.. parts.RegisteredVersions(), .. NativeRecordedVersions.Read(files)];
        }
        catch (Exception failure) when (failure is IOException or InvalidDataException or UnauthorizedAccessException or Win32Exception) { throw Later(failure); }
        bool known = Tray.ReleaseVersion.TryParse(parts.OwnVersion, out Version own);
        foreach (string named in versions)
        {
            if (!known || !Tray.ReleaseVersion.TryParse(named, out Version other) || other > own)
            { throw new SetupRecordsAsideException(SetupStrings.Format("OpenBlade {0} was installed on this computer, and this installer is older. Setup did not move the records. Use the newest OpenBlade installer.", named)); }
        }
    }

    // The Service is off, so nothing starts again meanwhile. A Service or a
    // guardian is never asked to end here: the restart ended them.
    private async Task RequireNothingRunsAsync(CancellationToken token)
    {
        await service.DisableAsync(token);
        try
        {
            if (await parts.ServiceControl.GetStatusAsync(OpenBladeWindowsService.Name, token) is { } status && (status.State != SetupServiceState.Stopped || status.ProcessId is > 0)) { throw StillRuns(); }
            parts.Guardian.EnsureClear();
            await parts.EndTrayAndAgent(token);
        }
        catch (Exception failure) when (failure is not (SetupRecordsAsideException or OperationCanceledException)) { throw StillRuns(failure); }
        foreach (string program in Programs)
        {
            var running = parts.Processes.GetProcessesByName(program);
            foreach (var process in running) { process.Dispose(); }
            if (running.Count != 0) { throw StillRuns(); }
        }
    }

    private static SetupRecordsAsideException StillRuns(Exception? cause = null) =>
        new(SetupStrings.Get("OpenBlade is still running, so Setup did not move the records. Restart Windows and try again."), mayPass: true, cause);

    // The folders that "remove settings" leaves on purpose.
    internal static void ReportKept(SetupPaths paths)
    {
        foreach (string kept in Directory.Exists(paths.MachineDataRoot) ? Directory.EnumerateDirectories(paths.MachineDataRoot, WindowsNativeEpochFiles.SetAsidePrefix + "*") : [])
        { Report(SetupStrings.Format("The damaged records of OpenBlade were kept in this folder: {0}.", kept)); }
    }

    // The graphical installer keeps only the log.
    private static void Report(string message)
    {
        Trace.TraceInformation(message);
        Console.WriteLine(message);
    }
}
