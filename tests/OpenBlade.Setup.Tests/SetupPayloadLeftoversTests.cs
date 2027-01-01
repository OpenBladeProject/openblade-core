using Files = OpenBlade.Setup.Tests.SetupPayloadTransactionTests.DelegatingPayloadFileSystem;
using Tree = OpenBlade.Setup.Tests.SetupPayloadTransactionTests.TestTree;

namespace OpenBlade.Setup.Tests;

// What Setup does with the folders an earlier run left in Program Files.
public sealed class SetupPayloadLeftoversTests
{
    // Nothing in Setup catches this, as nothing runs after a crash.
    private sealed class CrashException : Exception;

    // Crashes before the change with this number, or before the first one of
    // the kind it stops at. Later changes fail as well, so that no cleanup of
    // the crashed run reaches the disk.
    private sealed class Crash(int change, string? stopAt = null)
    {
        private int count;
        internal bool Reached { get; private set; }
        internal bool Stopped { get; private set; }
        internal Files Files() => new() { BeforeChange = Before };
        internal Exception? Before(string kind, string path)
        {
            // Folders inside staging are part of copying into it.
            if (kind == "create" && !Path.GetFileName(path).StartsWith("OpenBlade.installing.", StringComparison.Ordinal)) { return null; }
            Stopped |= kind == stopAt;
            Reached |= count++ == change;
            return Reached || Stopped ? new CrashException() : null;
        }
    }

    private static void WritePayload(Tree tree, string version)
    {
        tree.CreateCompletePayload();
        File.WriteAllText(Path.Combine(tree.Payload, "OpenBlade.Service.exe"), version);
    }

    private static string Version(string folder) => File.ReadAllText(Path.Combine(folder, "OpenBlade.Service.exe"));
    private static string[] Entries(Tree tree) => [.. Directory.EnumerateFileSystemEntries(tree.ProgramFiles).Select(path => Path.GetFileName(path)!)];
    private static string Folder(Tree tree, string kind, char id) => Path.Combine(tree.ProgramFiles, $"OpenBlade.{kind}.{new string(id, 32)}");
    private static string JournalPath(Tree tree, char id) => Path.Combine(tree.ProgramFiles, $"OpenBlade.setup.{new string(id, 32)}.journal");
    private static string Header(char id) => $"OpenBlade.SetupTransaction.v1 {new string(id, 32)}\n";

    private static void WriteVersion(string folder, string version)
    {
        Directory.CreateDirectory(folder);
        File.WriteAllText(Path.Combine(folder, "OpenBlade.Service.exe"), version);
    }

    // One Setup run. An "abandon" run ends as one that asked Windows to start a
    // native Service and then failed: neither committed nor rolled back.
    private static async Task<Exception?> RunAsync(Tree tree, string version, Files files, string outcome = "commit")
    {
        WritePayload(tree, version);
        ISetupPayloadTransaction? transaction = null;
        try
        {
            transaction = await tree.CreatePlatform(files).StagePayloadAsync(CancellationToken.None);
            await transaction.ActivateAsync(CancellationToken.None);
            if (outcome == "commit") { await transaction.CommitAsync(CancellationToken.None); }
            if (outcome == "rollback") { await transaction.RollbackAsync(CancellationToken.None); }
            return null;
        }
        catch (Exception failure) { return failure; }
        finally { if (transaction is not null) { await transaction.DisposeAsync(); } }
    }

    // The complete table, by journal state and which of the installation,
    // staging, backup and failed folder exist.
    [Fact]
    public void EveryCombinationOfFoldersHasOneAction()
    {
        // I installed, S staging, B backup, F failed.
        var expected = new Dictionary<string, SetupPayloadLeftoverAction>();
        foreach (string folders in new[] { "S", "IS", "F", "IF" }) { expected["Open " + folders] = SetupPayloadLeftoverAction.Discard; }
        foreach (string folders in new[] { "B", "SB", "BF" }) { expected["Open " + folders] = SetupPayloadLeftoverAction.Restore; }
        expected["Open IB"] = expected["Superseded IB"] = expected["Superseded B"] = SetupPayloadLeftoverAction.Keep;
        for (int combination = 0; combination < 16; combination++)
        {
            bool installed = (combination & 1) != 0, staging = (combination & 2) != 0, backup = (combination & 4) != 0, failed = (combination & 8) != 0;
            string folders = (installed ? "I" : "") + (staging ? "S" : "") + (backup ? "B" : "") + (failed ? "F" : "");
            foreach (var state in Enum.GetValues<SetupPayloadJournalState>())
            {
                var action = !staging && !backup && !failed || state == SetupPayloadJournalState.Finished ? SetupPayloadLeftoverAction.Discard
                    : expected.GetValueOrDefault($"{state} {folders}", SetupPayloadLeftoverAction.Refuse);
                Assert.True(action == SetupPayloadLeftovers.Decide(state, installed, staging, backup, failed), $"{state} {folders}");
            }
        }
    }

