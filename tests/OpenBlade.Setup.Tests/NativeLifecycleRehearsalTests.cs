#if OPENBLADE_NATIVE_PACKAGE_TESTS
using System.ComponentModel;
using OpenBlade.Deployment.Tests;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Setup.Tests;

// The whole life of a native package on one computer, through the real Setup.
// After every step exactly one backend may take control, or none may and the
// test names the recovery. RehearsedComputer explains what is real. Tests that
// stop the native Service first cover a computer where it was not running.
public sealed class NativeLifecycleRehearsalTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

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

    // An uninstall removes everything that a failed install left, and any
    // version can be installed after it.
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
        Assert.Empty(computer.ProgramFilesEntries());
        Assert.Equal(0, await computer.InstallManagedAsync("managed 2", SetupBuild.Released));
        computer.RequireOwner(LaptopOwner.Managed);
        computer.RequireSavedDataUntouched();
    }

    // The previous files stay until the new run has a working version.
    [Theory]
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

        // It can fail again, and still nothing is in the way of the next run.
        await RequireRecoveryAskedAsync(() => InstallFailingAtAsync(computer, 'c', "readiness"));
        Assert.Equal(["rollback", "rollback"], computer.PayloadLeftovers());
        computer.Windows.Stop();

        Assert.Equal(0, await computer.InstallNativeAsync('c'));

        computer.RequireOwner(LaptopOwner.Native);
        Assert.Equal(["OpenBlade"], computer.ProgramFilesEntries());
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

        Assert.Equal(0, await computer.InstallManagedAsync("managed 2", SetupBuild.WithNativeSupport));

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
        Assert.Equal(0, await computer.InstallManagedAsync("managed 2", SetupBuild.WithNativeSupport));

        computer.RequireOwner(LaptopOwner.Managed);
        computer.Windows.Stop();
        using var managed = computer.StartManaged();
        string commitment = Assert.Single(managed.NativeHandbacks.Commitments, pair => pair.Key == epoch).Value;
        var handback = WindowsNativeHandback.Parse(File.ReadAllBytes(Path.Combine(computer.Epochs.Root, epoch, "handback.json"))).Handback;
        Assert.Equal((commitment, "performance", "Balanced"), (handback.Commitment, handback.Pending!.Family, handback.Pending.Performance));
    }

    // A released Setup takes the native Service for a managed one. Its install
    // points the stopped Service at the managed version and fails; its
    // uninstall removes the Service and succeeds. Either way the epoch stays
    // committed, so no managed version can run again. A native Setup recovers.
    [Theory]
    [InlineData("install")]
    [InlineData("uninstall")]
    public async Task ANativeSetupRecoversFromAReleasedSetup(string command)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        computer.Windows.Stop();

        if (command == "uninstall") { Assert.Equal(0, await computer.UninstallAsync(setup: SetupBuild.Released)); }
        await Assert.ThrowsAsync<TimeoutException>(() => computer.InstallManagedAsync("managed 2", SetupBuild.Released));

        Assert.Null(computer.Windows.RunningImage);
        Assert.Equal(NativeEpochPhase.Committed, computer.Selected!.Phase);
        Assert.Throws<NativeCustodyFenceException>(() => computer.StartManaged());

        // This version's ordinary Setup knows that its Service could not run.
        var (files, service) = (computer.InstalledFiles(), computer.Windows.ServicePath);
        var refused = await Assert.ThrowsAsync<SetupNativeRecordsRefusedException>(() => computer.InstallManagedAsync("managed 3"));
        Assert.Equal("This installer's version of OpenBlade cannot start on this computer, because a later version was not removed completely. "
            + "Nothing was changed. Run the installer of the later version again.", refused.Message);
        Assert.Equal(files, computer.InstalledFiles());
        Assert.Equal(service, computer.Windows.ServicePath);
        Assert.Equal(files.Count == 0 ? [] : ["OpenBlade"], computer.ProgramFilesEntries());

        Assert.Equal(0, await computer.InstallNativeAsync('c'));
        computer.RequireOwner(LaptopOwner.Native);
        computer.RequireSavedDataUntouched();
    }

    // A selection that nobody can read names no version whose installer could
    // help, so Setup sends the user to the newest one. NativeEarlyRefusal-
    // RehearsalTests covers the other records.
    [Fact]
    public async Task AnUnreadableSelectionStopsAnOrdinarySetupBeforeAnyChange()
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        computer.Windows.Stop();
        Assert.Equal(0, await computer.UninstallAsync(setup: SetupBuild.Released));
        File.WriteAllBytes(Path.Combine(computer.Epochs.Root, "current.bin"), [1]);
        var before = computer.State();

        var refused = await Assert.ThrowsAsync<SetupNativeRecordsRefusedException>(() => computer.InstallManagedAsync("managed 2"));

        Assert.Contains("Install the newest OpenBlade version.", refused.Message, StringComparison.Ordinal);
        Assert.Equal(before, computer.State());
    }

    // Windows refused the first read. That may end with a restart, so Setup does
    // not send the user to the later version, although its selection is there.
    [Fact]
    public async Task ARefusedReadNamesNoLaterVersion()
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        computer.Windows.Stop();
        Assert.Equal(0, await computer.UninstallAsync(setup: SetupBuild.Released));
        var before = computer.State();
        computer.ReadingRecords = () => { computer.ReadingRecords = null; throw new Win32Exception(5); };

        var refused = await Assert.ThrowsAsync<SetupNativeRecordsRefusedException>(() => computer.InstallManagedAsync("managed 2"));

        Assert.StartsWith("Setup could not check OpenBlade's records on this computer.", refused.Message, StringComparison.Ordinal);
        Assert.Null(computer.ReadingRecords);
        Assert.Equal(before, computer.State());
    }

    // The later version may have a kind of package that this one does not admit.
    // This version's managed Service cannot read that record in any phase.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ASelectionOfAPackageThisVersionDoesNotAdmitStopsAnOrdinarySetup(bool retired)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        computer.Windows.Stop();
        Assert.Equal(0, await computer.UninstallAsync(setup: SetupBuild.Released));
        var selected = computer.Selected!;
        NativePackageRecipe.AdmitGuardianForTest();
        if (retired) { selected = selected with { Phase = NativeEpochPhase.Retired, Readiness = new string('0', 64) }; }
        byte[] later = (selected with { GuardianId = selected.ServiceId[..64] + "-guardian" }).Encode();
        NativePackageRecipe.AdmitGuardianForTest(false);
        File.WriteAllBytes(Path.Combine(computer.Epochs.Root, "current.bin"), later);

        var refused = await Assert.ThrowsAsync<SetupNativeRecordsRefusedException>(() => computer.InstallManagedAsync("managed 2"));

        Assert.StartsWith("This installer's version of OpenBlade cannot start on this computer", refused.Message, StringComparison.Ordinal);
        Assert.Empty(computer.ProgramFilesEntries());
        Assert.Null(computer.Windows.ServicePath);
        Assert.Throws<NativeCustodyFenceException>(() => computer.StartManaged());
    }

    // The power fails while the first native install prepares its files. They
    // may be cut off. The managed version does not start any more, and each of
    // these steps gets the user a working one.
    [Theory]
    [InlineData("the same installer", false)]
    [InlineData("the same installer", true)]
    [InlineData("a later installer", true)]
    [InlineData("an uninstall and the previous installer", true)]
    public async Task APowerFailureDuringTheFirstNativeInstallIsRecovered(string step, bool torn)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallManagedAsync("managed 1", SetupBuild.Released);
        computer.Windows.Stop();
        using (var package = await WindowsNativeEpochTests.Package(computer.Epochs, nonce: 'b', schema: 2))
        {
            Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(computer.Epochs, package, Guid.NewGuid(),
                testCrashBoundary: boundary => { if (boundary == NativeEpochBoundary.OriginWritten) { throw new IOException("power failure"); } }).Dispose());
        }
        if (torn)
        {
            string written = Directory.EnumerateFiles(computer.Epochs.Root, "package.exe", SearchOption.AllDirectories).Single();
            using var file = new FileStream(written, FileMode.Open, FileAccess.Write);
            file.SetLength(100);
        }
        Assert.Throws<NativeCustodyFenceException>(() => computer.StartManaged());

        if (step.StartsWith("an uninstall", StringComparison.Ordinal))
        {
            Assert.Equal(0, await computer.UninstallAsync());
            Assert.Equal(0, await computer.InstallManagedAsync("managed 1", SetupBuild.Released));
            computer.RequireOwner(LaptopOwner.Managed);
        }
        else
        {
            Assert.Equal(0, await computer.InstallNativeAsync(step == "a later installer" ? 'c' : 'b'));
            computer.RequireOwner(LaptopOwner.Native);
        }
        Assert.Equal(["OpenBlade"], computer.ProgramFilesEntries());
        computer.RequireSavedDataUntouched();
    }

    // Setup configures the Service for the native image, and the run ends before
    // it asks Windows to start it. The next run of that installer gives the
    // Service back, also when it is interrupted, and the previous installer
    // then works.
    [Theory]
    [InlineData("power failure")]
    [InlineData("the service path cannot be restored")]
    [InlineData("the records cannot be closed")]
    public async Task AServiceConfiguredForAnUnfinishedNativeInstallIsReturned(string end)
    {
        using var computer = new RehearsedComputer();
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        await computer.InstallManagedAsync("managed 1");
        string managed = computer.Windows.ServicePath!;
        computer.Windows.Stop();
        bool recordsOpen = end == "the records cannot be closed";
        if (end == "power failure") { await computer.CrashAfterServiceConfigurationAsync(packages); }
        else
        {
            computer.Windows.FailingStep = "service-description";
            computer.Windows.NextFailingStep = recordsOpen ? null : "service-configuration";
            var failed = await Assert.ThrowsAnyAsync<AggregateException>(() => computer.InstallNativeAfterHandoffAsync(packages, recordsOpen ? RefuseRetirement : null));
            Assert.Equal(recordsOpen, failed.Message.Contains("Repair is needed.", StringComparison.Ordinal));
        }
        string native = Path.Combine(computer.Epochs.Root, computer.Selected!.Epoch, "app", "OpenBlade.Service.exe");
        // The run that could prove that nothing started gave the path back.
        Assert.Equal(recordsOpen ? managed : native, computer.Windows.ServicePath);
        Assert.Null(computer.Windows.RunningImage);

        var refused = await Assert.ThrowsAnyAsync<InvalidOperationException>(() => computer.InstallManagedAsync("managed 1"));
        Assert.Contains(recordsOpen ? "Run the installer of the later version again." : "To update it, use its own installer.", refused.Message, StringComparison.Ordinal);

        if (!recordsOpen)
        {
            computer.Windows.FailingStep = "service-configuration";
            var interrupted = await Assert.ThrowsAsync<SetupNativeRecordsClosedException>(() => computer.InstallNativeAskingForHandoffAsync(packages));
            Assert.Equal("OpenBlade is stopped. Setup closed the records of an install that did not finish, "
                + "but could not return the OpenBlade service to the previous version. Run this installer again.", interrupted.Message);
            Assert.Equal((NativeEpochPhase.Retired, native), (computer.Selected!.Phase, computer.Windows.ServicePath));
        }

        var closed = await Assert.ThrowsAsync<SetupNativeRecordsClosedException>(() => computer.InstallNativeAskingForHandoffAsync(packages));
        Assert.EndsWith("Run the previous version's installer, then run this installer again.", closed.Message, StringComparison.Ordinal);
        Assert.Equal((NativeEpochPhase.Retired, managed), (computer.Selected!.Phase, computer.Windows.ServicePath));
        Assert.Null(computer.Windows.RunningImage);

        Assert.Equal(0, await computer.InstallManagedAsync("managed 1"));
        computer.RequireOwner(LaptopOwner.Managed);
        Assert.Equal(["OpenBlade"], computer.ProgramFilesEntries());
        computer.RequireSavedDataUntouched();

        static void RefuseRetirement(string path)
        {
            if (Path.GetFileName(path) == "Retired.bin") { File.Delete(path); throw new IOException("not published"); }
        }
    }

    private static string NewBundle() => Guid.NewGuid().ToString("D");

    // The graphical installer's Setup fails or refuses and puts back what was
    // there, and Burn rolls the package back. The version that was there still
    // works, and a user can still remove it.
    [Theory]
    [InlineData("command line", "health")]
    [InlineData("command line", "service-start")]
    [InlineData("command line", "bundle-marker")]
    [InlineData("command line", "refusal")]
    [InlineData("installer", "health")]
    [InlineData("installer", "bundle-marker")]
    [InlineData("installer", "refusal")]
    public async Task ABurnRollbackKeepsTheVersionThatAFailedInstallPutBack(string installedBy, string cause)
    {
        using var computer = new RehearsedComputer();
        string earlier = NewBundle(), failing = NewBundle();
        bool commandLine = installedBy == "command line";
        Assert.Equal(0, commandLine ? await computer.InstallManagedAsync("managed 1") : await computer.InstallBundleAsync("managed 1", earlier));
        var files = computer.InstalledFiles();
        string unproven = Path.Combine(computer.ProgramFiles, "OpenBlade.rollback.old");
        if (cause == "refusal")
        {
            Directory.CreateDirectory(unproven);
            await Assert.ThrowsAsync<InvalidOperationException>(() => computer.InstallBundleAsync("managed 2", failing));
            Directory.Delete(unproven);
        }
        else
        {
            computer.Windows.FailingStep = cause;
            await Assert.ThrowsAsync<IOException>(() => computer.InstallBundleAsync("managed 2", failing));
        }

        Assert.Equal(0, await computer.UninstallBundleAsync(failing));

        computer.RequireOwner(LaptopOwner.Managed);
        Assert.Equal(files, computer.InstalledFiles());
        Assert.Equal(["OpenBlade"], computer.ProgramFilesEntries());
        Assert.Equal((commandLine, commandLine ? null : earlier), (computer.Windows.Exists(), computer.Windows.BundleMarker));

        Assert.Equal(0, commandLine ? await computer.UninstallAsync(setup: SetupBuild.Ordinary) : await computer.UninstallBundleAsync(earlier));
        RequireNothingInstalled(computer);
        computer.RequireSavedDataUntouched();
    }

    // Without an earlier version there is nothing to keep, also when Setup ended
    // before it could remove its own files.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ABurnRollbackOfAFirstInstallLeavesNothing(bool ended)
    {
        using var computer = new RehearsedComputer();
        if (ended)
        {
            await computer.CrashAfterActivationAsync("managed 1");
            Assert.Contains("OpenBlade", computer.ProgramFilesEntries());
        }
        else
        {
            computer.Windows.FailingStep = "health";
            await Assert.ThrowsAsync<IOException>(() => computer.InstallBundleAsync("managed 1", NewBundle()));
        }

        Assert.Equal(0, await computer.UninstallBundleAsync(NewBundle()));

        RequireNothingInstalled(computer);
        computer.RequireSavedDataUntouched();
    }

    // A bundle that took over from the command-line Setup owns the installation,
    // so the removal in Windows removes everything.
    [Fact]
    public async Task ABundleThatReplacedACommandLineVersionIsRemovedCompletely()
    {
        using var computer = new RehearsedComputer();
        string bundle = NewBundle();
        await computer.InstallManagedAsync("managed 1");
        Assert.Equal(0, await computer.InstallBundleAsync("managed 2", bundle));
        Assert.Equal((false, bundle), (computer.Windows.Exists(), computer.Windows.BundleMarker));

        Assert.Equal(0, await computer.UninstallBundleAsync(bundle));

        RequireNothingInstalled(computer);
        computer.RequireSavedDataUntouched();
    }

    [Fact]
    public async Task ACommandLineVersionIsRemovedWithItsDataAfterABurnRollback()
    {
        using var computer = new RehearsedComputer();
        await computer.InstallManagedAsync("managed 1");
        computer.Windows.FailingStep = "health";
        string failing = NewBundle();
        await Assert.ThrowsAsync<IOException>(() => computer.InstallBundleAsync("managed 2", failing));
        Assert.Equal(0, await computer.UninstallBundleAsync(failing));

        Assert.Equal(0, await computer.UninstallAsync(removeData: true, SetupBuild.Ordinary));

        RequireNothingInstalled(computer);
        computer.RequireSavedDataRemoved();
    }

    private static void RequireNothingInstalled(RehearsedComputer computer)
    {
        computer.RequireOwner(LaptopOwner.None, running: false);
        Assert.Empty(computer.ProgramFilesEntries());
        Assert.False(computer.Windows.Exists());
        Assert.Null(computer.Windows.BundleMarker);
        Assert.Null(computer.Windows.ServicePath);
    }

    // The graphical installer's Setup ends after it replaced a version that has
    // no bundle marker, and Burn rolls the package back. The next Setup run
    // works, and an uninstall that the user asks for removes everything.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task ABurnRollbackKeepsTheVersionAnInterruptedUpdateReplaced(bool install)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallManagedAsync("managed 1");
        await computer.CrashAfterActivationAsync("managed 2");
        string[] before = [.. computer.ProgramFilesEntries().Order()];
        Assert.Equal(["rollback", "setup"], before.Where(entry => entry != "OpenBlade").Select(entry => entry.Split('.')[1]));

        Assert.Equal(0, await computer.UninstallBundleAsync(NewBundle()));

        Assert.Equal(before, computer.ProgramFilesEntries().Order());
        Assert.NotNull(computer.Windows.ServicePath);
        if (install)
        {
            Assert.Equal(0, await computer.InstallManagedAsync("managed 3"));
            computer.RequireOwner(LaptopOwner.Managed);
            Assert.Equal(["OpenBlade"], computer.ProgramFilesEntries());
        }
        else
        {
            Assert.Equal(0, await computer.UninstallAsync(setup: SetupBuild.Ordinary));
            computer.RequireOwner(LaptopOwner.None, running: false);
            Assert.Empty(computer.ProgramFilesEntries());
        }
        computer.RequireSavedDataUntouched();
    }

    // An ordinary Setup cannot retire the epoch, so it stops before it changes
    // anything, with the native Service running or stopped.
    [Theory]
    [InlineData("install", false)]
    [InlineData("install", true)]
    [InlineData("uninstall", false)]
    [InlineData("uninstall", true)]
    [InlineData("uninstall and remove data", true)]
    public async Task AnOrdinarySetupLeavesANativeInstallationAlone(string command, bool running)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        if (!running) { computer.Windows.Stop(); }
        var (selected, files, process) = (computer.Selected, computer.InstalledFiles(), computer.Windows.RunningProcessId);

        var refused = await Assert.ThrowsAsync<InvalidOperationException>(() => command == "install"
            ? computer.InstallManagedAsync("managed 2")
            : computer.UninstallAsync(removeData: command != "uninstall", SetupBuild.Ordinary));

        Assert.StartsWith(command == "install" ? "This installer cannot replace the installed version of OpenBlade, and did not change it."
                : "This installer cannot remove the installed version of OpenBlade. Nothing was changed.",
            refused.Message, StringComparison.Ordinal);
        computer.RequireOwner(LaptopOwner.Native, running);
        Assert.Equal(selected, computer.Selected);
        Assert.Equal(files, computer.InstalledFiles());
        Assert.Equal(process, computer.Windows.RunningProcessId);
        Assert.True(computer.Windows.Exists());
        computer.RequireSavedDataUntouched();
        // The way back that the refusal names.
        Assert.Equal(0, await computer.UninstallAsync());
        computer.RequireOwner(LaptopOwner.None, running: false);
        Assert.Equal(0, await computer.InstallManagedAsync("managed 2"));
        computer.RequireOwner(LaptopOwner.Managed);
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

    // Setup stops the native Service, waits for that exact process to exit and
    // then retires its epoch from the drain it recorded.
    [Theory]
    [InlineData("upgrade")]
    [InlineData("managed")]
    [InlineData("uninstall")]
    public async Task ARunningNativeServiceIsReplacedOrRemoved(string command)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        string first = computer.Selected!.Epoch;

        Assert.Equal(0, await ReplaceOrRemoveAsync(computer, command));

        LaptopOwner owner = command == "upgrade" ? LaptopOwner.Native : command == "managed" ? LaptopOwner.Managed : LaptopOwner.None;
        computer.RequireOwner(owner, running: owner != LaptopOwner.None);
        Assert.True(File.Exists(Path.Combine(computer.Epochs.Root, first, "Retired.bin")));
        computer.RequireSavedDataUntouched();
    }

    // Windows reports a service as stopped before its process is gone. Setup
    // retires nothing until that process has exited, and running it again
    // finishes the job.
    [Theory]
    [InlineData("upgrade")]
    [InlineData("managed")]
    [InlineData("uninstall")]
    public async Task ANativeServiceWhoseExitIsNotConfirmedKeepsItsEpoch(string command)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        var (selected, files, service) = (computer.Selected, computer.InstalledFiles(), computer.Windows.ServicePath);
        computer.Windows.FailingStep = "service-exit";

        var reported = await Assert.ThrowsAnyAsync<InvalidOperationException>(() => ReplaceOrRemoveAsync(computer, command));

        Assert.IsType(command == "uninstall" ? typeof(SetupUninstallRefusedException) : typeof(SetupPreviousVersionRestoredException), reported);
        Assert.Equal("injected failure at service-exit", reported.InnerException!.Message);
        Assert.Equal(selected, computer.Selected);
        Assert.Equal(files, computer.InstalledFiles());
        Assert.Equal(service, computer.Windows.ServicePath);
        computer.RequireOwner(LaptopOwner.Native);
        Assert.Equal(0, await ReplaceOrRemoveAsync(computer, command));
        Assert.NotEqual(selected, computer.Selected);
    }

    private static Task<int> ReplaceOrRemoveAsync(RehearsedComputer computer, string command) => command switch
    {
        "upgrade" => computer.InstallNativeAsync('c'),
        "managed" => computer.InstallManagedAsync("managed 2", SetupBuild.WithNativeSupport),
        _ => computer.UninstallAsync(),
    };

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
