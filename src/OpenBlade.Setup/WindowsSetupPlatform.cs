using System.ComponentModel;
using System.Diagnostics;
using System.Reflection;
using System.Runtime.ExceptionServices;
using System.Security.Principal;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;

namespace OpenBlade.Setup;

public interface ISetupFileOperations
{
    bool FileExists(string path);
    void DeleteFile(string path);
}

internal sealed class WindowsSetupFileOperations : ISetupFileOperations
{
    public bool FileExists(string path) => File.Exists(path);
    public void DeleteFile(string path) => File.Delete(path);
}

public sealed record WindowsSetupPlatformOptions(
    ISetupServiceControl? ServiceControl = null,
    IStartupShortcutWriter? ShortcutWriter = null,
    ISignInTaskScheduler? SignInTaskScheduler = null,
    IAuthorizedUserSidWriter? SidWriter = null,
    ISetupServiceHealthProbe? HealthProbe = null,
    ISetupFileOperations? FileOperations = null,
    ISetupProcessOperations? ProcessOperations = null,
    SetupPaths? Paths = null,
    string? PayloadDirectory = null,
    ISetupPayloadFileSystem? PayloadFileSystem = null,
    IMachineDataDirectorySecurity? MachineDataDirectorySecurity = null,
    IUninstallRegistration? UninstallRegistration = null,
    IBundleOwnershipRegistration? BundleOwnershipRegistration = null,
    IInstalledUninstallerWriter? InstalledUninstallerWriter = null,
    IDynamicLightingIdentityRegistration? DynamicLightingIdentityRegistration = null,
    string? SetupExecutablePath = null,
    ISetupProgressReporter? ProgressReporter = null,
    IDotNetRuntimeAdmission? DotNetRuntimeAdmission = null,
    string? BundleOwnerId = null,
    string? CurrentUserSid = null,
    ISetupGuardianQuiescenceGuard? GuardianQuiescenceGuard = null,
    IPawnIoPrerequisite? PawnIoPrerequisite = null,
    TimeSpan? GuardianExitTimeout = null);

public sealed class WindowsSetupPlatform : ISetupPlatform
{
    private const string ServiceName = OpenBladeWindowsService.Name;
    private const int ServiceNotActive = 1062;
    private const int ServiceDoesNotExist = 1060;
    private const int ServiceAlreadyRunning = 1056;
    private static readonly TimeSpan ServiceHealthTimeout = TimeSpan.FromSeconds(30);
    private static readonly TimeSpan CandidateServiceHealthTimeout = TimeSpan.FromSeconds(10);
    private static readonly TimeSpan GuardianExitPoll = TimeSpan.FromMilliseconds(100);
    private static readonly TimeSpan ServiceStatePoll = TimeSpan.FromMilliseconds(200);
    private readonly SetupPaths paths;
    private readonly string payloadDirectory;
    private readonly ISetupPayloadFileSystem payloadFileSystem;
    private readonly ISetupServiceControl serviceControl;
    private readonly IStartupShortcutWriter shortcutWriter;
    private readonly ISignInTaskScheduler signInTaskScheduler;
    private readonly IAuthorizedUserSidWriter sidWriter;
    private readonly ISetupServiceHealthProbe healthProbe;
    private readonly ISetupFileOperations fileOperations;
    private readonly ISetupProcessOperations processOperations;
    private readonly ISetupGuardianQuiescenceGuard guardianQuiescenceGuard;
    private readonly TimeSpan guardianExitTimeout;
    private readonly IMachineDataDirectorySecurity machineDataDirectorySecurity;
    private readonly IUninstallRegistration uninstallRegistration;
    private readonly IBundleOwnershipRegistration bundleOwnershipRegistration;
    private readonly IInstalledUninstallerWriter installedUninstallerWriter;
    private readonly IDynamicLightingIdentityRegistration dynamicLightingIdentityRegistration;
    private readonly ISetupProgressReporter progressReporter;
    private readonly IDotNetRuntimeAdmission dotNetRuntimeAdmission;
    private readonly IPawnIoPrerequisite pawnIoPrerequisite;
    private readonly string setupExecutablePath;
    private readonly string currentUserSid;
    private IAuthenticatedNativePackage? selectedNativePackage;
    private Guid nativeRequest;
    private SetupNativePackageTransaction? selectedNativeTransaction;
    private WindowsNativeInstalledSelection? priorNativeSelection;
    private WindowsManagedMailboxTransfer? managedTransfer;
    // Staging consumes the selected package before the managed handoff runs, so
    // the handoff keeps the incoming package's own identity and trust domain.
    private sealed record IncomingMailbox(string Installation, string Package, INativePackageAuthenticator Trust);
    private IncomingMailbox? incomingMailbox;
    public SetupServiceTransition ServiceTransition { get; private set; }
    // Tests substitute a scripted Windows for the installed Service and its
    // running process.
    internal Func<CancellationToken, Task<SetupCandidateServiceObservation>> ReadPredecessorService { get; set; } = WindowsSetupCandidateService.ReadAsync;
    internal Func<SetupCandidateServiceObservation, string, string, ISetupOriginalManagedProcess> RetainPredecessorProcess { get; set; } = WindowsSetupRetainedNativeLaunch.Capture;
    internal Func<int, bool> IsBlockedServiceProcess { get; set; } = BlockedServiceSign.IsShownBy;
    // Tests substitute private fixtures for the machine native and handoff stores.
    internal Func<WindowsNativeEpochFiles> OpenNativeProductStore { get; set; } = WindowsNativeEpochFiles.CreateOrOpenProductForInstall;
    internal Func<string, NativeStorePresence> ObserveNativeStore { get; set; } = root => WindowsNativeEpochFiles.ObserveStore(root, NativeStoreDeniedOwner.Setup);
    // The managed Service's own order: the older store location is asked first.
    internal Func<string, WindowsNativeEpochFiles> ReadNativeStore { get; set; } = root =>
    {
        WindowsNativeEpochFiles.RequireLegacyStoreAbsent();
        return WindowsNativeEpochFiles.OpenProductForReading(root);
    };
    internal ManagedMailboxStorage ReadManagedHandoff { get; set; } = ManagedMailboxStorage.ProductForReading;
    // The trust of the managed Service that this Setup installs.
    internal INativePackageAuthenticator ManagedServiceTrust { get; set; } =
#if OPENBLADE_NATIVE_STATUS_INTEGRATION
        OpenBlade.Deployment.LocalDevNativePackageTrust.Default;
#else
        RefusingNativePackageAuthenticator.Instance;
#endif
    // A LocalDev Service has the LocalDev trust domain, and an ordinary LocalDev
    // Setup does not. There a refused signature says nothing about the Service.
    internal bool ManagedServiceTrustsMore { get; set; } =
#if OPENBLADE_LOCAL_DEV_DEPLOYMENT && !OPENBLADE_NATIVE_STATUS_INTEGRATION
        true;
#else
        false;
#endif
    internal Action<TimeSpan>? NativeRecordsWait { get; set; }
    // The keys that may set damaged records aside. No product Setup has any yet.
    internal INativePackageAuthenticator? ReleaseTrust { get; set; }
    internal IRecordsAsideWindow RecordsAsideWindow { get; set; } = new RecordsAsideWindow();
    internal ISetupRestartSigns RestartSigns { get; set; } = new WindowsSetupRestartSigns();
    internal string OwnVersion { get; set; } = OpenBladeProductVersion.Read(typeof(WindowsSetupPlatform).Assembly);
    private SetupRecordsAside? recordsAside;
    private bool runEntered;
    private NativeStorePresence nativeStore = NativeStorePresence.Absent;
    internal SetupNativeReadinessAdapters NativeReadiness { get; set; } = SetupNativeReadinessAdapters.Windows;
    internal Func<WindowsNativeEpochFiles> OpenManagedHandoffStore { get; set; } =
        () => WindowsNativeEpochFiles.OpenProtected(WindowsNativeEpochFiles.ManagedHandoffRoot);
    // The installation and the machine data, which only administrators may change.
    internal Func<string, WindowsNativeEpochFiles> OpenProtectedFolder { get; set; } = WindowsNativeEpochFiles.OpenProtected;
    private SetupSwitchFromManaged SwitchFromManaged => new(paths.MachineDataDirectory, OpenProtectedFolder, SetupOwnerAccount.Windows);
    internal void BindExistingNativeSelection(WindowsNativeInstalledSelection? selection)
    {
        priorNativeSelection = selection;
        ServiceTransition = selection?.Record.Phase switch
        {
            null => SetupServiceTransition.Unchanged,
            NativeEpochPhase.Committed when !selection.CanNoLongerStart => SetupServiceTransition.Unchanged,
            NativeEpochPhase.Committed or NativeEpochPhase.Retired => SetupServiceTransition.NativeRetired,
            // An earlier run left this epoch open. No Service may run from it.
            _ => SetupServiceTransition.NativeRetirementPossible,
        };
    }
    internal void BindSelectedNativeTransaction(SetupNativePackageTransaction selection)
    {
        if (selectedNativeTransaction is not null) { throw new InvalidOperationException("Native selection cannot be replaced."); }
        selectedNativeTransaction = selection;
    }
    private async Task<ISetupOriginalManagedProcess?> CaptureNativeStopAsync(CancellationToken token)
    {
        if (priorNativeSelection is null || priorNativeSelection.Record.Phase == NativeEpochPhase.Retired) { return null; }
        priorNativeSelection.RequireCurrent();
        // Stopped/absent is not drain evidence. The recovery path below uses
        // enforced original-attempt custody/history instead of a Running capture.
        if (await serviceControl.GetStateAsync(ServiceName, token) != SetupServiceState.Running) { return null; }
        return RetainPredecessorProcess(await ReadPredecessorService(token),
            priorNativeSelection.ServicePath, priorNativeSelection.ServiceSha256);
    }
    private async Task ConfirmNativeStopAsync(ISetupOriginalManagedProcess? original, TimeSpan budget, CancellationToken token)
    {
        if (priorNativeSelection is null || priorNativeSelection.Record.Phase == NativeEpochPhase.Retired) { return; }
        var handback = WindowsNativeHandbackWriter.ForMachineData(paths.MachineDataDirectory);
        if (original is not null)
        {
            await original.WaitForExitAsync(budget, token).ConfigureAwait(false);
            token.ThrowIfCancellationRequested();
        }
        // Until here nothing changed the epoch, and its Service may run again.
        var before = ServiceTransition;
        ServiceTransition = SetupServiceTransition.NativeRetirementPossible;
        try { priorNativeSelection.RetireRecoverableSelection(original?.Launch.ProcessId, original?.Launch.CreationFileTimeUtc, handback); }
        catch when (!priorNativeSelection.RetirementMayHaveBegun) { ServiceTransition = before; throw; }
        ServiceTransition = SetupServiceTransition.NativeRetired;
    }