    // A power loss can cut off the last line. The state is then the one before.
    [Fact]
    public void ACutOffLineDoesNotCount()
    {
        const string header = "header\n", superseded = "superseded\n", finished = "finished\n";
        SetupPayloadJournalState State(string content) => SetupPayloadJournal.Classify(header, content);
        for (int length = 0; length < header.Length; length++) { Assert.Equal(SetupPayloadJournalState.Unreadable, State(header[..length])); }
        for (int length = 0; length < finished.Length; length++)
        {
            Assert.Equal(SetupPayloadJournalState.Open, State(header + finished[..length]));
            Assert.Equal(SetupPayloadJournalState.Superseded, State(header + superseded + finished[..length]));
        }
        for (int length = 0; length < superseded.Length; length++) { Assert.Equal(SetupPayloadJournalState.Open, State(header + superseded[..length])); }
        Assert.Equal(SetupPayloadJournalState.Finished, State(header + finished));
        Assert.Equal(SetupPayloadJournalState.Finished, State(header + superseded + finished));
        foreach (string other in new[] { "other", "finished\nx", "superseded\nsuper", "superseded\nfinished\nfinished\n" })
        { Assert.Equal(SetupPayloadJournalState.Unreadable, State(header + other)); }
        Assert.Equal(SetupPayloadJournalState.Unreadable, State("other\n" + finished));
    }

