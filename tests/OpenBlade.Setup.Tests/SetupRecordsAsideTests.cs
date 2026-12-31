#if OPENBLADE_NATIVE_PACKAGE_TESTS
using System.Diagnostics;
using OpenBlade.Deployment.Tests;
using OpenBlade.NativeCustody;

namespace OpenBlade.Setup.Tests;

// The whole way of damaged records into the kept folder: two questions to the
// user with a restart between them, and every place where that can stop.
public sealed class SetupRecordsAsideTests : IDisposable
{
    private const string Yes = "asked about root.bin", Restart = "asked to restart", Move = "asked to move";
    private readonly RecordsAsideComputer computer = new();
    public void Dispose() => computer.Dispose();

    private async Task RequestAsync() => Assert.Equal(SetupRecordsAside.RestartNeeded, await computer.RunAsync());
    private async Task RequestAndRestartAsync() { await RequestAsync(); computer.Restart(); }
    private async Task<string> RefusedAsync() => (await Assert.ThrowsAsync<SetupRecordsAsideException>(() => computer.RunAsync())).Message;
    // The move cannot be done now, and the user wants to try it again later.
    private async Task<string> ObstacleAsync() { await RequestAsync(); return computer.Obstacle!; }
    private static void AssertPassed(Exception end) => Assert.True((end as SetupNativeRecordsRefusedException)?.InnerException is RecordsAsideComputer.FirstChange, end.ToString());
    private async Task RequestAndCrashAsync(string step)
    {
        await RequestAndRestartAsync();
        computer.CrashAfter = step;
        await Assert.ThrowsAnyAsync<Exception>(() => computer.RunAsync());
        Assert.Equal(step, computer.Steps[^1]);
        computer.Restart();
    }
    private async Task<SetupNativeRecordsRefusedException> InstallRefusedAsync() => Assert.IsType<SetupNativeRecordsRefusedException>(await computer.InstallAsync());

    [Fact]
    public async Task TwoAnswersAndARestartMoveTheRecords()
    {
        await RequestAsync();
        Assert.Equal([Yes, "protected its folder", "wrote set-aside-request.bin", "marked", "start disabled", "stopped", Restart], computer.Steps);
        computer.AssertRecordsInPlace();

        computer.Restart();
        Assert.Equal((4u, false), (computer.StartType, computer.Running));
        Assert.Equal(0, await computer.RunAsync());

        Assert.Equal((Move, "wrote set-aside.bin"), (computer.Steps[0], computer.Steps[1]));
        Assert.Equal(["wrote set-aside-done.bin", "cleared the mark", "said where"], computer.Steps[^3..]);
        string kept = computer.AssertMoved();
        Assert.Equal((kept, true), (computer.ShownFolder, computer.SaidStillOff));
        Assert.Equal([computer.Installed("OpenBlade.Tray"), computer.Installed("OpenBlade.SessionAgent")], computer.Ended);
        Assert.Equal([$"RecordsMoved {kept}"], computer.Reports.Select(report => $"{report.Code} {report.Arguments[0]}"));
        // OpenBlade stays off until an installer turns it on.
        Assert.Equal((4u, computer.ManagedCommand), (computer.StartType, computer.Command));

        // The next run and the next install only say or do nothing more.
        Assert.Equal(0, await computer.RunAsync());
        Assert.Equal(["said where"], computer.Steps);
        Assert.IsType<RecordsAsideComputer.FirstChange>(await computer.InstallAsync());
        Assert.Equal(["first change"], computer.Steps);
        computer.AssertMoved();
        // An installer turned it on.
        computer.StartType = 2;
        Assert.Equal(0, await computer.RunAsync());
        Assert.False(computer.SaidStillOff);
    }

    // --- The user's answers ---

    [Fact]
    public async Task WithoutTheFirstYesNothingHappens()
    {
        computer.AgreesToRequest = false;
        Assert.Equal(SetupRecordsAside.Cancelled, await computer.RunAsync());
        Assert.Equal([Yes], computer.Steps);
        computer.AssertAsBefore();
        Assert.True(computer.Running);
    }

    [Theory]
    [InlineData(2u)]
    [InlineData(3u)]
    [InlineData(4u)]
    public async Task ACancelBeforeOrAfterTheRestartTakesTheRequestBack(uint startType)
    {
        computer.StartType = startType;
        computer.AgreesToRestart = false;
        Assert.Equal(SetupRecordsAside.Cancelled, await computer.RunAsync());
        computer.AssertAsBefore(startType);

        computer.AgreesToRestart = true;
        await RequestAndRestartAsync();
        computer.AgreesToMove = false;
        Assert.Equal(SetupRecordsAside.Cancelled, await computer.RunAsync());
        Assert.Equal(Move, Assert.Single(computer.Questions));
        Assert.Equal("said cancelled", computer.Steps[^1]);
        computer.AssertAsBefore(startType);
    }

