#if OPENBLADE_NATIVE_PACKAGE_TESTS
using System.Reflection;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;
using OpenBlade.Deployment;
using OpenBlade.Deployment.Tests;
using OpenBlade.NativeCustody;

namespace OpenBlade.Setup.Tests;

internal enum LaptopOwner { None, Managed, Native }

// The Setups a user can run. Program binds the existing native selection before
// every command only when it is built with native support. An ordinary Setup
// recognizes a native Service without that, and one from a release before the
// native backend takes every Service for a managed one.
internal enum SetupBuild { Ordinary, WithNativeSupport, Released }

// One private computer for a rehearsal of Setup. Program Files, ProgramData and
// the native store are temporary folders, and Windows is RehearsedWindows. The
// command runner, the platform, the payload and native transactions and every
// custody record are the real ones.
internal sealed class RehearsedComputer : IDisposable
{
    private const string UserSid = "S-1-5-21-1-2-3-1001";
    private const char HandoffRequest = '6';
    private readonly SetupPayloadTransactionTests.TestTree tree = new();
    private readonly WindowsNativeEpochFiles epochs;
    private WindowsNativeEpochFiles handoff = ManagedMailboxCorrectionTests.Handoff();
    private readonly IReadOnlyDictionary<string, string> savedData;
    // Setup's process ends after a refusal and closes these; here Dispose does.
    private readonly List<WindowsNativeEpochFiles> stores = [];

    internal RehearsedComputer()
    {
        // A rehearsal is about Setup's steps, not the publication's oplock wait.
        WindowsNativeEpochFiles.PublicationOplockWaitForTests.Value = TimeSpan.FromSeconds(30);
        epochs = CreateNativeStore(tree.Paths);
        Windows = new RehearsedWindows(tree.Paths, epochs, AdmitsManaged) { ManagedStarted = HoldServiceLock, ManagedEnded = ReleaseServiceLock };
        // Windows always has these folders, and Setup deletes old shortcuts from it.
        Directory.CreateDirectory(tree.Paths.StartupRoot);
        Directory.CreateDirectory(tree.Paths.CommonStartupRoot);
        Save(Path.Combine(tree.Paths.MachineDataDirectory, "users", UserSid, "profiles.json"), "profiles");
        Save(Path.Combine(tree.Paths.MachineDataDirectory, "users", UserSid, "manual-overrides.json"), "overrides");
        Save(Path.Combine(tree.Paths.MachineDataDirectory, "hyperboost-ownership.json"), "journal");
        Save(Path.Combine(tree.Paths.UserDataDirectory, "preferences.json"), "preferences");
        savedData = SavedData();

        static void Save(string path, string text)
        {
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllText(path, text);
        }
    }

    // The store is where Setup looks for it on this computer.
    private static WindowsNativeEpochFiles CreateNativeStore(SetupPaths paths)
    {
        Directory.CreateDirectory(paths.MachineDataRoot);
        using var user = WindowsIdentity.GetCurrent();
        WindowsNativeEpochFiles.FixtureFactoryForTests.Value = () => WindowsNativeEpochFiles.CreateSuppliedPrivateFixture(paths.NativeStoreDirectory, user.User!.Value);
        try { return ManagedMailboxCorrectionTests.Bootstrap(); }
        finally { WindowsNativeEpochFiles.FixtureFactoryForTests.Value = null; }
    }

    internal RehearsedWindows Windows { get; }
    internal WindowsNativeEpochFiles Epochs => epochs;
    internal string ProgramFiles => tree.ProgramFiles;
    internal string InstallDirectory => tree.Install;
    // Zero refuses a guardian that stays at the first look. Null is the product's wait.
    internal TimeSpan? GuardianExitTimeout { get; set; }
    // Where a Fan Stop guardian keeps its reservation and its history.
    internal string GuardianStore => Path.Combine(tree.Paths.MachineDataDirectory, "FanStopGuardian");

    // What an ordinary Setup sees of the native records before its first change,
    // and how often it looks, reads and waits. The store's owner here is the
    // user who runs the tests, which Setup would take for another program's.
    internal NativeStorePresence ObservedStore { get; init; } = NativeStorePresence.Present;
    internal int StoreLooks { get; private set; }
    internal int RecordReads { get; private set; }
    internal List<TimeSpan> RecordWaits { get; } = [];
    internal Action? ReadingRecords { get; set; }
    internal Action? WaitingForRecords { get; set; }
    internal bool ScriptsRecordWaits { get; set; } = true;
    // The keys of the managed Service that the next Setup installs.
    internal INativePackageAuthenticator ManagedTrust { get; set; } = LocalDevNativePackageTrust.Default;
    // The file that the user started, which Burn names to Setup.
    internal string? StartedFile { get; set; }
    // The managed Service's files in the payload, where a test needs those of its package.
    internal IReadOnlyDictionary<string, byte[]> ServiceFiles { get; set; } = new Dictionary<string, byte[]>();
    // How often Setup opened the handoff store to keep its own package or to select the previous one again.
    internal int PackageStoreOpens { get; private set; }
    internal Action? OpeningPackageStore { get; set; }
    // Another program holds the handoff store's lock for the whole rehearsal.
    internal bool ManagedStartsUnasked { get; set; }
    internal WindowsNativeEpochFiles Handoff => handoff;
    internal string Root => tree.Root;
    internal IReadOnlyDictionary<string, string> NativeRecords() => Contents(epochs.Root);

    // Ends the next Setup run at one of its writes.
    internal SetupInterruption? Interruption
    {
        get;
        set { field = value; Windows.Reaching = value is null ? null : value.Reach; }
    }

    private WindowsNativeEpochFiles OpenStore()
    {
        var store = epochs.RetainFixtureView();
        stores.Add(store);
        Interruption?.Watch(store);
        return store;
    }

