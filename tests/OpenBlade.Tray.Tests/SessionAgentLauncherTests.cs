using System.Diagnostics;
using System.Security.Principal;
using System.Text;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Tray.Tests;

// Private stores and inert image bytes only: no process is started and no
// installed store or service is read. WindowsNativeSelectedAgentTests covers
// the store verification against the real publisher.
public sealed class SessionAgentLauncherTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();

    private const string ManagedService = "\"C:\\Program Files\\OpenBlade\\OpenBlade.Service.exe\"";
    private readonly string trayDirectory = Directory.CreateTempSubdirectory("OpenBlade.TrayAgent-").FullName + Path.DirectorySeparatorChar;
    private readonly List<ProcessStartInfo> starts = [];

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void ManagedInstallationStartsItsSiblingExactlyAsBefore(bool emptyNativeStore)
    {
        using var store = new Store();
        string sibling = CreateSibling();
        Assert.True(Start(() => emptyNativeStore ? store.Open(ManagedService) : null));
        ProcessStartInfo start = Assert.Single(starts);
        Assert.Equal(sibling, start.FileName);
        Assert.Equal(trayDirectory, start.WorkingDirectory);
        Assert.Empty(start.Arguments);
        Assert.Empty(start.ArgumentList);
        Assert.Empty(start.Verb);
        Assert.False(start.UseShellExecute);
        Assert.True(start.CreateNoWindow);
        Assert.Equal(ProcessWindowStyle.Hidden, start.WindowStyle);
    }

    [Fact]
    public void ManagedInstallationWithoutAnAgentStartsNothing()
    {
        Assert.False(Start(() => null));
        Assert.Empty(starts);
    }

    [Fact]
    public void NativeInstallationStartsItsOwnAgentWithTheTraysTokenWhenBothArePresent()
    {
        using var store = new Store();
        string agent = store.Commit();
        CreateSibling();
        Assert.True(Start(() => store.Open(store.Service)));
        ProcessStartInfo start = Assert.Single(starts);
        Assert.Equal(agent, start.FileName);
        Assert.Equal(Path.GetDirectoryName(agent), start.WorkingDirectory);
        // The native Agent admits no argument. No verb and no shell: the child
        // gets the tray's user and integrity.
        Assert.Empty(start.Arguments);
        Assert.Empty(start.ArgumentList);
        Assert.Empty(start.Verb);
        Assert.False(start.UseShellExecute);
    }

    [Fact]
    public void UnverifiedNativeInstallationStartsNeitherAgent()
    {
        using var store = new Store();
        string agent = store.Commit();
        CreateSibling();
        File.AppendAllText(agent, "changed");
        var refusal = Assert.Throws<SessionAgentUnavailableException>(() => Start(() => store.Open(store.Service)));
        Assert.Contains("no Session Agent was selected: Native Session Agent image differs.", refusal.Message, StringComparison.Ordinal);
        Assert.IsType<InvalidDataException>(refusal.InnerException);
        Assert.Empty(starts);
    }

    // The committed record names these records by digest, so only records that
    // were published inconsistent can reach the checks on their contents.
    [Theory]
    [InlineData("installation", "Native package differs from its selection.")]
    [InlineData("agent-id", "Native package differs from its selection.")]
    [InlineData("agent-role", "Native package differs from its selection.")]
    [InlineData("roles-header", "Native role inventory differs.")]
    [InlineData("roles-length", "Native role inventory differs.")]
    public void InconsistentPublishedRecordsStartNeitherAgent(string fault, string reason)
    {
        using var store = new Store();
        store.Commit(fault);
        CreateSibling();
        var refusal = Assert.Throws<SessionAgentUnavailableException>(() => Start(() => store.Open(store.Service)));
        Assert.Equal(reason, refusal.InnerException!.Message);
        Assert.Empty(starts);
    }

    [Theory]
    [InlineData(typeof(IOException))]
    [InlineData(typeof(UnauthorizedAccessException))]
    [InlineData(typeof(InvalidDataException))]
    [InlineData(typeof(System.Security.SecurityException))]
    [InlineData(typeof(System.ComponentModel.Win32Exception))]
    public void UnreadableNativeInstallationIsNeverTakenAsManaged(Type failure)
    {
        CreateSibling();
        Assert.Throws<SessionAgentUnavailableException>(() => Start(() => throw (Exception)Activator.CreateInstance(failure)!));
        Assert.Empty(starts);
    }

    [Fact]
    public void EpochReplacedBetweenResolutionAndLaunchStartsNothing()
    {
        using var store = new Store();
        store.Commit();
        CreateSibling();
        Assert.Throws<SessionAgentUnavailableException>(() => SessionAgentLauncher.TryStart(() =>
        {
            ActiveSessionAgent agent = Resolve(() => store.Open(store.Service));
            store.Commit();
            return agent;
        }, Record));
        Assert.Empty(starts);
    }

    [Fact]
    public void StartHoldsTheVerifiedImageUntilTheProcessExists()
    {
        using var store = new Store();
        string agent = store.Commit();
        Assert.True(SessionAgentLauncher.TryStart(() => Resolve(() => store.Open(store.Service)), start =>
        {
            Assert.Throws<IOException>(() => File.WriteAllBytes(agent, [1]));
            return Record(start);
        }));
        File.WriteAllBytes(agent, [1]);
    }

    // Any user can create an entry with the store's name in ProgramData.
    [Fact]
    public void EntrySetupDidNotCreateLeavesTheManagedAgentActive()
    {
        string sibling = CreateSibling(), root = Path.Combine(trayDirectory, "OpenBlade.NativeEpochs");
        Own(Directory.CreateDirectory(root));
        string? service = ManagedService;
        List<(string Key, string Value)> reads = [];
        // The composition the Tray uses, over this test's folders and registry.
        bool StartInstalled() => SessionAgentLauncher.TryStart(
            () => ActiveSessionAgent.Resolve(trayDirectory, root, (key, value) => { reads.Add((key, value)); return service; }),
            Record);
        Assert.True(StartInstalled());
        Assert.Equal(sibling, Assert.Single(starts).FileName);
        Assert.Equal((@"SYSTEM\CurrentControlSet\Services\OpenBlade", "ImagePath"), Assert.Single(reads));
        starts.Clear();
        service = $"\"{Path.Combine(root, new string('a', 32), "app", "OpenBlade.Service.exe")}\"";
        Assert.Throws<SessionAgentUnavailableException>(() => StartInstalled());
        Assert.Empty(starts);
    }

    [Fact]
    public void ServiceCommandIsTheOpenBladeServicesImagePath()
    {
        (string Key, string Value)? read = null;
        Assert.Equal("command", ActiveSessionAgent.ReadServiceCommand((key, value) => { read = (key, value); return "command"; }));
        Assert.Equal((@"SYSTEM\CurrentControlSet\Services\OpenBlade", "ImagePath"), read);
        Assert.Null(ActiveSessionAgent.ReadServiceCommand((_, _) => null));
    }

    [Fact]
    public void StopSignalsBothRunningAgents()
    {
        using var store = new Store();
        using EventWaitHandle native = ShutdownEvent(store.Commit()), managed = ShutdownEvent(ActiveSessionAgent.SiblingPath(trayDirectory));
        Assert.True(Stop(() => store.Open(store.Service)));
        Assert.True(native.WaitOne(0));
        Assert.True(managed.WaitOne(0));
    }

    [Fact]
    public void ManagedStopSignalsOnlyTheSibling()
    {
        Assert.False(Stop(() => null));
        using EventWaitHandle managed = ShutdownEvent(ActiveSessionAgent.SiblingPath(trayDirectory));
        Assert.True(Stop(() => null));
        Assert.True(managed.WaitOne(0));
    }

    [Fact]
    public void StopReachesTheSiblingBeforeAnUnverifiedNativeInstallationIsReported()
    {
        using EventWaitHandle managed = ShutdownEvent(ActiveSessionAgent.SiblingPath(trayDirectory));
        Assert.Throws<SessionAgentUnavailableException>(() => Stop(() => throw new IOException("changing")));
        Assert.True(managed.WaitOne(0));
    }

    [Fact]
    public void VersionsComeFromTheNativePackageAndNeverFromTheSiblingsOfAnUnverifiedOne()
    {
        using var store = new Store();
        foreach ((byte nightly, string stated) in new[] { ((byte)0, "1.2.3+abababab"), ((byte)4, "1.2.3-nightly.4+abababab") })
        {
            store.Commit(nightly: nightly);
            Assert.Equal((stated, stated), InstalledComponentVersion.ReadNative(() => Resolve(() => store.Open(store.Service))));
        }

        Assert.Equal(("Unavailable", "Unavailable"),
            InstalledComponentVersion.ReadNative(() => Resolve(() => throw new IOException("changing"))));
        Assert.Null(InstalledComponentVersion.ReadNative(() => Resolve(() => null)));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ThxSetupStartsForEitherVerifiedBackendAndNotForAnUnverifiedOne(bool native)
    {
        using var store = new Store();
        store.Commit();
        int runs = 0;
        Task<int> Run(ProcessStartInfo start, CancellationToken token) { runs++; return Task.FromResult(0); }
        Assert.Equal(ThxAudioProvisioningResult.Installed, await new ThxAudioInstallLauncher(Run,
            () => Resolve(() => native ? store.Open(store.Service) : null)).RequestAsync(CancellationToken.None));
        Assert.Equal(1, runs);
        // "Failed before changes were submitted": setup may be requested again.
        Assert.Equal(ThxAudioProvisioningResult.Failed, await new ThxAudioInstallLauncher(Run,
            () => Resolve(() => store.Open(ManagedService))).RequestAsync(CancellationToken.None));
        Assert.Equal(1, runs);
    }

    public void Dispose()
    {
        fixtures.Dispose();
        Directory.Delete(trayDirectory, recursive: true);
    }

    private bool Start(Func<WindowsNativeSelectedAgent?> openNative) =>
        SessionAgentLauncher.TryStart(() => Resolve(openNative), Record);

    private bool Stop(Func<WindowsNativeSelectedAgent?> openNative) =>
        SessionAgentLauncher.TryStop(trayDirectory, () => Resolve(openNative));

    private ActiveSessionAgent Resolve(Func<WindowsNativeSelectedAgent?> openNative) =>
        ActiveSessionAgent.Resolve(trayDirectory, openNative);

    private Process Record(ProcessStartInfo start)
    {
        starts.Add(start);
        return new Process();
    }

    private string CreateSibling()
    {
        string path = Path.Combine(trayDirectory, "OpenBlade.SessionAgent.exe");
        File.WriteAllText(path, "managed agent");
        return path;
    }

    private static SecurityIdentifier User => WindowsIdentity.GetCurrent().User!;

    // An elevated test token owns new entries as Administrators.
    private static void Own(DirectoryInfo directory)
    {
        var security = new System.Security.AccessControl.DirectorySecurity();
        security.SetOwner(User);
        directory.SetAccessControl(security);
    }

    private static EventWaitHandle ShutdownEvent(string executable) =>
        new(false, EventResetMode.ManualReset, SessionAgentShutdownEndpoint.ForExecutablePath(executable));

    // The records of a committed epoch that the reader needs.
    private sealed class Store : IDisposable
    {
        private readonly WindowsNativeEpochFiles files = WindowsNativeEpochFiles.CreatePrivateFixture();
        private int ordinal;

        internal string Service { get; private set; } = string.Empty;

        internal WindowsNativeSelectedAgent? Open(string service) =>
            WindowsNativeSelectedAgent.Open(files.RetainView(), () => service);

        internal string Commit(string? fault = null, byte nightly = 0)
        {
            string epoch = Guid.NewGuid().ToString("N"), installation = new('1', 32);
            string directory = Path.Combine(files.Root, epoch), app = Path.Combine(directory, "app");
            string agent = Path.Combine(app, "OpenBlade.SessionAgent.exe"), agentId = new string('b', 64) + "-agent";
            foreach (string created in new[] { directory, app }) { Own(Directory.CreateDirectory(created)); }
            byte[] image = Encoding.ASCII.GetBytes("native agent " + epoch);
            Write(agent, image);
            Service = $"\"{Path.Combine(app, "OpenBlade.Service.exe")}\"";
            Write(Service.Trim('"'), "native service"u8.ToArray());
            byte[] roles = [.. "OpenBlade.WindowsNativeRoles\0v1\0win-x64\0"u8, .. Enumerable.Repeat((byte)0xab, 20),
                1, 0, 2, 0, 3, 0, nightly, 0, .. new byte[64]];
            if (fault == "roles-header") { roles[0] ^= 1; }
            if (fault == "roles-length") { roles = roles[..^1]; }
            var artifact = new NativeArtifact(fault == "agent-id" ? agentId + "x" : agentId, fault == "agent-role" ? "service" : "agent", "target", "source", "features", "compiler", "release",
                image.Length, NativeCanonical.Digest(image), "kernel32.dll", 2);
            byte[] package = NativeCanonical.Lines("OpenBlade.NativePackage.v2", "LocalDev", fault == "installation" ? "other" : installation, "2", "3", "4", "5", "6",
                NativeCanonical.Digest(roles), "8", Convert.ToBase64String(artifact.Encode()), "10", "11");
            var origin = new NativeEpochRecord(NativeEpochPhase.Provisional, epoch, new string('0', 64), ++ordinal, installation,
                NativeCanonical.Digest(package), new string('2', 32), new string('a', 64) + "-service", agentId,
                new string('0', 64), new string('3', 64));
            var committed = origin with { Phase = NativeEpochPhase.Committed, Readiness = new string('e', 64) };
            Write(Path.Combine(directory, "roles.bin"), roles);
            Write(Path.Combine(directory, "package.bin"), package);
            Write(Path.Combine(directory, "origin.bin"), origin.Encode());
            Write(Path.Combine(directory, "Committed.bin"), committed.Encode());
            Write(Path.Combine(files.Root, WindowsNativeEpochTransaction.FrontierName(committed)), committed.Encode());
            Write(Path.Combine(files.Root, "current.bin"), committed.Encode());
            return agent;
        }

        // An elevated test token owns new objects as Administrators, which the
        // fixture's owner check refuses.
        private void Write(string path, byte[] bytes)
        {
            File.WriteAllBytes(path, bytes);
            var file = new FileInfo(path);
            var security = new System.Security.AccessControl.FileSecurity();
            security.SetOwner(User);
            file.SetAccessControl(security);
        }

        public void Dispose()
        {
            files.Dispose();
            Directory.Delete(files.Root, recursive: true);
        }
    }
}