    [Fact]
    public async Task WithoutAWindowThereIsNoAnswer()
    {
        computer.CanAsk = false;
        Assert.Equal(SetupRecordsAside.AnswerNeeded, await computer.RunAsync());
        computer.AssertAsBefore();
        computer.CanAsk = true;
        await RequestAndRestartAsync();
        computer.CanAsk = false;
        Assert.Equal(SetupRecordsAside.AnswerNeeded, await computer.RunAsync());
        Assert.Empty(computer.Steps);
        computer.AssertRecordsInPlace();
    }

    // --- The restart ---

    // Fast Startup keeps both signs. A changed clock moves only the time of the
    // start, and somebody who deletes the mark does not change that time.
    [Theory]
    [InlineData("nothing happened")]
    [InlineData("the clock was changed")]
    [InlineData("the mark was deleted")]
    public async Task WithoutARestartItAsksForOneAgain(string happened)
    {
        await RequestAsync();
        if (happened == "the clock was changed") { computer.Boot = "another time"; }
        if (happened == "the mark was deleted") { computer.Mark = null; }
        Assert.Equal(SetupRecordsAside.RestartNeeded, await computer.RunAsync());
        Assert.Equal([Restart], computer.Questions);
        computer.AssertRecordsInPlace();
        Assert.NotNull(computer.Mark);
        computer.Restart();
        Assert.Equal(0, await computer.RunAsync());
        computer.AssertMoved();
    }

    // Somebody turned OpenBlade on again, so it may have run since the restart.
    [Fact]
    public async Task AServiceThatIsOnAgainNeedsANewRequest()
    {
        await RequestAndRestartAsync();
        computer.StartType = 2;
        byte[] first = File.ReadAllBytes(RecordsAsideComputer.RequestPath);
        await RequestAsync();
        Assert.Equal([Yes, Restart], computer.Questions);
        Assert.NotEqual(first, File.ReadAllBytes(RecordsAsideComputer.RequestPath));
        computer.AssertRecordsInPlace();
    }

    [Fact]
    public async Task ARequestThatNobodyCanReadIsNoYes()
    {
        await RequestAndRestartAsync();
        File.WriteAllBytes(RecordsAsideComputer.RequestPath, [1]);
        await RequestAsync();
        Assert.Equal([Yes, Restart], computer.Questions);
        computer.AssertRecordsInPlace();
    }

    // --- Only damage, and only for the newest version ---

    [Theory]
    [InlineData("another version", false)]
    [InlineData("no damage", false)]
    [InlineData("another damaged record", false)]
    [InlineData("an open Fan Stop", false)]
    [InlineData("in use", true)]
    [InlineData("a guardian", true)]
    public async Task EveryOtherStateRefusesBothStepsAndSaysWhatIsLeft(string state, bool mayPass)
    {
        Action undo = Arrange(state);
        if (state != "another damaged record")
        {
            _ = await RefusedAsync();
            Assert.Empty(computer.Steps);
            Assert.False(File.Exists(RecordsAsideComputer.RequestPath));
        }
        undo();
        await RequestAndRestartAsync();
        undo = Arrange(state);

        string message = mayPass ? await ObstacleAsync() : await RefusedAsync();

        Assert.Empty(computer.Questions);
        Assert.Empty(computer.KeptFolders);
        // For good: OpenBlade is on again. For now: it stays off, and the same
        // request still works.
        Assert.Equal(!mayPass, message.EndsWith("OpenBlade starts with Windows as before.", StringComparison.Ordinal));
        Assert.Equal((mayPass ? 4u : 2u, mayPass), (computer.StartType, File.Exists(RecordsAsideComputer.RequestPath)));
        undo();
        if (mayPass) { Assert.Equal(0, await computer.RunAsync()); computer.AssertMoved(); }
        else { computer.AssertAsBefore(); }
    }

