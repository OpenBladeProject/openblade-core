using System.Runtime.Versioning;
using System.Security.AccessControl;
using System.Security.Principal;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// Setup's move of a damaged store, on a private computer with the product's
// own names. After every place where it can stop, either the store is as it
// was, or no version opens it and the next run finishes the move.
[SupportedOSPlatform("windows")]
public sealed class NativeSetAsideMoveTests : IDisposable
{
    private const string Damaged = "root.bin", First = NativeSetAsideNote.FileName, Done = NativeSetAsideNote.DoneFileName;
    private static readonly string Epoch = new('d', 32);
    private static readonly DateTimeOffset Now = new(2026, 12, 30, 10, 0, 0, TimeSpan.Zero);
    private static readonly INativePackageAuthenticator Trust = RefusingNativePackageAuthenticator.Instance;
    private readonly PrivateMachineData data = new();
    private readonly Dictionary<string, string> before;

    public NativeSetAsideMoveTests()
    {
        PrivateMachineData.CreateHandoff();
        data.CreateFolder(WindowsNativeEpochFiles.LegacyManagedHandoffRoot);
        using (var store = PrivateMachineData.OpenStore())
        {
            store.CreateDirectoryOnce(Of(Epoch));
            store.Publish(Of(Epoch, "package.bin"), "OpenBl"u8.ToArray());
            store.CreateDirectoryOnce(Of(Epoch, "attempts"));
            store.PublishCustody(Of(Epoch, "attempts", "custody.lock"), "lock"u8.ToArray());
        }
        byte[] whole = File.ReadAllBytes(Of(Damaged));
        File.WriteAllBytes(Of(Damaged), whole[..^1]);
        before = Records();
        Assert.Contains("writer.lock", before.Keys);
        Assert.Contains(@"owner\writer.lock", before.Keys);
        Assert.Contains("managed-handoff-complete-v2.bin", before.Keys);
        Assert.Contains(@"ManagedHandoff\handoff-root.bin", before.Keys);
    }
    public void Dispose() => data.Dispose();

    private static string Of(params string[] names) => Path.Combine([PrivateMachineData.Store, .. names]);
    private string[] KeptFolders => [.. Directory.GetDirectories(data.Root, WindowsNativeEpochFiles.SetAsidePrefix + "*")];
    private static string[] Names(string folder) => [.. Directory.EnumerateFileSystemEntries(folder).Select(path => Path.GetFileName(path)).Order(StringComparer.Ordinal)];

    // Every file and folder that has to move, with its bytes, by the name it
    // has in the kept folder: wherever it stands at the moment.
    private Dictionary<string, string> Records()
    {
        var found = new Dictionary<string, string>(StringComparer.Ordinal);
        void Take(string folder, Func<string, bool> mine)
        {
            foreach (string top in Directory.EnumerateFileSystemEntries(folder).Where(path => mine(Path.GetFileName(path))))
            {
                foreach (string path in (string[])[top, .. Directory.Exists(top) ? Directory.GetFileSystemEntries(top, "*", SearchOption.AllDirectories) : []])
                { found.Add(Path.GetRelativePath(folder, path), Directory.Exists(path) ? "folder" : Convert.ToHexString(File.ReadAllBytes(path))); }
            }
        }
        Take(PrivateMachineData.Store, name => name is not (First or Done));
        Take(PrivateMachineData.Anchor, name => name.Contains("andoff", StringComparison.Ordinal));
        Take(data.Root, name => name == "OpenBlade.ManagedHandoff");
        foreach (string kept in KeptFolders) { Take(kept, _ => true); }
        return found;
    }

    private static string Begin(Action<WindowsNativeEpochFiles>? arrange = null, string agreed = Damaged)
    {
        using var files = PrivateMachineData.OpenStore();
        arrange?.Invoke(files);
        return WindowsNativeSetAside.Begin(files, Trust, agreed, Now);
    }
    private static string Finish(Action<WindowsNativeEpochFiles>? arrange = null)
    {
        using var files = PrivateMachineData.OpenStore();
        arrange?.Invoke(files);
        return WindowsNativeSetAside.Finish(files);
    }
    private static NativeSetAsideNote? ServiceStarts()
    {
        using var admission = PrivateMachineData.StartService(Trust);
        return admission.NativeHandbacks.SetAside;
    }

    private void AssertUntouched()
    {
        Assert.Equal(before, Records());
        Assert.DoesNotContain(First, Names(PrivateMachineData.Store));
        Assert.Equal((NativeStoreVerdict.Damaged, Damaged), (Ask().Verdict, Ask().File));
    }
    private static NativeStoreAnswer Ask() => WindowsNativeStoreExamination.Examine(Trust);