    // Internal typed selection only: no arbitrary executable path or public
    // option/CLI switch. Default product construction stays managed.
    internal WindowsSetupPlatform(WindowsSetupPlatformOptions? options, IAuthenticatedNativePackage package, Guid request) : this(options)
    {
        if (request == Guid.Empty) { throw new ArgumentException("A selected native transaction requires its authenticated request."); }
        selectedNativePackage = package;
        nativeRequest = request;
        if (package.Service.RequiresMailboxHandoff)
        { incomingMailbox = new(package.Installation, NativeCanonical.Digest(package.Record), package.Authenticator); }
    }


    public WindowsSetupPlatform(WindowsSetupPlatformOptions? options = null)
    {
        options ??= new();
        paths = options.Paths ?? SetupPaths.CreateForCurrentIdentity();
        payloadDirectory = options.PayloadDirectory ?? Path.Combine(AppContext.BaseDirectory, "payload");
        payloadFileSystem = options.PayloadFileSystem ?? new WindowsSetupPayloadFileSystem();
        serviceControl = options.ServiceControl ?? new ScSetupServiceControl();
        shortcutWriter = options.ShortcutWriter ?? new WindowsStartupShortcutWriter();
        signInTaskScheduler = options.SignInTaskScheduler ?? new WindowsSignInTaskScheduler();
        sidWriter = options.SidWriter ?? new AtomicAuthorizedUserSidWriter();
        healthProbe = options.HealthProbe ?? new SetupServiceHealthProbe();
        fileOperations = options.FileOperations ?? new WindowsSetupFileOperations();
        processOperations = options.ProcessOperations ?? new WindowsSetupProcessOperations();
        guardianQuiescenceGuard = options.GuardianQuiescenceGuard ??
            new SetupGuardianQuiescenceGuard(paths, processOperations, payloadFileSystem.GetAttributes);
        guardianExitTimeout = options.GuardianExitTimeout ?? TimeSpan.FromSeconds(10);
        machineDataDirectorySecurity = options.MachineDataDirectorySecurity
            ?? new WindowsMachineDataDirectorySecurity();
        uninstallRegistration = options.UninstallRegistration ?? new WindowsUninstallRegistration();
        bundleOwnershipRegistration = options.BundleOwnershipRegistration
            ?? new WindowsBundleOwnershipRegistration(options.BundleOwnerId);
        installedUninstallerWriter = options.InstalledUninstallerWriter
            ?? new VerifiedInstalledUninstallerWriter();
        dynamicLightingIdentityRegistration = options.DynamicLightingIdentityRegistration
            ?? new DynamicLightingIdentityRegistration();
        progressReporter = options.ProgressReporter ?? NullSetupProgressReporter.Instance;
        dotNetRuntimeAdmission = options.DotNetRuntimeAdmission
            ?? InstalledDotNetRuntimeAdmission.CreateForCurrentBuild();
        pawnIoPrerequisite = options.PawnIoPrerequisite ?? new PawnIoPrerequisite(new WindowsPawnIoSetupOperations(paths));
        setupExecutablePath = options.SetupExecutablePath
            ?? Environment.ProcessPath
            ?? throw new InvalidOperationException("The OpenBlade setup executable path is unavailable.");
        currentUserSid = ResolveCurrentUserSid(options.CurrentUserSid);
    }

    public string CurrentUserSid => currentUserSid;

    public Task<bool> EnsureCpuTemperaturePrerequisiteAsync(string stagedPayloadDirectory, CancellationToken cancellationToken) =>
        pawnIoPrerequisite.EnsureAsync(stagedPayloadDirectory, cancellationToken);

    internal static string ResolveCurrentUserSid(string? enrolledUserSid)
    {
        if (enrolledUserSid is null)
        {
            return WindowsIdentity.GetCurrent().User?.Value
                ?? throw new InvalidOperationException("The installing user's SID is unavailable.");
        }

        try
        {
            SecurityIdentifier identity = new(enrolledUserSid);
            if (!identity.IsAccountSid()
                || identity.AccountDomainSid is null
                || !string.Equals(identity.Value, enrolledUserSid, StringComparison.Ordinal))
            {
                throw new InvalidDataException(
                    "The local-development enrollment must contain a canonical account SID.");
            }

            return identity.Value;
        }
        catch (ArgumentException exception)
        {
            throw new InvalidDataException(
                "The local-development enrollment contains an invalid account SID.",
                exception);
        }
    }

