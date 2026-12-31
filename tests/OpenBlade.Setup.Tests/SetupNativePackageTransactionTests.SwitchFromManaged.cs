#if OPENBLADE_NATIVE_PACKAGE_TESTS
using System.Collections.Immutable;
using OpenBlade.Deployment;
using OpenBlade.Deployment.Tests;
using OpenBlade.NativeCustody;
using static OpenBlade.Setup.Tests.SetupCommandRunnerTests;

namespace OpenBlade.Setup.Tests;

// The two checks of the managed Service's unfinished work around a switch to a
// native package, over the real platform and custody stores. Only Windows'
// view of the managed Service is scripted.
public sealed partial class SetupNativePackageTransactionTests
{
    // Before the first change. Only a switch from managed reads the record. A
    // managed Service that does not run left it behind all the same.
    [Theory]
    [InlineData("state/restore-pending", SetupSwitchFromManagedTests.Pending)]
    [InlineData("state/enable-pending", SetupSwitchFromManagedTests.NotOff)]
    [InlineData("state/undefined", SetupSwitchFromManagedTests.Invalid)]
    [InlineData("state/owned-confirmed", null)]
    [InlineData("written/balanced", null)]
    [InlineData(null, null)]
    [InlineData("laptop-control", SetupSwitchFromManagedTests.LaptopControl)]
    public async Task ASwitchToNativeStartsOnlyWhenTheStopCanFinishHyperBoost(string? record, string? refusal)
    {
        foreach (var state in (SetupServiceState[])[SetupServiceState.Running, SetupServiceState.Stopped])
        {
            using var world = await SwitchWorld.CreateAsync();
            world.WriteRecord(record);
            world.Scm.State = state;
            await using var staged = await world.Platform.StagePayloadAsync(CancellationToken.None);
            var lifecycle = await world.Platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);
            Assert.Equal(SetupServicePredecessorKind.Managed, lifecycle.Service.Kind);
            Assert.Equal(state == SetupServiceState.Running, lifecycle.Service.WasRunning);
            Assert.Equal(refusal is null ? null : refusal + SetupSwitchFromManagedTests.NothingChanged, lifecycle.Service.NativeSwitchRefusal);
            Assert.Empty(world.Scm.Commands);
        }
    }

    [Theory]
    [InlineData("managed-package")]
    [InlineData("native-predecessor")]
    [InlineData("no-service")]
    public async Task OnlyASwitchFromManagedReadsTheHyperBoostRecord(string path)
    {
        using var world = await SwitchWorld.CreateAsync(managedPackage: path == "managed-package");
        world.WriteRecord("state/restore-pending");
        world.Scm.Exists = path != "no-service";
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        if (path == "native-predecessor")
        {
            WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()).Dispose();
            world.Platform.BindExistingNativeSelection(
                await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files, CancellationToken.None));
        }
        var lifecycle = await world.Platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);
        Assert.Null(lifecycle.Service.NativeSwitchRefusal);
        Assert.Equal(0, world.RecordReads);
    }

    // The stop turns HyperBoost off. Whatever it leaves behind is judged once
    // the old process has ended, and a handoff follows only a finished record.
    [Theory]
    [InlineData("written/balanced")]
    [InlineData(null)]
    public async Task AFinishedHyperBoostRecordLetsTheNativeServiceTakeOver(string? left)
    {
        using var world = await SwitchWorld.CreateAsync();
        world.WriteRecord("state/owned-confirmed");
        world.OnExit = () => world.WriteRecord(left);
        var staged = Assert.IsType<SetupNativePackageTransaction>(await world.Platform.StagePayloadAsync(CancellationToken.None));
        await using (staged)
        {
            await world.Platform.PrepareServiceForInstallAsync(CancellationToken.None);
            Assert.True(staged.HasManagedHandoff);
            Assert.Equal(SetupServiceTransition.ManagedPrepared, world.Platform.ServiceTransition);
            Assert.Equal(1, world.RecordReads);
            // Rollback asks again whether anything runs. The record was judged once.
            await world.Platform.PrepareServiceForInstallAsync(CancellationToken.None);
            Assert.Equal(1, world.RecordReads);
        }
    }

    [Theory]
    [InlineData("state/restore-pending", SetupSwitchFromManagedTests.Pending)]
    [InlineData("state/owned-confirmed", SetupSwitchFromManagedTests.NotOff)]
    [InlineData("state/undefined", SetupSwitchFromManagedTests.Invalid)]
    [InlineData("written/turbo-battery", SetupSwitchFromManagedTests.Invalid)]
    [InlineData("laptop-control", SetupSwitchFromManagedTests.LaptopControl)]
    public async Task AnUnfinishedHyperBoostRecordAfterTheStopReturnsToTheManagedService(string left, string reason)
    {
        using var world = await SwitchWorld.CreateAsync();
        world.WriteRecord("state/owned-confirmed");
        world.OnExit = () => world.WriteRecord(left);
        var staged = Assert.IsType<SetupNativePackageTransaction>(await world.Platform.StagePayloadAsync(CancellationToken.None));
        string[] before = Directory.GetFileSystemEntries(world.Epochs.Root, "*", SearchOption.AllDirectories);
        var installed = (await world.Platform.CaptureInstallLifecycleStateAsync(CancellationToken.None)).Service;
        var platform = new RecordingSetupPlatform
        {
            PayloadOverride = staged,
            ServiceExists = true,
            Transaction = new RecordingPayloadTransaction(true),
            PrepareService = world.Platform.PrepareServiceForInstallAsync,
            RestoreService = token => world.Platform.RestoreServiceInstallStateAsync(installed, token),
            ReadTransition = () => world.Platform.ServiceTransition,
        };

        var reported = await Assert.ThrowsAsync<SetupPreviousVersionRestoredException>(
            () => new SetupCommandRunner(platform).RunAsync(["install"], CancellationToken.None));

        Assert.Equal("Setup did not finish. The previous version of OpenBlade was restored. Reason: " + reason, reported.Message);
        Assert.True(platform.ServiceRunning);
        Assert.Contains("service-restore", platform.Operations);
        // The real platform put the managed image back, started it and asked it.
        Assert.Equal(["stop", "config", "description", "failure", "failureflag", "start"], world.Scm.Commands.Select(command => command[0]));
        Assert.Equal($"\"{installed.ExecutablePath}\"", world.Scm.Commands[1][3]);
        Assert.Equal(SetupServiceState.Running, world.Scm.State);
        Assert.Equal(1, world.HealthChecks);
        Assert.False(staged.HasManagedHandoff);
        Assert.False(staged.IsActivated);
        // No epoch was opened, and the managed Service is admitted again: its
        // stop is confirmed, so its next start resolves this request.
        Assert.Null(world.Epochs.ReadCurrent());
        Assert.Equal(before, Directory.GetFileSystemEntries(world.Epochs.Root, "*", SearchOption.AllDirectories));
        AdmitManagedService(world.Epochs);
        for (int start = 0; start < 2; start++) { StartManagedService(world.Epochs, world.Handoff).Dispose(); }
        Assert.Equal(SwitchWorld.Record(left).Bytes, File.ReadAllBytes(world.FileOf(left)));
    }

    // It has no run that it could hand over, so it is neither asked nor stopped.
    [Fact]
    public async Task ABlockedManagedServiceIsNotAskedForAHandoff()
    {
        using var world = await SwitchWorld.CreateAsync();
        world.Block();
        await using var staged = await world.Platform.StagePayloadAsync(CancellationToken.None);
        Assert.True((await world.Platform.CaptureInstallLifecycleStateAsync(CancellationToken.None)).Service.WasBlocked);

        await Assert.ThrowsAsync<SetupServiceBlockedException>(() => world.Platform.PrepareServiceForInstallAsync(CancellationToken.None));

        Assert.Empty(world.Scm.Commands);
        Assert.Equal((SetupServiceState.Running, SetupServiceTransition.Unchanged, 0), (world.Scm.State, world.Platform.ServiceTransition, world.HealthChecks));
    }

    // A computer that runs a managed Service and receives a mailbox package.
    // Its folders are private fixtures, because the test does not run as SYSTEM.
    private sealed class SwitchWorld : IDisposable
    {
        private readonly SetupPayloadTransactionTests.TestTree tree = new();
        private readonly WindowsNativeEpochFiles data = WindowsNativeEpochFiles.CreatePrivateFixture();
        private readonly WindowsNativeEpochFiles installed = WindowsNativeEpochFiles.CreatePrivateFixture();
        private readonly WindowsNativeEpochFiles source = WindowsNativeEpochFiles.CreatePrivateFixture();
        private ManagedMailboxCorrectionTests.SignedPair packages = null!;
        private WindowsManagedMailboxRun owner = null!;
        internal WindowsNativeEpochFiles Epochs { get; } = ManagedMailboxCorrectionTests.Bootstrap();
        internal WindowsNativeEpochFiles Handoff { get; } = ManagedMailboxCorrectionTests.Handoff();
        internal StoppableScm Scm { get; } = new();
        internal WindowsSetupPlatform Platform { get; private set; } = null!;
        internal int RecordReads { get; private set; }
        internal int HealthChecks { get; private set; }
        // Its process shows that native records do not let it take over.
        internal void Block() => Platform.IsBlockedServiceProcess = process => process == 17;
        // Runs when the old process ends, which is later than its Stopped state.
        internal Action? OnExit { get; set; }
        internal static (string File, byte[] Bytes) Record(string row) => row == "laptop-control"
            ? (SetupSwitchFromManaged.LaptopControlFile, SetupSwitchFromManagedTests.LaptopControlRecord("Gaming mode, unconfirmed"))
            : (SetupSwitchFromManaged.HyperBoostFile, SetupSwitchFromManagedTests.Document(row));
        internal string FileOf(string row) => Path.Combine(data.Root, Record(row).File);

        // One record at a time: a new one replaces both.
        internal void WriteRecord(string? row)
        {
            File.Delete(Path.Combine(data.Root, SetupSwitchFromManaged.HyperBoostFile));
            File.Delete(Path.Combine(data.Root, SetupSwitchFromManaged.LaptopControlFile));
            if (row is not null) { File.WriteAllBytes(FileOf(row), Record(row).Bytes); }
        }

        internal static async Task<SwitchWorld> CreateAsync(bool managedPackage = false)
        {
            var world = new SwitchWorld();
            var tree = world.tree;
            tree.CreateCompletePayload();
            byte[] image = [1, 2, 3];
            tree.WriteInstall("OpenBlade.Service.exe", image);
            File.WriteAllBytes(Path.Combine(world.installed.Root, "OpenBlade.Service.exe"), image);
            Directory.CreateDirectory(tree.Paths.MachineDataDirectory);
            var packages = world.packages = await ManagedMailboxCorrectionTests.Packages();
            packages.Managed.Preserve(world.Handoff);
            var run = MailboxRun('1', "17:100") with { Executable = NativeCanonical.Digest(image) };
            world.owner = WindowsManagedMailboxRun.StartForTests(world.Handoff.RetainFixtureView(), run,
                binding: new(NativeCanonical.Digest(run.Encode()), packages.Managed.Installation, packages.Managed.PackageDigest, packages.Managed.EnrollmentDigest),
                projection: packages.Managed.VerificationProjection);
            world.Scm.Stopping = () => { world.owner.PublishQuiescent(); world.owner.Dispose(); };

            string managed = Path.Combine(tree.Paths.InstallDirectory, "OpenBlade.Service.exe");
            IAuthenticatedNativePackage? incoming = managedPackage ? null
                : new Incoming(await OpenPackage(packages.Native, world.source), new Trust(packages.Managed, run));
            var platform = world.Platform = WindowsSetupPlatformTestFactory.Create(serviceControl: world.Scm, paths: tree.Paths, payloadDirectory: tree.Payload,
                fileOperations: new InertNativeFiles(), nativePackage: incoming, nativeRequest: Guid.NewGuid(),
                healthProbe: new InertNativeHealth { Verified = () => world.HealthChecks++ });
            platform.OpenNativeProductStore = world.Epochs.RetainFixtureView;
            platform.OpenManagedHandoffStore = world.Handoff.RetainFixtureView;
            platform.OpenProtectedFolder = folder =>
            {
                if (folder == tree.Paths.InstallDirectory) { return world.installed.RetainFixtureView(); }
                Assert.Equal(tree.Paths.MachineDataDirectory, folder);
                world.RecordReads++;
                return world.data.RetainFixtureView();
            };
            platform.ReadPredecessorService = _ => Task.FromResult(new SetupCandidateServiceObservation(17, true, 0x10, 2, "LocalSystem", $"\"{managed}\""));
            platform.RetainPredecessorProcess = (_, path, digest) => new Original(new(17, 100, path, digest), () => world.OnExit?.Invoke());
            return world;
        }

        public void Dispose()
        {
            owner.Dispose(); packages.Dispose(); Handoff.Dispose(); Epochs.Dispose();
            source.Dispose(); installed.Dispose(); data.Dispose(); tree.Dispose();
        }
    }

    private sealed class Original(SetupCandidateLaunch launch, Action exited) : ISetupOriginalManagedProcess
    {
        public SetupCandidateLaunch Launch => launch;
        public Task WaitForExitAsync(TimeSpan budget, CancellationToken token) { exited(); return Task.CompletedTask; }
        public void Dispose() { }
    }

    private sealed class StoppableScm : ISetupServiceControl
    {
        private readonly InertNativeScm inert = new() { Exists = true, State = SetupServiceState.Running };
        internal Action? Stopping { get; set; }
        internal bool Exists { set => inert.Exists = value; }
        internal SetupServiceState State { get => inert.State; set => inert.State = value; }
        internal List<string[]> Commands => inert.Commands;
        public Task<bool> ExistsAsync(string name, CancellationToken token) => inert.ExistsAsync(name, token);
        public Task<SetupServiceState?> GetStateAsync(string name, CancellationToken token) => inert.GetStateAsync(name, token);
        public Task<SetupServiceStatus?> GetStatusAsync(string name, CancellationToken token) =>
            Task.FromResult<SetupServiceStatus?>(new(inert.State, inert.State == SetupServiceState.Running ? 17 : null));
        public Task RunAsync(IReadOnlyList<string> arguments, IReadOnlyCollection<int> codes, CancellationToken token)
        {
            if (arguments[0] == "stop") { Stopping?.Invoke(); inert.State = SetupServiceState.Stopped; }
            if (arguments[0] == "start") { inert.State = SetupServiceState.Running; }
            return inert.RunAsync(arguments, codes, token);
        }
        public Task WaitForStateAsync(string name, SetupServiceState state, TimeSpan timeout, CancellationToken token) => Task.CompletedTask;
        public Task WaitForDeletionAsync(string name, TimeSpan timeout, CancellationToken token) => Task.CompletedTask;
    }

    // The fixture has no installed managed build, so this trust domain names
    // the run's own identity. Everything else is the signed package's.
    private sealed class Trust(IAuthenticatedManagedPackage managed, ManagedMailboxRun run) : INativePackageAuthenticator
    {
        public NativeTrustDomain Domain => NativeTrustDomain.LocalDev;
        public Task<IAuthenticatedNativePackage> OpenRetainedNativeAsync(FileStream package, byte[] manifest, byte[] signature, byte[] projection, CancellationToken token) =>
            throw new NotSupportedException();
        public IAuthenticatedManagedPackage OpenCachedManaged(WindowsNativeEpochFiles files, string digest) => throw new NotSupportedException();
        public IAuthenticatedManagedPackage OpenEnrolledManaged(WindowsNativeEpochFiles files, string digest) => new Predecessor(managed, run);
        public IAuthenticatedManagedPackage OpenCachedManagedHistorical(WindowsNativeEpochFiles files, string digest, byte[] projection) => throw new NotSupportedException();
        public bool KnowsKey(Guid installation, string key) => throw new NotSupportedException();
        public NativeSignedRelease AuthenticateKeptRelease(byte[] manifest, byte[] signature, byte[] projection) => throw new NotSupportedException();
        public bool IsAuthenticationFailure(Exception error) => false;
    }

    private sealed class Predecessor(IAuthenticatedManagedPackage managed, ManagedMailboxRun run) : IAuthenticatedManagedPackage
    {
        public string PackageDigest => managed.PackageDigest;
        public string Installation => managed.Installation;
        public string EnrollmentDigest => managed.EnrollmentDigest;
        public byte[] VerificationProjection => managed.VerificationProjection;
        public ManagedServiceBuildIdentity AuthenticateInstalled(string directory) => new(run.Executable, run.Assembly, run.Module);
        [System.Diagnostics.CodeAnalysis.RequiresAssemblyFiles("Not called.")]
        public ManagedServiceBuildIdentity AuthenticateLoadedService(string directory) => throw new NotSupportedException();
        public void ReleaseInstalledPins() { }
        public void Preserve(WindowsNativeEpochFiles files) => throw new NotSupportedException();
        public void Dispose() { }
    }

    private sealed class Incoming(IAuthenticatedNativePackage package, INativePackageAuthenticator trust) : IAuthenticatedNativePackage
    {
        public INativePackageAuthenticator Authenticator => trust;
        public string Installation => package.Installation;
        public string SourceRevision => package.SourceRevision;
        public long Sequence => package.Sequence;
        public byte[] Manifest => package.Manifest;
        public byte[] Signature => package.Signature;
        public byte[] Record => package.Record;
        public byte[] Inventory => package.Inventory;
        public byte[] VerificationProjection => package.VerificationProjection;
        public ImmutableArray<byte> ServiceImage => package.ServiceImage;
        public ImmutableArray<byte> AgentImage => package.AgentImage;
        public ImmutableArray<byte> GuardianImage => package.GuardianImage;
        public NativeArtifact Service => package.Service;
        public NativeArtifact Agent => package.Agent;
        public NativeArtifact? Guardian => package.Guardian;
        public void CopyPackageTo(Stream destination) => package.CopyPackageTo(destination);
        public void Dispose() => package.Dispose();
    }
}
#endif
