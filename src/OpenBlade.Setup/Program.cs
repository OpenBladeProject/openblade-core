using System.Diagnostics;
using OpenBlade.Setup;

#if OPENBLADE_LOCAL_DEV_DEPLOYMENT
LocalDevRelatedBundleCompatibility.PrepareCachedSetupEnvironment();
#endif
SetupPaths paths = SetupPaths.CreateForCurrentIdentity();
string executablePath = Environment.ProcessPath
    ?? throw new InvalidOperationException("The OpenBlade setup executable path is unavailable.");
bool interactiveRequested = SetupCommandParser.IsInteractiveUninstall(args);
bool interactiveRelay = InstalledUninstallBootstrapper.ConsumeInteractiveRelayMarker();
IReadOnlyList<string> effectiveArguments = args;

if (interactiveRequested)
{
    UninstallUserInterface.HideOwnedConsoleWindow();
    if (!UninstallUserInterface.ConfirmPreservingProfiles())
    {
        return 0;
    }

    effectiveArguments = ["uninstall"];
}

if (InstalledUninstallBootstrapper.IsInstalledUninstallInvocation(effectiveArguments, executablePath, paths))
{
    InstalledUninstallBootstrapper.RelaunchFromSecureRelay(
        effectiveArguments,
        executablePath,
        paths,
        interactiveRequested);
    return 0;
}

bool isUninstallRelay = InstalledUninstallBootstrapper.IsRelayExecutable(executablePath, paths);
_ = SetupCommandParser.TryParseInvocation(
    effectiveArguments,
    out SetupInvocation invocation);
// Burn discards stderr, so bundle-managed runs also record their outcome in the package log.
var log = new SetupLog(invocation.LogPath);
using var diagnosticTraceListener = new SetupDiagnosticTraceListener(log);
bool diagnosticTraceListenerAdded = false;
LoggingSetupProgressReporter? progress = null;
try
{
    Trace.Listeners.Add(diagnosticTraceListener);
    diagnosticTraceListenerAdded = true;
}
catch
{
    // An unavailable diagnostic sink must not change setup behavior.
}
try
{
    log.Write($"Started: {invocation.Command} (bundle-managed: {invocation.BundleManaged})");
    if (isUninstallRelay)
    {
        await InstalledUninstallBootstrapper.WaitForInstalledParentExitAsync(CancellationToken.None);
    }

#if OPENBLADE_LOCAL_DEV_DEPLOYMENT
    string enrolledUserSid = LocalDevEnrollmentUser.ReadEnrolledAccountSid();
#else
    string? enrolledUserSid = null;
#endif
    progress = new LoggingSetupProgressReporter(
        SetupProgressReporter.Create(invocation.ProgressPipeName),
        log);
    var platformOptions = new WindowsSetupPlatformOptions(Paths: paths, ProgressReporter: progress,
        BundleOwnerId: invocation.BundleOwnerId, CurrentUserSid: enrolledUserSid);
    WindowsSetupPlatform platform;
#if OPENBLADE_NATIVE_STATUS_INTEGRATION
    OpenBlade.NativePackages.WindowsNativePackage? incomingNative = null;
    if (invocation.Command is SetupCommand.Install)
    {
        var selected = await OpenBlade.DeploymentBroker.BrokerNativePackageCommitmentProducer.OpenCurrentAsync(CancellationToken.None);
        incomingNative = selected.Package;
        platform = new WindowsSetupPlatform(platformOptions, selected.Package, selected.Request);
    }
    else { platform = new WindowsSetupPlatform(platformOptions); }
#else
    platform = new WindowsSetupPlatform(platformOptions);
#endif
#if OPENBLADE_NATIVE_STATUS_INTEGRATION
    using var run = platform.EnterRun();
    // Damaged records have no selection to open, and a move of them is finished first.
    if (invocation.Command is SetupCommand.Install) { await platform.PrepareRecordsAsideAsync(CancellationToken.None); }
    OpenBlade.NativeCustody.WindowsNativeInstalledSelection? opened = null;
    if (invocation.Command is not SetupCommand.SetRecordsAside)
    {
        try
        {
            opened = await OpenBlade.NativeCustody.WindowsNativeInstalledSelection.OpenProductAsync(
                OpenBlade.Deployment.LocalDevNativePackageTrust.Default, CancellationToken.None, incomingNative);
        }
        catch (Exception failure)
        {
            Exception explained = await platform.ExplainRecordsAsync(failure, refusedRecords: invocation.Command is SetupCommand.Install, CancellationToken.None);
            if (explained != failure) { throw explained; }
            throw;
        }
    }
    using var existingNative = opened;
    platform.BindExistingNativeSelection(existingNative);
    // This install passed the check of the records. The switch from a managed
    // Service needs that Service as it was before the request.
    if (invocation.Command is SetupCommand.Install) { await platform.TakeBackRecordsRequestAsync(CancellationToken.None); }
#endif
    int exitCode = await new SetupCommandRunner(platform,
        progress)
        .RunAsync(effectiveArguments, CancellationToken.None);
    log.Write($"Finished with exit code {exitCode}.");
    if ((interactiveRequested || interactiveRelay) && exitCode == 0)
    {
        UninstallUserInterface.ShowSuccess();
    }

    return exitCode;
}
catch (Exception exception)
{
    log.WriteFailure(exception);
    progress?.ReportFailure(exception);
    if (interactiveRequested || interactiveRelay)
    {
        UninstallUserInterface.ShowFailure(exception.Message);
    }
    // The graphical installer shows it on its page.
    else if (invocation.Command is SetupCommand.SetRecordsAside && invocation.ProgressPipeName is null && Environment.UserInteractive)
    {
        RecordsAsideWindow.ShowFailure(exception.Message);
    }
    else
    {
        Console.Error.WriteLine($"OpenBlade setup failed: {exception.Message}");
    }
    return 1;
}
finally
{
    try
    {
        if (isUninstallRelay)
        {
            InstalledUninstallBootstrapper.ScheduleRelayCleanup(executablePath, paths);
        }
    }
    finally
    {
        try
        {
            progress?.Dispose();
        }
        catch
        {
            // Diagnostic channel cleanup must preserve the setup result.
        }
        if (diagnosticTraceListenerAdded)
        {
            try
            {
                Trace.Listeners.Remove(diagnosticTraceListener);
            }
            catch
            {
                // Listener cleanup is best effort during process exit.
            }
        }
    }
}