    internal NativeEpochRecord? Selected => epochs.ReadCurrent() is { } bytes ? NativeEpochRecord.Parse(bytes) : null;

    // Every installed file by relative path and content.
    internal IReadOnlyDictionary<string, string> InstalledFiles() => Contents(tree.Install);

    // Folders an interrupted payload transaction left beside the installation.
    internal string[] PayloadLeftovers() =>
        [.. Directory.EnumerateDirectories(tree.ProgramFiles).Select(path => Path.GetFileName(path)!.Split('.')).Where(name => name.Length > 1).Select(name => name[1])];

    internal string[] ProgramFilesEntries() => [.. Directory.EnumerateFileSystemEntries(tree.ProgramFiles).Select(path => Path.GetFileName(path)!)];

    // Everything a Setup run can change on this computer. Its own payload folder is left out.
    internal IReadOnlyDictionary<string, string> State()
    {
        var state = Contents(tree.Root).Where(file => !file.Key.StartsWith(Path.GetFileName(tree.Payload) + Path.DirectorySeparatorChar, StringComparison.Ordinal))
            .ToDictionary(StringComparer.Ordinal);
        state.Add("Windows", Windows.State);
        return state;
    }

    private void WritePayload(string release)
    {
        tree.CreateCompletePayload();
        foreach (string file in new[] { "OpenBlade.Service.exe", "OpenBlade.SessionAgent.exe", "OpenBlade.Tray.exe" })
        { File.WriteAllText(Path.Combine(tree.Payload, file), release + " " + file); }
        foreach (var (file, bytes) in ServiceFiles) { File.WriteAllBytes(Path.Combine(tree.Payload, file), bytes); }
    }

    // Start of the content of a managed Service that ends when it may not take
    // over the laptop. The later ones stay and say so.
    internal const string EndsWhenBlocked = "released ";

    internal Task<int> InstallManagedAsync(string release, SetupBuild setup = SetupBuild.Ordinary, CancellationToken cancellation = default)
    {
        WritePayload(setup == SetupBuild.Released ? EndsWhenBlocked + release : release);
        return RunAsync(platform => new SetupCommandRunner(platform).RunAsync(["install"], cancellation), setup, null, null);
    }

    internal async Task<int> InstallNativeAsync(char build, Action<NativeEpochBoundary>? preparation = null, bool guardian = false) =>
        await InstallNativeAsync(build, guardian ? await NativeGuardianPackageTests.Package(epochs, build)
            : await WindowsNativeEpochTests.Package(epochs, nonce: build, schema: 2), preparation);

    internal Task<int> InstallNativeAsync(char build, WindowsNativePackage package, Action<NativeEpochBoundary>? preparation = null)
    {
        WritePayload("native " + build);
        return RunAsync(["install"], SetupBuild.WithNativeSupport, package, payload =>
            new(payload, OpenStore(), package, Guid.NewGuid(), Interruption is null ? preparation : Interruption.Prepare, Windows.Readiness));
    }

    // A build that the managed Service hands its hardware access to, and that
    // may write to the laptop. Setup would ask the running managed Service for
    // the handoff; here it has already confirmed one and stopped.
    internal async Task<int> InstallNativeAfterHandoffAsync()
    {
        using var packages = await ManagedMailboxCorrectionTests.Packages(mutation: true);
        return await InstallNativeAfterHandoffAsync(packages);
    }