    private Action Arrange(string state)
    {
        string first = Path.Combine(RecordsAsideComputer.Store, RecordsAsideComputer.Damaged);
        byte[] bytes = File.ReadAllBytes(first);
        string later = Path.Combine(RecordsAsideComputer.Store, "later-version.bin"), current = Path.Combine(RecordsAsideComputer.Store, "current.bin");
        string pending = WindowsNativeStoreExamination.FanStopReservation;
        switch (state)
        {
            case "another version": File.WriteAllBytes(later, [1]); return () => File.Delete(later);
            case "no damage": File.WriteAllBytes(first, NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent")); return () => File.WriteAllBytes(first, bytes);
            case "another damaged record":
                File.WriteAllBytes(first, NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent"));
                File.WriteAllBytes(current, []);
                return () => { File.Delete(current); File.WriteAllBytes(first, bytes); };
            case "an open Fan Stop":
                Directory.CreateDirectory(Path.GetDirectoryName(pending)!);
                File.WriteAllText(pending, "{}");
                return () => File.Delete(pending);
            case "in use":
                var held = new FileStream(Path.Combine(RecordsAsideComputer.Store, "writer.lock"), FileMode.Open, FileAccess.Read, FileShare.None);
                return held.Dispose;
            case "a guardian": computer.GuardianLeft = true; return () => computer.GuardianLeft = false;
            default: throw new ArgumentOutOfRangeException(nameof(state));
        }
    }

    [Fact]
    public async Task ASetupWithoutReleaseKeysOffersNothing()
    {
        computer.ReleaseTrust = null;
        Assert.Contains("Use the newest OpenBlade installer", await RefusedAsync(), StringComparison.Ordinal);
        Assert.Empty(computer.Steps);
        computer.AssertAsBefore();
        // The product has none, so no Setup offers it before the cutover.
        Assert.Null(WindowsSetupPlatformTestFactory.CreateWithProductSeams().ReleaseTrust);
    }

    [Theory]
    [InlineData("bundle", "0.80.1", true)]
    [InlineData("bundle", "0.80.0", false)]
    [InlineData("bundle", "0.79.9", false)]
    [InlineData("bundle", "something else", true)]
    [InlineData("entry", "0.80.0-nightly.2", true)]
    [InlineData("entry", "0.79.0-nightly.2+0123abcd", false)]
    [InlineData("package", "0.81.0", true)]
    [InlineData("package", "0.80.0", false)]
    [InlineData("damaged package", "0.81.0", false)]
    public async Task ASetupThatIsOlderThanAnyNamedVersionRefuses(string where, string version, bool refuses)
    {
        computer.BundleVersion = where == "bundle" ? version : null;
        computer.EntryVersion = where == "entry" ? version : null;
        if (where.EndsWith("package", StringComparison.Ordinal))
        {
            string manifest = $"{{\"version\":\"{version}\"}}";
            string epoch = new('d', 32);
            using var store = PrivateMachineData.OpenStore();
            store.CreateDirectoryOnce(Path.Combine(store.Root, epoch));
            store.Publish(Path.Combine(store.Root, epoch, "release.json"), System.Text.Encoding.UTF8.GetBytes(where == "package" ? manifest : manifest[..^1]));
            var answer = WindowsNativeStoreExamination.Examine(store, RefusingNativePackageAuthenticator.Instance, WindowsNativeStoreExamination.FanStopReservation);
            Assert.True(answer.Verdict == NativeStoreVerdict.Damaged, answer.ToString());
        }
        if (!refuses) { await RequestAsync(); return; }
        string message = await RefusedAsync();
        Assert.Contains(version, message, StringComparison.Ordinal);
        Assert.Contains("older", message, StringComparison.Ordinal);
        Assert.Empty(computer.Steps);
        Assert.True(computer.Running);
    }

    [Fact]
    public async Task ASetupThatDoesNotKnowItsOwnVersionRefuses()
    {
        computer.OwnVersion = "Unavailable";
        _ = await RefusedAsync();
        computer.AssertAsBefore();
    }

    // --- Nothing of OpenBlade may run ---

    [Theory]
    [InlineData("OpenBlade.Service")]
    [InlineData("OpenBlade.SessionAgent")]
    [InlineData("OpenBlade.Tray")]
    [InlineData("OpenBlade.FanStop.Guardian")]
    public async Task AProgramThatStillRunsStopsTheMoveBeforeItsFirstChange(string program)
    {
        await RequestAndRestartAsync();
        computer.Programs.Add(RecordsAsideComputer.Elsewhere(program));
        Assert.StartsWith("OpenBlade is still running", await ObstacleAsync(), StringComparison.Ordinal);
        Assert.DoesNotContain(RecordsAsideComputer.Elsewhere(program), computer.Ended);
        computer.AssertRecordsInPlace();
        Assert.Equal((4u, true), (computer.StartType, File.Exists(RecordsAsideComputer.RequestPath)));
        computer.Programs.Clear();
        Assert.Equal(0, await computer.RunAsync());
        computer.AssertMoved();
    }

    // The sign-in task of a native version starts its Session Agent from the store.
    [Fact]
    public async Task TheProgramsOfANativeVersionAreAskedToEnd()
    {
        computer.InstallNative();
        await RequestAndRestartAsync();
        computer.Programs.Add(RecordsAsideComputer.InStore("OpenBlade.Tray"));
        Assert.Contains(RecordsAsideComputer.InStore("OpenBlade.SessionAgent"), computer.Programs);
        Assert.Equal(0, await computer.RunAsync());
        Assert.Equal([RecordsAsideComputer.InStore("OpenBlade.SessionAgent"), RecordsAsideComputer.InStore("OpenBlade.Tray"), computer.Installed("OpenBlade.Tray")], computer.Ended.Order(StringComparer.OrdinalIgnoreCase));
        Assert.Null(computer.Command);
        computer.AssertMoved();
        // The task is still there, and its program is gone.
        computer.Restart();
        Assert.Equal([computer.Installed("OpenBlade.Tray")], computer.Programs);
        Assert.IsType<RecordsAsideComputer.FirstChange>(await computer.InstallAsync());
    }

    // Something turned the Service on again while the question was open.
    [Fact]
    public async Task TheServiceIsTurnedOffBeforeAnythingIsAskedToEnd()
    {
        await RequestAndRestartAsync();
        computer.Reached = step => { if (step == Move) { computer.StartType = 2; } };
        Assert.Equal(0, await computer.RunAsync());
        Assert.Equal((4u, "start disabled"), (computer.StartType, computer.Steps[1]));
        computer.AssertMoved();
    }

    [Fact]
    public async Task AServiceThatStillRunsStopsTheMove()
    {
        await RequestAndRestartAsync();
        computer.Running = true;
        Assert.StartsWith("OpenBlade is still running", await ObstacleAsync(), StringComparison.Ordinal);
        computer.AssertRecordsInPlace();
    }

    // No install turns OpenBlade on again while the records are damaged.
    [Fact]
    public async Task TheUserCanGiveUpWhenSomethingStaysInTheWay()
    {
        await RequestAndRestartAsync();
        computer.GuardianLeft = true;
        computer.AgreesToWait = false;
        Assert.Equal(SetupRecordsAside.Cancelled, await computer.RunAsync());
        Assert.Equal("said cancelled", computer.Steps[^1]);
        computer.AssertAsBefore();
    }

    // The restart ends a Service that does not answer to the stop.
    [Fact]
    public async Task AServiceThatDoesNotStopIsLeftToTheRestart()
    {
        computer.IgnoresStop = true;
        await RequestAsync();
        Assert.True(computer.Running);
        computer.Restart();
        Assert.Equal(0, await computer.RunAsync());
        computer.AssertMoved();
    }

    [Fact]
    public async Task AServiceThatCannotBeTurnedOffTakesTheRequestBack()
    {
        computer.KeepsStartType = true;
        Assert.Contains("could not turn OpenBlade off", await RefusedAsync(), StringComparison.Ordinal);
        computer.AssertAsBefore();
    }

    // The user is told how to turn OpenBlade on without this Setup.
    [Fact]
    public async Task AServiceThatCannotBeTurnedOnAgainIsNamed()
    {
        await RequestAndRestartAsync();
        computer.AgreesToMove = false;
        computer.KeepsStartType = true;
        Assert.Contains("startup type of \"OpenBlade Service\" to Automatic", await RefusedAsync(), StringComparison.Ordinal);
        computer.AssertRecordsInPlace();
        Assert.True(File.Exists(RecordsAsideComputer.RequestPath));
        computer.KeepsStartType = false;
        Assert.Equal(SetupRecordsAside.Cancelled, await computer.RunAsync());
        computer.AssertAsBefore();
    }

    // --- The Service entry ---

    [Fact]
    public async Task AServiceThatRanFromTheStoreIsRemovedAndItsConfigurationKept()
    {
        string command = $"\"{Path.Combine(RecordsAsideComputer.Store, new string('e', 32), "app", "OpenBlade.Service.exe")}\"";
        computer.Command = command;
        await RequestAndRestartAsync();
        computer.KeepsService = true;
        Assert.Equal("The records were moved, but Setup could not finish. Restart Windows and try again.", await RefusedAsync());
        computer.KeepsService = false;
        Assert.Equal(0, await computer.RunAsync());
        Assert.Null(computer.Command);
        string text = File.ReadAllText(Path.Combine(computer.AssertMoved(), SetupRecordsAside.ServiceConfigurationName));
        Assert.Contains("Command: " + command, text, StringComparison.Ordinal);
        Assert.Contains("Start type: 2", text, StringComparison.Ordinal);
    }

    // The entry of a Service that runs is never removed.
    [Fact]
    public async Task AServiceThatStartedDuringTheMoveIsNotRemoved()
    {
        computer.InstallNative();
        await RequestAndRestartAsync();
        computer.Reached = step => computer.Running |= step == "wrote set-aside-done.bin";
        Assert.StartsWith("OpenBlade is still running", await RefusedAsync(), StringComparison.Ordinal);
        Assert.NotNull(computer.Command);
        computer.Reached = null;
        computer.Restart();
        Assert.Equal(0, await computer.RunAsync());
        Assert.Null(computer.Command);
        computer.AssertMoved();
    }

    [Fact]
    public async Task WithoutAServiceTheRecordsStillMove()
    {
        computer.Command = null;
        await RequestAndRestartAsync();
        Assert.Equal(0, await computer.RunAsync());
        computer.AssertMoved();
    }

    // --- A run that stops anywhere ---

    // Before the first note. The next run of this command goes on or starts
    // anew, and an install changes nothing about it.
    [Theory]
    [InlineData("wrote set-aside-request.bin", false)]
    [InlineData("marked", false)]
    [InlineData("start disabled", false)]
    [InlineData("stopped", false)]
    [InlineData(Restart, false)]
    [InlineData(Move, true)]
    public async Task ACrashBeforeTheMoveLeavesTheRecordsAndARequestThatIsFinishedOrTakenBack(string step, bool restarted)
    {
        foreach (bool install in (bool[])[true, false])
        {
            if (restarted) { await RequestAndRestartAsync(); }
            computer.CrashAfter = step;
            await Assert.ThrowsAnyAsync<Exception>(() => computer.RunAsync());
            Assert.Equal(step, computer.Steps[^1]);
            computer.AssertRecordsInPlace();
            if (install)
            {
                bool off = computer.StartType == 4;
                Assert.Equal(!off ? SetupRecordsState.NotAsked : restarted ? SetupRecordsState.Restarted : SetupRecordsState.WaitsForRestart, (await InstallRefusedAsync()).Records);
                Assert.Empty(computer.Steps);
                Assert.Equal((off, true), (computer.StartType == 4, File.Exists(RecordsAsideComputer.RequestPath)));
                computer.AgreesToRestart = computer.AgreesToMove = false;
                Assert.Equal(SetupRecordsAside.Cancelled, await computer.RunAsync());
                computer.AssertAsBefore();
                computer.AgreesToRestart = computer.AgreesToMove = true;
                computer.Restart();
                continue;
            }
            if (!restarted) { await RequestAsync(); Assert.Equal([Restart], computer.Questions); computer.Restart(); }
            Assert.Equal(0, await computer.RunAsync());
            computer.AssertMoved();
        }
    }

    // From the first note on. Nothing of OpenBlade starts, nobody is asked
    // again, and the next run of any kind finishes.
    [Theory]
    [InlineData("wrote set-aside.bin")]
    [InlineData("moved owner")]
    [InlineData("moved root.bin")]
    [InlineData("moved writer.lock")]
    [InlineData("wrote set-aside-done.bin")]
    [InlineData("deleted the service")]
    [InlineData("cleared the mark")]
    public async Task ACrashDuringTheMoveIsFinishedByTheNextRun(string step)
    {
        foreach (bool install in (bool[])[true, false])
        {
            using var other = new RecordsAsideComputer { Command = $"\"{Path.Combine(RecordsAsideComputer.Store, "x", "OpenBlade.Service.exe")}\"" };
            Assert.Equal(SetupRecordsAside.RestartNeeded, await other.RunAsync());
            other.Restart();
            other.CrashAfter = step;
            await Assert.ThrowsAnyAsync<Exception>(() => other.RunAsync());
            Assert.Equal(step, other.Steps[^1]);
            Assert.Equal(other.Records, other.ReadRecords());
            bool noted = File.Exists(Path.Combine(RecordsAsideComputer.Store, NativeSetAsideNote.DoneFileName));
            Assert.Equal(noted, Record.Exception(() => PrivateMachineData.StartService(RefusingNativePackageAuthenticator.Instance).Dispose()) is null);
            other.Restart();
            // An install finishes the move first and then passes the check.
            if (install) { AssertPassed(await other.InstallAsync()); }
            else { Assert.Equal(0, await other.RunAsync()); }
            Assert.Empty(other.Questions);
            Assert.Null(other.Command);
            Assert.True(File.Exists(Path.Combine(other.AssertMoved(), SetupRecordsAside.ServiceConfigurationName)));
        }
        // The other computers took this one's place.
        WindowsNativeEpochFiles.MachineDataForTests.Value = null;
    }

    [Fact]
    public async Task AnInstallThatCannotFinishAMoveChangesNothingAndSaysSo()
    {
        await RequestAndCrashAsync("moved owner");
        computer.Programs.Add(RecordsAsideComputer.Elsewhere("OpenBlade.Tray"));
        var refused = await InstallRefusedAsync();
        Assert.Equal(("OpenBlade is still running, so Setup did not move the records. Restart Windows and try again.", null), (refused.Message, refused.Records));
        Assert.Empty(computer.Steps);
        computer.Programs.Clear();
        AssertPassed(await computer.InstallAsync());
        computer.AssertMoved();
    }

    [Fact]
    public async Task ARecordThatCannotBeMovedIsNamed()
    {
        await RequestAndRestartAsync();
        string record = Path.Combine(RecordsAsideComputer.Store, RecordsAsideComputer.Damaged);
        FileStream? held = null;
        computer.Reached = step => { if (step == "wrote set-aside.bin") { held = new(record, FileMode.Open, FileAccess.Read, FileShare.Read); } };
        string message = await RefusedAsync();
        Assert.Contains(record, message, StringComparison.Ordinal);
        Assert.EndsWith("OpenBlade stays off until then.", message, StringComparison.Ordinal);
        computer.Reached = null;
        Assert.Contains(record, (await InstallRefusedAsync()).Message, StringComparison.Ordinal);
        held!.Dispose();
        Assert.Equal(0, await computer.RunAsync());
        Assert.Empty(computer.Questions);
        computer.AssertMoved();
    }

    // --- What an install or uninstall does with a request ---

    private void ArrangeInstalled(string run) => computer.BundleVersion = run switch { "repair" => computer.OwnVersion, "update" => "0.79.0", _ => null };

    [Fact]
    public async Task ARefusedInstallOffersTheMove()
    {
        var refused = await InstallRefusedAsync();
        Assert.Equal(SetupRecordsState.NotAsked, refused.Records);
        Assert.StartsWith("This version of OpenBlade cannot start on this computer, because the records that another version left here are damaged. Nothing was changed.", refused.Message, StringComparison.Ordinal);
        Assert.Empty(computer.Steps);
        computer.AssertAsBefore();
    }

    // OpenBlade is off, so the user learns why and both ways out. For Setup, a
    // repair is an install of the same version and an update one of an older version.
    [Theory]
    [InlineData("repair", false, "then Cancel.")]
    [InlineData("repair", true, "then No.")]
    [InlineData("update", false, "then Cancel.")]
    [InlineData("update", true, "then No.")]
    [InlineData("install", true, "then No.")]
    public async Task ARefusedInstallLeavesTheRequestAndSaysWhyOpenBladeIsOff(string run, bool restarted, string wayBack)
    {
        ArrangeInstalled(run);
        await RequestAsync();
        if (restarted) { computer.Restart(); }
        byte[] request = File.ReadAllBytes(RecordsAsideComputer.RequestPath);
        var refused = await InstallRefusedAsync();
        Assert.Equal(restarted ? SetupRecordsState.Restarted : SetupRecordsState.WaitsForRestart, refused.Records);
        Assert.StartsWith("OpenBlade is off, because its damaged records are waiting to be moved.", refused.Message, StringComparison.Ordinal);
        Assert.Equal(!restarted, refused.Message.Contains("restart Windows. Use Restart, not Shut down.", StringComparison.Ordinal));
        Assert.EndsWith(wayBack, refused.Message, StringComparison.Ordinal);
        Assert.Empty(computer.Steps);
        Assert.Equal(request, File.ReadAllBytes(RecordsAsideComputer.RequestPath));
        // The same request still works.
        if (!restarted) { computer.Restart(); }
        Assert.Equal(0, await computer.RunAsync());
        Assert.Equal([Move], computer.Questions);
        computer.AssertMoved();
    }

    // For example when the user put the record back from a backup.
    [Theory]
    [InlineData("repair", false)]
    [InlineData("repair", true)]
    [InlineData("update", true)]
    [InlineData("install", true)]
    public async Task AnInstallThatPassesTheCheckTakesTheRequestBackBeforeItsFirstChange(string run, bool restarted)
    {
        ArrangeInstalled(run);
        await RequestAsync();
        if (restarted) { computer.Restart(); }
        _ = Arrange("no damage");
        Assert.IsType<RecordsAsideComputer.FirstChange>(await computer.InstallAsync());
        Assert.Equal(["start auto", "cleared the mark", "first change"], computer.Steps);
        Assert.Equal((2u, null, false), (computer.StartType, computer.Mark, File.Exists(RecordsAsideComputer.RequestPath)));
    }

    // Any other failure, here of an uninstall, is said after it.
    [Fact]
    public async Task AnotherFailureIsNotTheWholeStoryWhileARequestIsOpen()
    {
        string reason = (await Assert.ThrowsAsync<InvalidOperationException>(() => computer.RunAsync("uninstall"))).Message;
        await RequestAsync();
        var failure = await Assert.ThrowsAsync<SetupNativeRecordsRefusedException>(() => computer.RunAsync("uninstall"));
        Assert.Equal((SetupRecordsState.WaitsForRestart, reason), (failure.Records, failure.InnerException!.Message));
        Assert.StartsWith("OpenBlade is off, ", failure.Message, StringComparison.Ordinal);
        Assert.EndsWith(" Reason: " + reason, failure.Message, StringComparison.Ordinal);
    }

    [Theory]
    [InlineData("the Service is on again", SetupRecordsState.NotAsked)]
    [InlineData("the request cannot be read", SetupRecordsState.Restarted)]
    [InlineData("there is no Service", SetupRecordsState.WaitsForRestart)]
    [InlineData("the records are of another version", null)]
    [InlineData("Setup has no keys of released packages", null)]
    public async Task TheStateComesFromTheComputer(string state, object? expected)
    {
        await RequestAsync();
        switch (state)
        {
            case "the Service is on again": computer.StartType = 2; break;
            case "the request cannot be read": File.WriteAllBytes(RecordsAsideComputer.RequestPath, [1]); break;
            case "there is no Service": computer.Command = null; break;
            case "the records are of another version": computer.StartType = 2; Arrange("another version"); break;
            default: computer.ReleaseTrust = null; break;
        }
        var refused = await InstallRefusedAsync();
        Assert.Equal(expected, refused.Records);
        Assert.Equal(computer.StartType == 4, refused.Message.StartsWith("OpenBlade is off, ", StringComparison.Ordinal));
    }

    // An uninstall has removed the Service by then.
    [Fact]
    public async Task WithoutAServiceARequestIsOnlyRemoved()
    {
        await RequestAsync();
        computer.Command = null;
        await computer.CreatePlatform().TakeBackRecordsRequestAsync(CancellationToken.None);
        Assert.Equal((null, false), (computer.Mark, File.Exists(RecordsAsideComputer.RequestPath)));
        computer.AssertRecordsInPlace();
    }

    // The user learns where the records are, also from an install without a window.
    [Fact]
    public async Task AnInstallThatFinishesTheMoveSaysWhere()
    {
        await RequestAndCrashAsync("moved owner");
        var (end, lines) = await ListenAsync(computer.InstallAsync);
        AssertPassed(end);
        string kept = computer.AssertMoved();
        Assert.Contains($"The damaged records of OpenBlade are now in this folder: {kept}. Nothing was deleted.", lines);
        // What failed after that is not the whole story.
        Assert.StartsWith($"Setup moved the damaged records of OpenBlade to this folder: {kept}. Nothing was deleted. OpenBlade is off now, ", end.Message, StringComparison.Ordinal);
        Assert.EndsWith(" Reason: " + end.InnerException!.Message, end.Message, StringComparison.Ordinal);
    }

    // The refusals about the records say that nothing was changed.
    [Theory]
    [InlineData("a native version", true, "This version of OpenBlade cannot be installed after such a move.")]
    [InlineData("a native version", false, null)]
    [InlineData("another refusal", true, "because Setup could not finish after that. Try again.")]
    [InlineData("another refusal", false, null)]
    public async Task NoRefusalSaysThatNothingWasChangedAfterAMove(string refusal, bool movedHere, string? expected)
    {
        await RequestAndCrashAsync("moved owner");
        if (!movedHere) { Assert.Equal(0, await computer.RunAsync()); }
        var platform = computer.CreatePlatform();
        await platform.PrepareRecordsAsideAsync(CancellationToken.None);
        Exception failure = refusal == "a native version" ? new NativeVersionAfterSetAsideException() : new SetupNativeRecordsRefusedException("Nothing was changed.");
        Exception explained = await platform.ExplainRecordsAsync(failure, refusedRecords: true, CancellationToken.None);
        string kept = computer.AssertMoved();
        if (expected is null) { Assert.Same(failure, explained); return; }
        Assert.Null(Assert.IsType<SetupNativeRecordsRefusedException>(explained).Records);
        Assert.StartsWith($"Setup moved the damaged records of OpenBlade to this folder: {kept}.", explained.Message, StringComparison.Ordinal);
        Assert.Contains(expected, explained.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("Nothing was changed", explained.Message, StringComparison.Ordinal);
    }

    // Nothing can be moved any more, and no OpenBlade can start beside such a note.
    [Theory]
    [InlineData(NativeSetAsideNote.FileName)]
    [InlineData(NativeSetAsideNote.DoneFileName)]
    [InlineData("no first note")]
    [InlineData("an entry beside them")]
    public async Task ADamagedNoteOfAnEarlierMoveIsNotDamagedRecords(string damage)
    {
        await RequestAndRestartAsync();
        Assert.Equal(0, await computer.RunAsync());
        string first = Path.Combine(RecordsAsideComputer.Store, NativeSetAsideNote.FileName);
        if (damage == "no first note") { File.Delete(first); }
        else if (damage == "an entry beside them") { File.WriteAllText(Path.Combine(RecordsAsideComputer.Store, "writer.lock"), ""); }
        else { File.WriteAllBytes(Path.Combine(RecordsAsideComputer.Store, damage), [1]); }
        computer.StartType = 2;
        const string text = "OpenBlade cannot start on this computer, because Setup's own note about damaged records that it moved earlier is damaged. Nothing was changed. Report a problem on GitHub.";
        if (damage != "an entry beside them") { Assert.Equal(text, await RefusedAsync()); Assert.Empty(computer.Steps); }
        var refused = await InstallRefusedAsync();
        Assert.Equal((text, null), (refused.Message, refused.Records));
        Assert.Empty(computer.Steps);
        Assert.Equal(2u, computer.StartType);
    }

    // --- Uninstall ---

    // It would remove records that the move did not reach yet, and the folder
    // that the move needs.
    [Theory]
    [InlineData("wrote set-aside.bin", false)]
    [InlineData("moved owner", false)]
    [InlineData("moved writer.lock", false)]
    [InlineData("moved owner", true)]
    public async Task AnUninstallFinishesABegunMoveFirst(string step, bool native)
    {
        if (native) { computer.InstallNative(); }
        await RequestAndCrashAsync(step);
        computer.Programs.Add(RecordsAsideComputer.Elsewhere("OpenBlade.Tray"));
        foreach (string[] purge in (string[][])[[], ["--purge"]])
        {
            var refused = await Assert.ThrowsAsync<SetupNativeRecordsRefusedException>(() => computer.RunAsync(["uninstall", .. RecordsAsideComputer.Bundle, .. purge]));
            Assert.StartsWith("OpenBlade was not removed, because Setup has not finished moving its damaged records. OpenBlade is still running, ", refused.Message, StringComparison.Ordinal);
            Assert.Empty(computer.Steps);
            Assert.NotNull(computer.BundleVersion);
            Assert.Equal(computer.Records, computer.ReadRecords());
        }
        computer.Programs.Remove(RecordsAsideComputer.Elsewhere("OpenBlade.Tray"));

        Assert.Equal(0, await computer.RunAsync(["uninstall", .. RecordsAsideComputer.Bundle, "--purge"]));
        Assert.Equal((null, null), (computer.Command, computer.BundleVersion));
        Assert.False(Directory.Exists(PrivateMachineData.Anchor));
        Assert.Equal(computer.Records, computer.ReadRecords());
        // And the next install is free to go on.
        Assert.IsType<RecordsAsideComputer.FirstChange>(await computer.InstallAsync());
    }

    // An older Setup removed the folder in the middle of the move.
    [Fact]
    public async Task AMissingFolderOfTheSettingsHoldsNoRecords()
    {
        await RequestAndCrashAsync("moved owner");
        Directory.Delete(PrivateMachineData.Anchor, recursive: true);
        File.WriteAllText(PrivateMachineData.Anchor, "not a folder");
        _ = await InstallRefusedAsync();
        Assert.Empty(computer.Steps);
        File.Delete(PrivateMachineData.Anchor);
        AssertPassed(await computer.InstallAsync());
        Assert.Equal([NativeSetAsideNote.DoneFileName, NativeSetAsideNote.FileName], Directory.EnumerateFileSystemEntries(RecordsAsideComputer.Store).Select(path => Path.GetFileName(path)).Order(StringComparer.Ordinal));
    }

    // --- Two Setups ---

    [Theory]
    [InlineData(Yes)]
    [InlineData(Restart)]
    [InlineData(Move)]
    public async Task WhileAWindowIsOpenNoOtherSetupRuns(string question)
    {
        if (question == Move) { await RequestAndRestartAsync(); }
        List<string> refusals = [];
        computer.Reached = step =>
        {
            if (step != question) { return; }
            computer.Reached = null;
            foreach (string[] command in (string[][])[["set-records-aside"], ["install"], ["uninstall"]])
            { refusals.Add(Assert.ThrowsAsync<InvalidOperationException>(() => new SetupCommandRunner(computer.CreatePlatform(), computer).RunAsync(command, CancellationToken.None)).GetAwaiter().GetResult().Message); }
        };
        Assert.Equal(question == Move ? 0 : SetupRecordsAside.RestartNeeded, await computer.RunAsync());
        Assert.Equal(3, refusals.Count);
        Assert.All(refusals, refusal => Assert.StartsWith("Another OpenBlade Setup is running.", refusal, StringComparison.Ordinal));
        // It is over with the run that held it.
        Assert.IsNotType<InvalidOperationException>(await computer.InstallAsync());
    }

    // The native build takes the lock before it opens the native store.
    [Fact]
    public async Task ARunThatHoldsTheLockAlreadyGoesOn()
    {
        var platform = computer.CreatePlatform();
        using (platform.EnterRun())
        {
            Assert.Equal(SetupRecordsAside.RestartNeeded, await new SetupCommandRunner(platform).RunAsync(["set-records-aside"], CancellationToken.None));
            await Assert.ThrowsAsync<InvalidOperationException>(() => computer.RunAsync());
        }
        computer.Restart();
        Assert.Equal(0, await computer.RunAsync());
    }

    // --- Remove settings ---

    private static async Task<(T Result, List<string> Lines)> ListenAsync<T>(Func<Task<T>> run)
    {
        using var log = new SetupCommandRunnerTests.TraceOfThisTest();
        Trace.Listeners.Add(log);
        try { return (await run(), log.Lines); }
        finally { Trace.Listeners.Remove(log); }
    }


    [Fact]
    public async Task RemovingTheSettingsKeepsTheRecordsAndSaysWhere()
    {
        await RequestAndRestartAsync();
        Assert.Equal(0, await computer.RunAsync());
        string kept = computer.AssertMoved();
        var (end, lines) = await ListenAsync(() => computer.RunAsync(["uninstall", .. RecordsAsideComputer.Bundle, "--purge"]));
        Assert.Equal(0, end);
        Assert.Contains($"The damaged records of OpenBlade were kept in this folder: {kept}.", lines);
        Assert.False(Directory.Exists(PrivateMachineData.Anchor));
        Assert.True(Directory.EnumerateFiles(kept, "*", SearchOption.AllDirectories).Any());
    }
}
#endif