    [Theory]
    [InlineData("OpenBlade.setup.0123456789abcdef0123456789abcdef.journal", true)]
    [InlineData("OpenBlade.setup.0123456789abcdef0123456789abcde.journal", false)]
    [InlineData("OpenBlade.setup.0123456789abcdef0123456789abcdeg.journal", false)]
    [InlineData("OpenBlade.setup.0123456789abcdef0123456789abcdef.journal2", false)]
    [InlineData("OpenBladeXsetup.0123456789abcdef0123456789abcdef.journal", false)]
    public void OnlyAnExactNameIsAJournal(string name, bool journal) =>
        Assert.Equal(journal, SetupPayloadJournal.ReadTransactionId(@"C:\Program Files\" + name) is not null);

    // Crashes one run before each of its changes, then the next run before each
    // change until it has dealt with what it found. The installed version is never lost, and a third run and an
    // uninstall both leave nothing behind.
    [Theory]
    [InlineData("commit", true)]
    [InlineData("rollback", true)]
    [InlineData("abandon", true)]
    [InlineData("commit", false)]
    [InlineData("rollback", false)]
    public async Task EveryCrashIsRecoveredByTheNextRun(string outcome, bool update)
    {
        int crashes = 0;
        for (bool firstCrashed = true; firstCrashed; crashes++)
        {
            bool secondCrashed = true;
            for (int step = 0; secondCrashed; step++)
            {
                Crash first = new(crashes), second = new(step, stopAt: "create");
                using var tree = new Tree();
                if (update) { WriteVersion(tree.Install, "v1"); }
                await RunAsync(tree, "v2", first.Files(), outcome);
                await RunAsync(tree, "v3", second.Files());
                (firstCrashed, secondCrashed) = (first.Reached, !second.Stopped);

                if (update)
                {
                    string kept = Directory.Exists(tree.Install) ? tree.Install
                        : Directory.EnumerateDirectories(tree.ProgramFiles, "OpenBlade.rollback.*").Single(folder => Version(folder) is "v1" or "v2");
                    Assert.Contains(Version(kept), new[] { "v1", "v2", "v3" });
                }

                WritePayload(tree, "v4");
                await using (var third = await tree.CreatePlatform(new Files()).StagePayloadAsync(CancellationToken.None))
                {
                    // A version that was installed is back before the next change.
                    Assert.True(third.HadExistingInstall || !update);
                    await third.ActivateAsync(CancellationToken.None);
                    await third.CommitAsync(CancellationToken.None);
                    Assert.Null(third.CommitWarning);
                }
                Assert.Equal(["OpenBlade"], Entries(tree));
                Assert.Equal("v4", Version(tree.Install));
            }
        }
        // The journal, staging and its rename, then the backup's rename, and
        // what each outcome deletes.
        Assert.Equal((outcome, update) switch { ("abandon", _) => 4, ("commit", true) => 6, ("rollback", true) => 8, ("commit", false) => 4, _ => 5 }, crashes - 1);
    }

    // An uninstall ends the same way from every crash, also when it is
    // interrupted itself. Leftovers go before the installation does.
    [Theory]
    [InlineData("commit")]
    [InlineData("rollback")]
    [InlineData("abandon")]
    public async Task AnUninstallRemovesEveryLeftover(string outcome)
    {
        bool firstCrashed = true;
        for (int crashes = 0; firstCrashed; crashes++)
        {
            bool secondCrashed = true;
            for (int step = 0; secondCrashed; step++)
            {
                Crash first = new(crashes), second = new(step);
                using var tree = new Tree();
                WriteVersion(tree.Install, "v1");
                await RunAsync(tree, "v2", first.Files(), outcome);
                bool installed = Directory.Exists(tree.Install);
                Exception? Before(string kind, string path)
                {
                    // Setup deletes the installation itself without this seam.
                    Assert.Equal(installed, Directory.Exists(tree.Install));
                    return second.Before(kind, path);
                }
                try { await tree.CreatePlatform(new Files { BeforeChange = Before }).RemoveBinariesAsync(CancellationToken.None); }
                catch (CrashException) { }
                (firstCrashed, secondCrashed) = (first.Reached, second.Reached);
                await tree.CreatePlatform(new Files()).RemoveBinariesAsync(CancellationToken.None);
                Assert.Empty(Entries(tree));
            }
        }
    }

    // Two versions wait beside a new one that nobody confirmed. A version that
    // was already replaced once is not put back over the later one.
    [Fact]
    public async Task ABackupIsKeptUntilARunCommitsAndRestoredOnlyByItsOwnRun()
    {
        using var tree = new Tree();
        WriteVersion(tree.Install, "v1");
        Assert.Null(await RunAsync(tree, "v2", new(), "abandon"));
        string first = Directory.GetDirectories(tree.ProgramFiles, "OpenBlade.rollback.*").Single();
        Assert.Null(await RunAsync(tree, "v3", new(), "rollback"));
        Assert.Equal("v2", Version(tree.Install));
        Assert.Equal("v1", Version(first));

        // It crashes after it moved v2 away.
        bool crashed = false;
        Exception? CrashAtRename(string kind, string path) =>
            (crashed |= kind == "move" && path.Contains(".installing.", StringComparison.Ordinal)) ? new CrashException() : null;
        Assert.NotNull(await RunAsync(tree, "v3", new() { BeforeChange = CrashAtRename }));
        Assert.False(Directory.Exists(tree.Install));
        WritePayload(tree, "v4");
        await using var next = await tree.CreatePlatform(new Files()).StagePayloadAsync(CancellationToken.None);
        Assert.Equal("v2", Version(tree.Install));
        Assert.Equal("v1", Version(first));
        await next.ActivateAsync(CancellationToken.None);
        await next.CommitAsync(CancellationToken.None);
        await next.DisposeAsync();
        Assert.Equal(["OpenBlade"], Entries(tree));
    }

    // Every refusal names the folders and comes before the first change.
    [Theory]
    [InlineData("staging without a journal", "installing")]
    [InlineData("backup without a journal", "rollback")]
    [InlineData("failed without a journal", "failed")]
    [InlineData("not a transaction id", "rollback")]
    [InlineData("more than a transaction id", "rollback")]
    [InlineData("backup beside a new version and staging", "rollback")]
    [InlineData("staging beside a failed version", "installing")]
    [InlineData("torn header", "rollback")]
    [InlineData("header of another transaction", "rollback")]
    [InlineData("two versions to restore", "rollback")]
    [InlineData("junction", "rollback")]
    public async Task WhatIsNotProvenIsLeftAndNamed(string evidence, string named)
    {
        using var tree = new Tree();
        WritePayload(tree, "v3");
        string folder = Folder(tree, named, 'a');
        string? second = null;
        if (evidence is not ("two versions to restore" or "junction")) { WriteVersion(tree.Install, "v2"); }
        if (evidence is not ("not a transaction id" or "more than a transaction id" or "junction")) { WriteVersion(folder, "v1"); }
        // Proven on its own, and still not touched beside an unproven one.
        WriteVersion(Folder(tree, "installing", 'b'), "v3");
        File.WriteAllText(JournalPath(tree, 'b'), Header('b'));
        switch (evidence)
        {
            case "not a transaction id": WriteVersion(folder = Path.Combine(tree.ProgramFiles, "OpenBlade.rollback.old"), "v1"); break;
            case "more than a transaction id": WriteVersion(folder = Path.Combine(tree.ProgramFiles, "OpenBlade.rollback.old." + new string('b', 32)), "v1"); break;
            case "backup beside a new version and staging": File.WriteAllText(JournalPath(tree, 'a'), Header('a')); WriteVersion(second = Folder(tree, "installing", 'a'), "v3"); break;
            case "staging beside a failed version": File.WriteAllText(JournalPath(tree, 'a'), Header('a')); WriteVersion(second = Folder(tree, "failed", 'a'), "v3"); break;
            case "torn header": File.WriteAllText(JournalPath(tree, 'a'), Header('a')[..^1]); break;
            case "header of another transaction": File.WriteAllText(JournalPath(tree, 'a'), Header('b')); break;
            case "two versions to restore":
                File.WriteAllText(JournalPath(tree, 'a'), Header('a'));
                File.WriteAllText(JournalPath(tree, 'b'), Header('b'));
                WriteVersion(second = Folder(tree, "rollback", 'b'), "v2");
                break;
            case "junction":
                File.WriteAllText(JournalPath(tree, 'a'), Header('a'));
                WriteVersion(Path.Combine(tree.Root, "elsewhere"), "v1");
                CreateJunction(folder, Path.Combine(tree.Root, "elsewhere"));
                break;
        }
        bool installed = Directory.Exists(tree.Install);
        string[] before = [.. Entries(tree).Order()];
        var changes = new List<string>();
        var files = new Files { BeforeChange = (kind, _) => { if (kind != "journal") { changes.Add(kind); } return null; } };

        var refusal = await Assert.ThrowsAsync<InvalidOperationException>(() => tree.CreatePlatform(files).StagePayloadAsync(CancellationToken.None));

        const string question = " these folders out of Program Files and run Setup again. Setup cannot tell if they are needed: ";
        Assert.StartsWith((installed ? "Move" : "Uninstall OpenBlade, then move") + question, refusal.Message, StringComparison.Ordinal);
        Assert.Equal(new[] { folder, second }.OfType<string>().Select(path => Path.GetFileName(path)).Order(),
            refusal.Message[(refusal.Message.IndexOf(question, StringComparison.Ordinal) + question.Length)..].Split(", ").Order());
        Assert.Equal(refusal.Message, SetupFailureDetails.Sanitize(refusal.Message, maximumLength: 240));
        Assert.Empty(changes);
        Assert.Equal(before, Entries(tree).Order());
        // An uninstall continues and leaves the same folder.
        await tree.CreatePlatform(new Files()).RemoveBinariesAsync(CancellationToken.None);
        Assert.False(Directory.Exists(tree.Install));
        if (evidence != "two versions to restore") { Assert.True(Directory.Exists(folder)); }
        Assert.False(Directory.Exists(Folder(tree, "installing", 'b')));
        if (evidence == "junction") { Assert.Equal("v1", Version(folder)); Directory.Delete(folder); }
    }

    // What a Setup without a journal left when it stopped between its two renames.
    // One message names both folders, and the dialog shows all of it.
    [Fact]
    public async Task FoldersOfAnOlderSetupAreNamedTogether()
    {
        using var tree = new Tree();
        WritePayload(tree, "v2");
        WriteVersion(Folder(tree, "rollback", 'a'), "v1");
        WriteVersion(Folder(tree, "installing", 'a'), "v2");
        var refusal = await Assert.ThrowsAsync<InvalidOperationException>(() => tree.CreatePlatform(new Files()).StagePayloadAsync(CancellationToken.None));
        Assert.StartsWith("Uninstall OpenBlade, then move these folders out of Program Files and run Setup again.", refusal.Message, StringComparison.Ordinal);
        foreach (string entry in Entries(tree)) { Assert.Contains(entry, refusal.Message, StringComparison.Ordinal); }
        Assert.Equal(refusal.Message, SetupFailureDetails.Sanitize(refusal.Message, maximumLength: 240));
    }

    // Every combination of folders beside one journal, by what the next Setup
    // run would do with it. Asking changes nothing.
    [Theory]
    [InlineData("B", "", true)]
    [InlineData("IB", "", true)]
    [InlineData("SB", "", true)]
    [InlineData("BF", "", true)]
    [InlineData("IB", "superseded\n", true)]
    [InlineData("IB", "finished\n", false)]
    [InlineData("IS", "", false)]
    [InlineData("IF", "", false)]
    [InlineData("I", "", false)]
    public void AReplacedVersionIsHeldWhileItMayBeNeeded(string folders, string state, bool held)
    {
        using var tree = new Tree();
        bool Holds(Files? files = null) => SetupPayloadLeftovers.AnyHoldsReplacedVersion(tree.Paths, files ?? new Files { BeforeChange = (kind, _) => { Assert.Equal("journal", kind); return null; } });
        Assert.False(Holds());
        if (folders.Contains('I')) { WriteVersion(tree.Install, "v2"); }
        if (folders.Contains('S')) { WriteVersion(Folder(tree, "installing", 'a'), "v2"); }
        if (folders.Contains('B')) { WriteVersion(Folder(tree, "rollback", 'a'), "v1"); }
        if (folders.Contains('F')) { WriteVersion(Folder(tree, "failed", 'a'), "v2"); }
        File.WriteAllText(JournalPath(tree, 'a'), Header('a') + state);
        string[] before = [.. Entries(tree).Order()];
        Assert.Equal(held, Holds());
        Assert.Equal(before, Entries(tree).Order());
        // A journal that cannot be opened may be the one that counts.
        Assert.True(Holds(new() { BeforeChange = (_, _) => new UnauthorizedAccessException("denied") }));
    }

    [Fact]
    public void WithoutProgramFilesNothingIsHeld()
    {
        using var tree = new Tree();
        Directory.Delete(tree.ProgramFiles);
        Assert.False(SetupPayloadLeftovers.AnyHoldsReplacedVersion(tree.Paths, new Files()));
    }

    // Both runs saw no other journal at first. The one that looks again last
    // sees the other, stops, and leaves nothing of its own.
    [Fact]
    public async Task ASetupThatStartedAtTheSameMomentStops()
    {
        using var tree = new Tree();
        WriteVersion(tree.Install, "v1");
        WritePayload(tree, "v2");
        ISetupPayloadTransaction? other = null;
        Exception? StartAnother(string kind, string _)
        {
            if (kind == "journal" && other is null) { other = tree.CreatePlatform(new Files()).StagePayloadAsync(CancellationToken.None).GetAwaiter().GetResult(); }
            return null;
        }
        var refusal = await Assert.ThrowsAsync<InvalidOperationException>(
            () => tree.CreatePlatform(new Files { BeforeChange = StartAnother }).StagePayloadAsync(CancellationToken.None));
        Assert.StartsWith("Another OpenBlade Setup started at the same moment, so this one stopped. Run Setup again.", refusal.Message, StringComparison.Ordinal);
        Assert.Equal(3, Entries(tree).Length);
        await other!.ActivateAsync(CancellationToken.None);
        await other.CommitAsync(CancellationToken.None);
        await other.DisposeAsync();
        Assert.Equal(["OpenBlade"], Entries(tree));
        Assert.Equal("v2", Version(tree.Install));
    }

    // Windows names the cause, for example a full disk. The first sentences say
    // what it means.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AJournalThatCannotBeWrittenIsExplained(bool earlierRun)
    {
        using var tree = new Tree();
        WriteVersion(tree.Install, "v1");
        if (earlierRun) { File.WriteAllText(JournalPath(tree, 'a'), Header('a')); }
        string[] before = [.. Entries(tree).Order()];
        var cause = new UnauthorizedAccessException("Access is denied.");
        var failure = await RunAsync(tree, "v2", new() { BeforeChange = (kind, _) => kind == "journal" ? cause : null });
        Assert.Equal("Setup could not write to Program Files. The installed version was not changed. Access is denied.", Assert.IsType<InvalidOperationException>(failure).Message);
        Assert.Same(cause, failure.InnerException);
        Assert.Equal(before, Entries(tree).Order());
        Assert.Equal("v1", Version(tree.Install));
    }

    // A backup whose deletion began must never be restored, so none begins
    // before that is on disk.
    [Fact]
    public async Task ABackupStaysWhenTheCommitCannotBeRecorded()
    {
        using var tree = new Tree();
        WriteVersion(tree.Install, "v1");
        WritePayload(tree, "v2");
        bool full = false;
        await using (var transaction = await tree.CreatePlatform(new Files { JournalWriteFailure = () => full ? new IOException("disk full") : null }).StagePayloadAsync(CancellationToken.None))
        {
            await transaction.ActivateAsync(CancellationToken.None);
            full = true;
            await transaction.CommitAsync(CancellationToken.None);
            Assert.NotNull(transaction.CommitWarning);
        }
        Assert.Equal("v2", Version(tree.Install));
        Assert.Equal("v1", Version(Directory.GetDirectories(tree.ProgramFiles, "OpenBlade.rollback.*").Single()));
        Assert.Null(await RunAsync(tree, "v3", new()));
        Assert.Equal(["OpenBlade"], Entries(tree));
    }

    // The same after an uninstall, which succeeds. A journal that another
    // program holds does not stop it either.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AnUninstallLeavesABackupItCannotRecord(bool heldJournal)
    {
        using var tree = new Tree();
        WriteVersion(tree.Install, "v2");
        WriteVersion(Folder(tree, "rollback", 'a'), "v1");
        File.WriteAllText(JournalPath(tree, 'a'), Header('a'));
        using (var held = heldJournal ? new FileStream(JournalPath(tree, 'a'), FileMode.Open, FileAccess.Read, FileShare.Read) : null)
        {
            await tree.CreatePlatform(new Files { JournalWriteFailure = () => new IOException("disk full") }).RemoveBinariesAsync(CancellationToken.None);
        }
        Assert.Equal([Path.GetFileName(Folder(tree, "rollback", 'a')), Path.GetFileName(JournalPath(tree, 'a'))], Entries(tree).Order());
        Assert.Equal("v1", Version(Folder(tree, "rollback", 'a')));
        await tree.CreatePlatform(new Files()).RemoveBinariesAsync(CancellationToken.None);
        Assert.Empty(Entries(tree));
    }

    [Fact]
    public async Task ASecondSetupLeavesTheFirstOneAlone()
    {
        using var tree = new Tree();
        WriteVersion(tree.Install, "v1");
        WritePayload(tree, "v2");
        await using var live = await tree.CreatePlatform(new Files()).StagePayloadAsync(CancellationToken.None);
        string[] before = [.. Entries(tree).Order()];
        var refusal = await Assert.ThrowsAsync<InvalidOperationException>(() => tree.CreatePlatform(new Files()).StagePayloadAsync(CancellationToken.None));
        Assert.StartsWith("Another OpenBlade Setup is running. Wait until it has finished, then run Setup again. "
            + "If none is running, restart the computer first.", refusal.Message, StringComparison.Ordinal);
        Assert.Equal(before, Entries(tree).Order());
        await live.ActivateAsync(CancellationToken.None);
        await live.CommitAsync(CancellationToken.None);
        Assert.Equal("v2", Version(tree.Install));
    }

    // A folder that is not needed but cannot be deleted does not stop Setup.
    // The journal continues after whatever a power loss left of its last line.
    [Theory]
    [InlineData("")]
    [InlineData("finish")]
    [InlineData("super")]
    [InlineData("\0\0\0\0\0\0\0\0\0\0\0\0")]
    public async Task ALeftoverThatCannotBeDeletedWaitsForALaterRun(string cutOff)
    {
        using var tree = new Tree();
        WriteVersion(tree.Install, "v1");
        WriteVersion(Folder(tree, "failed", 'a'), "v0");
        File.WriteAllText(JournalPath(tree, 'a'), Header('a') + cutOff);
        Assert.Null(await RunAsync(tree, "v2", new() { DeleteFailure = path => path == Folder(tree, "failed", 'a') ? new UnauthorizedAccessException("in use") : null }));
        Assert.Equal("v2", Version(tree.Install));
        Assert.Equal(Header('a') + "finished\n", File.ReadAllText(JournalPath(tree, 'a')));
        Assert.True(Directory.Exists(Folder(tree, "failed", 'a')));
        Assert.Null(await RunAsync(tree, "v3", new()));
        Assert.Equal(["OpenBlade"], Entries(tree));
    }

    // Deleting the backup can stop halfway. Once a run commits, what is left
    // of it is never a version to put back, whatever happens to the new one.
    [Fact]
    public async Task ABackupThatACommittedRunBeganToDeleteIsNeverRestored()
    {
        using var tree = new Tree();
        WriteVersion(tree.Install, "v1");
        Assert.Null(await RunAsync(tree, "v2", new() { DeleteFailure = path => path.Contains(".rollback.", StringComparison.Ordinal) ? new IOException("in use") : null }));
        Assert.Contains(Entries(tree), entry => entry.StartsWith("OpenBlade.rollback.", StringComparison.Ordinal));
        Directory.Delete(tree.Install, recursive: true);

        await using var next = await tree.CreatePlatform(new Files()).StagePayloadAsync(CancellationToken.None);

        Assert.False(next.HadExistingInstall);
        Assert.DoesNotContain(Entries(tree), entry => entry.StartsWith("OpenBlade.rollback.", StringComparison.Ordinal));
    }

    [Theory]
    [InlineData(1)]
    [InlineData(25)]
    public async Task ABackupThatCannotBeMovedIsRetriedAndThenNamed(int failures)
    {
        using var tree = new Tree();
        WriteVersion(Folder(tree, "rollback", 'a'), "v1");
        File.WriteAllText(JournalPath(tree, 'a'), Header('a'));
        int attempts = 0;
        Exception? InUse(string source, string _) => source == Folder(tree, "rollback", 'a') && ++attempts <= failures ? new IOException("in use") : null;
        var failure = await RunAsync(tree, "v2", new() { MoveFailure = InUse });
        if (failures == 1) { Assert.Null(failure); Assert.Equal("v2", Version(tree.Install)); return; }
        Assert.Equal($"Setup could not put back the previous version of OpenBlade from '{Folder(tree, "rollback", 'a')}'. "
            + "Restart the computer, then run Setup again.", Assert.IsType<InvalidOperationException>(failure).Message);
        Assert.Equal("v1", Version(Folder(tree, "rollback", 'a')));
        Assert.Equal(Header('a'), File.ReadAllText(JournalPath(tree, 'a')));
    }

    // Fan control still runs from one of these folders until its guardian is gone.
    [Fact]
    public async Task ARunningGuardianKeepsEveryFolder()
    {
        using var tree = new Tree();
        WriteVersion(Folder(tree, "rollback", 'a'), "v1");
        File.WriteAllText(JournalPath(tree, 'a'), Header('a'));
        WritePayload(tree, "v2");
        // Setup checks once itself before an uninstall removes anything.
        int passes = 0;
        var guard = new Guard(() => { if (passes-- <= 0) { throw new InvalidOperationException("guardian runs"); } });
        var platform = tree.CreatePlatform(new Files(), guardianGuard: guard);
        Assert.Equal("guardian runs", (await Assert.ThrowsAsync<InvalidOperationException>(() => platform.StagePayloadAsync(CancellationToken.None))).Message);
        Assert.Equal("v1", Version(Folder(tree, "rollback", 'a')));
        WriteVersion(tree.Install, "v2");
        passes = 1;
        Assert.Equal("guardian runs", (await Assert.ThrowsAsync<InvalidOperationException>(() => platform.RemoveBinariesAsync(CancellationToken.None))).Message);
        Assert.Equal("v1", Version(Folder(tree, "rollback", 'a')));
        Assert.Equal("v2", Version(tree.Install));
    }

    private static void CreateJunction(string junction, string target)
    {
        using var mklink = System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo("cmd.exe")
        {
            ArgumentList = { "/d", "/c", "mklink", "/J", junction, target },
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardOutput = true,
        })!;
        mklink.StandardOutput.ReadToEnd();
        mklink.WaitForExit();
        Assert.Equal(0, mklink.ExitCode);
    }

    private sealed class Guard(Action check) : ISetupGuardianQuiescenceGuard
    {
        public void EnsureClear() => check();
        public void EnsureNoForeignReservation(int? serviceProcessId) => throw new NotSupportedException();
        public void EnsureNoFanOwner() => throw new NotSupportedException();
    }
}
