using OpenBlade.NativeCustody;

using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// Setup's first step on a store whose earlier native install stopped before it
// selected anything. Private filesystem only.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class WindowsNativeAbandonedPreparationTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    private static readonly LocalDevNativePackageTrust Trust = LocalDevNativePackageTrust.Default;

    // The managed Service's own admission without a mailbox transfer.
    private static void Admit(WindowsNativeEpochFiles files) => NativeCustodyAdmission.Admit(() =>
    {
        var custody = ManagedMailboxNativeCustody.AcquireForTests(Trust, files.RetainFixtureView());
        try { custody.RequireSafe(); return custody; }
        catch { custody.Dispose(); throw; }
    }, Trust).Dispose();

    private static void Fenced(WindowsNativeEpochFiles files) => Assert.Throws<NativeCustodyFenceException>(() => Admit(files));

    // Every entry of a preparation, in the order Begin writes them, without the
    // two of a mailbox handoff.
    private static readonly string[] Entries = Order();
    private static string[] Order(params string[] moreImages) =>
    [
        "app.reserved", "app", "verification.bin", "release.json", "release.sig", "package.bin", "roles.bin",
        @"app\OpenBlade.Service.exe", @"app\OpenBlade.SessionAgent.exe", .. moreImages, "package.exe", "startup-owner.bin",
        "attempts.reserved", "attempts", @"attempts\custody.lock", "startup-policy.bin", "origin.bin", "Provisional.bin",
    ];

    private static string Prepare(WindowsNativeEpochFiles files, WindowsNativePackage package)
    {
        var reservation = new NativeEpochReservation();
        Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid(), testCrashBoundary: reached =>
        { if (reached == NativeEpochBoundary.PhaseWritten) { throw new IOException("crash"); } }, reservation: reservation));
        return reservation.Epoch!;
    }

    // Leaves the first count entries. -1 leaves only the epoch's reservation.
    private static void Cut(WindowsNativeEpochFiles files, string epoch, int count, string[]? entries = null)
    {
        string directory = Path.Combine(files.Root, epoch);
        foreach (string name in (entries ?? Entries).Skip(Math.Max(count, 0)).Reverse())
        {
            string path = Path.Combine(directory, name);
            if (Directory.Exists(path)) { Directory.Delete(path); } else { File.Delete(path); }
        }
        if (count < 0) { Directory.Delete(directory); }
    }

    private static Dictionary<string, byte[]> Snapshot(string root) => Directory.EnumerateFileSystemEntries(root, "*", SearchOption.AllDirectories)
        .ToDictionary(path => Path.GetRelativePath(root, path), path => Directory.Exists(path) ? [] : File.ReadAllBytes(path));

    private static async Task RequireInstallAndServiceWork(WindowsNativeEpochFiles files, IAuthenticatedNativePackage package)
    {
        Admit(files);
        Assert.Null(await WindowsNativeInstalledSelection.RecoverAndOpenForSetupAsync(Trust, files.RetainFixtureView(), default, package));
        using var next = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        Assert.Equal(1, next.Record.Ordinal);
    }

    [Fact]
    public async Task EveryPrefixOfAPreparationIsMovedOutOfTheStore()
    {
        for (int count = -1; count <= Entries.Length; count++)
        {
            using var files = ManagedMailboxCorrectionTests.Bootstrap();
            using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
            var bootstrap = Snapshot(files.Root);
            string epoch = Prepare(files, package);
            Cut(files, epoch, count);
            Fenced(files);
            var left = Snapshot(files.Root).Where(entry => !bootstrap.ContainsKey(entry.Key)).ToDictionary();
            Assert.Equal(count < 0 ? 1 : count + 2, left.Count);

            Assert.Equal([epoch], WindowsNativeAbandonedPreparation.MoveAside(files));

            // The store is the verified bootstrap that every version accepts,
            // and nothing of the preparation is lost.
            Assert.Equal(bootstrap, Snapshot(files.Root));
            Assert.Equal(left, Snapshot(files.Abandoned));
            Assert.Empty(WindowsNativeAbandonedPreparation.MoveAside(files));
            if (count is -1 or 5) { await RequireInstallAndServiceWork(files, package); } else { Admit(files); }
        }
    }

    // A package with the Fan Stop guardian has one image more. Moving what is
    // left of its preparation reads no package, so it does not need this build
    // to admit one.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task EveryPrefixOfAPreparationWithAGuardianIsMovedOutOfTheStore(bool admitted)
    {
        string[] entries = Order(@"app\OpenBlade.FanStop.Guardian.exe");
        for (int count = -1; count <= entries.Length; count++)
        {
            NativePackageRecipe.AdmitGuardianForTest();
            using var files = ManagedMailboxCorrectionTests.Bootstrap();
            using var package = await NativeGuardianPackageTests.Package(files);
            var bootstrap = Snapshot(files.Root);
            string epoch = Prepare(files, package), directory = Path.Combine(files.Root, epoch);
            Assert.Equal(entries.Order(StringComparer.Ordinal), Snapshot(directory).Keys.Order(StringComparer.Ordinal));
            Cut(files, epoch, count, entries);
            var left = Snapshot(files.Root).Where(entry => !bootstrap.ContainsKey(entry.Key)).ToDictionary();
            NativePackageRecipe.AdmitGuardianForTest(admitted);
            Fenced(files);

            Assert.Equal([epoch], WindowsNativeAbandonedPreparation.MoveAside(files));

            Assert.Equal(bootstrap, Snapshot(files.Root));
            Assert.Equal(left, Snapshot(files.Abandoned));
            Admit(files);
        }
    }

    // A power loss can cut off the content of a file that is already there.
    [Fact]
    public async Task ATornEntryIsMovedWithItsPreparation()
    {
        using var source = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(source, schema: 2);
        string sample = Path.Combine(source.Root, Prepare(source, package));
        string[] written = [.. Entries.Where(name => File.Exists(Path.Combine(sample, name)) && !name.EndsWith(".reserved", StringComparison.Ordinal))];
        Assert.Equal(13, written.Length);
        foreach (string name in written)
        {
            foreach (int length in new[] { 0, 1 })
            {
                using var files = ManagedMailboxCorrectionTests.Bootstrap();
                string epoch = Prepare(files, package);
                Cut(files, epoch, Array.IndexOf(Entries, name) + 1);
                using (var torn = new FileStream(Path.Combine(files.Root, epoch, name), FileMode.Open, FileAccess.Write)) { torn.SetLength(length); }
                Assert.Equal([epoch], WindowsNativeAbandonedPreparation.MoveAside(files));
                Admit(files);
            }
        }
    }

    [Fact]
    public async Task ACrashAfterEachMoveIsFinishedByTheNextRun()
    {
        for (int crash = 1; crash <= 4; crash++)
        {
            using var files = ManagedMailboxCorrectionTests.Bootstrap();
            using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
            var bootstrap = Snapshot(files.Root);
            string first = Prepare(files, package);
            // Another build's preparation, which stopped before its package.
            using var other = await WindowsNativeEpochTests.Package(files, nonce: 'c', schema: 2);
            string second = new('2', 32);
            files.CreateDirectoryOnce(Path.Combine(files.Root, second));
            var left = Snapshot(files.Root).Where(entry => !bootstrap.ContainsKey(entry.Key)).ToDictionary();
            int moves = 0;
            files.MovedAsideForTests = _ => { if (++moves == crash) { throw new IOException("crash"); } };
            Assert.Equal("crash", Assert.Throws<IOException>(() => WindowsNativeAbandonedPreparation.MoveAside(files)).Message);
            files.MovedAsideForTests = null;
            if (crash < 4) { Fenced(files); } else { Admit(files); }

            await RequireInstallAndServiceWorkAfterRecovery(files, other, bootstrap);
            Assert.Equal(left, Snapshot(files.Abandoned));
            Assert.True(Directory.Exists(Path.Combine(files.Abandoned, first)));
        }

        static async Task RequireInstallAndServiceWorkAfterRecovery(WindowsNativeEpochFiles files, IAuthenticatedNativePackage package, Dictionary<string, byte[]> bootstrap)
        {
            _ = WindowsNativeAbandonedPreparation.MoveAside(files);
            Assert.Equal(bootstrap, Snapshot(files.Root));
            await RequireInstallAndServiceWork(files, package);
        }
    }

    // One entry that Begin does not leave before its frontier keeps everything
    // where it is, also the preparation that would qualify on its own.
    [Theory]
    [InlineData("unknown-root-entry", 0)]
    [InlineData("uppercase-epoch", 0)]
    [InlineData("folder-without-reservation", 0)]
    [InlineData("file-instead-of-folder", 0)]
    [InlineData("written-reservation", 0)]
    [InlineData("written-inner-reservation", 0)]
    [InlineData("unknown-entry", 0)]
    [InlineData("phase-after-selection", 0)]
    [InlineData("submission", 0)]
    [InlineData("unknown-image", 0)]
    [InlineData("app-is-a-file", 0)]
    [InlineData("link-instead-of-folder", 0)]
    [InlineData("launch", 0)]
    [InlineData("handback", 0)]
    [InlineData("owner-row", 0)]
    [InlineData("other-root-record", 1)]
    [InlineData("another-writer", 1)]
    [InlineData("custody-held", 2)]
    [InlineData("owner-held", 3)]
    public async Task AnythingElseMovesNothing(string evidence, int refusal)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        string epoch = Prepare(files, package), directory = Path.Combine(files.Root, epoch);
        // Reserved by an earlier run, and in order before the other one.
        files.CreateDirectoryOnce(Path.Combine(files.Root, new string('0', 32)));
        string named = directory;
        void Write(string path, byte[]? bytes = null) => File.WriteAllBytes(named = path, bytes ?? [1]);
        switch (evidence)
        {
            case "unknown-root-entry": Write(Path.Combine(files.Root, "notes.txt")); break;
            case "uppercase-epoch": Write(Path.Combine(files.Root, new string('A', 32) + ".reserved"), []); break;
            case "folder-without-reservation": File.Delete(directory + ".reserved"); break;
            case "file-instead-of-folder": Write(Path.Combine(files.Root, new string('3', 32) + ".reserved"), []); Write(Path.Combine(files.Root, new string('3', 32))); break;
            case "written-reservation": Write(directory + ".reserved"); break;
            case "written-inner-reservation": Write(Path.Combine(directory, "attempts.reserved")); break;
            case "unknown-entry": Write(Path.Combine(directory, "notes.txt")); named = directory; break;
            case "phase-after-selection": Write(Path.Combine(directory, "Committed.bin")); named = directory; break;
            case "submission": Write(Path.Combine(directory, "submission.bin")); named = directory; break;
            case "unknown-image": Write(Path.Combine(directory, "app", "other.exe")); named = directory; break;
            case "app-is-a-file":
                Cut(files, epoch, 1);
                Write(Path.Combine(directory, "app"));
                named = directory;
                break;
            case "link-instead-of-folder":
                // The folder it leads to would pass on its own.
                Directory.Move(directory, files.Root + ".elsewhere");
                ManagedMailboxCorrectionTests.CreateJunction(directory, files.Root + ".elsewhere");
                break;
            case "launch": Write(Path.Combine(directory, "attempts", "launch-17-1.bin")); named = directory; break;
            case "handback": Write(Path.Combine(directory, "attempts", "handback.bin")); named = directory; break;
            case "owner-row":
                ManagedMailboxCorrectionTests.RetiredOwner(files, epoch, package.Installation, package.Service.Id);
                named = Path.Combine(files.Root, "owner");
                break;
            case "other-root-record": Write(Path.Combine(files.Root, "root.bin")); break;
            case "custody-held": named = Path.Combine(directory, "attempts", "custody.lock"); break;
        }
        var before = Snapshot(files.Root);
        Exception? failure;
        using (evidence == "custody-held" ? files.AcquireServiceCustody(named) : evidence == "owner-held" ? files.AcquireOwnerWriter() : evidence == "another-writer" ? files.AcquireWriter() : null)
        { failure = Record.Exception(() => WindowsNativeAbandonedPreparation.MoveAside(files)); }

        Assert.NotNull(failure);
        if (refusal == 0)
        {
            Assert.Equal($"Setup cannot verify these records of a native installation: '{named}'. "
                + "Keep them, and report this at https://github.com/OpenBladeProject/openblade-core/issues.", Assert.IsType<NativeRecoveryException>(failure).Message);
        }
        if (refusal == 2)
        {
            Assert.Equal($"Setup could not move an unfinished installation: '{named}'. Another program may be using it. Restart the computer, then run Setup again.",
                Assert.IsType<NativeRecoveryException>(failure).Message);
        }
        if (refusal == 3) { Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, Assert.IsType<NativeRecoveryException>(failure).Reason); }
        Assert.Equal(before, Snapshot(files.Root));
        Assert.False(Directory.Exists(files.Abandoned));
        if (refusal != 1) { Fenced(files); }
        if (evidence == "link-instead-of-folder") { Directory.Delete(directory); Directory.Delete(files.Root + ".elsewhere", recursive: true); }
    }

    // A store that ever selected something keeps its own rules. Either record of
    // the selection is enough, whatever was lost beside it.
    [Theory]
    [InlineData("both")]
    [InlineData("frontier")]
    [InlineData("index")]
    public async Task AStoreWithASelectionIsLeftAlone(string left)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        using (WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid())) { }
        files.CreateDirectoryOnce(Path.Combine(files.Root, new string('0', 32)));
        if (left == "frontier") { File.Delete(Path.Combine(files.Root, "current.bin")); }
        if (left == "index") { foreach (string entry in Directory.GetFiles(files.Root, "selection-*.bin")) { File.Delete(entry); } }
        var before = Snapshot(files.Root);
        Assert.Empty(WindowsNativeAbandonedPreparation.MoveAside(files));
        Assert.Equal(before, Snapshot(files.Root));
    }

    // The managed Service resolves its own transfer from such a folder.
    [Theory]
    [InlineData("preparation.bin")]
    [InlineData("managed-handoff.bin")]
    public async Task APreparationWithAHandoffStaysForTheManagedService(string record)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        string directory = Path.Combine(files.Root, Prepare(files, package));
        files.Publish(Path.Combine(directory, record), [1]);
        var before = Snapshot(files.Root);
        Assert.Empty(WindowsNativeAbandonedPreparation.MoveAside(files));
        Assert.Equal(before, Snapshot(files.Root));
    }

    // The mailbox was handed over, and Setup crashed before it recorded that in
    // the epoch. The next managed start takes the mailbox back.
    [Theory]
    [InlineData("reserved")]
    [InlineData("package.bin")]
    [InlineData("startup-policy.bin")]
    public async Task ATransferredMailboxReturnsToTheManagedServiceAfterTheMove(string cut)
    {
        using var handoff = ManagedMailboxCorrectionTests.Handoff(); using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        var storage = new ManagedMailboxStorage(() => false, () => throw new InvalidOperationException("no legacy root"), handoff.RetainFixtureView);
        ManagedMailboxRun Run(char value, string process) => new(new string(value, 32), process, new string('2', 64), new string('3', 64), new string('4', 32));
        using (var transfer = ManagedMailboxCorrectionTests.SignedTransfer(handoff, packages, Run('1', "17:100"), '6'))
        {
            epochs.PublishedForTests = path => { if (Path.GetFileName(path) == cut) { throw new IOException("crash"); } };
            Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(epochs, packages.Native, Guid.ParseExact(new string('6', 32), "N"), managedTransfer: transfer, storage: storage,
                testCrashBoundary: reached => { if (cut == "reserved" && reached == NativeEpochBoundary.Reserved) { throw new IOException("crash"); } }));
            epochs.PublishedForTests = null;
        }

        ManagedMailboxStartup.Admission Start() => ManagedMailboxStartup.Open(() => ManagedMailboxNativeCustody.AcquireForTests(Trust, epochs.RetainFixtureView()),
            _ => null, _ => null, fresh => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(handoff.RetainFixtureView(), fresh));
        Assert.NotNull(Record.Exception(() => Start().Dispose()));
        Assert.Single(WindowsNativeAbandonedPreparation.MoveAside(epochs));
        for (int start = 0; start < 2; start++) { Start().Dispose(); }

        using var second = ManagedMailboxCorrectionTests.SignedTransfer(handoff, packages, Run('9', "18:101"), 'a');
        using var next = WindowsNativeEpochTransaction.Begin(epochs, packages.Native, Guid.ParseExact(new string('a', 32), "N"), managedTransfer: second, storage: storage);
        Assert.Equal(1, next.Record.Ordinal);
    }

    // A virus scanner that opened a new file holds up its folder's rename.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task AFileThatIsStillOpenDelaysOrRefusesTheMove(bool released)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(files, schema: 2);
        string epoch = Prepare(files, package), directory = Path.Combine(files.Root, epoch);
        var before = Snapshot(files.Root);
        var scanner = new FileStream(Path.Combine(directory, "package.bin"), FileMode.Open, FileAccess.Read, FileShare.Read);
        try
        {
            if (released)
            {
                var release = Task.Run(async () => { await Task.Delay(300); scanner.Dispose(); });
                Assert.Equal([epoch], WindowsNativeAbandonedPreparation.MoveAside(files));
                await release;
                Admit(files);
                return;
            }
            var refusal = Assert.Throws<NativeRecoveryException>(() => WindowsNativeAbandonedPreparation.MoveAside(files));
            Assert.Equal($"Setup could not move an unfinished installation: '{directory}'. Another program may be using it. Restart the computer, then run Setup again.", refusal.Message);
        }
        finally { scanner.Dispose(); }
        Assert.Equal(before, Snapshot(files.Root));
        Assert.Equal([epoch], WindowsNativeAbandonedPreparation.MoveAside(files));
    }

    // The first install creates root.bin, writer.lock, owner and owner's lock,
    // in that order. No epoch can exist before all of them do.
    [Theory]
    [InlineData(0)]
    [InlineData(1)]
    [InlineData(2)]
    [InlineData(3)]
    [InlineData(4)]
    public async Task AnInterruptedBootstrapIsCompleted(int entries)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var source = ManagedMailboxCorrectionTests.Bootstrap();
        using var package = await WindowsNativeEpochTests.Package(source, schema: 2);
        if (entries > 0) { files.Publish(Path.Combine(files.Root, "root.bin"), NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent")); }
        if (entries > 1)
        {
            files.EnsureOwnerStore();
            if (entries < 4) { File.Delete(Path.Combine(files.Root, "owner", "writer.lock")); }
            if (entries < 3) { Directory.Delete(Path.Combine(files.Root, "owner")); }
        }
        if (entries is 1 or 2) { Fenced(files); }
        // This one is repaired by the open that comes first.
        if (entries == 3)
        {
            files.CompleteInterruptedBootstrap();
            Assert.False(File.Exists(Path.Combine(files.Root, "owner", "writer.lock")));
            return;
        }
        // Through Setup's own entry, which every command uses.
        Assert.Null(await WindowsNativeInstalledSelection.RecoverAndOpenForSetupAsync(Trust, files.RetainFixtureView(), default, package));
        Assert.Equal(["owner", @"owner\writer.lock", "root.bin", "writer.lock"], Snapshot(files.Root).Keys.Order(StringComparer.Ordinal));
        await RequireInstallAndServiceWork(files, package);
    }

    [Theory]
    [InlineData("notes.txt")]
    [InlineData("current.bin")]
    [InlineData("root.bin")]
    public void AStoreThatHoldsAnythingElseIsNotCompleted(string entry)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        File.WriteAllBytes(Path.Combine(files.Root, entry), [1]);
        var failure = Record.Exception(files.CompleteInterruptedBootstrap);
        Assert.Equal(entry == "root.bin", failure is not null);
        Assert.Equal([entry], Snapshot(files.Root).Keys);
    }
}