    private void AssertMoved(string kept)
    {
        Assert.Equal([Done, First], Names(PrivateMachineData.Store));
        Assert.Equal(before, Records());
        Assert.Equal([.. before.Keys.Where(name => !name.Contains('\\', StringComparison.Ordinal)).Order(StringComparer.Ordinal)], Names(kept));
        var note = ServiceStarts();
        Assert.Equal((kept, "2026-12-30T10:00:00Z", "damaged:root.bin"), (Path.Combine(data.Root, WindowsNativeEpochFiles.SetAsidePrefix + note!.Id), note.Time, note.Reason));
    }

    [Fact]
    public void ItMovesEveryRecordAndLeavesTheTwoNotes()
    {
        string kept = Begin();
        AssertMoved(kept);
        Assert.Equal([kept], KeptFolders);
        using var files = PrivateMachineData.OpenStore();
        using var root = files.RetainDirectory(files.Root);
        // Made with its private rights, which an ordinary user cannot read.
        using (files.RetainSetAside(Path.GetFileName(kept)[WindowsNativeEpochFiles.SetAsidePrefix.Length..], root)) { }
        // Nothing makes the lock again, and a second run has nothing to finish.
        Assert.Throws<NativeSetAsideUnfinishedException>(() => Finish());
        Assert.Equal([Done, First], Names(PrivateMachineData.Store));
    }

    // A Setup with native support looks for an installed native version first.
    // That must not put the lock back, or the notes are no longer alone.
    [Fact]
    public async Task ASetupWithNativeSupportFindsNoVersionAndInstallsNoneBesideTheNotes()
    {
        string kept = Begin();
        Assert.Null(await WindowsNativeInstalledSelection.OpenProductAsync(Trust, CancellationToken.None));
        using var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(source, nonce: 'b', schema: 2);
        var refused = await Assert.ThrowsAsync<NativeVersionAfterSetAsideException>(() => WindowsNativeInstalledSelection.OpenProductAsync(LocalDevNativePackageTrust.Default, CancellationToken.None, package));
        Assert.Contains("damaged records were set aside", refused.Message, StringComparison.Ordinal);
        AssertMoved(kept);
        // The second note is enough.
        File.Delete(Of(First));
        Assert.Null(await WindowsNativeInstalledSelection.OpenProductAsync(Trust, CancellationToken.None));
        Assert.Equal([Done], Names(PrivateMachineData.Store));
    }

    // Every place where a crash can stop it. "moved" stops right after the
    // named entry was moved.
    public static TheoryData<string> Stops => ["note written", "note published", "moved " + Epoch, "moved " + Epoch + ".reserved", "moved owner", "moved root.bin",
        "moved ManagedHandoff", "moved managed-handoff-bootstrap-v2.bin", "moved managed-handoff-complete-v2.bin", "moved OpenBlade.ManagedHandoff", "moved writer.lock", "done written", "done published"];

    [Theory]
    [MemberData(nameof(Stops))]
    public void ACrashAnywhereLeavesTheOldStateOrAMoveThatTheNextRunFinishes(string stop)
    {
        int written = 0;
        void Arrange(WindowsNativeEpochFiles files)
        {
            files.UnpublishedForTests = _ => { if (stop == (written++ == 0 ? "note written" : "done written")) { throw new Crash(); } };
            files.PublishedForTests = path => { if (stop == (Path.GetFileName(path) == First ? "note published" : "done published")) { throw new Crash(); } };
            files.MovedAsideForTests = name => { if (stop == "moved " + name) { throw new Crash(); } };
        }
        Assert.Throws<Crash>(() => Begin(Arrange));
        Assert.Equal(before, Records());
        if (stop == "note written") { AssertUntouched(); Assert.Empty(KeptFolders); AssertMoved(Begin()); return; }
        string kept = Assert.Single(KeptFolders);
        if (stop == "done published") { AssertMoved(kept); return; }
        // No version of this branch starts, and none creates the lock again.
        for (int start = 0; start < 2; start++) { Assert.Throws<NativeSetAsideUnfinishedException>(ServiceStarts); }
        Assert.Throws<NativeSetAsideRefusedException>(() => Begin());
        Assert.Equal(stop is "moved writer.lock" or "done written", !File.Exists(Of("writer.lock")));
        AssertMoved(Finish());
        Assert.Equal([kept], KeptFolders);
    }

