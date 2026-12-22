#if OPENBLADE_NATIVE_PACKAGE_TESTS
using OpenBlade.NativeCustody;

namespace OpenBlade.Setup.Tests;

// The whole life of a native package on one computer, through the real Setup.
// After every step exactly one backend may take control, or none may and the
// test names the recovery. RehearsedComputer explains what is real.
//
// A native Service that is still running cannot be rehearsed: see
// ARunningNativeServiceIsReplacedOrRemoved. The other tests stop it first.
public sealed class NativeLifecycleRehearsalTests
{
    [Fact]
    public async Task AFirstNativeInstallTakesOverFromTheManagedVersion()
    {
        using var computer = new RehearsedComputer();
        computer.RequireOwner(LaptopOwner.None, running: false);
        Assert.Equal(0, await computer.InstallManagedAsync("managed 1"));
        computer.RequireOwner(LaptopOwner.Managed);

        Assert.Equal(0, await computer.InstallNativeAsync('b'));

        computer.RequireOwner(LaptopOwner.Native);
        Assert.Equal(1, computer.Selected!.Ordinal);
        computer.Windows.Restart();
        computer.RequireOwner(LaptopOwner.Native);
        computer.RequireSavedDataUntouched();
    }

    [Fact]
    public async Task AFirstNativeInstallOnACleanComputerOwnsIt()
    {
        using var computer = new RehearsedComputer();
        Assert.Equal(0, await computer.InstallNativeAsync('b'));
        computer.RequireOwner(LaptopOwner.Native);
        computer.RequireSavedDataUntouched();
    }

    // A repair installs the same build again and an upgrade installs another
    // one. Both retire the old epoch and select a new one.
    [Theory]
    [InlineData('b')]
    [InlineData('c')]
    public async Task ARepairOrUpgradeMovesOwnershipToANewEpoch(char build)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallManagedAsync("managed 1");
        await computer.InstallNativeAsync('b');
        string first = computer.Selected!.Epoch;
        computer.Windows.Stop();
        computer.RequireOwner(LaptopOwner.Native, running: false);

        Assert.Equal(0, await computer.InstallNativeAsync(build));

