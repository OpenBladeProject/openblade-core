#if OPENBLADE_NATIVE_PACKAGE_TESTS
using OpenBlade.Deployment;
using OpenBlade.Deployment.Tests;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;
using static OpenBlade.Setup.Tests.SetupNativePackageTransactionTests;

namespace OpenBlade.Setup.Tests;

// The commands a user has after a native Service ended without a clean stop,
// over each end that leaves a file cut or that Setup refuses
// (native-unclean-ends-v1.json). NativeUncleanEndTests judges every end by the
// retirement alone; here the real runner and platform reach it on their own
// path, with only Windows itself replaced.
public sealed class SetupUncleanEndTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    private const string NativeRepair = "native repair", ManagedInstall = "managed install", Uninstall = "uninstall", Purge = "uninstall with data";

    public static TheoryData<string, string> CutAndRefusedEnds()
    {
        var data = new TheoryData<string, string>();
        foreach (var end in NativeHandbackTests.Ends().GetProperty("cases").EnumerateArray())
        {
            bool cut = end.TryGetProperty("files", out var files);
            if (!cut && end.GetProperty("setup").GetString() == "retired") { continue; }
            string name = end.GetProperty("name").GetString()!;
            data.Add(name, NativeRepair);
            data.Add(name, Uninstall);
            // A managed install retires as a repair does and a purge as an uninstall, so the cuts of the journal are enough.
            if (cut && files.EnumerateArray().Any(file => file[1].GetString()!.StartsWith("thermal-mutation.journal", StringComparison.Ordinal))) { data.Add(name, ManagedInstall); data.Add(name, Purge); }
        }
        return data;
    }

    // What a crashed writer leaves without a cut file: an owned fan or an open row.
    public static TheoryData<string, string, bool> CrashedWriters()
    {
        var data = new TheoryData<string, string, bool>();
        foreach (string name in new[] { "a run ends active over owned fans", "a run ends active over an unsettled row" })
        {
            foreach (string command in new[] { NativeRepair, ManagedInstall, Uninstall, Purge }) { data.Add(name, command, false); }
        }
        // Windows starts the Service again after a crash, so the next process usually runs when Setup does.
        data.Add("a crashed writer and a reader that did not drain", NativeRepair, true);
        return data;
    }

    [Theory]
    [MemberData(nameof(CrashedWriters))]
    public async Task EveryCommandHandsBackWhatACrashedWriterLeft(string name, string command, bool running)
    {
        using var ended = await NativeHandbackTests.Generation(name);
        using var tree = InstalledTree();
        using var process = running ? new RunningReader(ended, 18, 2) : null;
        await AssertClosed(ended, tree, command, process);
        Assert.Equal(running, process?.Exited ?? false);
        // The journal of each names one request, so its handback is known to the last value.
        var fan = new NativeHandbackItem("aaaaaaaa-bbbb-cccc-dddd-000000000001", "fan", 30, "S-1-5-21-111-222-333-1002", null, "Fixed", null);
        var row = fan with { Family = "performance", Progress = 2, Performance = "Balanced", FanMode = null };
        bool ownsFan = ended.End.GetProperty("handback").GetString() == "ownedFan";
        var record = WindowsNativeHandback.Parse(File.ReadAllBytes(Path.Combine(ended.Generation, "handback.json")));
        Assert.Equal(new WindowsNativeHandback(ended.Record.Epoch, ownsFan ? null : row, ownsFan ? fan : null, null, null, null), record.Handback);
        Assert.Empty(record.PendingOverrides);
    }

    [Theory]
    [MemberData(nameof(CutAndRefusedEnds))]
    public async Task EveryCommandClosesOrRefusesACutEnd(string name, string command)
    {
        using var ended = await NativeHandbackTests.Generation(name);
        using var tree = InstalledTree();
        string setup = ended.End.GetProperty("setup").GetString()!;
        if (setup == "retired") { await AssertClosed(ended, tree, command); return; }
        // A refusal changes no record and no registration, however often it is asked.
        var before = Records(ended);
        for (int run = 0; run < 2; run++)
        {
            var scm = new InertNativeScm { Exists = true };
            var reported = await Assert.ThrowsAnyAsync<InvalidOperationException>(() => RunOver(ended, tree, scm, command));
            // The epoch is as it was, so the installed version stays.
            Assert.IsType(command is NativeRepair or ManagedInstall ? typeof(SetupPreviousVersionRestoredException) : typeof(SetupUninstallRefusedException), reported);
            Assert.Equal(Enum.Parse<NativeRecoveryReason>(setup), Assert.IsType<NativeRecoveryException>(reported.InnerException).Reason);
            Assert.Equal(before, Records(ended));
            Assert.DoesNotContain(scm.Commands, sent => sent[0] is "config" or "create" or "start" or "delete");
        }
    }

    private static SetupPayloadTransactionTests.TestTree InstalledTree()
    {
        var tree = new SetupPayloadTransactionTests.TestTree();
        tree.CreateCompletePayload();
        tree.WriteInstall("OpenBlade.Service.exe", [1]);
        // Windows has these folders before any installation.
        foreach (string shortcut in new[] { tree.Paths.StartupFile, tree.Paths.StartMenuFile }) { Directory.CreateDirectory(Path.GetDirectoryName(shortcut)!); }
        return tree;
    }

    private static async Task AssertClosed(NativeHandbackTests.Ended ended, SetupPayloadTransactionTests.TestTree tree, string command, RunningReader? running = null)
    {
        var scm = new InertNativeScm { Exists = true };
        running?.RunIn(scm);
        Assert.Equal(0, await RunOver(ended, tree, scm, command, running));
        Assert.True(File.Exists(Path.Combine(ended.Generation, "Retired.bin")));
        var current = NativeEpochRecord.Parse(ended.Epochs.ReadCurrent()!);
        Assert.Equal(command == NativeRepair ? (2, NativeEpochPhase.Committed) : (1, NativeEpochPhase.Retired), (current.Ordinal, current.Phase));
        bool install = command is NativeRepair or ManagedInstall;
        Assert.Equal(install, scm.Commands.Any(run => run[0] == "start"));
        Assert.Equal(!install, scm.Commands.Any(run => run[0] == "delete"));
        Assert.Equal(install, Directory.Exists(tree.Install));
    }

    // One Setup process, as Program.cs composes it, over the stores of `ended`.
    private static async Task<int> RunOver(NativeHandbackTests.Ended ended, SetupPayloadTransactionTests.TestTree tree, InertNativeScm scm, string command, RunningReader? running = null)
    {
        using var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        // Without a mailbox handoff, which only a running managed predecessor can give.
        using var incoming = command == NativeRepair ? await WindowsNativeEpochTests.Package(source, nonce: 'c', schema: 2) : null;
        var windows = new InertWindows();
        var platform = WindowsSetupPlatformTestFactory.Create(serviceControl: scm, paths: tree.Paths, payloadDirectory: tree.Payload,
            shortcutWriter: windows, uninstallRegistration: windows, bundleOwnershipRegistration: windows, installedUninstallerWriter: windows,
            dynamicLightingIdentityRegistration: windows, pawnIoPrerequisite: windows, healthProbe: new InertNativeHealth(),
            currentUserSid: "S-1-5-21-1-2-3-1001", nativePackage: incoming, nativeRequest: Guid.NewGuid());
        platform.OpenNativeProductStore = ended.Epochs.RetainFixtureView;
        platform.OpenManagedHandoffStore = ended.Managed.RetainFixtureView;
        platform.NativeReadiness = new SetupNativeReadinessAdapters(
            _ => Task.FromResult(new SetupCandidateServiceObservation(31, true, 0x10, 2, "LocalSystem",
                scm.Commands.Last(sent => sent[0] is "config" or "create")[3])),
            (_, path, digest) => { var launch = new SetupCandidateLaunch(31, 1, path, digest); return (launch, new InertNativeLaunch(launch)); },
            (candidate, token) => candidate.VerifyLaunchAsync(token));
        using var existing = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default,
            ended.Epochs.RetainFixtureView(), CancellationToken.None, incoming: incoming);
        platform.BindExistingNativeSelection(existing);
        if (running is not null)
        {
            platform.ReadPredecessorService = _ => Task.FromResult(new SetupCandidateServiceObservation(running.Launch.ProcessId, true, 0x10, 2, "LocalSystem", $"\"{existing!.ServicePath}\""));
            platform.RetainPredecessorProcess = (observed, path, digest) =>
            {
                Assert.Equal((running.Launch.ProcessId, $"\"{path}\"", existing!.ServiceSha256), (observed.ProcessId, observed.CommandLine, digest));
                return running;
            };
        }
        string[] arguments = command switch { Uninstall => ["uninstall"], Purge => ["uninstall", "--purge"], _ => ["install"] };
        return await new SetupCommandRunner(platform).RunAsync(arguments, CancellationToken.None);
    }

    private static string[] Records(NativeHandbackTests.Ended ended) =>
        [.. new[] { ended.Epochs.Root, ended.Managed.Root }.SelectMany(root => Directory.EnumerateFiles(root, "*", SearchOption.AllDirectories))
            .Order(StringComparer.Ordinal).Select(path => path + ":" + Convert.ToBase64String(File.ReadAllBytes(path)))];

    // A recovery-only process of the generation. It holds the attempt custody, as
    // the Service does, and goes on for a moment after Windows calls it stopped.
    private sealed class RunningReader(NativeHandbackTests.Ended ended, uint pid, long created) : ISetupOriginalManagedProcess
    {
        private readonly FileStream custody = new(Path.Combine(ended.Attempts, "custody.lock"), FileMode.Open, FileAccess.Read, FileShare.None);
        private bool stopping;
        private int looks;
        internal bool Exited { get; private set; }
        public SetupCandidateLaunch Launch { get; } = new(pid, created, "", "");
        internal void RunIn(InertNativeScm scm)
        {
            scm.State = SetupServiceState.Running;
            scm.BeforeRun = command => { if (command[0] == "stop") { stopping = true; scm.State = SetupServiceState.Stopped; } };
        }
        public Task WaitForExitAsync(TimeSpan budget, CancellationToken token) => SetupRetainedOriginalExit.WaitAsync(() =>
        {
            Assert.True(stopping);
            Assert.False(File.Exists(Path.Combine(ended.Generation, "Retired.bin")));
            if (looks++ < 2) { return false; }
            custody.Dispose();
            return Exited = true;
        }, budget, token);
        public void Dispose() => custody.Dispose();
    }

    // What Setup changes in Windows beside its files and its Service.
    private sealed class InertWindows : IStartupShortcutWriter, IUninstallRegistration, IBundleOwnershipRegistration, IInstalledUninstallerWriter,
        IDynamicLightingIdentityRegistration, IPawnIoPrerequisite
    {
        public Task CreateAsync(ShortcutRequest request, CancellationToken cancellationToken) => Task.CompletedTask;
        public bool Exists() => false;
        public void Install(UninstallRegistrationRequest request) { }
        public void Install() { }
        public void Remove() { }
        public BundleOwnershipIdentity? Capture() => null;
        public bool IsOwnedByCurrentBuild(BundleOwnershipIdentity ownership) => true;
        public void Restore(BundleOwnershipIdentity ownership) { }
        public Task WriteVerifiedAsync(InstalledUninstallerWriteRequest request, CancellationToken cancellationToken) => Task.CompletedTask;
        public Task<bool> IsRegisteredAsync(string installDirectory, string userSid, CancellationToken cancellationToken) => Task.FromResult(false);
        public Task InstallIfPresentAsync(string installDirectory, string userSid, CancellationToken cancellationToken) => Task.CompletedTask;
        public Task RemoveIfPresentAsync(string installDirectory, string userSid, CancellationToken cancellationToken) => Task.CompletedTask;
        public Task<bool> EnsureAsync(string stagedPayloadDirectory, CancellationToken cancellationToken) => Task.FromResult(false);
    }
}
#endif