    // What a power loss leaves before the note: a folder that means nothing.
    [Fact]
    public void AnEmptyKeptFolderOfAnEarlierTryStaysAndIsNotUsed()
    {
        string old = Path.Combine(data.Root, WindowsNativeEpochFiles.SetAsidePrefix + new string('a', 32));
        data.CreateFolder(old);
        string kept = Begin();
        Assert.NotEqual(old, kept);
        Assert.Empty(Names(old));
        AssertMoved(kept);
    }

    // It asks again under the locks, and only the damage the user was told of
    // starts the move.
    [Theory]
    [InlineData("another file", "Damaged")]
    [InlineData("whole again", "NotProven")]
    [InlineData("another version", "AnotherVersion")]
    [InlineData("the same file of another version", "AnotherVersion")]
    [InlineData("held", "Held")]
    [InlineData("Fan Stop", "Damaged")]
    [InlineData("Fan Stop unknown", "Damaged")]
    public void AnythingElseThanTheAgreedDamageRefusesAndChangesNothing(string found, string verdict)
    {
        string agreed = Damaged, guardian = Path.Combine(PrivateMachineData.Anchor, "FanStopGuardian");
        using var store = PrivateMachineData.OpenStore();
        FileStream? held = null;
        switch (found)
        {
            case "another file": agreed = "current.bin"; break;
            case "whole again": File.AppendAllText(Of(Damaged), "\n"); break;
            case "another version": store.Publish(Of("root-v2.bin"), "OpenBlade.NativeRoot.v2\n"u8.ToArray()); break;
            case "the same file of another version": File.WriteAllBytes(Of(Damaged), "OpenBlade.NativeRoot.v2\n"u8.ToArray()); break;
            case "held": held = store.AcquireServiceCustody(Of(Epoch, "attempts", "custody.lock")); break;
            case "Fan Stop": data.CreateFolder(guardian); File.WriteAllBytes(Path.Combine(guardian, "pending.json"), []); break;
            case "Fan Stop unknown":
                string pending = Path.Combine(guardian, "pending.json");
                data.CreateFolder(guardian);
                File.WriteAllBytes(pending, []);
                using (var me = WindowsIdentity.GetCurrent())
                {
                    var file = new FileSecurity(); file.AddAccessRule(new(me.User!, FileSystemRights.ReadAttributes, AccessControlType.Deny));
                    new FileInfo(pending).SetAccessControl(file);
                    var folder = new DirectorySecurity(); folder.AddAccessRule(new(me.User!, FileSystemRights.ListDirectory, AccessControlType.Deny));
                    new DirectoryInfo(guardian).SetAccessControl(folder);
                }
                break;
        }
        string[] names = Names(PrivateMachineData.Store);
        NativeStoreAnswer answer;
        using (held) { answer = Assert.Throws<NativeSetAsideRefusedException>(() => Begin(agreed: agreed)).Answer; }
        Assert.Equal(verdict, answer.Verdict.ToString());
        Assert.Equal(found switch { "Fan Stop" => NativeFanStopReservation.Open, "Fan Stop unknown" => NativeFanStopReservation.Unknown, _ => NativeFanStopReservation.None }, answer.FanStop);
        Assert.Equal(names, Names(PrivateMachineData.Store));
        Assert.Empty(KeptFolders);
    }

    // The locks stay taken until the note is there.
    [Fact]
    public void NobodyCanTakeALockBetweenTheQuestionAndTheNote()
    {
        int asked = 0;
        AssertMoved(Begin(files => files.UnpublishedForTests = _ =>
        {
            if (asked++ > 0) { return; }
            foreach (string file in (string[])[Of("writer.lock"), Of("owner", "writer.lock"), Of(Epoch, "attempts", "custody.lock")])
            { Assert.Throws<IOException>(() => File.Open(file, FileMode.Open, FileAccess.Read, FileShare.ReadWrite).Dispose()); }
        }));
        Assert.Equal(2, asked);
    }

    // Whoever holds a lock is still at work: the next run moves nothing at all.
    [Theory]
    [InlineData("writer.lock")]
    [InlineData(@"owner\writer.lock")]
    [InlineData(@"dddddddddddddddddddddddddddddddd\attempts\custody.lock")]
    public void AHeldLockStopsTheNextRunBeforeItMovesAnything(string name)
    {
        Assert.Throws<Crash>(() => Begin(files => files.PublishedForTests = _ => throw new Crash()));
        string kept = Assert.Single(KeptFolders);
        using (File.Open(Of(name), FileMode.Open, FileAccess.Read, FileShare.Read))
        { Assert.True(NativeCustodyAdmission.IsContention(Assert.ThrowsAny<IOException>(() => Finish()))); }
        Assert.Empty(Names(kept));
        AssertMoved(Finish());
    }

