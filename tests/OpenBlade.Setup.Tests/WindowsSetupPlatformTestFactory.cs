using OpenBlade.NativeCustody;
using OpenBlade.Setup;

namespace OpenBlade.Setup.Tests;

internal static class WindowsSetupPlatformTestFactory
{
    public static WindowsSetupPlatform Create(
        ISetupServiceControl? serviceControl = null,
        IStartupShortcutWriter? shortcutWriter = null,
        IAuthorizedUserSidWriter? sidWriter = null,
        ISetupServiceHealthProbe? healthProbe = null,
        ISetupFileOperations? fileOperations = null,
        ISetupProcessOperations? processOperations = null,
        // Not created: a test that needs folders passes its own.
        SetupPaths? paths = null,
        string? payloadDirectory = null,
        ISetupPayloadFileSystem? payloadFileSystem = null,
        IMachineDataDirectorySecurity? machineDataDirectorySecurity = null,
        IUninstallRegistration? uninstallRegistration = null,
        IBundleOwnershipRegistration? bundleOwnershipRegistration = null,
        IInstalledUninstallerWriter? installedUninstallerWriter = null,
        IDynamicLightingIdentityRegistration? dynamicLightingIdentityRegistration = null,
        ISetupProgressReporter? progressReporter = null,
        IDotNetRuntimeAdmission? dotNetRuntimeAdmission = null,
        string? setupExecutablePath = null,
        string? currentUserSid = null,
        ISignInTaskScheduler? signInTaskScheduler = null,
        IPawnIoPrerequisite? pawnIoPrerequisite = null,
        ISetupGuardianQuiescenceGuard? guardianQuiescenceGuard = null,
        TimeSpan? guardianExitTimeout = null,
        IAuthenticatedNativePackage? nativePackage = null,
        Guid nativeRequest = default,
        string? bundlePath = null)
    {
        paths ??= PrivatePaths();
        WindowsSetupPlatform platform = Construct(
            new WindowsSetupPlatformOptions(
                ServiceControl: serviceControl ?? NoInstalledService(),
                ShortcutWriter: shortcutWriter,
                SignInTaskScheduler: signInTaskScheduler ?? new InMemorySignInTaskScheduler(),
                SidWriter: sidWriter,
                HealthProbe: healthProbe ?? new SetupServiceHealthProbe(_ => throw NotScripted("the Service's pipe"), () => throw NotScripted("the Service's pipe")),
                FileOperations: fileOperations,
                ProcessOperations: processOperations ?? new EmptyProcessOperations(paths),
                Paths: paths,
                PayloadDirectory: payloadDirectory,
                PayloadFileSystem: payloadFileSystem,
                MachineDataDirectorySecurity: machineDataDirectorySecurity ?? NoOpMachineDataDirectorySecurity.Instance,
                UninstallRegistration: uninstallRegistration ?? NothingRegistered.Instance,
                BundleOwnershipRegistration: bundleOwnershipRegistration ?? NothingRegistered.Instance,
                InstalledUninstallerWriter: installedUninstallerWriter,
                DynamicLightingIdentityRegistration: dynamicLightingIdentityRegistration ?? NothingRegistered.Instance,
                ProgressReporter: progressReporter,
                DotNetRuntimeAdmission: dotNetRuntimeAdmission ?? AcceptingDotNetRuntimeAdmission.Instance,
                PawnIoPrerequisite: pawnIoPrerequisite ?? NothingRegistered.Instance,
                SetupExecutablePath: setupExecutablePath,
                CurrentUserSid: currentUserSid,
                // Unit fixtures must not consult installed guardian records or
                // enumerate real helpers. Guardian behavior tests inject their
                // own guard with controlled paths and process observations.
                GuardianQuiescenceGuard: guardianQuiescenceGuard ?? AcceptingGuardianQuiescenceGuard.Instance,
                GuardianExitTimeout: guardianExitTimeout,
                BundlePath: bundlePath), nativePackage, nativeRequest);
        platform.ReadPredecessorService = _ => throw NotScripted("the service configuration");
        platform.RetainPredecessorProcess = (_, _, _) => throw NotScripted("the Service's process");
        platform.IsBlockedServiceProcess = _ => false;
        platform.OpenNativeProductStore = () => throw NotScripted("the native store");
        platform.OpenManagedHandoffStore = () => throw NotScripted("the handoff store");
        platform.CreateManagedHandoffStore = () => throw NotScripted("the handoff store");
        platform.OpenProtectedFolder = folder => throw NotScripted(folder);
        return platform;
    }

    // For what the product uses itself. Nothing may be run on it.
    internal static WindowsSetupPlatform CreateWithProductSeams() => Construct(new WindowsSetupPlatformOptions(Paths: PrivatePaths()), null, default);

    // The computer that runs the tests may have OpenBlade installed. A platform
    // without a script for a part of Windows works on private paths, finds
    // nothing installed there, and throws instead of asking or changing more.
    private static InvalidOperationException NotScripted(string part) => new($"This test reached {part} without a script for it.");