        computer.RequireOwner(LaptopOwner.Native);
        Assert.NotEqual(first, computer.Selected!.Epoch);
        Assert.Equal(2, computer.Selected.Ordinal);
        Assert.True(File.Exists(Path.Combine(computer.Epochs.Root, first, "Retired.bin")));
        computer.RequireSavedDataUntouched();
    }

    // The failures before Windows is asked to start the native Service: the
    // managed version is back, byte for byte and running, and can be upgraded.
    [Theory]
    [InlineData("epoch")]
    [InlineData("uninstaller")]
    [InlineData("service-configuration")]
    public async Task AFirstInstallThatFailsBeforeNativeStartReturnsToTheManagedVersion(string step)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallManagedAsync("managed 1");
        var managed = computer.InstalledFiles();

        await Assert.ThrowsAsync<SetupPreviousVersionRestoredException>(() => InstallFailingAtAsync(computer, 'b', step));

        computer.RequireOwner(LaptopOwner.Managed);
        Assert.Equal(managed, computer.InstalledFiles());
        computer.RequireSavedDataUntouched();
        Assert.Equal(0, await computer.InstallNativeAsync('b'));
        computer.RequireOwner(LaptopOwner.Native);
    }

    // Once Windows was asked to start the native Service, Setup restores
    // nothing. Neither backend takes control after a restart, and the reported
    // failure asks for recovery.
    [Theory]
    [InlineData("service-start", false)]
    [InlineData("readiness", true)]
    [InlineData(SignInTaskNames.SessionAgent, true)]
    [InlineData(SignInTaskNames.Tray, true)]
    public async Task AFirstInstallThatFailsAfterNativeStartLeavesNoOwner(string step, bool started)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallManagedAsync("managed 1");

        await RequireRecoveryAskedAsync(() => InstallFailingAtAsync(computer, 'b', step));

        // The Agent's task is written before the Tray's and is not removed again.
        RequireStoppedForRecovery(computer, NativeEpochPhase.Unresolved, started, agentTaskLeft: step == SignInTaskNames.Tray);
        Assert.Equal(["rollback"], computer.PayloadLeftovers());
    }

    // An upgrade retires the old epoch first, so there is no version to return
    // to from then on. A new epoch that never became Setup's to commit stays
    // provisional, which nothing starts without a live Setup.
    [Theory]
    [InlineData("epoch", 0)]
    [InlineData("uninstaller", 1)]
    [InlineData("service-configuration", 1)]
    [InlineData("service-start", 1)]
    [InlineData("readiness", 1)]
    public async Task AFailedUpgradeLeavesNoOwner(string step, int leftovers)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        computer.Windows.Stop();

        await RequireRecoveryAskedAsync(() => InstallFailingAtAsync(computer, 'c', step));

        RequireStoppedForRecovery(computer, step == "epoch" ? NativeEpochPhase.Provisional : NativeEpochPhase.Unresolved, started: step == "readiness");
        Assert.Equal(leftovers, computer.PayloadLeftovers().Length);
    }

    // The recovery that Setup asks for is to run Setup again.
    [Fact]
    public async Task SetupRunAgainRecoversAnUpgradeThatFailedBeforeItReplacedFiles()
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        computer.Windows.Stop();
        await RequireRecoveryAskedAsync(() => InstallFailingAtAsync(computer, 'c', "epoch"));

        Assert.Equal(0, await computer.InstallNativeAsync('c'));

        computer.RequireOwner(LaptopOwner.Native);
        computer.RequireSavedDataUntouched();
    }

    // Until that works, an uninstall at least removes everything that a failed
    // install left registered. The folder it leaves still blocks an install.
    [Theory]
    [InlineData(false, "service-start")]
    [InlineData(false, "readiness")]
    [InlineData(true, "service-configuration")]
    public async Task AnUninstallClearsAnInstallThatFailedAfterItReplacedFiles(bool upgrade, string step)
    {
        using var computer = new RehearsedComputer();
        if (upgrade) { await computer.InstallNativeAsync('b'); computer.Windows.Stop(); }
        else { await computer.InstallManagedAsync("managed 1"); }
        await RequireRecoveryAskedAsync(() => InstallFailingAtAsync(computer, 'c', step));
        computer.Windows.Stop();

        Assert.Equal(0, await computer.UninstallAsync());

        computer.RequireOwner(LaptopOwner.None, running: false);
        Assert.Null(computer.Windows.ServicePath);
        Assert.Equal(NativeEpochPhase.Retired, computer.Selected!.Phase);
        Assert.Equal(["rollback"], computer.PayloadLeftovers());
        computer.RequireSavedDataUntouched();
    }

    [Theory(Skip = "SetupPayloadTransaction.EnsureNoAmbiguousTransactionSiblings refuses every later install, because SetupNativePackageTransaction neither commits nor rolls back its payload in this state and OpenBlade.rollback stays.")]
    [InlineData(false, "service-start")]
    [InlineData(false, "readiness")]
    [InlineData(true, "uninstaller")]
    [InlineData(true, "service-configuration")]
    [InlineData(true, "service-start")]
    [InlineData(true, "readiness")]
    public async Task SetupRunAgainRecoversAnInstallThatFailedAfterItReplacedFiles(bool upgrade, string step)
    {
        using var computer = new RehearsedComputer();
        if (upgrade) { await computer.InstallNativeAsync('b'); computer.Windows.Stop(); }
        else { await computer.InstallManagedAsync("managed 1"); }
        await RequireRecoveryAskedAsync(() => InstallFailingAtAsync(computer, 'c', step));
        computer.Windows.Stop();

        Assert.Equal(0, await computer.InstallNativeAsync('c'));

        computer.RequireOwner(LaptopOwner.Native);
    }

    // A Setup that reads the native store can install the managed version over
    // a native one. Setup's Program has no command for this today: with native
    // support, "install" always selects a native package.
    [Fact]
    public async Task AManagedInstallThatReadsTheNativeStoreTakesControlBack()
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        computer.Windows.Stop();

        Assert.Equal(0, await computer.InstallManagedAsync("managed 2", readsNativeStore: true));

        computer.RequireOwner(LaptopOwner.Managed);
        Assert.Equal(NativeEpochPhase.Retired, computer.Selected!.Phase);
        computer.RequireSavedDataUntouched();
        Assert.Equal(0, await computer.InstallNativeAsync('c'));
        computer.RequireOwner(LaptopOwner.Native);
    }

    // The native Service dies in the middle of a performance change. Setup hands
    // that change to the managed Service, which finds it when it starts.
    [Theory]
    [InlineData("managed")]
    [InlineData("uninstall")]
    [InlineData("uninstall and remove data")]
    public async Task AnUnfinishedNativeChangeIsHandedToTheManagedService(string command)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallManagedAsync("managed 1");
        computer.Windows.Stop();
        Assert.Equal(0, await computer.InstallNativeAfterHandoffAsync());
        computer.RequireOwner(LaptopOwner.Native);
        string epoch = computer.Selected!.Epoch;
        computer.Windows.CrashDuringPerformanceChange();

        if (command != "managed") { Assert.Equal(0, await computer.UninstallAsync(removeData: command != "uninstall")); }
        Assert.Equal(0, await computer.InstallManagedAsync("managed 2", readsNativeStore: true));

        computer.RequireOwner(LaptopOwner.Managed);
        computer.Windows.Stop();
        using var managed = computer.StartManaged();
        string commitment = Assert.Single(managed.NativeHandbacks.Commitments, pair => pair.Key == epoch).Value;
        var handback = WindowsNativeHandback.Parse(File.ReadAllBytes(Path.Combine(computer.Epochs.Root, epoch, "handback.json"))).Handback;
        Assert.Equal((commitment, "performance", "Balanced"), (handback.Commitment, handback.Pending!.Family, handback.Pending.Performance));
    }

    // The ordinary Setup does not read the native store. It fails, and points
    // the stopped Service back at the managed version, which may not take
    // control. A native Setup recovers from that.
    [Fact]
    public async Task ANativeSetupRecoversFromAnOrdinarySetup()
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        computer.Windows.Stop();

        await Assert.ThrowsAsync<TimeoutException>(() => computer.InstallManagedAsync("managed 2"));

        Assert.Null(computer.Windows.RunningImage);
        Assert.Equal(NativeEpochPhase.Committed, computer.Selected!.Phase);
        Assert.Throws<NativeCustodyFenceException>(() => computer.StartManaged());
        Assert.Equal(0, await computer.InstallNativeAsync('c'));
        computer.RequireOwner(LaptopOwner.Native);
        computer.RequireSavedDataUntouched();
    }

    [Theory(Skip = "WindowsSetupPlatform.CaptureInstallLifecycleStateAsync reads the service path only for an incoming native package, so an ordinary Setup takes a native Service for a managed one and restores the managed service path and Agent task.")]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AnOrdinarySetupLeavesANativeInstallationAlone(bool running)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        if (!running) { computer.Windows.Stop(); }

        await Assert.ThrowsAnyAsync<Exception>(() => computer.InstallManagedAsync("managed 2"));

        computer.RequireOwner(LaptopOwner.Native, running);
    }

    // Removing the program keeps the native store with or without the saved
    // data. Its retired history lets the managed version be installed again.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AnUninstallLeavesNoOwnerAndTheManagedVersionCanFollow(bool removeData)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        computer.Windows.Stop();

        Assert.Equal(0, await computer.UninstallAsync(removeData));

        computer.RequireOwner(LaptopOwner.None, running: false);
        Assert.Null(computer.Windows.ServicePath);
        Assert.False(computer.Windows.Exists());
        Assert.Empty(computer.InstalledFiles());
        Assert.Equal(NativeEpochPhase.Retired, computer.Selected!.Phase);
        if (removeData) { computer.RequireSavedDataRemoved(); } else { computer.RequireSavedDataUntouched(); }
        Assert.Equal(0, await computer.InstallManagedAsync("managed 2"));
        computer.RequireOwner(LaptopOwner.Managed);
        // A build without the store's trust domain stops and says so.
        computer.Windows.Stop();
        Assert.Throws<NativeCustodyFenceException>(() => computer.StartManaged(RefusingNativePackageAuthenticator.Instance));
    }

    [Theory(Skip = "WindowsSetupPlatform.CaptureNativeStopAsync reads the real service control manager and WindowsSetupRetainedNativeLaunch.Capture opens a real LocalSystem process; neither uses the ReadPredecessorService seam.")]
    [InlineData("upgrade")]
    [InlineData("managed")]
    [InlineData("uninstall")]
    public async Task ARunningNativeServiceIsReplacedOrRemoved(string command)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');

        Task<int> setup = command switch
        {
            "upgrade" => computer.InstallNativeAsync('c'),
            "managed" => computer.InstallManagedAsync("managed 2", readsNativeStore: true),
            _ => computer.UninstallAsync(),
        };
        Assert.Equal(0, await setup);

        LaptopOwner owner = command == "upgrade" ? LaptopOwner.Native : command == "managed" ? LaptopOwner.Managed : LaptopOwner.None;
        computer.RequireOwner(owner, running: owner != LaptopOwner.None);
    }

    private static Task<int> InstallFailingAtAsync(RehearsedComputer computer, char build, string step)
    {
        if (step == "epoch") { return computer.InstallNativeAsync(build, FailOncePublished); }
        computer.Windows.FailingStep = step;
        return computer.InstallNativeAsync(build);

        static void FailOncePublished(NativeEpochBoundary reached)
        {
            if (reached == NativeEpochBoundary.SelectionPublished) { throw new IOException("injected failure at epoch"); }
        }
    }

    private static async Task RequireRecoveryAskedAsync(Func<Task> setup)
    {
        var failure = await Assert.ThrowsAsync<NativeRecoveryException>(setup);
        Assert.Equal(NativeRecoveryReason.PreStartTransitionInterrupted, failure.Reason);
        Assert.StartsWith("injected failure at ", failure.InnerException!.Message, StringComparison.Ordinal);
    }

    // Neither Service takes control when Windows starts it. The process that
    // Setup itself started runs until then.
    private static void RequireStoppedForRecovery(RehearsedComputer computer, NativeEpochPhase phase, bool started, bool agentTaskLeft = false)
    {
        Assert.Equal(phase, computer.Selected!.Phase);
        computer.RequireOwner(LaptopOwner.None, running: started, agentTaskLeft);
        computer.Windows.Stop();
        if (computer.Windows.ServicePath!.Contains(computer.Selected.Epoch, StringComparison.Ordinal)) { computer.Windows.Start(); }
        computer.RequireOwner(LaptopOwner.None, running: false, agentTaskLeft);
        computer.RequireSavedDataUntouched();
    }
}
#endif
