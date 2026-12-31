#if OPENBLADE_NATIVE_PACKAGE_TESTS
using OpenBlade.Deployment.Tests;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Setup.Tests;

// A managed Service that may not take over the laptop keeps running and says so.
// Setup must not take that for an install that worked, or for a Service that it
// has to ask for a handoff. RehearsedComputer explains what is real.
public sealed class BlockedServiceRehearsalTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    // What this Setup gets when it asks the Service that was there. It is blocked in
    // every case, and shows that to a Setup of any version.
    private static readonly string[] EveryAnswer = ["blocked", "another protocol", "nothing"];
    public static TheoryData<string> Answers => [.. EveryAnswer];
    public static IEnumerable<object[]> With(string first, string second) =>
        from step in new[] { first, second } from answer in EveryAnswer select new object[] { step, answer };

    // Setup asks first whether its own Service would start. That one would be
    // blocked too, so the installed Service is not even stopped.
    [Theory]
    [MemberData(nameof(Answers))]
    public async Task AnUpdateToAVersionThatIsBlockedTooIsRefusedBeforeAnyChange(string answer)
    {
        using var computer = await BlockedAsync();
        computer.Windows.AnswersFromNowOn(answer);
        var (before, process) = (computer.State(), computer.Windows.RunningProcessId);
        List<string> steps = [];
        computer.Windows.Reaching = steps.Add;

        var refused = await Assert.ThrowsAsync<SetupNativeRecordsRefusedException>(() => computer.InstallManagedAsync("managed 2"));

        Assert.Contains("Nothing was changed. Install the newest OpenBlade version.", refused.Message, StringComparison.Ordinal);
        Assert.Empty(steps);
        Assert.Equal(before, computer.State());
        Assert.Equal((process, true), (computer.Windows.RunningProcessId, computer.Windows.RunsBlocked));
    }

    // Setup cannot answer that question for a store whose owner it cannot read,
    // but the Service is blocked beside it. The Service that was there comes back
    // and says the same as before. Its sign needs a moment, so Setup asks it first
    // and looks afterwards.
    [Theory]
    [MemberData(nameof(Answers))]
    public async Task AnUpdateThatDoesNotEndTheBlockIsRolledBackAndLeavesTheServiceThatWasThere(string answer)
    {
        using var computer = await BlockedAsync(NativeStorePresence.Unreadable);
        computer.Windows.ShowsItsSignLate = true;
        computer.Windows.AnswersFromNowOn(answer);
        var files = computer.InstalledFiles();

        await Assert.ThrowsAsync<SetupServiceBlockedException>(() => computer.InstallManagedAsync("managed 2"));

        Assert.Equal(files, computer.InstalledFiles());
        Assert.Equal((computer.Windows.ServicePath, true), (computer.Windows.RunningImage, computer.Windows.RunsBlocked));
        Assert.NotNull(computer.Windows.SignInAgent);
        Assert.Equal(["OpenBlade"], computer.ProgramFilesEntries());
        computer.RequireSavedDataUntouched();
    }

    [Fact]
    public async Task AnUpdateThatEndsTheBlockSucceeds()
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        Assert.Equal(0, await computer.UninstallAsync());
        await computer.InstallManagedAsync("managed 1");
        // The new version has the key of the native one, and the old one has not.
        INativePackageAuthenticator newer = computer.ManagedTrust;
        computer.ManagedTrust = RefusingNativePackageAuthenticator.Instance;
        computer.Windows.Restart();
        Assert.True(computer.Windows.RunsBlocked);
        computer.ManagedTrust = newer;

        Assert.Equal(0, await computer.InstallManagedAsync("managed 2"));

        computer.RequireOwner(LaptopOwner.Managed);
        Assert.False(computer.Windows.RunsBlocked);
    }

    // It controlled the laptop before this run and does not any more, so the
    // previous version is not back.
    [Theory]
    [MemberData(nameof(Answers))]
    public async Task AServiceThatIsBlockedOnlyAfterTheRollbackIsReported(string answer)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallManagedAsync("managed 1");
        computer.Windows.AnswersFromNowOn(answer);
        computer.Windows.Reaching = step => { if (step == "service-stop") { File.WriteAllBytes(Selection(computer), [1]); } };

        var reported = await Assert.ThrowsAsync<SetupRestoreIncompleteException>(() => computer.InstallManagedAsync("managed 2"));

        Assert.All(reported.InnerExceptions, failure => Assert.IsType<SetupServiceBlockedException>(failure));
        Assert.Equal(2, reported.InnerExceptions.Count);
    }

    // A native install did not finish and left its records open. Windows then
    // started the managed Service, which says that it is blocked. The run that
    // closes the records finds a running Service now, and used to find none.
    [Theory]
    [MemberData(nameof(With), "install", "uninstall")]
    public async Task AnOpenEpochIsClosedAlthoughTheBlockedServiceRuns(string command, string answer)
    {
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        using var computer = await BlockedBehindOpenEpochAsync(packages);
        computer.Windows.AnswersFromNowOn(answer);

        if (command == "uninstall")
        {
            Assert.Equal(0, await computer.UninstallAsync());
            computer.RequireOwner(LaptopOwner.None, running: false);
            Assert.Null(computer.Windows.ServicePath);
        }
        else
        {
            var closed = await Assert.ThrowsAsync<SetupNativeRecordsClosedException>(() => computer.InstallNativeAskingForHandoffAsync(packages));
            Assert.EndsWith("Run the previous version's installer, then run this installer again.", closed.Message, StringComparison.Ordinal);
            Assert.Null(computer.Windows.RunningImage);
        }

        Assert.Equal(NativeEpochPhase.Retired, computer.Selected!.Phase);
        // The previous version's own installer.
        computer.Windows.AnswersNormally();
        Assert.Equal(0, await computer.InstallManagedAsync("managed 1"));
        computer.RequireOwner(LaptopOwner.Managed);
        computer.RequireSavedDataUntouched();
    }

    // Refused before the epoch is touched, the blocked Service is what comes back.
    [Theory]
    [MemberData(nameof(With), "service-stop", "guardian")]
    public async Task ARefusalBesideAnOpenEpochBringsTheBlockedServiceBack(string refusal, string answer)
    {
        using var computer = await BlockedBesideCommittedEpochAsync();
        computer.Windows.AnswersFromNowOn(answer);
        if (refusal == "guardian")
        {
            computer.GuardianExitTimeout = TimeSpan.Zero;
            string image = Path.Combine(computer.InstallDirectory, "OpenBlade.FanStop.Guardian.exe");
            computer.Windows.Guardians.Add(new(() => image));
        }
        else { computer.Windows.FailingStep = refusal; }

        var reported = await Assert.ThrowsAsync<SetupUninstallRefusedException>(() => computer.UninstallAsync());

        Assert.StartsWith("Setup did not remove OpenBlade. OpenBlade is running again. Reason: ", reported.Message, StringComparison.Ordinal);
        Assert.Equal((computer.Windows.ServicePath, true), (computer.Windows.RunningImage, computer.Windows.RunsBlocked));
        Assert.Equal(NativeEpochPhase.Committed, computer.Selected!.Phase);
        computer.Windows.Guardians.Clear();

        Assert.Equal(0, await computer.UninstallAsync());
        computer.RequireOwner(LaptopOwner.None, running: false);
        Assert.Equal(NativeEpochPhase.Retired, computer.Selected!.Phase);
    }

    // The native installer takes such a computer back as well, and an uninstall
    // ends with nothing installed.
    [Theory]
    [MemberData(nameof(With), "install", "uninstall")]
    public async Task ACommittedEpochIsReplacedOrRetiredAlthoughTheBlockedServiceRuns(string command, string answer)
    {
        using var computer = await BlockedBesideCommittedEpochAsync();
        computer.Windows.AnswersFromNowOn(answer);

        Assert.Equal(0, await (command == "install" ? computer.InstallNativeAsync('c') : computer.UninstallAsync()));

        if (command == "install") { computer.RequireOwner(LaptopOwner.Native); }
        else
        {
            computer.RequireOwner(LaptopOwner.None, running: false);
            Assert.Equal(NativeEpochPhase.Retired, computer.Selected!.Phase);
        }
        computer.RequireSavedDataUntouched();
    }

    // A Setup that knows nothing of the native version failed over it. Windows
    // names the managed Service since then.
    private static async Task<RehearsedComputer> BlockedBesideCommittedEpochAsync()
    {
        var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        computer.Windows.Stop();
        await Assert.ThrowsAsync<TimeoutException>(() => computer.InstallManagedAsync("managed 2", SetupBuild.Released));
        computer.Windows.Start();
        Assert.True(computer.Windows.RunsBlocked);
        return computer;
    }

    // The records of an earlier run that ended before it could close them.
    private static async Task<RehearsedComputer> BlockedBehindOpenEpochAsync(ManagedMailboxCorrectionTests.SignedPair packages)
    {
        var computer = new RehearsedComputer();
        await computer.InstallManagedAsync("managed 1");
        computer.Windows.Stop();
        computer.Windows.FailingStep = "service-description";
        await Assert.ThrowsAnyAsync<AggregateException>(() => computer.InstallNativeAfterHandoffAsync(packages, path =>
        {
            if (Path.GetFileName(path) == "Retired.bin") { File.Delete(path); throw new IOException("not published"); }
        }));
        computer.Windows.Start();
        Assert.True(computer.Windows.RunsBlocked);
        return computer;
    }

    private static async Task<RehearsedComputer> BlockedAsync(NativeStorePresence observed = NativeStorePresence.Present)
    {
        var computer = new RehearsedComputer { ObservedStore = observed };
        await computer.InstallManagedAsync("managed 1");
        File.WriteAllBytes(Selection(computer), [1]);
        computer.Windows.Restart();
        Assert.True(computer.Windows.RunsBlocked);
        return computer;
    }

    private static string Selection(RehearsedComputer computer) => Path.Combine(computer.Epochs.Root, "current.bin");
}
#endif