    // It stops at an entry it cannot move, says which, and goes on from there.
    [Theory]
    [InlineData("owner", @"owner\receipt-dddddddddddddddddddddddddddddddd.tmp")]
    [InlineData("root.bin", "root.bin")]
    public void AnEntryThatCannotBeMovedStopsThereAndNamesItself(string entry, string open)
    {
        if (!File.Exists(Of(open))) { File.WriteAllText(Of(open), "open"); before[open] = Convert.ToHexString("open"u8); }
        NativeSetAsideStoppedException stopped;
        using (File.Open(Of(open), FileMode.Open, FileAccess.Read, FileShare.ReadWrite)) { stopped = Assert.Throws<NativeSetAsideStoppedException>(() => Begin()); }
        Assert.Equal((Of(entry), false), (stopped.Entry, stopped.InTwoPlaces));
        Assert.Contains(Of(entry), stopped.Message, StringComparison.Ordinal);
        Assert.Equal(before, Records());
        Assert.False(File.Exists(Of(Done)));
        AssertMoved(Finish());
    }

    // It never writes over what is in the kept folder already.
    [Fact]
    public void AnEntryInBothPlacesStops()
    {
        Assert.Throws<Crash>(() => Begin(files => files.MovedAsideForTests = _ => throw new Crash()));
        string kept = Assert.Single(KeptFolders), copy = Path.Combine(kept, Damaged);
        File.WriteAllText(copy, "another");
        var stopped = Assert.Throws<NativeSetAsideStoppedException>(() => Finish());
        Assert.Equal((Of(Damaged), true), (stopped.Entry, stopped.InTwoPlaces));
        Assert.Equal("another", File.ReadAllText(copy));
        Assert.True(File.Exists(Of(Damaged)));
        Assert.False(File.Exists(Of(Done)));
        File.Delete(copy);
        AssertMoved(Finish());
    }

    // The name is public once the note is there. Only a folder with the exact
    // private rights, at that place, takes records.
    [Theory]
    [InlineData("open to users")]
    [InlineData("a link")]
    [InlineData("gone")]
    public void TheKeptFolderMustStillBeSetupsOwn(string found)
    {
        Assert.Throws<Crash>(() => Begin(files => files.PublishedForTests = _ => throw new Crash()));
        string kept = Assert.Single(KeptFolders), target = data.Root + ".elsewhere";
        Directory.Delete(kept);
        try
        {
            if (found == "open to users")
            {
                Directory.CreateDirectory(kept);
                new DirectoryInfo(kept).SetAccessControl(Shared());
            }
            if (found == "a link") { data.CreateFolder(target); ManagedMailboxCorrectionTests.CreateJunction(kept, target); }
            if (found == "gone") { Assert.Equal(kept, Finish()); AssertMoved(kept); return; }
            Assert.NotNull(Record.Exception(() => Finish()));
            Assert.Empty(Directory.EnumerateFileSystemEntries(kept));
            Directory.Delete(kept);
            AssertMoved(Finish());
        }
        finally { if (Directory.Exists(target)) { Directory.Delete(target); } }
    }

    [Fact]
    public void ADamagedFirstNoteStopsWithoutAnyMove()
    {
        Assert.Throws<Crash>(() => Begin(files => files.PublishedForTests = _ => throw new Crash()));
        File.WriteAllText(Of(First), "OpenBlade.NativeSetAside.v1\n");
        Assert.Throws<NativeSetAsideNoteException>(() => Finish());
        Assert.Throws<NativeSetAsideRefusedException>(() => Begin());
        Assert.Empty(Names(Assert.Single(KeptFolders)));
    }

    // Tests of other stores never reach the names of the installed computer.
    [Fact]
    public void OnlyTheInstalledStoreMoves()
    {
        using var fixtures = new NativeFixtureRoots();
        var other = WindowsNativeEpochFiles.CreatePrivateFixture();
        Assert.Throws<InvalidOperationException>(() => WindowsNativeSetAside.Begin(other, Trust, Damaged, Now));
        Assert.Throws<InvalidOperationException>(() => WindowsNativeSetAside.Finish(other));
    }

    private static DirectorySecurity Shared()
    {
        using var identity = WindowsIdentity.GetCurrent();
        var security = WindowsNativeEpochFiles.PrivateDirectorySecurity(identity.User!);
        security.AddAccessRule(new(new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null), FileSystemRights.Write,
            InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
        return security;
    }
    private sealed class Crash : Exception;
}