    public async Task<SetupInstallLifecycleState> CaptureInstallLifecycleStateAsync(
        CancellationToken cancellationToken)
    {
        SetupServiceState? state = await serviceControl.GetStateAsync(ServiceName, cancellationToken);
        SetupStartupRegistration tray = signInTaskScheduler.GetState(SignInTaskNames.Tray)
            != SignInTaskState.Missing
            ? SetupStartupRegistration.SignInTask
            : fileOperations.FileExists(paths.StartupFile)
                || fileOperations.FileExists(paths.LegacyTrayStartupFile)
                || fileOperations.FileExists(paths.LegacyStartupFile)
                ? SetupStartupRegistration.Shortcut
                : SetupStartupRegistration.None;
        SetupStartupRegistration sessionAgent = signInTaskScheduler.GetState(SignInTaskNames.SessionAgent)
            != SignInTaskState.Missing
            ? SetupStartupRegistration.SignInTask
            : fileOperations.FileExists(paths.SessionAgentStartupFile)
                || fileOperations.FileExists(paths.LegacySessionAgentStartupFile)
                ? SetupStartupRegistration.Shortcut
                : SetupStartupRegistration.None;
        bool startMenuShortcutExisted = fileOperations.FileExists(paths.StartMenuFile);
        bool uninstallShortcutExisted = fileOperations.FileExists(paths.UninstallStartMenuFile);
        bool uninstallRegistrationExisted = uninstallRegistration.Exists();
        BundleOwnershipIdentity? bundleOwnership =
            bundleOwnershipRegistration.Capture();
        bool dynamicLightingIdentityRegistered =
            await dynamicLightingIdentityRegistration.IsRegisteredAsync(
                paths.InstallDirectory,
                CurrentUserSid,
                cancellationToken);
        string? managedPath = null;
        // A retired native selection is history. When Windows still runs the
        // fixed managed Service, that Service is the predecessor, for example
        // after an earlier native install failed and Setup restored it.
        if (priorNativeSelection?.Record.Phase == NativeEpochPhase.Retired && state is not null
            && IsManagedService(await ReadInstalledServiceAsync(cancellationToken)))
        {
            priorNativeSelection.Dispose();
            priorNativeSelection = null;
            ServiceTransition = SetupServiceTransition.Unchanged;
        }
        if (selectedNativeTransaction is not null && state is not null && priorNativeSelection is null)
        {
            // Only the fixed managed predecessor may be restarted on this path.
            // Capture its exact SCM configuration before any transition mutation.
            var observed = await ReadInstalledServiceAsync(cancellationToken);
            managedPath = ManagedServicePath;
            if (!IsManagedService(observed))
            { throw new InvalidDataException("The prior service is not the verified fixed managed predecessor."); }
        }
        // Without a store there is nothing native, and nothing more is read.
        nativeStore = priorNativeSelection is null ? ObserveNativeStore(paths.NativeStoreDirectory) : NativeStorePresence.Absent;
        bool nativeService = nativeStore != NativeStorePresence.Absent && state is not null && await IsNativeServiceAsync(cancellationToken);
        return new(
            new(state is not null, state == SetupServiceState.Running)
            {
                WasBlocked = state == SetupServiceState.Running && await IsServiceBlockedAsync(cancellationToken),
                Kind = priorNativeSelection is not null ? SetupServicePredecessorKind.Native
                    : state is null ? SetupServicePredecessorKind.Absent
                    : nativeService ? SetupServicePredecessorKind.UnopenedNative
                    : SetupServicePredecessorKind.Managed,
                ExecutablePath = managedPath,
                // Only a switch from managed. No managed Service ran since a
                // native one took over, so an upgrade of that one skips this.
                NativeSwitchRefusal = incomingMailbox is not null && priorNativeSelection is null && state is not null
                    ? SwitchFromManaged.DescribeRefusalBeforeStop() : null,
            },
            new(
                tray,
                sessionAgent,
                startMenuShortcutExisted,
                uninstallShortcutExisted,
                uninstallRegistrationExisted),
            bundleOwnership is not null,
            dynamicLightingIdentityRegistered,
            bundleOwnership is null
                || bundleOwnershipRegistration.IsOwnedByCurrentBuild(bundleOwnership))
        {
            BundleOwnership = bundleOwnership,
        };
    }

    // Whether the Service runs only to say that it did not take over the laptop.
    // Its process shows that to a Setup of every version, and nothing is asked of
    // the Service. What cannot be read does not say so, and Setup goes on as with
    // any other Service.
    private async Task<bool> IsServiceBlockedAsync(CancellationToken cancellationToken)
    {
        try
        {
            return await serviceControl.GetStatusAsync(ServiceName, cancellationToken) is { State: SetupServiceState.Running, ProcessId: { } process }
                && IsBlockedServiceProcess(process);
        }
        catch (Exception failure) when (!cancellationToken.IsCancellationRequested)
        {
            DiagnosticTrace.TraceException(nameof(WindowsSetupPlatform), nameof(IsServiceBlockedAsync), failure);
            return false;
        }
    }

    // Beside an open epoch the managed Service runs only to say that it may not
    // take over. It never had the laptop, so there is no stop to prove and no
    // handoff to ask it for. Stopped here, this run goes on as it does when that
    // Service is not running.
    private async Task StopBlockedServiceAsync(CancellationToken cancellationToken)
    {
        if (priorNativeSelection is null or { Record.Phase: NativeEpochPhase.Retired } || !await IsServiceBlockedAsync(cancellationToken)) { return; }
        await StopServiceAndWaitForExitAsync(cancellationToken);
    }

    // Recognizes a native Service by where its image is, and nothing else, so
    // a managed one that was reconfigured by hand is still replaced.
    private async Task<bool> IsNativeServiceAsync(CancellationToken cancellationToken) =>
        WindowsNativeEpochFiles.RunsFromStore(paths.NativeStoreDirectory, (await ReadInstalledServiceAsync(cancellationToken)).CommandLine);

    // For the capture, which runs before any change. A failure there is all
    // that the user sees of this Setup.
    private async Task<SetupCandidateServiceObservation> ReadInstalledServiceAsync(CancellationToken cancellationToken)
    {
        try { return await ReadPredecessorService(cancellationToken); }
        catch (Win32Exception failure)
        {
            throw new InvalidOperationException("Setup could not read the settings of the installed OpenBlade service. The installed version was not changed. "
                + "Restart Windows, then try again.", failure);
        }
    }

    // The managed Service reads the native records before it takes control, and
    // only says so when it cannot accept them. Setup asks the same reader
    // first (ManagedMailboxStartup.RequireAdmissible), so that it does not
    // replace a version only to put it back. It stays out of three cases:
    // without a store there is nothing to read; a store that Setup did not
    // create, or whose owner nobody can read, says nothing about OpenBlade; and
    // a Setup that installs a native version, or opened the store to retire
    // one, has its own checks.
    public async Task RequireManagedServiceCanStartAsync(CancellationToken cancellationToken)
    {
        if (nativeStore is NativeStorePresence.Absent or NativeStorePresence.Foreign or NativeStorePresence.Unreadable) { return; }
        if (nativeStore == NativeStorePresence.DeletePending)
        { throw new InvalidOperationException(SetupStrings.Format(WindowsNativeEpochFiles.StoreIsBeingDeletedText, paths.NativeStoreDirectory)); }
        if (selectedNativePackage is not null || selectedNativeTransaction is not null) { return; }
        if (await Task.Run(() => DescribeUnreadNativeRecords(cancellationToken), cancellationToken) is { } refusal)
        { throw new SetupNativeRecordsRefusedException(refusal); }
    }

    internal static string SetAsideUnfinishedText =>
        SetupStrings.Get("Setup has not finished setting aside the damaged records of another OpenBlade version. Nothing was changed. Run this installer again.");

    internal static string SetAsideNoteDamagedText =>
        SetupStrings.Get("OpenBlade cannot start on this computer, because Setup's own note about damaged records that it moved earlier is damaged. Nothing was changed. Report a problem on GitHub.");

    private string? DescribeUnreadNativeRecords(CancellationToken cancellationToken)
    {
        try
        {
            // Admit waits for a lock as long as the Service does.
            return NativeCustodyAdmission.Admit<string?>(() =>
            {
                ManagedMailboxStartup.RequireAdmissible(
                    () => ManagedMailboxNativeCustody.AcquireForReading(ReadNativeStore(paths.NativeStoreDirectory), ManagedServiceTrust), ReadManagedHandoff);
                return null;
            }, ManagedServiceTrust, NativeRecordsWait ?? (time =>
            {
                cancellationToken.WaitHandle.WaitOne(time);
                cancellationToken.ThrowIfCancellationRequested();
            }));
        }
        catch (NativeCustodyContentionException held)
        {
            DiagnosticTrace.TraceException(nameof(WindowsSetupPlatform), nameof(DescribeUnreadNativeRecords), held);
            return SetupStrings.Get("Setup could not check the records of another OpenBlade version, because a program is using them. Nothing was changed. Run this installer again. If this happens again, restart the computer and try again.");
        }
        catch (Exception refused) when (refused is NativeCustodyFenceException or Win32Exception)
        {
            DiagnosticTrace.TraceException(nameof(WindowsSetupPlatform), nameof(DescribeUnreadNativeRecords), refused);
            // First, because the records that are still there may name a version.
            if (refused.InnerException is NativeSetAsideUnfinishedException)
            { return SetAsideUnfinishedText; }
            if (refused.InnerException is NativeSetAsideNoteException)
            { return SetAsideNoteDamagedText; }
            if (HoldsFencingSelection())
            { return SetupStrings.Get("This installer's version of OpenBlade cannot start on this computer, because a later version was not removed completely. Nothing was changed. Run the installer of the later version again."); }
            if (ManagedServiceTrustsMore && refused.InnerException is NativePackageTrustRefusedException) { return null; }
            // Setup writes a log for the graphical installer, not when it is
            // started on its own from a command line.
            return progressReporter.WritesLog
                ? SetupStrings.Get("This version of OpenBlade cannot start on this computer, because it cannot read the records that another version left here. Nothing was changed. Install the newest OpenBlade version. If this is already the newest version, report a problem on GitHub and attach the setup log.")
                : SetupStrings.Get("This version of OpenBlade cannot start on this computer, because it cannot read the records that another version left here. Nothing was changed. Install the newest OpenBlade version. If this is already the newest version, report a problem on GitHub.");
        }
    }

