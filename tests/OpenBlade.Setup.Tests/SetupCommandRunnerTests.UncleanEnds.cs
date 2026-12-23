#if OPENBLADE_NATIVE_PACKAGE_TESTS
using OpenBlade.Deployment;
using OpenBlade.Deployment.Tests;
using OpenBlade.NativeCustody;

namespace OpenBlade.Setup.Tests;

// The commands a user has after a native Service ended without a clean stop,
// over each end that leaves a file cut or that Setup refuses
// (native-unclean-ends-v1.json). NativeHandbackTests judges every end by the
// retirement alone; here the real runner and platform reach it on their own
// path, with only Windows itself replaced.
public sealed partial class SetupCommandRunnerTests
{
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
            if (cut && files[0][1].GetString()!.StartsWith("thermal-mutation.journal", StringComparison.Ordinal)) { data.Add(name, ManagedInstall); data.Add(name, Purge); }
        }
        return data;
    }

    [Theory]
    [MemberData(nameof(CutAndRefusedEnds))]
    public async Task EveryCommandClosesOrRefusesACutEnd(string name, string command)
    {
        using var ended = await NativeHandbackTests.Generation(name);
        using var tree = new SetupPayloadTransactionTests.TestTree();
        tree.CreateCompletePayload();
        tree.WriteInstall("OpenBlade.Service.exe", [1]);
        // Windows has these folders before any installation.
        foreach (string shortcut in new[] { tree.Paths.StartupFile, tree.Paths.StartMenuFile }) { Directory.CreateDirectory(Path.GetDirectoryName(shortcut)!); }
        string setup = ended.End.GetProperty("setup").GetString()!;
        if (setup == "retired")
        {
            var scm = new InertNativeScm { Exists = true };
            Assert.Equal(0, await RunOver(ended, tree, scm, command));
            Assert.True(File.Exists(Path.Combine(ended.Generation, "Retired.bin")));
            var current = NativeEpochRecord.Parse(ended.Epochs.ReadCurrent()!);
            Assert.Equal(command == NativeRepair ? (2, NativeEpochPhase.Committed) : (1, NativeEpochPhase.Retired), (current.Ordinal, current.Phase));
            bool install = command is NativeRepair or ManagedInstall;
            Assert.Equal(install, scm.Commands.Any(run => run[0] == "start"));
            Assert.Equal(!install, scm.Commands.Any(run => run[0] == "delete"));
            Assert.Equal(install, Directory.Exists(tree.Install));
            return;
        }
        // A refusal changes no record and no registration, however often it is asked.
        var before = Records(ended);
        for (int run = 0; run < 2; run++)
        {
            var scm = new InertNativeScm { Exists = true };
            var refusal = await Assert.ThrowsAsync<NativeRecoveryException>(() => RunOver(ended, tree, scm, command));
            if (command is NativeRepair or ManagedInstall)
            {
                Assert.Equal(NativeRecoveryReason.PreStartTransitionInterrupted, refusal.Reason);
                refusal = Assert.IsType<NativeRecoveryException>(refusal.InnerException);
            }
            Assert.Equal(Enum.Parse<NativeRecoveryReason>(setup), refusal.Reason);
            Assert.Equal(before, Records(ended));
            Assert.DoesNotContain(scm.Commands, sent => sent[0] is "config" or "create" or "start" or "delete");
        }
    }

    // One Setup process, as Program.cs composes it, over the stores of `ended`.
    private static async Task<int> RunOver(NativeHandbackTests.Ended ended, SetupPayloadTransactionTests.TestTree tree, InertNativeScm scm, string command)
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
        string[] arguments = command switch { Uninstall => ["uninstall"], Purge => ["uninstall", "--purge"], _ => ["install"] };
        return await new SetupCommandRunner(platform).RunAsync(arguments, CancellationToken.None);
    }

    private static string[] Records(NativeHandbackTests.Ended ended) =>
        [.. new[] { ended.Epochs.Root, ended.Managed.Root }.SelectMany(root => Directory.EnumerateFiles(root, "*", SearchOption.AllDirectories))
            .Order(StringComparer.Ordinal).Select(path => path + ":" + Convert.ToBase64String(File.ReadAllBytes(path)))];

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
