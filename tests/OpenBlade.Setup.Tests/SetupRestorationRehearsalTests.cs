#if OPENBLADE_NATIVE_PACKAGE_TESTS
using OpenBlade.NativeCustody;
using OpenBlade.Testing;
using static OpenBlade.Setup.Tests.NativeGuardianRehearsalTests;

namespace OpenBlade.Setup.Tests;

// What a refused upgrade or uninstall leaves behind once Setup has begun to
// take the installed version away. RehearsedComputer explains what is real, and
// no run on it may start a Service beside a guardian that may own the fans.
public sealed class SetupRestorationRehearsalTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    private const string Incomplete = "Setup did not finish and could not put everything back. Restart the computer, then run Setup again.";

    private const string FirstRetirementRecord = "a retirement proof", ExitRecord = "exited-";

    // Up to the first record of the epoch's retirement. A stopped Service has
    // no stop, guardian or exit to wait for.
    private static readonly (string At, bool Running)[] RefusalsBeforeRetirement =
    [
        ("removal of OpenBlade Tray", true), ("removal of OpenBlade Tray", false), ("removal of OpenBlade Session Agent", true), ("service-stop", true),
        ("slow stop", true), ("guardian", true), ("service-exit", true), ("custody held", true), ("custody held", false),
    ];

    // The epoch is as it was, so the same version comes back as it was, and the
    // next run starts from there.
    [Theory]
    [InlineData("update")]
    [InlineData("return to managed")]
    [InlineData("uninstall")]
    public async Task ARefusalThatLeftTheEpochUntouchedBringsTheNativeVersionBack(string command)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        foreach (var (refusal, running) in RefusalsBeforeRetirement)
        {
            using var computer = new RehearsedComputer();
            await PrepareAsync(computer, command);
            var before = Installed(computer);
            if (!running) { computer.Windows.Stop(); }

            var reported = await RefuseAsync(computer, command, refusal);

            string outcome = command != "uninstall" ? "Setup did not finish. The previous version of OpenBlade was restored" + (running ? "" : " and left stopped, as it was before")
                : Refused(running);
            Assert.True(Primary(reported).Message.StartsWith(outcome + ". Reason: ", StringComparison.Ordinal), $"{refusal}, {running}: {reported}");
            Assert.Equal(before, Installed(computer));
            computer.RequireOwner(LaptopOwner.Native, running, leftovers: computer.PayloadLeftovers().Length);
            Assert.True(computer.Windows.HasStartMenuShortcut);
            Assert.True(computer.Windows.Exists());
            Assert.False(computer.Windows.IsFenced);
            computer.RequireSavedDataUntouched();
            Assert.Equal(0, await RunAsync(computer, command));
            RequireDone(computer, command);
        }
    }

    // A managed version comes back in the same way, without a native one on the
    // computer. While a guardian may own the fans only its Service stays stopped.
    [Theory]
    [InlineData("update", "slow stop", true)]
    [InlineData("update", "guardian", true)]
    [InlineData("update", "guardian that owns the fans", true)]
    [InlineData("update", "lighting-identity", true)]
    [InlineData("update", "lighting-identity", false)]
    [InlineData("uninstall", "removal of OpenBlade Session Agent", true)]
    [InlineData("uninstall", "removal of OpenBlade Session Agent", false)]
    [InlineData("uninstall", "service-stop", true)]
    [InlineData("uninstall", "slow stop", true)]
    [InlineData("uninstall", "guardian", true)]
    [InlineData("uninstall", "guardian that owns the fans", true)]
    public async Task ARefusalBringsTheManagedVersionBack(string command, string refusal, bool running)
    {
        using var computer = new RehearsedComputer();
        await computer.InstallManagedAsync("managed 1");
        var before = Installed(computer);
        string? reservation = refusal == "guardian that owns the fans" ? Reserve(computer) : null;
        if (!running) { computer.Windows.Stop(); }

        var reported = await RefuseAsync(computer, command == "update" ? "managed update" : command, refusal);

        if (reservation is not null)
        {
            Assert.StartsWith(Incomplete, reported.Message, StringComparison.Ordinal);
            Assert.Contains("OpenBlade was not started again, because Fan Stop may still control the fans.", reported.Message, StringComparison.Ordinal);
            File.Delete(reservation);
        }
        else if (command == "uninstall") { Assert.StartsWith(Refused(running) + ". Reason: ", reported.Message, StringComparison.Ordinal); }
        Assert.Equal(before, Installed(computer));
        computer.RequireOwner(LaptopOwner.Managed, running && reservation is null, leftovers: computer.PayloadLeftovers().Length);
        Assert.Equal((true, true), (computer.Windows.HasStartMenuShortcut, computer.Windows.Exists()));
        Assert.Equal(0, await RunAsync(computer, command == "update" ? "managed update" : command));
        computer.RequireOwner(command == "update" ? LaptopOwner.Managed : LaptopOwner.None, running: command == "update");
    }

    // Windows starts a crashed Service again by itself, so Setup may find it
    // starting or running. It is back then, once it passed the same check.
    [Theory]
    [InlineData("update", "reading the state")]
    [InlineData("update", "the start")]
    [InlineData("uninstall", "the start")]
    [InlineData("managed update", "reading the state")]
    [InlineData("managed update", "the start")]
    public async Task AServiceThatWindowsStartedFirstIsBackToo(string command, string before)
    {
        bool native = command != "managed update";
        if (native) { NativePackageRecipe.AdmitGuardianForTest(); }
        using var computer = new RehearsedComputer();
        if (native) { await PrepareAsync(computer, command); } else { await computer.InstallManagedAsync("managed 1"); }
        List<string> steps = [];
        computer.Windows.Reaching = steps.Add;
        computer.Windows.StartsByItselfBefore = before;

        var reported = await RefuseAsync(computer, command, "guardian");

        Assert.IsNotType<SetupRestoreIncompleteException>(reported);
        Assert.Null(computer.Windows.StartsByItselfBefore);
        Assert.Equal(native ? "readiness" : "health", steps[^1]);
        Assert.Equal(before == "the start", steps.Contains("service-start"));
        computer.RequireOwner(native ? LaptopOwner.Native : LaptopOwner.Managed, leftovers: computer.PayloadLeftovers().Length);
    }

    [Theory]
    [InlineData("update")]
    [InlineData("managed update")]
    public async Task AServiceThatDoesNotAnswerIsReportedInPlainWords(string command)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var computer = new RehearsedComputer();
        if (command == "update") { await PrepareAsync(computer, command); } else { await computer.InstallManagedAsync("managed 1"); }
        computer.Windows.NeverAnswers = true;

        var reported = Assert.IsType<SetupRestoreIncompleteException>(await RefuseAsync(computer, command, "guardian"));

        Assert.Contains("The OpenBlade service did not respond to its health check within 30 seconds.", reported.InnerExceptions.Select(failure => failure.Message));
        Assert.DoesNotContain("canceled", reported.Message, StringComparison.Ordinal);
    }

    // Windows was asked to delete the Service. Setup cannot tell whether it did,
    // so it registers and starts nothing.
    [Fact]
    public async Task AnUninstallThatMayHaveDeletedTheServiceRestoresNothing()
    {
        using var computer = new RehearsedComputer();
        await computer.InstallManagedAsync("managed 1");
        var files = computer.InstalledFiles();

        var reported = await RefuseAsync(computer, "uninstall", "service-deletion");

        Assert.Equal("Setup did not finish removing OpenBlade, and OpenBlade may be stopped. Restart the computer, then remove OpenBlade again. "
            + "Reason: injected failure at service-deletion", reported.Message);
        Assert.Equal(files, computer.InstalledFiles());
        Assert.Equal((null, null, false), (computer.Windows.RunningImage, computer.Windows.SignInAgent, computer.Windows.HasStartMenuShortcut));
        Assert.Equal(0, await computer.UninstallAsync());
        computer.RequireOwner(LaptopOwner.None, running: false);
    }

    // The restoration fails as well. Everything else is still put back, Setup
    // says so, and the next run finishes. Windows starts the Service either way.
    [Theory]
    [InlineData("update", "service-start", false)]
    [InlineData("update", "readiness", true)]
    [InlineData("update", "OpenBlade Session Agent", true)]
    [InlineData("return to managed", "OpenBlade Tray", true)]
    [InlineData("return to managed", "shortcut", true)]
    [InlineData("uninstall", "service-start", false)]
    [InlineData("uninstall", "readiness", true)]
    [InlineData("uninstall", "OpenBlade Tray", true)]
    [InlineData("uninstall and remove data", "shortcut", true)]
    public async Task AFailedRestorationPutsTheRestBackAndIsReported(string command, string step, bool running)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var computer = new RehearsedComputer();
        await PrepareAsync(computer, command);
        var before = Installed(computer);
        computer.Windows.NextFailingStep = step;

        var reported = Assert.IsType<SetupRestoreIncompleteException>(await RefuseAsync(computer, command, "service-exit"));

        Assert.StartsWith(Incomplete, reported.Message, StringComparison.Ordinal);
        Assert.Equal(["injected failure at service-exit", "injected failure at " + step], reported.InnerExceptions.Select(failure => failure.Message));
        Assert.Equal(before.Where(file => step != "shortcut" || file.Key != "OpenBlade.lnk"), Installed(computer));
        Assert.Equal((LaptopOwner.Native, running), (computer.Owner(), computer.Windows.RunningImage is not null));
        Assert.Equal((step != "OpenBlade Session Agent", step != "OpenBlade Tray", step != "shortcut"),
            (computer.Windows.SignInAgent is not null, computer.Windows.TrayStartsAtSignIn, computer.Windows.HasStartMenuShortcut));
        computer.Windows.Restart();
        Assert.Equal(LaptopOwner.Native, computer.Owner());
        Assert.Equal(0, await RunAsync(computer, command));
        RequireDone(computer, command);
    }

    // From the first record of the retirement on, nothing proves that the epoch
    // may run again. It stays stopped with its records, and nothing starts it.
    [Theory]
    [InlineData("update", FirstRetirementRecord)]
    [InlineData("update", ExitRecord)]
    [InlineData("update", "Retired.bin")]
    [InlineData("return to managed", FirstRetirementRecord)]
    [InlineData("return to managed", ExitRecord)]
    [InlineData("return to managed", "Retired.bin")]
    [InlineData("uninstall", FirstRetirementRecord)]
    [InlineData("uninstall", ExitRecord)]
    [InlineData("uninstall", "Retired.bin")]
    public async Task ARefusalAfterTheRetirementBeganRestoresNothing(string command, string record)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var computer = new RehearsedComputer();
        // Only a mailbox Service that did not drain leaves Setup an exit to record.
        if (record == ExitRecord) { await PrepareMailboxServiceAsync(computer); computer.Windows.Stop(records: false); }
        else { await PrepareAsync(computer, command); }
        var files = computer.InstalledFiles();
        string epoch = Path.Combine(computer.Epochs.Root, computer.Selected!.Epoch);
        computer.Interruption = new SetupInterruption { UnconfirmedRecord = record };

        var reported = await Assert.ThrowsAnyAsync<Exception>(() => RunAsync(computer, command));

        Assert.StartsWith(command == "uninstall" ? "Setup did not finish removing OpenBlade, and OpenBlade may be stopped. Restart the computer, then remove OpenBlade again. Reason: "
            : "Setup did not finish, and OpenBlade may be stopped. ", reported.Message, StringComparison.Ordinal);
        Assert.Equal(files, computer.InstalledFiles());
        Assert.Single(Directory.EnumerateFiles(Path.Combine(epoch, "retirement-proofs")));
        Assert.Equal(record == "Retired.bin", File.Exists(Path.Combine(epoch, "Retired.bin")));
        Assert.Equal(record == ExitRecord ? 1 : 0, Directory.EnumerateFiles(Path.Combine(epoch, "attempts"), ExitRecord + "*").Count());
        Assert.Equal((null, null, false), (computer.Windows.RunningImage, computer.Windows.SignInAgent, computer.Windows.TrayStartsAtSignIn));
        computer.Interruption = null;
        Assert.Equal(0, await RunAsync(computer, command));
        RequireDone(computer, command);
    }

    // Setup ended inside the retirement. The epoch is still selected, but its
    // Service cannot start any more, so a refused run after that must not say
    // that this version was put back.
    [Theory]
    [InlineData("update", "Retired.bin")]
    [InlineData("return to managed", "Retired.bin")]
    [InlineData("return to managed", ExitRecord)]
    [InlineData("uninstall", "Retired.bin")]
    [InlineData("uninstall", ExitRecord)]
    public async Task ARefusalAfterARunThatEndedInTheRetirementSaysThatTheVersionCannotStart(string command, string record)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        var complete = new SetupInterruption();
        using (var whole = new RehearsedComputer())
        {
            await PrepareRetirementAsync(whole);
            whole.Interruption = complete;
            Assert.Equal(0, await RunAsync(whole, command));
        }
        int next = complete.Writes.ToList().FindIndex(write => write.StartsWith(record, StringComparison.Ordinal)) + 1;
        Assert.NotEqual(0, next);
        using var computer = new RehearsedComputer();
        await PrepareRetirementAsync(computer);
        computer.Interruption = new SetupInterruption(next);
        await Assert.ThrowsAnyAsync<Exception>(() => RunAsync(computer, command));
        computer.Interruption = null;
        Assert.Equal(NativeEpochPhase.Committed, computer.Selected!.Phase);
        computer.Windows.Restart();
        Assert.Null(computer.Windows.RunningImage);

        var reported = await RefuseAsync(computer, command, "custody held");

        Assert.StartsWith(command == "uninstall" ? "Setup did not finish removing OpenBlade, and OpenBlade can no longer start. Restart the computer, then remove OpenBlade again. Reason: "
            : "Setup did not finish, and the installed version of OpenBlade can no longer start. Restart the computer, then run this installer again. Reason: ",
            reported.Message, StringComparison.Ordinal);
        Assert.Equal((null, null), (computer.Windows.RunningImage, computer.Windows.SignInAgent));
        Assert.Equal(0, await RunAsync(computer, command));
        RequireDone(computer, command);

        // A Service that drained leaves no exit to record.
        async Task PrepareRetirementAsync(RehearsedComputer computer)
        {
            if (record == "Retired.bin") { await PrepareAsync(computer, command); return; }
            await PrepareCrashedServiceAsync(computer);
        }
    }

    // An earlier install left its epoch open. Its Service ran only for that
    // install, so this run does not bring it back either.
    [Fact]
    public async Task ARefusalOverAnUnfinishedInstallRestoresNothing()
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var computer = new RehearsedComputer();
        await computer.InstallManagedAsync("managed 1");
        computer.Windows.FailingStep = "readiness";
        await Assert.ThrowsAsync<NativeRecoveryException>(() => computer.InstallNativeAsync('b'));
        Assert.Equal(NativeEpochPhase.Unresolved, computer.Selected!.Phase);
        Assert.NotNull(computer.Windows.RunningImage);

        var reported = Assert.IsType<NativeRecoveryException>(await RefuseAsync(computer, "update", "guardian"));

        Assert.StartsWith("Setup did not finish, and OpenBlade may be stopped. ", reported.Message, StringComparison.Ordinal);
        Assert.Equal((null, null, false), (computer.Windows.RunningImage, computer.Windows.SignInAgent, computer.Windows.HasStartMenuShortcut));
        Assert.Equal(0, await computer.InstallNativeAsync('c'));
        computer.RequireOwner(LaptopOwner.Native);
    }

    // Something else changed the installed version meanwhile: Windows names
    // another file, or the store has another selection. Setup starts nothing
    // that it did not check, and takes neither back.
    [Theory]
    [InlineData("service", "Windows names another file for the OpenBlade service, so Setup did not start it.")]
    [InlineData("selection", "Native cleanup frontier differs.")]
    public async Task AVersionThatChangedDuringTheRunIsNotStarted(string changed, string reason)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var computer = new RehearsedComputer();
        await PrepareAsync(computer, "update");
        string other = Path.Combine(computer.InstallDirectory, "OpenBlade.Service.exe");
        List<string> steps = [];
        computer.Windows.Reaching = step =>
        {
            steps.Add(step);
            if (step != "service-exit") { return; }
            computer.Windows.Reaching = steps.Add;
            if (changed == "service") { computer.Windows.RunAsync(["config", Contracts.OpenBladeWindowsService.Name, "binPath=", other], [], CancellationToken.None).GetAwaiter().GetResult(); }
            else { File.WriteAllBytes(Path.Combine(computer.Epochs.Root, "selection-99999999999999999999-2.bin"), computer.Epochs.ReadCurrent()!); }
        };

        var reported = Assert.IsType<SetupRestoreIncompleteException>(await RefuseAsync(computer, "update", "service-exit"));

        Assert.Equal(reason, reported.InnerExceptions[^1].Message);
        Assert.DoesNotContain("service-start", steps);
        Assert.Equal((changed == "service", null), (computer.Windows.ServicePath == other, computer.Windows.RunningImage));
        // The tasks and shortcuts belong to the selected version.
        Assert.Equal(changed == "service", computer.Windows.SignInAgent is not null);
    }

    // The same from the change that a crashed Service leaves to the managed
    // version, which Setup writes before it retires anything.
    [Theory]
    [InlineData("return to managed")]
    [InlineData("uninstall")]
    public async Task ARefusalAfterTheHandbackBeganRestoresNothing(string command)
    {
        using var computer = new RehearsedComputer();
        await PrepareCrashedServiceAsync(computer);
        string epoch = Path.Combine(computer.Epochs.Root, computer.Selected!.Epoch);
        computer.Interruption = new SetupInterruption { UnconfirmedRecord = "handback.json" };

        var reported = await Assert.ThrowsAnyAsync<Exception>(() => RunAsync(computer, command));

        Assert.StartsWith("Setup did not finish", reported.Message, StringComparison.Ordinal);
        Assert.True(File.Exists(Path.Combine(epoch, "handback.json")));
        Assert.False(File.Exists(Path.Combine(epoch, "Retired.bin")));
        Assert.Equal((null, null, false), (computer.Windows.RunningImage, computer.Windows.SignInAgent, computer.Windows.HasStartMenuShortcut));
        computer.Interruption = null;
        Assert.Equal(0, await RunAsync(computer, command));
        RequireDone(computer, command);
    }

    // The guardian is gone, but its record was never closed. The Service comes
    // back and leaves the laptop alone, as it does when Windows starts it.
    [Theory]
    [InlineData("install")]
    [InlineData("update")]
    [InlineData("uninstall")]
    public async Task AReservationThatNoGuardianHoldsDoesNotKeepTheServiceStopped(string command)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var computer = new RehearsedComputer { GuardianExitTimeout = TimeSpan.Zero };
        await PrepareAsync(computer, command);
        string reservation = Reserve(computer);

        var reported = await Assert.ThrowsAnyAsync<Exception>(() => RunAsync(computer, command));

        string message = Primary(reported).Message;
        Assert.EndsWith(Pending, message, StringComparison.Ordinal);
        Assert.Equal(message, SetupFailureDetails.Create(SetupProgressEvent.Create(SetupProgressCode.RemoveService), reported).Arguments[2]);
        computer.RequireOwner(command == "install" ? LaptopOwner.Managed : LaptopOwner.Native, leftovers: computer.PayloadLeftovers().Length);
        Assert.True(computer.Windows.IsFenced);
        Assert.True(File.Exists(reservation));
    }

    // Setup ends at each write of a run that is refused and puts the version
    // back. The computer never gets two owners, and the next run finishes.
    [Theory]
    [InlineData("install")]
    [InlineData("update")]
    [InlineData("return to managed")]
    [InlineData("uninstall")]
    public async Task SetupRunAgainFinishesARestorationThatEndedAtAnyWrite(string command)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        var complete = new SetupInterruption();
        using (var computer = new RehearsedComputer()) { await EndAsync(computer, complete); }
        foreach (string write in (string[])["service-stop", "OpenBlade Tray", "OpenBlade Session Agent", "shortcut", "service-start"])
        { Assert.Contains(write, complete.Writes); }

        var unfinished = new string?[complete.Writes.Count];
        await Parallel.ForAsync(0, unfinished.Length, new ParallelOptions { MaxDegreeOfParallelism = 4 }, async (write, _) =>
        {
            try
            {
                using var computer = new RehearsedComputer();
                var interruption = new SetupInterruption(write);
                await EndAsync(computer, interruption);
                Assert.Equal(complete.Writes.Take(write), interruption.Writes);
                // The installed version starts with Windows at every point.
                computer.Windows.Restart();
                Assert.Equal((command == "install" ? LaptopOwner.Managed : LaptopOwner.Native, computer.Windows.ServicePath), (computer.Owner(), computer.Windows.RunningImage));

                Assert.Equal(0, await RunAsync(computer, command));

                RequireDone(computer, command);
                computer.RequireSavedDataUntouched();
            }
            catch (Exception failure) { unfinished[write] = $"{write} {complete.Writes[write]}: {failure}"; }
        });
        Assert.True(unfinished.All(reason => reason is null), string.Join(Environment.NewLine, unfinished.OfType<string>()));

        async Task EndAsync(RehearsedComputer computer, SetupInterruption interruption)
        {
            await PrepareAsync(computer, command);
            computer.GuardianExitTimeout = TimeSpan.Zero;
            string image = GuardianOf(computer, command);
            computer.Windows.Guardians.Add(new(() => image));
            computer.Interruption = interruption;
            await Assert.ThrowsAnyAsync<Exception>(() => RunAsync(computer, command));
            computer.Interruption = null;
            computer.Windows.Guardians.Clear();
        }
    }

    private static async Task PrepareCrashedServiceAsync(RehearsedComputer computer)
    {
        await PrepareMailboxServiceAsync(computer);
        computer.Windows.CrashDuringPerformanceChange();
    }

    private static async Task PrepareMailboxServiceAsync(RehearsedComputer computer)
    {
        await computer.InstallManagedAsync("managed 1");
        computer.Windows.Stop();
        Assert.Equal(0, await computer.InstallNativeAfterHandoffAsync());
    }

    private static async Task<Exception> RefuseAsync(RehearsedComputer computer, string command, string refusal)
    {
        using IDisposable? held = refusal != "custody held" ? null
            // Something still has the epoch open when Setup wants to retire it.
            : computer.Epochs.AcquireServiceCustody(Path.Combine(computer.Epochs.Root, computer.Selected!.Epoch, "attempts", "custody.lock"));
        switch (refusal)
        {
            case "guardian" or "guardian that owns the fans":
                computer.GuardianExitTimeout = TimeSpan.Zero;
                string image = GuardianOf(computer, command);
                computer.Windows.Guardians.Add(new(() => image));
                break;
            case "slow stop": computer.Windows.StopOutlastsSetup = true; break;
            case "custody held": break;
            default: computer.Windows.FailingStep = refusal; break;
        }
        computer.Windows.ProcessOutlivesItsStop = refusal == "service-exit";
        var reported = await Record.ExceptionAsync(() => RunAsync(computer, command));
        Assert.True(reported is not null, "Setup did not refuse: " + refusal);
        computer.Windows.Guardians.Clear();
        return reported;
    }

    private static string Refused(bool running) => "Setup did not remove OpenBlade. OpenBlade is " + (running ? "running again" : "still stopped, as it was before");

    private static string GuardianOf(RehearsedComputer computer, string command) => command == "install" || computer.Selected is null
        ? Path.Combine(computer.InstallDirectory, "OpenBlade.FanStop.Guardian.exe") : EpochGuardian(computer, computer.Selected!.Epoch);

    // A leftover folder is reported beside the outcome.
    private static Exception Primary(Exception reported) => reported is AggregateException several ? several.InnerExceptions[0] : reported;

    // What an attempt records is the Service's own.
    private static Dictionary<string, string> Installed(RehearsedComputer computer) => computer.State()
        .Where(file => file.Key != "Windows" && !file.Key.Contains(@"\attempts\", StringComparison.Ordinal) && !file.Key.Contains(".installing.", StringComparison.Ordinal)
            // The journal of that folder.
            && !file.Key.Contains(".setup.", StringComparison.Ordinal))
        .Append(new("Service", computer.Windows.ServicePath!)).ToDictionary();
}
#endif