    // Only chooses the text. A released Setup can replace or remove a native
    // Service without retiring its epoch, and then that version's own installer
    // is the way out.
    private bool HoldsFencingSelection()
    {
        try
        {
            using var store = ReadNativeStore(paths.NativeStoreDirectory);
            return store.ReadCurrent() is { } selected && NativeEpochRecord.FencesManagedService(selected);
        }
        catch (Exception failure) when (failure is IOException or InvalidDataException or UnauthorizedAccessException or Win32Exception)
        {
            DiagnosticTrace.TraceException(nameof(WindowsSetupPlatform), nameof(HoldsFencingSelection), failure);
            return false;
        }
    }

    private string ManagedServicePath => Path.Combine(paths.InstallDirectory, "OpenBlade.Service.exe");
    private bool IsManagedService(SetupCandidateServiceObservation observed) =>
        observed.ServiceType == 0x10 && observed.StartType == 2 && observed.Account == "LocalSystem"
        && observed.CommandLine == $"\"{ManagedServicePath}\"";

    // The native build takes it before it opens the native store, and the runner
    // of that Setup finds it taken.
    public IDisposable? EnterRun()
    {
        if (runEntered) { return null; }
        var run = SetupRunLock.Take(paths);
        runEntered = true;
        return run;
    }

    // Before anything opens the native store or changes the installation.
    public Task PrepareRecordsAsideAsync(CancellationToken cancellationToken) => RecordsAside.PrepareInstallAsync(cancellationToken);

    public Task<bool> FinishRecordsAsideAsync(CancellationToken cancellationToken) => RecordsAside.FinishBeforeUninstallAsync(cancellationToken);

    public Task TakeBackRecordsRequestAsync(CancellationToken cancellationToken) => RecordsAside.TakeBackRequestAsync(cancellationToken);

    public Task<Exception> ExplainRecordsAsync(Exception failure, bool refusedRecords, CancellationToken cancellationToken) =>
        RecordsAside.ExplainAsync(failure, refusedRecords, cancellationToken);

    public Task<int> SetRecordsAsideAsync(CancellationToken cancellationToken) => RecordsAside.RunAsync(RecordsAsideWindow, cancellationToken);

    // One for the whole run: it remembers what this run moved.
    private SetupRecordsAside RecordsAside => recordsAside ??= new(new(
        paths, new SetAsideServiceSwitch(serviceControl, ReadInstalledServiceAsync), serviceControl, processOperations, guardianQuiescenceGuard, RestartSigns,
        OpenStore: () => ReadNativeStore(paths.NativeStoreDirectory),
        OpenFolder: folder => OpenProtectedFolder(folder),
        ProtectMachineData: token => ProtectMachineDataAsync(token, includeDescendants: false),
        EndTrayAndAgent: async token =>
        {
            await StopProgramsOfAnyVersionAsync("OpenBlade.Tray", TrayShutdownEndpoint.ForExecutablePath, "tray", token);
            await StopProgramsOfAnyVersionAsync("OpenBlade.SessionAgent", SessionAgentShutdownEndpoint.ForExecutablePath, "session agent", token);
        },
        RegisteredVersions: () => ((string?[])[bundleOwnershipRegistration.Capture()?.InstalledVersion, uninstallRegistration.ReadVersion()]).OfType<string>(),
        ReleaseTrust, progressReporter, OwnVersion, TimeProvider.System));

    // A guardian ends by itself when its Service stops. While the Service runs,
    // only the checks after its stop can tell whether one stayed, but a
    // reservation that is not that Service's stays in any case.
    public async Task RequireNoStrandedGuardianAsync(CancellationToken cancellationToken)
    {
        SetupServiceStatus? service = await serviceControl.GetStatusAsync(ServiceName, cancellationToken);
        if (service?.State == SetupServiceState.Running) { guardianQuiescenceGuard.EnsureNoForeignReservation(service.ProcessId); }
        else { guardianQuiescenceGuard.EnsureClear(); }
    }

    public async Task PrepareServiceForInstallAsync(CancellationToken cancellationToken)
    {
        await StopBlockedServiceAsync(cancellationToken);
        long stopStarted = System.Diagnostics.Stopwatch.GetTimestamp();
        using var nativeStop = await CaptureNativeStopAsync(cancellationToken);
        SetupServiceState? state = await serviceControl.GetStateAsync(ServiceName, cancellationToken);
        // Rollback calls this again to confirm that nothing runs. The handoff
        // was confirmed once, against a process that has exited since.
        bool needsHandoff = incomingMailbox is not null && selectedNativeTransaction?.HasManagedHandoff != true;
        if (needsHandoff && state != SetupServiceState.Running) { await CloseNeverStartedSelectionAsync(state, cancellationToken); }
        using var managedStop = needsHandoff ? await CaptureManagedMailboxStopAsync(state, cancellationToken) : null;

        await StopPredecessorServiceAsync(nativeStop, [ServiceNotActive], cancellationToken);
        stopStarted += await WaitForGuardianExitAsync(cancellationToken);
        if (managedStop is not null)
        {
            var transfer = managedTransfer ?? throw new IOException("Managed handoff request was not retained.");
            await SetupManagedMailboxAdmission.ConfirmAsync(managedStop, transfer,
                TimeSpan.FromSeconds(30) - System.Diagnostics.Stopwatch.GetElapsedTime(stopStarted), cancellationToken).ConfigureAwait(false);
            // The stop itself may leave a HyperBoost restore or a laptop control
            // unfinished. Not before the exit is confirmed: without that record
            // the managed Service could not start again after this refusal.
            SwitchFromManaged.RequireFinishedAfterStop();
            (selectedNativeTransaction ?? throw new IOException("Native payload must be staged before managed handoff."))
                .BindManagedHandoff(transfer);
            managedTransfer = null;
        }
        await ConfirmNativeStopAsync(nativeStop, TimeSpan.FromSeconds(30) - System.Diagnostics.Stopwatch.GetElapsedTime(stopStarted), cancellationToken).ConfigureAwait(false);
        ServiceTransition = priorNativeSelection is null ? SetupServiceTransition.ManagedPrepared : SetupServiceTransition.NativeRetired;
    }

    // An earlier run may have left its epoch open. The managed Service refuses
    // to start behind it, so no handoff could ever follow. When nothing native
    // started from that epoch it is closed here, and the run ends: the handoff
    // still needs the managed Service running. The proof is custody's own, read
    // from disk. Whatever it refuses leaves the selection to the handoff
    // capture below, which refuses it as before.
    private async Task CloseNeverStartedSelectionAsync(SetupServiceState? state, CancellationToken cancellationToken)
    {
        if (priorNativeSelection is null) { return; }
        try { priorNativeSelection.RetireNeverStarted(); }
        catch (Exception refusal) when (refusal is IOException or InvalidDataException or UnauthorizedAccessException)
        {
            DiagnosticTrace.TraceException(nameof(WindowsSetupPlatform), nameof(CloseNeverStartedSelectionAsync), refusal);
            return;
        }
        ServiceTransition = SetupServiceTransition.NativeRetired;
        if (state is not null) { await ReturnServiceFromClosedEpochAsync(priorNativeSelection, cancellationToken); }
        throw new SetupNativeRecordsClosedException();
    }

