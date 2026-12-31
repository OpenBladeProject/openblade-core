#if OPENBLADE_NATIVE_PACKAGE_TESTS
using OpenBlade.Contracts;
using OpenBlade.Deployment.Tests;
using OpenBlade.NativeCustody;

namespace OpenBlade.Setup.Tests;

// A computer whose native records are damaged. The store, the kept folder and
// the request are real files on a private ProgramData. Windows' services, its
// restarts, its programs and the user are scripted. Every run is a new Setup.
internal sealed class RecordsAsideComputer : IDisposable, ISetupServiceControl, ISetupProcessOperations, ISetupRestartSigns, IRecordsAsideWindow,
    ISetupGuardianQuiescenceGuard, IBundleOwnershipRegistration, IUninstallRegistration, IPawnIoPrerequisite, IDynamicLightingIdentityRegistration, IMachineDataDirectorySecurity, ISetupProgressReporter
{
    internal const string Damaged = "root.bin";
    // The Setup process died. Its handlers do not run either.
    internal sealed class Crash() : Exception("The power failed.");
    // An install that got as far as its first change.
    internal sealed class FirstChange() : Exception("This computer installs nothing.");

    private readonly PrivateMachineData data = new();
    private readonly SetupPayloadTransactionTests.TestTree tree = new();
    private bool dead;
    // Setup may catch what a script throws, so the first one fails the test at its end.
    private Exception? unexpected;
    private Exception Unexpected(string what)
    {
        Exception failure = new NotSupportedException("Setup did what this computer has no script for: " + what);
        unexpected ??= failure;
        return failure;
    }

    internal RecordsAsideComputer()
    {
        tree.CreateCompletePayload();
        tree.WriteInstall("OpenBlade.Service.exe", [1]);
        Directory.CreateDirectory(Path.Combine(tree.Root, "Startup"));
        AgentAtSignIn = Installed("OpenBlade.SessionAgent");
        Command = ManagedCommand;
        PrivateMachineData.CreateHandoff();
        Damage();
        Records = ReadRecords();
    }

    // Every record by the name that it has in the store or in the kept folder.
    internal IReadOnlyDictionary<string, string> Records { get; private set; }
    internal string Root => data.Root;
    internal static string Store => PrivateMachineData.Store;
    internal static string RequestPath => Path.Combine(PrivateMachineData.Anchor, SetAsideRequestFile.FileName);
    internal string[] KeptFolders => [.. Directory.GetDirectories(data.Root, WindowsNativeEpochFiles.SetAsidePrefix + "*")];

    internal static void Damage() => File.WriteAllBytes(Path.Combine(Store, Damaged), File.ReadAllBytes(Path.Combine(Store, Damaged))[..^1]);

    internal IReadOnlyDictionary<string, string> ReadRecords()
    {
        var found = new SortedDictionary<string, string>(StringComparer.Ordinal);
        foreach (string folder in (string[])[Store, .. KeptFolders])
        {
            foreach (string file in Directory.GetFiles(folder, "*", SearchOption.AllDirectories))
            {
                string name = Path.GetRelativePath(folder, file);
                if (name is not (NativeSetAsideNote.FileName or NativeSetAsideNote.DoneFileName or SetupRecordsAside.ServiceConfigurationName)) { found.Add(name, Convert.ToHexString(File.ReadAllBytes(file))); }
            }
        }
        if (!Directory.Exists(PrivateMachineData.Anchor)) { return found; }
        // The next start of the Service makes these anew.
        foreach (string file in Directory.GetFiles(PrivateMachineData.Anchor, "managed-handoff-*")) { found.TryAdd(Path.GetFileName(file), Convert.ToHexString(File.ReadAllBytes(file))); }
        if (Directory.Exists(PrivateMachineData.Handoff))
        {
            foreach (string file in Directory.GetFiles(PrivateMachineData.Handoff, "*", SearchOption.AllDirectories))
            { found.TryAdd(Path.GetRelativePath(PrivateMachineData.Anchor, file), Convert.ToHexString(File.ReadAllBytes(file))); }
        }
        return found;
    }

    // What a run did, in order, and where the next one ends.
    internal List<string> Steps { get; } = [];
    internal string? CrashAfter { get; set; }
    internal Action<string>? Reached { get; set; }
    private void Reach(string step)
    {
        Alive();
        Steps.Add(step);
        Reached?.Invoke(step);
        if (CrashAfter != step) { return; }
        dead = true;
        throw new Crash();
    }
    private void Alive() { if (dead) { throw new Crash(); } }

    // --- Setup ---

    internal INativePackageAuthenticator? ReleaseTrust { get; set; } = RefusingNativePackageAuthenticator.Instance;
    internal string OwnVersion { get; set; } = "0.80.0";
    internal string? BundleVersion { get; set; } = "0.80.0";
    internal string? EntryVersion { get; set; }

    internal async Task<int> RunAsync(params string[] command)
    {
        dead = false;
        Steps.Clear();
        Reports.Clear();
        try { return await new SetupCommandRunner(CreatePlatform(), this).RunAsync(command.Length == 0 ? ["set-records-aside"] : command, CancellationToken.None); }
        finally { CrashAfter = null; }
    }

    internal const string BundleOwner = "01234567-89ab-cdef-0123-456789abcdef";
    internal static string[] Bundle => ["--bundle-managed", "--bundle-owner-id", BundleOwner];

    // The graphical installer's install, repair or update. It never succeeds here.
    internal async Task<Exception> InstallAsync() =>
        await Assert.ThrowsAnyAsync<Exception>(() => RunAsync(["install", .. Bundle]));

    internal List<SetupProgressEvent> Reports { get; } = [];
    void ISetupProgressReporter.Report(SetupProgressEvent progressEvent) => Reports.Add(progressEvent);
    Task<bool> IPawnIoPrerequisite.EnsureAsync(string stagedPayloadDirectory, CancellationToken cancellationToken) { Reach("first change"); throw new FirstChange(); }

    internal WindowsSetupPlatform CreatePlatform()
    {
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(serviceControl: this, processOperations: this, guardianQuiescenceGuard: this, dynamicLightingIdentityRegistration: this, machineDataDirectorySecurity: this,
            bundleOwnershipRegistration: this, uninstallRegistration: this, pawnIoPrerequisite: this, progressReporter: this, payloadDirectory: tree.Payload,
            paths: SetupPaths.Create(tree.ProgramFiles, data.Root, Path.Combine(tree.Root, "LocalData"), Path.Combine(tree.Root, "Startup")));
        var open = platform.ReadNativeStore;
        platform.ReadNativeStore = root =>
        {
            Alive();
            var files = open(root);
            files.PublishedForTests = path => Reach("wrote " + Path.GetFileName(path));
            files.MovedAsideForTests = name => Reach("moved " + name);
            return files;
        };
        platform.OpenProtectedFolder = folder =>
        {
            Alive();
            var files = WindowsNativeEpochFiles.OpenProtected(folder);
            files.PublishedForTests = path => Reach("wrote " + Path.GetFileName(path));
            return files;
        };
        platform.ReadPredecessorService = _ => Task.FromResult(new SetupCandidateServiceObservation(Running ? 40u : 0u, Running, 0x10, StartType, "LocalSystem", Command!));
        platform.RetainPredecessorProcess = (_, _, _) => throw Unexpected("the native Service's process");
        platform.OpenNativeProductStore = () => throw Unexpected("the native store");
        platform.OpenManagedHandoffStore = () => throw Unexpected("the handoff store");
        platform.ReleaseTrust = ReleaseTrust;
        platform.RestartSigns = this;
        platform.RecordsAsideWindow = this;
        platform.OwnVersion = OwnVersion;
        return platform;
    }

    // --- The user ---

    public bool CanAsk { get; set; } = true;
    internal bool AgreesToRequest { get; set; } = true;
    internal bool AgreesToRestart { get; set; } = true;
    internal bool AgreesToMove { get; set; } = true;
    internal bool AgreesToWait { get; set; } = true;
    internal string? Obstacle { get; private set; }
    internal string? ShownFolder { get; private set; }
    internal bool SaidStillOff { get; private set; }
    public bool AskToRequest(string damagedFile) { Reach("asked about " + damagedFile); return AgreesToRequest; }
    public bool AskToRestart() { Reach("asked to restart"); return AgreesToRestart; }
    public bool AskToMove() { Reach("asked to move"); return AgreesToMove; }
    public bool AskToWait(string reason) { Obstacle = reason; Reach("said what is in the way"); return AgreesToWait; }
    public void ShowMoved(string folder, bool off) { (ShownFolder, SaidStillOff) = (folder, off); Reach("said where"); }
    public void ShowCancelled() => Reach("said cancelled");
    internal IEnumerable<string> Questions => Steps.Where(step => step.StartsWith("asked", StringComparison.Ordinal));

    // --- Windows ---

    internal string Boot { get; set; } = "boot 1";
    internal string? Mark { get; set; }
    internal string ManagedCommand => $"\"{Installed("OpenBlade.Service")}\"";
    internal string? Command { get; set; }
    internal uint StartType { get; set; } = 2;
    internal bool Running { get; set; } = true;
    internal bool IgnoresStop { get; set; }
    internal bool KeepsStartType { get; set; }
    internal bool KeepsService { get; set; }
    // Every running program besides the Service, by its path.
    internal List<string> Programs { get; } = [];
    // The programs that Setup asked to end, and that did.
    internal List<string> Ended { get; } = [];
    // What the sign-in task of the Session Agent starts.
    internal string AgentAtSignIn { get; set; }
    internal bool GuardianLeft { get; set; }
    internal string Installed(string program) => Path.Combine(tree.Install, program + ".exe");
    internal static string Elsewhere(string program) => $@"C:\elsewhere\{program}.exe";
    internal static string InStore(string program) => Path.Combine(Store, new string('d', 32), "app", program + ".exe");

    // The Service and the Session Agent of a native version run from the store.
    internal void InstallNative()
    {
        Command = $"\"{InStore("OpenBlade.Service")}\"";
        AgentAtSignIn = InStore("OpenBlade.SessionAgent");
        using (var store = PrivateMachineData.OpenStore())
        {
            string app = Path.GetDirectoryName(AgentAtSignIn)!;
            store.CreateDirectoryOnce(Path.GetDirectoryName(app)!);
            store.CreateDirectoryOnce(app);
            store.Publish(AgentAtSignIn, [1]);
        }
        Records = ReadRecords();
    }

    internal void Restart()
    {
        dead = false;
        Boot += "+1";
        Mark = null;
        Programs.Clear();
        Ended.Clear();
        Running = Command is not null && StartType == 2;
        Programs.Add(Installed("OpenBlade.Tray"));
        // A task whose program is gone starts nothing.
        if (!AgentAtSignIn.StartsWith(Store, StringComparison.OrdinalIgnoreCase) || File.Exists(AgentAtSignIn)) { Programs.Add(AgentAtSignIn); }
    }

    string ISetupRestartSigns.ReadBoot() { Alive(); return Boot; }
    string? ISetupRestartSigns.ReadMark() { Alive(); return Mark; }
    void ISetupRestartSigns.SetMark(string value) { Alive(); Mark = value; Reach("marked"); }
    void ISetupRestartSigns.ClearMark() { Alive(); Mark = null; Reach("cleared the mark"); }

    public Task<bool> ExistsAsync(string serviceName, CancellationToken cancellationToken) { Alive(); return Task.FromResult(Command is not null); }
    public async Task<SetupServiceState?> GetStateAsync(string serviceName, CancellationToken cancellationToken) => (await GetStatusAsync(serviceName, cancellationToken))?.State;
    public Task<SetupServiceStatus?> GetStatusAsync(string serviceName, CancellationToken cancellationToken)
    {
        Alive();
        return Task.FromResult(Command is null ? null : new SetupServiceStatus(Running ? SetupServiceState.Running : SetupServiceState.Stopped, Running ? 40 : null));
    }
    public Task RunAsync(IReadOnlyList<string> arguments, IReadOnlyCollection<int> toleratedExitCodes, CancellationToken cancellationToken)
    {
        Alive();
        if (arguments[1] != OpenBladeWindowsService.Name) { throw Unexpected(string.Join(' ', arguments)); }
        switch (arguments[0])
        {
            case "config":
                if (arguments.Count != 4 || arguments[2] != "start=") { throw Unexpected(string.Join(' ', arguments)); }
                if (!KeepsStartType) { StartType = arguments[3] switch { "auto" => 2, "demand" => 3, "disabled" => 4, _ => throw Unexpected(arguments[3]) }; }
                Reach("start " + arguments[3]);
                break;
            case "stop":
                if (IgnoresStop) { throw new InvalidOperationException("Service Control failed (1053)"); }
                Running = false;
                Reach("stopped");
                break;
            case "delete":
                if (Running) { throw Unexpected("removing a Service that runs"); }
                if (KeepsService) { throw new InvalidOperationException("Service Control failed (5)"); }
                Command = null;
                Reach("deleted the service");
                break;
            default: throw Unexpected(arguments[0]);
        }
        return Task.CompletedTask;
    }
    public Task WaitForStateAsync(string serviceName, SetupServiceState state, TimeSpan timeout, CancellationToken cancellationToken) =>
        state == SetupServiceState.Stopped && !Running ? Task.CompletedTask : throw Unexpected($"waiting for {state}");
    public Task WaitForDeletionAsync(string serviceName, TimeSpan timeout, CancellationToken cancellationToken) =>
        Command is null ? Task.CompletedTask : throw Unexpected("waiting for a Service that stays");

    public IReadOnlyList<ISetupProcess> GetProcessesByName(string processName)
    {
        Alive();
        return [.. Programs.Append(Running ? ServicePath : null).OfType<string>().Where(path => Path.GetFileNameWithoutExtension(path) == processName).Select(path => new Program(this, path))];
    }
    private string ServicePath => Command!.Trim('"');
    public ISetupProcess GetProcessById(int processId) => processId == 40 ? new Program(this, ServicePath) : throw Unexpected($"process {processId}");
    public bool TrySignalEvent(string eventName)
    {
        Alive();
        string[] asked = [.. Programs.Where(path => eventName == (Path.GetFileName(path) == "OpenBlade.Tray.exe" ? TrayShutdownEndpoint.ForExecutablePath(path) : SessionAgentShutdownEndpoint.ForExecutablePath(path)))];
        if (asked.Length == 0) { throw Unexpected("asking a program to end that does not run"); }
        Ended.AddRange(asked);
        Programs.RemoveAll(asked.Contains);
        return true;
    }

    private sealed class Program(RecordsAsideComputer computer, string path) : ISetupProcess
    {
        private bool Runs => computer.Programs.Contains(path) || computer.Running && path == computer.ServicePath;
        public int Id => 40;
        public bool TryRetainLifetime() => Runs;
        public string? ExecutablePath => Runs ? path : null;
        public DateTime? StartTimeUtc => null;
        public Task WaitForExitAsync(CancellationToken cancellationToken) => Runs ? throw computer.Unexpected("waiting for a program that was not asked to end") : Task.CompletedTask;
        public void Dispose() { }
    }

    Task IMachineDataDirectorySecurity.ProtectAsync(string directory, CancellationToken cancellationToken, bool includeDescendants)
    {
        if (directory != PrivateMachineData.Anchor) { throw Unexpected(directory); }
        Reach("protected its folder");
        if (!Directory.Exists(directory)) { data.CreateFolder(directory); }
        return Task.CompletedTask;
    }

    void ISetupGuardianQuiescenceGuard.EnsureClear() { if (GuardianLeft) { throw new InvalidOperationException("Fan Stop is still open."); } }
    void ISetupGuardianQuiescenceGuard.EnsureNoForeignReservation(int? serviceProcessId) { }
    void ISetupGuardianQuiescenceGuard.EnsureNoFanOwner() { }

    BundleOwnershipIdentity? IBundleOwnershipRegistration.Capture() => BundleVersion is null ? null : new(BundleOwner, BundleVersion, "build");
    bool IBundleOwnershipRegistration.IsOwnedByCurrentBuild(BundleOwnershipIdentity ownership) => true;
    void IBundleOwnershipRegistration.Install() => throw Unexpected("registering the bundle");
    void IBundleOwnershipRegistration.Restore(BundleOwnershipIdentity ownership) => throw Unexpected("registering the bundle");
    void IBundleOwnershipRegistration.Remove() => BundleVersion = null;
    bool IUninstallRegistration.Exists() => EntryVersion is not null;
    string? IUninstallRegistration.ReadVersion() => EntryVersion;
    void IUninstallRegistration.Install(UninstallRegistrationRequest request) => throw Unexpected("registering OpenBlade");
    void IUninstallRegistration.Remove() => EntryVersion = null;
    Task<bool> IDynamicLightingIdentityRegistration.IsRegisteredAsync(string installDirectory, string userSid, CancellationToken cancellationToken) => Task.FromResult(false);
    Task IDynamicLightingIdentityRegistration.InstallIfPresentAsync(string installDirectory, string userSid, CancellationToken cancellationToken) => throw Unexpected("the lighting identity");
    Task IDynamicLightingIdentityRegistration.RemoveIfPresentAsync(string installDirectory, string userSid, CancellationToken cancellationToken) => Task.CompletedTask;

    // --- What has to be true ---

    // As before the first question, except that a stopped Service waits for the
    // next start of Windows.
    internal void AssertAsBefore(uint startType = 2)
    {
        AssertRecordsInPlace();
        Assert.Equal((startType, null, false), (StartType, Mark, File.Exists(RequestPath)));
        Assert.Equal(NativeStoreVerdict.Damaged, WindowsNativeStoreExamination.Examine(RefusingNativePackageAuthenticator.Instance).Verdict);
    }
    internal void AssertRecordsInPlace()
    {
        Assert.Empty(KeptFolders);
        Assert.False(File.Exists(Path.Combine(Store, NativeSetAsideNote.FileName)));
        Assert.Equal(Records, ReadRecords());
    }
    internal string AssertMoved()
    {
        string kept = Assert.Single(KeptFolders);
        Assert.Equal([NativeSetAsideNote.DoneFileName, NativeSetAsideNote.FileName], Directory.EnumerateFileSystemEntries(Store).Select(path => Path.GetFileName(path)).Order(StringComparer.Ordinal));
        Assert.Equal(Records, ReadRecords());
        Assert.Equal((null, false), (Mark, File.Exists(RequestPath)));
        // The managed Service starts and changes nothing by itself (H2's hold).
        using var admission = PrivateMachineData.StartService(RefusingNativePackageAuthenticator.Instance);
        Assert.Equal(kept, Path.Combine(data.Root, WindowsNativeEpochFiles.SetAsidePrefix + admission.NativeHandbacks.SetAside!.Id));
        return kept;
    }

    public void Dispose() { tree.Dispose(); data.Dispose(); Assert.Null(unexpected); }
}
#endif