    private static SetupPaths PrivatePaths()
    {
        string root = Path.Combine(Path.GetTempPath(), "OpenBlade.Setup.Tests", Guid.NewGuid().ToString("N"));
        return SetupPaths.Create(Path.Combine(root, "ProgramFiles"), Path.Combine(root, "ProgramData"),
            Path.Combine(root, "LocalData"), Path.Combine(root, "Programs", "Startup"));
    }

    private static ScSetupServiceControl NoInstalledService() => new((arguments, _) =>
        arguments[0] == "query" ? Task.FromResult(new ScProcessResult(1060, string.Empty, string.Empty)) : throw NotScripted("service control"));

    private sealed class NothingRegistered : IUninstallRegistration, IBundleOwnershipRegistration, IDynamicLightingIdentityRegistration, IPawnIoPrerequisite
    {
        internal static NothingRegistered Instance { get; } = new();

        bool IUninstallRegistration.Exists() => false;
        void IUninstallRegistration.Install(UninstallRegistrationRequest request) => throw NotScripted("Installed apps");
        void IUninstallRegistration.Remove() => throw NotScripted("Installed apps");

        BundleOwnershipIdentity? IBundleOwnershipRegistration.Capture() => null;
        bool IBundleOwnershipRegistration.IsOwnedByCurrentBuild(BundleOwnershipIdentity ownership) => throw NotScripted("the bundle registration");
        void IBundleOwnershipRegistration.Install() => throw NotScripted("the bundle registration");
        void IBundleOwnershipRegistration.Restore(BundleOwnershipIdentity ownership) => throw NotScripted("the bundle registration");
        void IBundleOwnershipRegistration.Remove() => throw NotScripted("the bundle registration");

        Task<bool> IDynamicLightingIdentityRegistration.IsRegisteredAsync(string installDirectory, string userSid, CancellationToken cancellationToken) => Task.FromResult(false);
        Task IDynamicLightingIdentityRegistration.InstallIfPresentAsync(string installDirectory, string userSid, CancellationToken cancellationToken) => throw NotScripted("the lighting identity");
        Task IDynamicLightingIdentityRegistration.RemoveIfPresentAsync(string installDirectory, string userSid, CancellationToken cancellationToken) => throw NotScripted("the lighting identity");

        Task<bool> IPawnIoPrerequisite.EnsureAsync(string stagedPayloadDirectory, CancellationToken cancellationToken) => throw NotScripted("PawnIO");
    }

    // A selected native package uses the internal native-selection constructor.
    private static WindowsSetupPlatform Construct(WindowsSetupPlatformOptions options,
        IAuthenticatedNativePackage? nativePackage, Guid nativeRequest) =>
        nativePackage is null ? new(options) : new(options, nativePackage, nativeRequest);

    private sealed class EmptyProcessOperations(SetupPaths paths) : ISetupProcessOperations
    {
        public ISetupProcess GetProcessById(int processId)
        {
            ServiceExitProcess process = new(Path.Combine(paths.InstallDirectory, "OpenBlade.Service.exe")) { Id = processId };
            process.Exit.SetResult();
            return process;
        }
        public IReadOnlyList<ISetupProcess> GetProcessesByName(string processName) => [];
        public bool TrySignalEvent(string eventName) => throw new NotSupportedException();
    }

    private sealed class NoOpMachineDataDirectorySecurity : IMachineDataDirectorySecurity
    {
        internal static NoOpMachineDataDirectorySecurity Instance { get; } = new();

        public Task ProtectAsync(string directory, CancellationToken cancellationToken, bool includeDescendants = true) =>
            Task.CompletedTask;
    }

    private sealed class AcceptingGuardianQuiescenceGuard : ISetupGuardianQuiescenceGuard
    {
        internal static AcceptingGuardianQuiescenceGuard Instance { get; } = new();

        public void EnsureClear()
        {
        }

        public void EnsureNoFanOwner()
        {
        }

        public void EnsureNoForeignReservation(int? serviceProcessId)
        {
        }
    }

    private sealed class AcceptingDotNetRuntimeAdmission : IDotNetRuntimeAdmission
    {
        internal static AcceptingDotNetRuntimeAdmission Instance { get; } = new();

        public void EnsureAvailable()
        {
        }
    }
}

internal sealed class InMemorySignInTaskScheduler : ISignInTaskScheduler
{
    private readonly Dictionary<string, SignInTaskState> states = [];

    public Action<SignInTaskDefinition>? BeforeRegister { get; set; }

    public SignInTaskState GetState(string taskName) =>
        states.TryGetValue(taskName, out SignInTaskState state) ? state : SignInTaskState.Missing;

    public void Register(SignInTaskDefinition definition)
    {
        BeforeRegister?.Invoke(definition);
        states[definition.TaskName] = SignInTaskState.Enabled;
    }

    public void Delete(string taskName) => states.Remove(taskName);
}