    // The earlier run may have ended after it configured the Service for the
    // closed epoch and before it asked Windows to start it. An ordinary Setup
    // refuses to replace such a Service, so the managed path goes back here,
    // without a start. The records are closed first, because closing them is
    // the proof that nothing started. A run that ends in between is repeated:
    // the closed epoch passes the same check again.
    private async Task ReturnServiceFromClosedEpochAsync(WindowsNativeInstalledSelection closed, CancellationToken cancellationToken)
    {
        try
        {
            string configured = (await ReadPredecessorService(cancellationToken)).CommandLine;
            if (!WindowsNativeEpochFiles.RunsFromStore(closed.StoreRoot, configured)) { return; }
            if (!string.Equals(configured, $"\"{closed.ServicePath}\"", StringComparison.OrdinalIgnoreCase))
            {
                throw new SetupNativeRecordsClosedException($"Setup does not expect this file of the OpenBlade service: '{configured.Trim('"')}'. "
                    + "Report this at https://github.com/OpenBladeProject/openblade-core/issues.");
            }
            // Also when that file is missing. The previous version's installer
            // brings it back, but refuses a Service that names a native image.
            await ConfigureServiceAsync(startService: false, cancellationToken, ManagedServicePath);
        }
        catch (Exception failure) when (failure is not (SetupNativeRecordsClosedException or OperationCanceledException))
        {
            throw new SetupNativeRecordsClosedException("OpenBlade is stopped. Setup closed the records of an install that did not finish, "
                + "but could not return the OpenBlade service to the previous version. Run this installer again.", failure);
        }
    }

    private async Task<ISetupOriginalManagedProcess> CaptureManagedMailboxStopAsync(SetupServiceState? state, CancellationToken token)
    {
        if (priorNativeSelection is { Record.Phase: not NativeEpochPhase.Retired })
        { throw new IOException("Native mailbox observation requires a running handoff-capable managed upgrade first."); }
        // It has no run that it could hand over.
        if (await IsServiceBlockedAsync(token)) { throw new SetupServiceBlockedException(); }
        if (state != SetupServiceState.Running)
        {
            throw new InvalidOperationException("This installer takes over from a running version of OpenBlade, and OpenBlade is not running. "
                + "Run the previous version's installer, then run this installer again.");
        }
        var files = OpenManagedHandoffStore();
        ISetupOriginalManagedProcess? original = null;
        IAuthenticatedManagedPackage? authenticated = null;
        try
        {
            byte[] runBytes = files.ReadCurrent() ?? throw new IOException("Managed handoff upgrade prerequisite is missing.");
            var run = ManagedMailboxRun.Parse(runBytes);
            using var bound = files.OpenFile(Path.Combine(files.Root, "run-binding-" + run.Run + ".bin"));
            var binding = ManagedMailboxBuildBinding.Parse(WindowsNativeEpochFiles.ReadBounded(bound));
            var incoming = incomingMailbox ?? throw new IOException("Incoming mailbox package identity is unavailable.");
            if (binding.RunDigest != NativeCanonical.Digest(runBytes) || binding.Installation != incoming.Installation)
            { throw new IOException("Managed predecessor installation/run differs from the authenticated incoming package."); }
            // The incoming package's trust domain authenticates its managed predecessor.
            authenticated = incoming.Trust.OpenEnrolledManaged(files, binding.Package);
            if (authenticated.Installation != binding.Installation || authenticated.EnrollmentDigest != binding.Enrollment)
            { throw new IOException("Managed predecessor trust enrollment changed."); }
            var identity = authenticated.AuthenticateInstalled(paths.InstallDirectory);
            if (identity.Executable != run.Executable || identity.Closure != run.Assembly || identity.Module != run.Module)
            { throw new IOException("Managed original build differs from its signed preserved package."); }
            using var installed = OpenProtectedFolder(paths.InstallDirectory);
            using var executable = installed.OpenFile(Path.Combine(installed.Root, "OpenBlade.Service.exe"));
            string digest = Convert.ToHexStringLower(System.Security.Cryptography.SHA256.HashData(executable));
            if (digest != run.Executable) { throw new IOException("Managed handoff build differs from the original run."); }
            original = RetainPredecessorProcess(await ReadPredecessorService(token),
                Path.Combine(paths.InstallDirectory, "OpenBlade.Service.exe"), digest);
            if (run.Process != original.Launch.ProcessId.ToString(System.Globalization.CultureInfo.InvariantCulture) + ":"
                + original.Launch.CreationFileTimeUtc.ToString(System.Globalization.CultureInfo.InvariantCulture))
            { throw new IOException("Managed handoff run belongs to a different process instance."); }
            managedTransfer = new(files, runBytes, new(NativeCanonical.Digest(runBytes),
                incoming.Installation, nativeRequest.ToString("N"), incoming.Package), authenticated);
            return original;
        }
        catch { authenticated?.Dispose(); original?.Dispose(); files.Dispose(); throw; }
    }