    // A later native version, taking over from the managed one that followed the
    // first. build gives its Service the identity that the caller wants.
    internal async Task<int> InstallLaterNativeAsync(Func<IAuthenticatedNativePackage, IAuthenticatedNativePackage> build)
    {
        using var packages = await ManagedMailboxCorrectionTests.Packages(nonce: 'c', mutation: true);
        return await InstallNativeAfterHandoffAsync(packages, null, platform => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None), 'c', build);
    }

    internal Task<int> InstallNativeAfterHandoffAsync(ManagedMailboxCorrectionTests.SignedPair packages, Action<string>? published = null) =>
        InstallNativeAfterHandoffAsync(packages, published, platform => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

    // The computer loses power after Setup configured the Service for the
    // native image and before it asked Windows to start it. Nothing is rolled
    // back; closing the files is what the end of the process does.
    internal Task CrashAfterServiceConfigurationAsync(ManagedMailboxCorrectionTests.SignedPair packages) =>
        InstallNativeAfterHandoffAsync(packages, null, async platform =>
        {
            await using var transaction = await platform.StagePayloadAsync(CancellationToken.None);
            await platform.PrepareServiceForInstallAsync(CancellationToken.None);
            await transaction.ActivateAsync(CancellationToken.None);
            Windows.FailingStep = "service-description";
            await Assert.ThrowsAsync<IOException>(() => platform.InstallServiceAsync(CancellationToken.None));
            return 0;
        });

    // An ordinary Setup ends after it replaced the installed version.
    internal Task CrashAfterActivationAsync(string release)
    {
        WritePayload(release);
        return RunAsync(async platform =>
        {
            await using var transaction = await platform.StagePayloadAsync(CancellationToken.None);
            await platform.PrepareServiceForInstallAsync(CancellationToken.None);
            await transaction.ActivateAsync(CancellationToken.None);
            return 0;
        }, SetupBuild.Ordinary, null, null);
    }

    // What the graphical installer runs for the package of one bundle.
    internal Task<int> InstallBundleAsync(string release, string bundle, SetupBuild setup = SetupBuild.Ordinary)
    {
        WritePayload(release);
        return RunBundleAsync("install", bundle, setup);
    }

    // What Burn runs for a package whose install failed, and also what it runs
    // when a user removes the bundle.
    internal Task<int> UninstallBundleAsync(string bundle, SetupBuild setup = SetupBuild.Ordinary) => RunBundleAsync("uninstall", bundle, setup);

    private Task<int> RunBundleAsync(string command, string bundle, SetupBuild setup)
    {
        Windows.RunningBundle = bundle;
        string[] started = StartedFile is null || command != "install" ? [] : ["--bundle-path", StartedFile];
        return RunAsync([command, "--bundle-managed", "--bundle-owner-id", bundle, .. started], setup, null);
    }

    private async Task<int> InstallNativeAfterHandoffAsync(ManagedMailboxCorrectionTests.SignedPair packages, Action<string>? published, Func<ISetupPlatform, Task<int>> run,
        char handoffRequest = HandoffRequest, Func<IAuthenticatedNativePackage, IAuthenticatedNativePackage>? build = null)
    {
        WritePayload("native handoff");
        using var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        IAuthenticatedNativePackage package = await SetupNativePackageTransactionTests.OpenPackage(packages.Native, source);
        if (build is not null) { package = build(package); }
        Guid request = Guid.ParseExact(new string(handoffRequest, 32), "N");
        var mailbox = new ManagedMailboxRun(new string(handoffRequest == HandoffRequest ? '1' : handoffRequest, 32), handoffRequest == HandoffRequest ? "17:100" : "30:102", new string('2', 64), new string('3', 64), new string('4', 32));
        var store = epochs.RetainFixtureView();
        store.PublishedForTests = published;
        try
        {
            return await RunAsync(run, SetupBuild.WithNativeSupport, package, payload =>
            {
                var native = new SetupNativePackageTransaction(payload, store, package, request, readiness: Windows.Readiness, mailboxStorage: HandoffStorage);
                // This plays the managed Service that is stopped for the handoff.
                ReleaseServiceLock();
                native.BindManagedHandoff(ManagedMailboxCorrectionTests.SignedTransfer(handoff, packages, mailbox, handoffRequest));
                return native;
            });
        }
        // A refusal before the payload is staged leaves nobody else to close it.
        catch { store.Dispose(); throw; }
    }

    // A later run of the same package. It has no confirmed handoff, so the
    // platform asks the managed Service for one.
    internal async Task<int> InstallNativeAskingForHandoffAsync(ManagedMailboxCorrectionTests.SignedPair packages)
    {
        WritePayload("native handoff");
        using var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        return await RunAsync(["install"], SetupBuild.WithNativeSupport, await SetupNativePackageTransactionTests.OpenPackage(packages.Native, source));
    }

    internal async Task<int> UninstallAsync(bool removeData = false, SetupBuild setup = SetupBuild.WithNativeSupport)
    {
        int result = await RunAsync(removeData ? ["uninstall", "--purge"] : ["uninstall"], setup, null);
        if (removeData)
        {
            // The product keeps this store inside the machine data that Setup
            // just removed, and creates it again when a Service starts.
            handoff.Dispose();
            handoff = ManagedMailboxCorrectionTests.Handoff();
        }
        return result;
    }

    private Task<int> RunAsync(string[] command, SetupBuild setup, IAuthenticatedNativePackage? incoming,
        Func<ISetupPayloadTransaction, SetupNativePackageTransaction>? select = null) =>
        RunAsync(platform => new SetupCommandRunner(platform).RunAsync(command, CancellationToken.None), setup, incoming, select);

    // Without a wrapped payload, the platform takes the package itself.
    private async Task<int> RunAsync(Func<ISetupPlatform, Task<int>> run, SetupBuild setup, IAuthenticatedNativePackage? incoming,
        Func<ISetupPayloadTransaction, SetupNativePackageTransaction>? select)
    {
        var selected = select is null ? incoming : null;
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            serviceControl: Windows, processOperations: Windows, healthProbe: Windows, shortcutWriter: Windows,
            uninstallRegistration: Windows, bundleOwnershipRegistration: Windows, installedUninstallerWriter: Windows,
            dynamicLightingIdentityRegistration: Windows, pawnIoPrerequisite: Windows, signInTaskScheduler: Windows,
            paths: tree.Paths, payloadDirectory: tree.Payload, currentUserSid: UserSid,
            payloadFileSystem: Interruption?.PayloadFiles ?? new UnflushedPayloadFiles(),
            guardianQuiescenceGuard: new SetupGuardianQuiescenceGuard(tree.Paths, Windows, File.GetAttributes),
            guardianExitTimeout: GuardianExitTimeout,
            nativePackage: selected, nativeRequest: selected is null ? default : Guid.NewGuid(),
            bundlePath: StartedFile);
        platform.NativeReadiness = Windows.Readiness;
        platform.OpenNativeProductStore = epochs.RetainFixtureView;
        platform.OpenManagedHandoffStore = handoff.RetainFixtureView;
        platform.CreateManagedHandoffStore = () => { PackageStoreOpens++; OpeningPackageStore?.Invoke(); return handoff.RetainFixtureView(); };
        if (ManagedTrust is ReleaseNativePackageTrust) { platform.OpenProtectedFolder = PrivateCopy; }
        // A released Setup does not look at where the Service's image is.
        platform.ReadPredecessorService = setup == SetupBuild.Released
            ? async token => await Windows.Readiness.ReadService(token) with { CommandLine = string.Empty }
            : Windows.Readiness.ReadService;
        platform.RetainPredecessorProcess = Windows.RetainServiceProcess;
        platform.IsBlockedServiceProcess = Windows.ShowsThatItIsBlocked;
        // Nor does it know of the store.
        platform.ObserveNativeStore = _ =>
        {
            StoreLooks++;
            return setup == SetupBuild.Released ? NativeStorePresence.Absent : ObservedStore;
        };
        platform.ReadNativeStore = _ => { RecordReads++; ReadingRecords?.Invoke(); return epochs.RetainFixtureView(); };
        platform.ReadManagedHandoff = HandoffStorage;
        platform.ManagedServiceTrust = ManagedTrust;
        if (ScriptsRecordWaits) { platform.NativeRecordsWait = time => { RecordWaits.Add(time); WaitingForRecords?.Invoke(); }; }
        // The same order as Setup's Program: the incoming package, then the
        // existing selection, then the command.
        using var existing = setup == SetupBuild.WithNativeSupport
            ? await WindowsNativeInstalledSelection.RecoverAndOpenForSetupAsync(LocalDevNativePackageTrust.Default, OpenStore(), CancellationToken.None, incoming, HandoffStorage)
            : null;
        platform.BindExistingNativeSelection(existing);
        Windows.SetupIsRunning = true;
        if (Windows.RunsManaged) { HoldServiceLock(); }
        try
        {
            return await run(select is null ? platform : NativeStaging.Over(platform, select));
        }
        finally
        {
            Windows.SetupIsRunning = false;
            // Whatever a run was asked and however it ended.
            Assert.False(Windows.SetupStartedBesideAFanOwner, "Setup started a Service while a guardian may own the fans.");
        }
    }

    private ManagedMailboxStorage HandoffStorage => new(() => false, () => throw new InvalidOperationException("no legacy root"), handoff.RetainFixtureView);

    // The managed Service's own start, up to the point where it may open the
    // laptop. It throws when the native store does not let it take control.
    internal ManagedMailboxStartup.Admission StartManaged(INativePackageAuthenticator? trust = null)
    {
        trust ??= ManagedTrust;
        ReleaseServiceLock();
        return NativeCustodyAdmission.Admit(() => ManagedMailboxStartup.Open(
            () => ManagedMailboxNativeCustody.AcquireForTests(trust, epochs.RetainFixtureView()),
            native => WindowsManagedMailboxRun.AcquireLegacyExclusion(native, HandoffStorage), Enroll,
            native => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(native, HandoffStorage)), trust, _ => { });
    }

    // The managed Service holds this lock while it runs. A test that asks the
    // Service's start needs it itself, so it ends the hold until the next Setup run.
    private FileStream? serviceLock;
    private void HoldServiceLock()
    {
        if (serviceLock is not null || ManagedStartsUnasked) { return; }
        try { serviceLock = handoff.AcquireServiceCustody(Path.Combine(handoff.Root, "exclusion.lock")); }
        catch (Exception held) when (NativeCustodyAdmission.IsContention(held)) { } // The test keeps an admission of its own.
    }
    private void ReleaseServiceLock()
    {
        serviceLock?.Dispose();
        serviceLock = null;
    }

    // The Service's own enrollment. Its files are read where they are installed, not from the process that runs the tests.
    private WindowsManagedMailboxRun? Enroll(ManagedMailboxNativeCustody native) => native.PackageTrust is ReleaseNativePackageTrust
        ? WindowsManagedMailboxRun.Start(handoff.RetainFixtureView(), native, incoming: null,
            package => ((WindowsManagedMailboxPackage)package).AuthenticateInstalled(PrivateCopy(tree.Install)))
        : null;

    // Custody reads only folders whose access is exactly the one it expects.
    private WindowsNativeEpochFiles PrivateCopy(string folder)
    {
        var copy = WindowsNativeEpochFiles.CreatePrivateFixture();
        foreach (string file in Directory.GetFiles(folder)) { File.WriteAllBytes(Path.Combine(copy.Root, Path.GetFileName(file)), File.ReadAllBytes(file)); }
        return copy;
    }

    private bool AdmitsManaged()
    {
        if (ManagedStartsUnasked) { return true; }
        try { StartManaged().Dispose(); return true; }
        catch (NativeCustodyFenceException) { return false; }
    }

    // The one backend Windows can start and that would then take control. Both
    // Services decide from the same store, so both are asked every time.
    internal LaptopOwner Owner()
    {
        var selected = Selected;
        // The native launcher starts only a committed epoch once Setup is gone.
        bool managedAdmitted = AdmitsManaged(), nativeAdmitted = selected?.Phase == NativeEpochPhase.Committed && !HasRetirementRecord(epochs, selected);
        Assert.False(managedAdmitted && nativeAdmitted, "both backends may take control");
        string epoch = selected is null ? "none" : Path.Combine(epochs.Root, selected.Epoch, "app");
        return Windows.ServicePath is not { } path || !File.Exists(path) ? LaptopOwner.None
            : managedAdmitted && path == Path.Combine(tree.Install, "OpenBlade.Service.exe") ? LaptopOwner.Managed
            : nativeAdmitted && path == Path.Combine(epoch, "OpenBlade.Service.exe") ? LaptopOwner.Native
            : LaptopOwner.None;
    }

    // The native launcher refuses such an epoch, whatever is selected.
    internal static bool HasRetirementRecord(WindowsNativeEpochFiles epochs, NativeEpochRecord selected) =>
        File.Exists(Path.Combine(epochs.Root, selected.Epoch, "Retired.bin"))
        || Directory.EnumerateFiles(Path.Combine(epochs.Root, selected.Epoch, "attempts"), "exited-*").Any();

    // The Tray and the sign-in tasks must agree with the owner.
    internal void RequireOwner(LaptopOwner owner, bool running = true, bool agentTaskLeft = false, int leftovers = 0)
    {
        Assert.Equal(owner, Owner());
        string epoch = Selected is { } selected ? Path.Combine(epochs.Root, selected.Epoch, "app") : "none";
        Assert.Equal(running ? Windows.ServicePath : null, Windows.RunningImage);
        if (owner == LaptopOwner.None)
        {
            Assert.Equal(agentTaskLeft ? Path.Combine(epoch, "OpenBlade.SessionAgent.exe") : null, Windows.SignInAgent);
            Assert.False(Windows.TrayStartsAtSignIn);
        }
        else
        {
            string app = owner == LaptopOwner.Native ? epoch : tree.Install;
            Assert.Equal(Path.Combine(app, "OpenBlade.SessionAgent.exe"), Windows.SignInAgent);
            Assert.True(File.Exists(Windows.SignInAgent));
            Assert.True(Windows.TrayStartsAtSignIn);
            Assert.Equal(owner == LaptopOwner.Native ? Windows.SignInAgent : null, TraySelectedAgent());
            Assert.Equal(leftovers, PayloadLeftovers().Length);
        }
    }

    // The Agent that the Tray starts: null is the one beside the Tray.
    internal string? TraySelectedAgent()
    {
        using var agent = WindowsNativeSelectedAgent.Open(epochs.RetainFixtureView(), () => Windows.CommandLine);
        return agent?.AgentPath;
    }

    internal void RequireSavedDataUntouched() => Assert.Equal(savedData, SavedData());
    internal void RequireSavedDataRemoved() => Assert.Empty(SavedData());

    private Dictionary<string, string> SavedData()
    {
        var found = Contents(tree.Paths.MachineDataDirectory);
        foreach (var (name, bytes) in Contents(tree.Paths.UserDataDirectory)) { found.Add(@"user\" + name, bytes); }
        return found;
    }

    private static Dictionary<string, string> Contents(string directory) => !Directory.Exists(directory) ? []
        : Directory.EnumerateFiles(directory, "*", SearchOption.AllDirectories)
            .ToDictionary(path => Path.GetRelativePath(directory, path), path => Convert.ToHexString(File.ReadAllBytes(path)));

    public void Dispose()
    {
        WindowsNativeEpochFiles.PublicationOplockWaitForTests.Value = null;
        ReleaseServiceLock();
        handoff.Dispose();
        foreach (var store in stores) { store.Dispose(); }
        epochs.Dispose();
        tree.Dispose();
    }

    // WindowsSetupPlatform always gives its native transaction the readiness
    // checks of the installed product. This forwards every step to the real
    // platform and only wraps the payload it staged with the scripted ones.
    internal class NativeStaging : DispatchProxy
    {
        private WindowsSetupPlatform platform = null!;
        private Func<ISetupPayloadTransaction, SetupNativePackageTransaction> select = null!;

        internal static ISetupPlatform Over(WindowsSetupPlatform platform, Func<ISetupPayloadTransaction, SetupNativePackageTransaction> select)
        {
            var proxy = Create<ISetupPlatform, NativeStaging>();
            ((NativeStaging)proxy).platform = platform;
            ((NativeStaging)proxy).select = select;
            return proxy;
        }

        protected override object? Invoke(MethodInfo? method, object?[]? arguments) =>
            method!.Name == nameof(ISetupPlatform.StagePayloadAsync) ? StageAsync((CancellationToken)arguments![0]!)
                : method.Invoke(platform, BindingFlags.DoNotWrapExceptions, null, arguments, null);

        private async Task<ISetupPayloadTransaction> StageAsync(CancellationToken token)
        {
            var native = select(await platform.StagePayloadAsync(token));
            platform.BindSelectedNativeTransaction(native);
            return native;
        }
    }
}

// The scripted Windows of a RehearsedComputer: the service control manager with
// the one process it runs, the sign-in tasks, the shortcuts and the registry
// entries that Setup writes.
internal sealed class RehearsedWindows(SetupPaths paths, WindowsNativeEpochFiles epochs, Func<bool> admitsManaged) : ISetupServiceControl, ISetupProcessOperations,
    ISetupServiceHealthProbe, ISignInTaskScheduler, IStartupShortcutWriter, IUninstallRegistration, IBundleOwnershipRegistration,
    IDynamicLightingIdentityRegistration, IInstalledUninstallerWriter, IPawnIoPrerequisite
{
    // A blocked one runs only to say that it may not take over the laptop.
    private sealed record ServiceProcess(string Image, uint Id, long Created, bool Blocked = false);

    // Fan Stop guardians, which run apart from the Service, and how many of
    // them Setup holds a handle to.
    internal List<RehearsedGuardian> Guardians { get; } = [];
    internal int GuardiansHeld { get; private set; }

    // How long Setup was willing to wait for each exit of the Service.
    internal List<TimeSpan> ExitBudgets { get; } = [];

    // Setup may look at a guardian and nothing else.
    private sealed class ObservedGuardian(RehearsedWindows windows, RehearsedGuardian guardian) : ISetupProcess
    {
        public int Id => 5000;
        public bool TryRetainLifetime() => !guardian.HasEnded;
        public string? ExecutablePath => guardian.HasEnded ? null : guardian.ReadImage();
        public DateTime? StartTimeUtc => throw new InvalidOperationException("Setup may not ask when a guardian started.");
        public Task WaitForExitAsync(CancellationToken cancellationToken) => throw new InvalidOperationException("Setup may not wait for a guardian.");
        public void Dispose() => windows.GuardiansHeld--;
    }

    private readonly Dictionary<string, SignInTaskDefinition> tasks = [];
    private ServiceProcess? process
    {
        get;
        set
        {
            field = value;
            if (RunsManaged) { ManagedStarted?.Invoke(); } else { ManagedEnded?.Invoke(); }
        }
    }
    internal Action? ManagedStarted { get; init; }
    internal Action? ManagedEnded { get; init; }
    internal bool RunsManaged => process is { Blocked: false } running && !running.Image.StartsWith(epochs.Root, StringComparison.OrdinalIgnoreCase);
    private uint lastProcessId = 100;
    private bool uninstallEntry;

    // The step that fails, by the name each member gives it below, and what
    // the failure throws. It fails once, as an interrupted run does, and then
    // the next one can fail as well.
    internal string? FailingStep { get; set; }
    internal string? NextFailingStep { get; set; }

    // The next stop outlasts the time that Setup waits for it, and then ends.
    internal bool StopOutlastsSetup { get; set; }
    private bool isStopping;

    // The process of the next stopped Service stays until Setup waits for it.
    internal bool ProcessOutlivesItsStop { get; set; }
    private ServiceExitProcess? lingering;

    // Windows starts the next stopped Service again by itself, as it does after
    // a crash: before Setup reads its state, or before Setup asks for a start.
    internal string? StartsByItselfBefore { get; set; }

    // The readiness and health checks get no answer in time.
    internal bool NeverAnswers { get; set; }

    // A Service that finds a reservation at its start leaves the laptop alone
    // until it is started again. That does not end a guardian that still runs.
    internal bool IsFenced { get; private set; }
    internal bool SetupStartedBesideAFanOwner { get; private set; }

    // Called with every step before it is taken.
    internal Action<string>? Reaching { get; set; }

    // What Setup has registered in Windows, and the process that runs.
    internal string State => string.Join('\n', [$"service {ServicePath}", $"process {process}", $"uninstall entry {uninstallEntry}", $"bundle {BundleMarker}",
        .. tasks.Values.Select(task => $"{task.TaskName} {task.ExecutablePath}").Order(StringComparer.Ordinal)]);

    // The native launcher starts a provisional epoch only for a live Setup.
    internal bool SetupIsRunning { get; set; }

    // The configured service image, or null while no service is registered.
    internal string? ServicePath { get; private set; }
    internal string? CommandLine => ServicePath is null ? null : $"\"{ServicePath}\"";
    internal string? RunningImage => process?.Image;
    internal bool RunsBlocked => process?.Blocked ?? false;
    // A Service that Windows just started has no sign yet. It has one before it
    // answers anything.
    internal bool ShowsItsSignLate { get; set; }
    private uint? withoutSign;
    internal bool ShowsThatItIsBlocked(int id) => process is { Blocked: true } running && running.Id == id && withoutSign != running.Id;
    internal uint? RunningProcessId => process?.Id;
    internal DateTime? RunningSinceUtc => process is null ? null : DateTime.FromFileTimeUtc(process.Created);
    internal string? SignInAgent => tasks.GetValueOrDefault(SignInTaskNames.SessionAgent)?.ExecutablePath;
    internal bool HasStartMenuShortcut => File.Exists(paths.StartMenuFile);
    internal bool TrayStartsAtSignIn => tasks.GetValueOrDefault(SignInTaskNames.Tray)?.ExecutablePath == Path.Combine(paths.InstallDirectory, "OpenBlade.Tray.exe");

    internal SetupNativeReadinessAdapters Readiness => new(
        _ => Task.FromResult(new SetupCandidateServiceObservation(process?.Id ?? 0, process is not null, 0x10, 2, "LocalSystem", CommandLine!)),
        (service, path, digest) =>
        {
            var retained = Retain(service, path, digest);
            return (retained.Launch, retained);
        },
        async (candidate, token) =>
        {
            Step("readiness");
            if (NeverAnswers) { throw new TaskCanceledException(); }
            await candidate.VerifyLaunchAsync(token);
        });

    internal ISetupOriginalManagedProcess RetainServiceProcess(SetupCandidateServiceObservation service, string path, string digest) => Retain(service, path, digest);

    // The product opens the process that Windows reports and refuses any other
    // image than the selected one.
    private RetainedLaunch Retain(SetupCandidateServiceObservation service, string path, string digest)
    {
        Assert.Equal((process!.Id, process.Image, CommandLine), (service.ProcessId, path, service.CommandLine));
        Assert.Equal(Convert.ToHexStringLower(SHA256.HashData(File.ReadAllBytes(path))), digest);
        return new(this, new(process.Id, process.Created, path, digest));
    }

    private sealed class RetainedLaunch(RehearsedWindows windows, SetupCandidateLaunch launch) : ISetupRetainedCandidateLaunch, ISetupOriginalManagedProcess
    {
        public SetupCandidateLaunch Launch => launch;
        private bool Lives => windows.process?.Id == launch.ProcessId;
        public ValueTask<SetupCandidateLaunch?> ReadLiveAsync(CancellationToken token) => ValueTask.FromResult(Lives ? launch : null);
        public Task WaitForExitAsync(TimeSpan budget, CancellationToken token)
        {
            windows.ExitBudgets.Add(budget);
            windows.Step("service-exit");
            return Lives ? Task.FromException(new TimeoutException("The Service still runs.")) : Task.CompletedTask;
        }
        public void Dispose() { }
    }

    private void Step(string name)
    {
        Reaching?.Invoke(name);
        if (FailingStep != name) { return; }
        FailingStep = NextFailingStep;
        NextFailingStep = null;
        throw new IOException("injected failure at " + name);
    }

    // Windows starts whatever the service names. The managed Service then asks
    // custody and, when it is refused, only says so; the native one records its
    // launch before it runs, and only for the epoch that is selected.
    internal void Start(bool bySetup = false)
    {
        Assert.Null(process);
        Assert.Null(lingering);
        Assert.True(File.Exists(ServicePath), "the configured Service image is missing");
        var started = new ServiceProcess(ServicePath!, ++lastProcessId, lastProcessId);
        IsFenced = File.Exists(Path.Combine(paths.MachineDataDirectory, "FanStopGuardian", "pending.json"));
        SetupStartedBesideAFanOwner |= SetupIsRunning && IsFenced && Guardians.Any(guardian => !guardian.HasEnded);
        if (!ServicePath!.StartsWith(epochs.Root, StringComparison.OrdinalIgnoreCase))
        {
            Assert.Equal(Path.Combine(paths.InstallDirectory, "OpenBlade.Service.exe"), ServicePath);
            bool blocked = !admitsManaged();
            if (!blocked || !File.ReadAllText(ServicePath).StartsWith(RehearsedComputer.EndsWhenBlocked, StringComparison.Ordinal))
            { process = started with { Blocked = blocked }; }
            if (ShowsItsSignLate) { withoutSign = started.Id; }
            return;
        }
        var selected = NativeEpochRecord.Parse(epochs.ReadCurrent()!);
        Assert.Equal(Path.Combine(epochs.Root, selected.Epoch, "app", "OpenBlade.Service.exe"), ServicePath);
        if (selected.Phase != NativeEpochPhase.Committed && !(SetupIsRunning && selected.Phase == NativeEpochPhase.Provisional)
            || RehearsedComputer.HasRetirementRecord(epochs, selected)) { return; }
        // Setup starts a finished epoch only to put it back. That Service gets
        // what it has at a Windows start: a store that no Setup holds.
        if (bySetup && selected.Phase == NativeEpochPhase.Committed) { epochs.AcquireWriter().Dispose(); }
        NativeRecoveryTests.AddAttempt(epochs, selected, started.Id, started.Created, drain: false);
        process = started;
    }

    // The Service stops itself: a native one records that it drained.
    internal void Stop(bool records = true)
    {
        if (process is not { } stopping) { return; }
        process = null;
        isStopping = false;
        if (ProcessOutlivesItsStop)
        {
            ProcessOutlivesItsStop = false;
            var last = lingering = new(stopping.Image) { Id = (int)stopping.Id };
            _ = last.WaitStarted.Task.ContinueWith(_ => { lingering = null; last.Exit.SetResult(); }, TaskScheduler.Default);
        }
        foreach (var guardian in Guardians.ToArray()) { guardian.ServiceEnded(); }
        string directory = Path.GetDirectoryName(Path.GetDirectoryName(stopping.Image))!;
        string name = $"{stopping.Id}-{stopping.Created}.bin";
        string launch = Path.Combine(directory, "attempts", "launch-" + name);
        if (!records || !stopping.Image.StartsWith(epochs.Root, StringComparison.OrdinalIgnoreCase)) { return; }
        epochs.Publish(Path.Combine(directory, "attempts", "drain-" + name), NativeCanonical.Lines("OpenBlade.NativeStatusDrain.v2",
            Path.GetFileName(directory), NativeCanonical.Digest(File.ReadAllBytes(launch)), stopping.Id.ToString(), stopping.Created.ToString()));
    }

    internal void Restart() { Stop(); Start(); }

    // The native Service leaves one-shot controls unconfirmed and the keyboard in
    // Driver mode. It is over after every end but "running".
    internal NativeHandbackStanding LeaveStanding(string end)
    {
        var left = NativeHandbackTests.LeaveStanding(epochs, process!.Id, process.Created, end);
        if (end != "running") { process = null; }
        return left;
    }

    // The native Service dies after it sent a performance change and before it
    // recorded the result.
    internal void CrashDuringPerformanceChange()
    {
        NativeHandbackTests.AddUnsettledOwner(epochs, NativeEpochRecord.Parse(epochs.ReadCurrent()!), $"{process!.Id}:{process.Created}", progress: 2);
        process = null;
    }

    public Task<bool> ExistsAsync(string serviceName, CancellationToken cancellationToken) => Task.FromResult(ServicePath is not null);
    public Task<SetupServiceState?> GetStateAsync(string serviceName, CancellationToken cancellationToken)
    {
        // A state that changes is seen once.
        if (isStopping)
        {
            if (!StopOutlastsSetup) { Stop(); }
            throw Transitional();
        }
        if (process is null && StartsByItself("reading the state")) { throw Transitional(); }
        return Task.FromResult<SetupServiceState?>(ServicePath is null ? null : process is null ? SetupServiceState.Stopped : SetupServiceState.Running);
    }
    private bool StartsByItself(string before)
    {
        if (StartsByItselfBefore != before) { return false; }
        StartsByItselfBefore = null;
        Start();
        return true;
    }
    public Task<SetupServiceStatus?> GetStatusAsync(string serviceName, CancellationToken cancellationToken) =>
        isStopping ? throw Transitional() : Task.FromResult(ServicePath is null ? null : new SetupServiceStatus(process is null ? SetupServiceState.Stopped : SetupServiceState.Running, (int?)process?.Id));
    private static InvalidOperationException Transitional() => new("The service is in a transitional state.");
    public Task RunAsync(IReadOnlyList<string> arguments, IReadOnlyCollection<int> toleratedExitCodes, CancellationToken cancellationToken)
    {
        Assert.Equal(OpenBlade.Contracts.OpenBladeWindowsService.Name, arguments[1]);
        switch (arguments[0])
        {
            case "create" or "config":
                Assert.Equal(arguments[0] == "config", ServicePath is not null);
                Step("service-configuration");
                ServicePath = arguments[3].Trim('"');
                break;
            case "description": Step("service-description"); break;
            case "failure" or "failureflag": break;
            case "start":
                Step("service-start");
                if (!StartsByItself("the start")) { Start(bySetup: true); }
                else if (!toleratedExitCodes.Contains(1056)) { throw new InvalidOperationException("Service Control failed (1056)"); }
                break;
            case "stop":
                Step("service-stop");
                if (StopOutlastsSetup) { isStopping = true; } else { Stop(); }
                break;
            case "delete": Step("service-deletion"); Assert.Null(process); ServicePath = null; break;
            default: throw new NotSupportedException(arguments[0]);
        }
        return Task.CompletedTask;
    }
    public Task WaitForStateAsync(string serviceName, SetupServiceState state, TimeSpan timeout, CancellationToken cancellationToken)
    {
        StopOutlastsSetup = false;
        return state == SetupServiceState.Running == process is not null ? Task.CompletedTask
            : Task.FromException(new TimeoutException($"The service did not become {state}."));
    }
    public Task WaitForDeletionAsync(string serviceName, TimeSpan timeout, CancellationToken cancellationToken)
    { Assert.Null(ServicePath); return Task.CompletedTask; }

    public IReadOnlyList<ISetupProcess> GetProcessesByName(string processName)
    {
        if (processName == SetupGuardianQuiescenceGuard.ProcessName)
        {
            GuardiansHeld += Guardians.Count;
            return [.. Guardians.Select(guardian => new ObservedGuardian(this, guardian))];
        }
        if (processName != "OpenBlade.Service") { return []; }
        return process is not null ? [GetProcessById((int)process.Id)] : lingering is not null ? [lingering] : [];
    }
    public ISetupProcess GetProcessById(int processId)
    {
        Assert.Equal((uint)processId, process?.Id);
        var found = new ServiceExitProcess(process!.Image) { Id = processId, StartTimeUtc = RunningSinceUtc };
        found.Exit.SetResult();
        return found;
    }
    public bool TrySignalEvent(string eventName) => throw new InvalidOperationException("No process may be signaled.");

    Task ISetupServiceHealthProbe.VerifyAsync(CancellationToken cancellationToken)
    { Step("health"); return AnswerAsync(); }

    // What Setup gets from the version that runs now, also after a rollback. A
    // Setup of another version speaks another protocol, or gets nothing in time.
    internal void AnswersFromNowOn(string answer) => answers = (File.ReadAllText(process!.Image), answer switch
    {
        "blocked" => () => new SetupServiceBlockedException(recordsUnconfirmed: true),
        "another protocol" => () => new OpenBlade.Contracts.IpcProtocolVersionMismatchException(94, 95),
        "nothing" => () => new TaskCanceledException(),
        _ => throw new ArgumentOutOfRangeException(nameof(answer)),
    });
    // The version's own Setup understands it again.
    internal void AnswersNormally() => answers = null;
    private (string Version, Func<Exception> Answer)? answers;

    private Task AnswerAsync()
    {
        withoutSign = null;
        return Answer();
    }

    private Task Answer() => process is not null && answers is { } old && File.ReadAllText(process.Image) == old.Version ? Task.FromException(old.Answer())
        : NeverAnswers ? Task.FromCanceled(new(canceled: true))
        : process is null ? Task.FromException(new TimeoutException("The Service did not answer."))
        : process.Blocked ? Task.FromException(new SetupServiceBlockedException(recordsUnconfirmed: true)) : Task.CompletedTask;

    public SignInTaskState GetState(string taskName) => tasks.ContainsKey(taskName) ? SignInTaskState.Enabled : SignInTaskState.Missing;
    public void Register(SignInTaskDefinition definition) { Step(definition.TaskName); tasks[definition.TaskName] = definition; }
    public void Delete(string taskName)
    {
        if (!tasks.ContainsKey(taskName)) { return; }
        Step("removal of " + taskName);
        tasks.Remove(taskName);
    }

    public Task CreateAsync(ShortcutRequest request, CancellationToken cancellationToken)
    {
        Step("shortcut");
        Directory.CreateDirectory(Path.GetDirectoryName(request.ShortcutPath)!);
        return File.WriteAllTextAsync(request.ShortcutPath, request.TargetPath, Encoding.UTF8, cancellationToken);
    }
    public Task WriteVerifiedAsync(InstalledUninstallerWriteRequest request, CancellationToken cancellationToken)
    { Step("uninstaller"); return File.WriteAllTextAsync(request.DestinationExecutable, "uninstaller", cancellationToken); }

    public bool Exists() => uninstallEntry;
    public void Install(UninstallRegistrationRequest request) => uninstallEntry = true;
    void IUninstallRegistration.Remove() => uninstallEntry = false;

    // The bundle whose Setup runs, and the marker of the bundle that owns the
    // installation. The command-line Setup writes no marker.
    internal string? RunningBundle { get; set; }
    internal string? BundleMarker { get; private set; }
    BundleOwnershipIdentity? IBundleOwnershipRegistration.Capture() => BundleMarker is { } bundle ? new("WiX Burn", "1.0.0", bundle) : null;
    bool IBundleOwnershipRegistration.IsOwnedByCurrentBuild(BundleOwnershipIdentity ownership) => ownership.InstalledBuild == RunningBundle;
    void IBundleOwnershipRegistration.Install()
    {
        BundleMarker = RunningBundle ?? throw new InvalidOperationException("no bundle runs");
        Step("bundle-marker");
    }
    void IBundleOwnershipRegistration.Restore(BundleOwnershipIdentity ownership) => BundleMarker = ownership.InstalledBuild;
    void IBundleOwnershipRegistration.Remove() => BundleMarker = null;
    Task<bool> IDynamicLightingIdentityRegistration.IsRegisteredAsync(string installDirectory, string userSid, CancellationToken cancellationToken) => Task.FromResult(false);
    Task IDynamicLightingIdentityRegistration.InstallIfPresentAsync(string installDirectory, string userSid, CancellationToken cancellationToken) => throw new NotSupportedException();
    Task IDynamicLightingIdentityRegistration.RemoveIfPresentAsync(string installDirectory, string userSid, CancellationToken cancellationToken)
    { Step("lighting-identity"); return Task.CompletedTask; }
    Task<bool> IPawnIoPrerequisite.EnsureAsync(string stagedPayloadDirectory, CancellationToken cancellationToken) => Task.FromResult(false);
}
#endif