    public async Task<ISetupPayloadTransaction> StagePayloadAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        dotNetRuntimeAdmission.EnsureAvailable();
        var payload = await SetupPayloadTransaction.StageAsync(
            paths,
            payloadDirectory,
            payloadFileSystem,
            cancellationToken,
            progressReporter,
            guardianQuiescenceGuard.EnsureClear);
        if (selectedNativePackage is null) { return payload; }
        try
        {
            BindSelectedNativeTransaction(new SetupNativePackageTransaction(payload,
                OpenNativeProductStore(), selectedNativePackage, nativeRequest,
                readiness: NativeReadiness, managedTransfer: managedTransfer));
            managedTransfer = null;
            selectedNativePackage = null;
            return selectedNativeTransaction ?? throw new InvalidOperationException("Native selection was not bound.");
        }
        catch { await payload.DisposeAsync(); throw; }

    }

    public async Task RestoreServiceInstallStateAsync(
        SetupServiceInstallState priorState,
        CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(priorState);
        if (selectedNativeTransaction?.RequiresExplicitNativeRecovery == true
            || priorState.Kind == SetupServicePredecessorKind.Native && priorNativeSelection is null
            || ServiceTransition is SetupServiceTransition.NativeRetirementPossible or SetupServiceTransition.NativeRetired)
        { throw new NativeRecoveryException(NativeRecoveryReason.PreStartTransitionInterrupted, "Native predecessor retirement requires explicit recovery; a retired or unprepared service path cannot be restored."); }
        if (priorState.Kind == SetupServicePredecessorKind.Native)
        {
            await RestoreNativeServiceAsync(priorNativeSelection!, priorState, cancellationToken);
            return;
        }
        if (!priorState.Existed)
        {
            await RemoveServiceAsync(cancellationToken);
            return;
        }

        SetupServiceState? current = await ReadSettledServiceStateAsync(cancellationToken);
        if (priorState.WasRunning)
        {
            bool stopped = current != SetupServiceState.Running;
            if (stopped || selectedNativeTransaction is not null)
            {
                await ConfigureServiceAsync(startService: false, cancellationToken, RestoreManagedPath(priorState));
            }
            if (stopped) { await StartInstalledServiceAgainAsync(paths.InstallDirectory, cancellationToken); }

            await VerifyRestoredManagedServiceAsync(priorState, cancellationToken);
            return;
        }

        await StopServiceAndWaitForExitAsync(cancellationToken);
        if (current is null || selectedNativeTransaction is not null)
        {
            // Configuration may already name the incoming native image even
            // though StartService was never submitted. Restore the captured path
            // for a stopped predecessor too, without starting it.
            await ConfigureServiceAsync(startService: false, cancellationToken, RestoreManagedPath(priorState));
        }
    }

    // One that did not control the laptop before is back when it says so again. It
    // can be of a version whose answer this Setup does not understand, so its sign
    // is enough. It shows the sign before it answers anything.
    private async Task VerifyRestoredManagedServiceAsync(SetupServiceInstallState priorState, CancellationToken cancellationToken)
    {
        ExceptionDispatchInfo? unhealthy = null;
        try { await VerifyServiceHealthAsync("rollback", cancellationToken); }
        catch (Exception failure) when (!cancellationToken.IsCancellationRequested) { unhealthy = ExceptionDispatchInfo.Capture(failure); }
        bool saysSo = unhealthy?.SourceException is SetupServiceBlockedException;
        if (saysSo || await IsServiceBlockedAsync(cancellationToken))
        {
            if (priorState.WasBlocked) { return; }
            if (!saysSo) { throw new SetupServiceBlockedException(); }
        }
        unhealthy?.Throw();
    }

    // For an epoch that Setup did not change. Windows still names its Service, or
    // the managed one that the epoch blocks.
    private async Task RestoreNativeServiceAsync(WindowsNativeInstalledSelection selection, SetupServiceInstallState priorState, CancellationToken cancellationToken)
    {
        selection.RequireCurrent();
        if (!priorState.WasRunning) { return; }
        bool running = await ReadSettledServiceStateAsync(cancellationToken) == SetupServiceState.Running;
        var (image, digest) = (priorState.WasBlocked ? ManagedServicePath : selection.ServicePath, selection.ServiceSha256);
        if ((await ReadPredecessorService(cancellationToken)).CommandLine != $"\"{image}\"")
        { throw new InvalidDataException("Windows names another file for the OpenBlade service, so Setup did not start it."); }
        // The Service starts as it does with Windows, when no Setup holds its files.
        selection.Dispose();
        if (!running) { await StartInstalledServiceAgainAsync(Path.GetDirectoryName(image)!, cancellationToken); }
        if (priorState.WasBlocked) { await VerifyRestoredManagedServiceAsync(priorState, cancellationToken); return; }
        await VerifyServiceHealthAsync("rollback", cancellationToken,
            (token, _) => NativeReadiness.VerifyRunningAsync(image, digest, token), ServiceHealthTimeout);
    }

    // A Service that took longer to stop than Setup waits is still stopping, and
    // Windows starts one again by itself after a crash.
    private async Task<SetupServiceState?> ReadSettledServiceStateAsync(CancellationToken cancellationToken)
    {
        long started = Stopwatch.GetTimestamp();
        while (true)
        {
            try { return await serviceControl.GetStateAsync(ServiceName, cancellationToken); }
            catch (InvalidOperationException) when (Stopwatch.GetElapsedTime(started) < TimeSpan.FromSeconds(30)) { }
            await Task.Delay(ServiceStatePoll, cancellationToken);
        }
    }

    // After a run that stopped the Service and then refused. A Service that
    // starts beside an open reservation blocks its own hardware access, but not
    // the guardian that owns the fans, so Setup does not start one beside it.
    private async Task StartInstalledServiceAgainAsync(string directory, CancellationToken cancellationToken)
    {
        // Windows can report the Service stopped before its process has ended.
        // Until then the process keeps its locks and can still close the reservation.
        await SetupServiceQuiescence.StopAsync(serviceControl, processOperations, directory, TimeSpan.FromSeconds(30), cancellationToken);
        try { guardianQuiescenceGuard.EnsureNoFanOwner(); }
        catch (InvalidOperationException refusal)
        { throw new InvalidOperationException("OpenBlade was not started again, because Fan Stop may still control the fans. It starts when the computer restarts.", refusal); }
        // Windows may have started it since Setup read its state.
        await StartServiceAsync(cancellationToken, ServiceAlreadyRunning);
    }

    private string RestoreManagedPath(SetupServiceInstallState priorState)
    {
        string expected = Path.Combine(paths.InstallDirectory, "OpenBlade.Service.exe");
        if (selectedNativeTransaction is not null && priorState.ExecutablePath != expected)
        { throw new InvalidDataException("Managed rollback requires the exact captured predecessor path."); }
        return priorState.ExecutablePath ?? expected;
    }

    public async Task WriteAuthorizedUserSidAsync(string sid, CancellationToken cancellationToken)
    {
        SecurityIdentifier identity;
        try
        {
            identity = new SecurityIdentifier(sid?.Trim() ?? string.Empty);
        }
        catch (ArgumentException exception)
        {
            throw new ArgumentException("A valid Windows account SID is required.", nameof(sid), exception);
        }

        if (!identity.IsAccountSid())
        {
            throw new ArgumentException("A valid Windows account SID is required.", nameof(sid));
        }

        await ProtectMachineDataAsync(cancellationToken, includeDescendants: true);
        await sidWriter.WriteAsync(
            new AuthorizedSidWriteRequest(
                Path.Combine(paths.MachineDataDirectory, "authorized-user.sid"),
                identity.Value),
            cancellationToken);
    }

    public async Task InstallServiceAsync(CancellationToken cancellationToken)
    {
        // Multi-user setup no longer writes a legacy authorized-user SID.
        // Protect the shared root before the service inspects ownership journals.
        // Do not re-own existing descendants: that could grant trust to an
        // untrusted recovery record. Subsystems still validate their own state.
        await ProtectMachineDataAsync(cancellationToken, includeDescendants: false);
        guardianQuiescenceGuard.EnsureClear();
        await ConfigureServiceAsync(startService: true, cancellationToken);
    }

    private Task ProtectMachineDataAsync(CancellationToken cancellationToken, bool includeDescendants)
    {
        if (!SetupPaths.IsExactOpenBladeDirectory(
            paths.MachineDataDirectory,
            paths.MachineDataRoot))
        {
            throw new InvalidOperationException(
                $"Refusing to secure unexpected machine data path '{paths.MachineDataDirectory}'.");
        }

        return machineDataDirectorySecurity.ProtectAsync(
            paths.MachineDataDirectory,
            cancellationToken,
            includeDescendants);
    }

    public Task InstallUninstallerAsync(CancellationToken cancellationToken) =>
        installedUninstallerWriter.WriteVerifiedAsync(
            new InstalledUninstallerWriteRequest(
                setupExecutablePath,
                Path.Combine(paths.InstallDirectory, "OpenBlade.Setup.exe")),
            cancellationToken);

    private async Task ConfigureServiceAsync(
        bool startService,
        CancellationToken cancellationToken, string? restoredManagedPath = null)
    {
        string serviceExecutable = restoredManagedPath ?? selectedNativeTransaction?.SelectedServicePath() ?? Path.Combine(paths.InstallDirectory, "OpenBlade.Service.exe");
        bool serviceExists = await serviceControl.ExistsAsync(ServiceName, cancellationToken);
        await serviceControl.RunAsync(
            [serviceExists ? "config" : "create", ServiceName, "binPath=", $"\"{serviceExecutable}\"", "start=", "auto", "obj=", "LocalSystem", "DisplayName=", "OpenBlade Service"],
            Array.Empty<int>(),
            cancellationToken);
        await serviceControl.RunAsync(["description", ServiceName, "OpenBlade hardware control and profile service"], Array.Empty<int>(), cancellationToken);
        await serviceControl.RunAsync(
            ["failure", ServiceName, "reset=", "86400", "actions=", "restart/5000/restart/15000/restart/60000"],
            Array.Empty<int>(),
            cancellationToken);
        await serviceControl.RunAsync(["failureflag", ServiceName, "1"], Array.Empty<int>(), cancellationToken);
        if (startService)
        {
            cancellationToken.ThrowIfCancellationRequested();
            if (restoredManagedPath is null) { selectedNativeTransaction?.MarkNativeStartupPossible(); }
            await StartServiceAsync(cancellationToken);
        }
    }

    private async Task StartServiceAsync(CancellationToken cancellationToken, params int[] acceptedStartErrors)
    {
        await serviceControl.RunAsync(["start", ServiceName], acceptedStartErrors, cancellationToken);
        await serviceControl.WaitForStateAsync(
            ServiceName,
            SetupServiceState.Running,
            TimeSpan.FromSeconds(30),
            cancellationToken);
    }

    public Task VerifyServiceHealthAsync(CancellationToken cancellationToken)
        => VerifyServiceHealthAsync("install", cancellationToken);

    internal Task VerifyCandidateServiceHealthAsync(
        SetupCandidateLaunch expectedLaunch,
        ISetupRetainedCandidateLaunch retainedLaunch,
        Func<CancellationToken, Task<SetupCandidateServiceObservation>> readService,
        SetupServiceHealthProbe probe,
        CancellationToken cancellationToken)
    {
        var candidate = new SetupCandidateServiceVerification(expectedLaunch, retainedLaunch, readService);
        return VerifyServiceHealthAsync("candidate", cancellationToken,
            (token, timing) => probe.VerifyAsync(token, timing, candidate));
    }

    private async Task VerifyServiceHealthAsync(
        string purpose,
        CancellationToken cancellationToken,
        Func<CancellationToken, SetupServiceHealthTiming, Task>? verifyCandidate = null,
        TimeSpan? limit = null)
    {
        TimeSpan budget = limit ?? (verifyCandidate is null ? ServiceHealthTimeout : CandidateServiceHealthTimeout);
        using CancellationTokenSource timeout = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        long deadlineArmedQpc = Stopwatch.GetTimestamp();
        timeout.CancelAfter(budget);
        for (int attempt = 1; ; attempt++)
        {
            var timing = new SetupServiceHealthTiming(purpose, budget)
            {
                DeadlineArmedQpc = deadlineArmedQpc,
            };
            string outcome = "success";
            string? cause = null;
            try
            {
                await (verifyCandidate ?? healthProbe.VerifyWithTimingAsync)(timeout.Token, timing);
                return;
            }
            catch (OperationCanceledException exception) when (!cancellationToken.IsCancellationRequested)
            {
                outcome = nameof(TimeoutException);
                cause = exception.GetType().Name;
                throw new TimeoutException(
                    $"The OpenBlade service did not respond to its health check within {budget.TotalSeconds:0} seconds.",
                    exception);
            }
            // Candidate identity and retained-generation failures can also be IOExceptions.
            catch (IOException exception) when (verifyCandidate is null && attempt == 1
                && timing.Connect.Succeeded && !timeout.IsCancellationRequested
                && exception is not IpcProtocolVersionMismatchException)
            {
                // A cold start can outlast the server's first-frame window after connection.
                // GetStatus is read-only, so reconnect once within the original deadline.
                outcome = "reconnect";
                cause = exception.GetType().Name;
            }
            catch (Exception exception)
            {
                outcome = exception.GetType().Name;
                throw;
            }
            finally
            {
                timing.Report(outcome, cause, cancellationToken.IsCancellationRequested, timeout.IsCancellationRequested);
            }
        }
    }

    public Task InstallTrayStartupAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        signInTaskScheduler.Register(new SignInTaskDefinition(
            SignInTaskNames.Tray,
            Path.Combine(paths.InstallDirectory, "OpenBlade.Tray.exe"),
            paths.InstallDirectory,
            StartupShortcutArguments.Tray,
            "Starts OpenBlade when you sign in."));
        DeleteTrayStartupFiles();
        return Task.CompletedTask;
    }

    public Task RemoveTrayStartupAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        signInTaskScheduler.Delete(SignInTaskNames.Tray);
        DeleteTrayStartupFiles();
        return Task.CompletedTask;
    }

    public Task InstallSessionAgentStartupAsync(CancellationToken cancellationToken)
        => RegisterSessionAgentStartupAsync(selectedNativeTransaction?.SelectedAgentPath()
            ?? Path.Combine(paths.InstallDirectory, "OpenBlade.SessionAgent.exe"), cancellationToken);

    private Task RegisterSessionAgentStartupAsync(string executable, CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        signInTaskScheduler.Register(new SignInTaskDefinition(
            SignInTaskNames.SessionAgent, executable, Path.GetDirectoryName(executable)!, null,
            "Starts the OpenBlade Session Agent when you sign in."));
        DeleteSessionAgentStartupFiles();
        return Task.CompletedTask;
    }

    public Task RemoveSessionAgentStartupAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        signInTaskScheduler.Delete(SignInTaskNames.SessionAgent);
        DeleteSessionAgentStartupFiles();
        return Task.CompletedTask;
    }

    public async Task RestoreTrayStartupAsync(
        SetupStartupRegistration prior,
        CancellationToken cancellationToken)
    {
        RequireSafeStartupRestoration();
        switch (prior)
        {
            case SetupStartupRegistration.Shortcut:
                await shortcutWriter.CreateAsync(
                    new ShortcutRequest(
                        paths.StartupFile,
                        Path.Combine(paths.InstallDirectory, "OpenBlade.Tray.exe"),
                        paths.InstallDirectory,
                        Arguments: StartupShortcutArguments.Tray),
                    cancellationToken);
                break;
            case SetupStartupRegistration.SignInTask:
                await InstallTrayStartupAsync(cancellationToken);
                break;
        }
    }

    public async Task RestoreSessionAgentStartupAsync(
        SetupStartupRegistration prior,
        CancellationToken cancellationToken)
    {
        RequireSafeStartupRestoration();
        string agent = InstalledAgentPath;
        switch (prior)
        {
            case SetupStartupRegistration.Shortcut:
                await shortcutWriter.CreateAsync(
                    new ShortcutRequest(
                        paths.SessionAgentStartupFile,
                        agent,
                        Path.GetDirectoryName(agent)!),
                    cancellationToken).ConfigureAwait(false);
                break;
            case SetupStartupRegistration.SignInTask:
                await RegisterSessionAgentStartupAsync(agent, cancellationToken).ConfigureAwait(false);
                break;
        }
    }

    private string InstalledAgentPath => priorNativeSelection?.AgentPath ?? Path.Combine(paths.InstallDirectory, "OpenBlade.SessionAgent.exe");

    private void RequireSafeStartupRestoration()
    {
        if (selectedNativeTransaction?.RequiresExplicitNativeRecovery == true
            || ServiceTransition is SetupServiceTransition.NativeRetirementPossible or SetupServiceTransition.NativeRetired)
        { throw new NativeRecoveryException(NativeRecoveryReason.PreStartTransitionInterrupted, "Startup restoration requires a safe managed predecessor; native recovery remains fenced."); }
        priorNativeSelection?.RequireCurrent();
    }

    private void DeleteTrayStartupFiles()
    {
        fileOperations.DeleteFile(paths.StartupFile);
        if (!string.Equals(
                paths.LegacyTrayStartupFile,
                paths.StartupFile,
                StringComparison.OrdinalIgnoreCase))
        {
            fileOperations.DeleteFile(paths.LegacyTrayStartupFile);
        }
        fileOperations.DeleteFile(paths.LegacyStartupFile);
    }

    private void DeleteSessionAgentStartupFiles()
    {
        fileOperations.DeleteFile(paths.SessionAgentStartupFile);
        if (!string.Equals(
                paths.LegacySessionAgentStartupFile,
                paths.SessionAgentStartupFile,
                StringComparison.OrdinalIgnoreCase))
        {
            fileOperations.DeleteFile(paths.LegacySessionAgentStartupFile);
        }
    }

    public Task InstallStartMenuShortcutAsync(CancellationToken cancellationToken)
    {
        string trayExecutable = Path.Combine(paths.InstallDirectory, "OpenBlade.Tray.exe");
        return shortcutWriter.CreateAsync(
            new ShortcutRequest(
                paths.StartMenuFile,
                trayExecutable,
                paths.InstallDirectory),
            cancellationToken);
    }

    public Task RemoveStartMenuShortcutAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        fileOperations.DeleteFile(paths.StartMenuFile);
        return Task.CompletedTask;
    }

    public Task InstallUninstallShortcutAsync(CancellationToken cancellationToken)
    {
        string setupExecutable = Path.Combine(paths.InstallDirectory, "OpenBlade.Setup.exe");
        return shortcutWriter.CreateAsync(
            new ShortcutRequest(
                paths.UninstallStartMenuFile,
                setupExecutable,
                paths.InstallDirectory,
                "uninstall --interactive",
                SetupStrings.Get("Uninstall OpenBlade and keep saved profiles"),
                WindowStyle: 7),
            cancellationToken);
    }

    public Task RemoveUninstallShortcutAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        fileOperations.DeleteFile(paths.UninstallStartMenuFile);
        return Task.CompletedTask;
    }

    public Task InstallUninstallRegistrationAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        string setupExecutable = Path.Combine(paths.InstallDirectory, "OpenBlade.Setup.exe");
        string trayExecutable = Path.Combine(paths.InstallDirectory, "OpenBlade.Tray.exe");
        string displayVersion = typeof(WindowsSetupPlatform).Assembly
            .GetCustomAttribute<AssemblyInformationalVersionAttribute>()?
            .InformationalVersion
            ?? typeof(WindowsSetupPlatform).Assembly.GetName().Version?.ToString()
            ?? "0.0.0";
        uninstallRegistration.Install(
            new UninstallRegistrationRequest(
                displayVersion,
                paths.InstallDirectory,
                trayExecutable,
                $"\"{setupExecutable}\" uninstall --interactive"));
        return Task.CompletedTask;
    }

    public Task RemoveUninstallRegistrationAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        uninstallRegistration.Remove();
        return Task.CompletedTask;
    }

    public Task InstallBundleOwnershipAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        bundleOwnershipRegistration.Install();
        return Task.CompletedTask;
    }

    public Task RestoreBundleOwnershipAsync(
        BundleOwnershipIdentity ownership,
        CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        bundleOwnershipRegistration.Restore(ownership);
        return Task.CompletedTask;
    }

    public Task RemoveBundleOwnershipAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        bundleOwnershipRegistration.Remove();
        return Task.CompletedTask;
    }

    public Task RestoreDynamicLightingIdentityAsync(CancellationToken cancellationToken) =>
        dynamicLightingIdentityRegistration.InstallIfPresentAsync(
            paths.InstallDirectory,
            CurrentUserSid,
            cancellationToken);

    public Task RemoveDynamicLightingIdentityAsync(CancellationToken cancellationToken) =>
        dynamicLightingIdentityRegistration.RemoveIfPresentAsync(
            paths.InstallDirectory,
            CurrentUserSid,
            cancellationToken);

    public async Task RemoveServiceAsync(CancellationToken cancellationToken)
    {
        await StopBlockedServiceAsync(cancellationToken);
        long stopStarted = System.Diagnostics.Stopwatch.GetTimestamp();
        using var nativeStop = await CaptureNativeStopAsync(cancellationToken);
        await StopPredecessorServiceAsync(nativeStop, [ServiceDoesNotExist, ServiceNotActive], cancellationToken);
        if (!await serviceControl.ExistsAsync(ServiceName, cancellationToken))
        {
            guardianQuiescenceGuard.EnsureClear();
            await ConfirmNativeStopAsync(nativeStop, TimeSpan.FromSeconds(30) - System.Diagnostics.Stopwatch.GetElapsedTime(stopStarted), cancellationToken).ConfigureAwait(false);
            return;
        }

        stopStarted += await WaitForGuardianExitAsync(cancellationToken);
        await ConfirmNativeStopAsync(nativeStop, TimeSpan.FromSeconds(30) - System.Diagnostics.Stopwatch.GetElapsedTime(stopStarted), cancellationToken).ConfigureAwait(false);
        ServiceTransition = SetupServiceTransition.RemovalPossible;
        await serviceControl.RunAsync(["delete", ServiceName], [ServiceDoesNotExist], cancellationToken);
        await serviceControl.WaitForDeletionAsync(ServiceName, TimeSpan.FromSeconds(30), cancellationToken);
    }

    // The guardian of a stopped Service returns the fans to Automatic and ends
    // by itself, which can take a moment longer than the Service. Returns the
    // time this took, which does not count against the Service's stop budget.
    private async Task<long> WaitForGuardianExitAsync(CancellationToken cancellationToken)
    {
        long started = System.Diagnostics.Stopwatch.GetTimestamp();
        while (true)
        {
            try
            {
                guardianQuiescenceGuard.EnsureClear();
                return System.Diagnostics.Stopwatch.GetTimestamp() - started;
            }
            catch (InvalidOperationException) when (System.Diagnostics.Stopwatch.GetElapsedTime(started) < guardianExitTimeout) { }
            await Task.Delay(GuardianExitPoll, cancellationToken);
        }
    }

    private Task StopServiceAndWaitForExitAsync(CancellationToken cancellationToken) =>
        SetupServiceQuiescence.StopAsync(serviceControl, processOperations,
            paths.InstallDirectory, TimeSpan.FromSeconds(30), cancellationToken);

    // The managed quiescence above admits only the installed managed executable,
    // so it refuses a running native predecessor. That predecessor's exact
    // retained launch confirms its own exit later in ConfirmNativeStopAsync.
    private async Task StopPredecessorServiceAsync(
        ISetupOriginalManagedProcess? nativeStop, int[] acceptedStopErrors, CancellationToken cancellationToken)
    {
        if (nativeStop is null)
        {
            await StopServiceAndWaitForExitAsync(cancellationToken);
            return;
        }
        await serviceControl.RunAsync(["stop", ServiceName], acceptedStopErrors, cancellationToken);
        await serviceControl.WaitForStateAsync(
            ServiceName,
            SetupServiceState.Stopped,
            TimeSpan.FromSeconds(30),
            cancellationToken);
    }

    public Task StopTrayAsync(CancellationToken cancellationToken)
    {
        string installedTray = Path.Combine(paths.InstallDirectory, "OpenBlade.Tray.exe");
        return StopProcessesAsync(
            "OpenBlade.Tray",
            path => TrayProcessIdentity.IsExactInstalledExecutable(path, installedTray),
            TrayShutdownEndpoint.ForExecutablePath,
            "tray",
            cancellationToken);
    }

    public async Task StopSessionAgentAsync(CancellationToken cancellationToken)
    {
        string installedAgent = InstalledAgentPath;
        await StopProcessesAsync(
            "OpenBlade.SessionAgent",
            path => TrayProcessIdentity.IsExactInstalledExecutable(path, installedAgent),
            SessionAgentShutdownEndpoint.ForExecutablePath,
            "session agent",
            cancellationToken);
        priorNativeSelection?.Dispose();
        priorNativeSelection = null;
    }

    // A native version runs its Session Agent from the store. While its records
    // are damaged no selection names that file, so every version in the store
    // counts. Programs of that name anywhere else are left alone.
    private Task StopProgramsOfAnyVersionAsync(string processName, Func<string, string> shutdownEventName, string componentName, CancellationToken cancellationToken)
    {
        string file = processName + ".exe", installed = Path.Combine(paths.InstallDirectory, file);
        return StopProcessesAsync(processName,
            path => TrayProcessIdentity.IsExactInstalledExecutable(path, installed) || TrayProcessIdentity.IsInFolder(path, paths.NativeStoreDirectory, file),
            shutdownEventName, componentName, cancellationToken);
    }

    // Each program has a shutdown event that is named after its own path.
    private async Task StopProcessesAsync(
        string processName,
        Func<string?, bool> isInstalled,
        Func<string, string> shutdownEventName,
        string componentName,
        CancellationToken cancellationToken)
    {
        List<ISetupProcess> installedProcesses = [];
        SortedSet<string> shutdownEvents = new(StringComparer.Ordinal);
        foreach (ISetupProcess process in processOperations.GetProcessesByName(processName))
        {
            try
            {
                string? path = process.ExecutablePath;
                if (isInstalled(path))
                {
                    shutdownEvents.Add(shutdownEventName(path!));
                    installedProcesses.Add(process);
                }
                else
                {
                    process.Dispose();
                }
            }
            catch (Exception exception) when (exception is System.ComponentModel.Win32Exception or InvalidOperationException)
            {
                DiagnosticTrace.TraceException(nameof(WindowsSetupPlatform), nameof(StopProcessesAsync), exception,
                    $"component={componentName}");
                process.Dispose();
            }
        }

        if (installedProcesses.Count == 0)
        {
            return;
        }

        if (!shutdownEvents.All(processOperations.TrySignalEvent))
        {
            installedProcesses.ForEach(process => process.Dispose());
            throw new InvalidOperationException(
                $"The installed {componentName} process does not expose its shutdown event.");
        }

        try
        {
            foreach (ISetupProcess process in installedProcesses)
            {
                await process.WaitForExitAsync(cancellationToken).WaitAsync(TimeSpan.FromSeconds(10), cancellationToken);
            }
        }
        catch (TimeoutException exception)
        {
            throw new InvalidOperationException(
                $"The installed {componentName} process did not exit; binaries were not removed.",
                exception);
        }
        finally
        {
            installedProcesses.ForEach(process => process.Dispose());
        }
    }

    public bool HoldsReplacedVersion() => SetupPayloadLeftovers.AnyHoldsReplacedVersion(paths, payloadFileSystem);

    public Task RemoveBinariesAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        guardianQuiescenceGuard.EnsureClear();
        SetupPayloadLeftovers.RemoveAll(paths, payloadFileSystem, guardianQuiescenceGuard.EnsureClear);
        guardianQuiescenceGuard.EnsureClear();
        DeleteOwnedDirectoryIfPresent(paths.InstallDirectory, paths.ProgramFilesRoot);

        return Task.CompletedTask;
    }

    public Task RemoveDataAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        guardianQuiescenceGuard.EnsureClear();
        DeleteOwnedDirectoryIfPresent(paths.MachineDataDirectory, paths.MachineDataRoot);
        DeleteOwnedDirectoryIfPresent(paths.UserDataDirectory, paths.UserDataRoot);
        SetupRecordsAside.ReportKept(paths);
        return Task.CompletedTask;
    }

    private static void DeleteOwnedDirectoryIfPresent(string directory, string knownFolderRoot)
    {
        if (!SetupPaths.IsExactOpenBladeDirectory(directory, knownFolderRoot))
        {
            throw new InvalidOperationException($"Refusing to recursively delete unexpected path '{directory}'.");
        }

        if (Directory.Exists(directory))
        {
            Directory.Delete(directory, recursive: true);
        }
    }

}
