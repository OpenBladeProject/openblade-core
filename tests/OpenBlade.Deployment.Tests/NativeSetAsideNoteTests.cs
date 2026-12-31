using System.Runtime.Versioning;
using System.Text;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// The two notes Setup leaves in the store after it set damaged records aside.
[SupportedOSPlatform("windows")]
public sealed class NativeSetAsideNoteTests : IDisposable
{
    private static readonly NativeSetAsideNote Note = new("0123456789abcdef0123456789abcdef", "2026-12-30T10:00:00Z", "damaged:Retired.bin");
    private readonly NativeFixtureRoots fixtures = new();
    private readonly WindowsNativeEpochFiles files = WindowsNativeEpochFiles.CreatePrivateFixture();
    public void Dispose() => fixtures.Dispose();

    private string Path(string name) => System.IO.Path.Combine(files.Root, name);

    private void Write(NativeSetAsideNote note)
    {
        files.Publish(Path(NativeSetAsideNote.FileName), note.Encode());
        files.Publish(Path(NativeSetAsideNote.DoneFileName), note.EncodeDone());
    }

    private ManagedMailboxStartup.Admission Admit() => NativeCustodyAdmission.Admit(
        () => ManagedMailboxStartup.Open(
            () => ManagedMailboxNativeCustody.AcquireForTests(RefusingNativePackageAuthenticator.Instance, files.RetainFixtureView()),
            _ => null, _ => null, _ => null),
        RefusingNativePackageAuthenticator.Instance, _ => { });

    // Setup and a later version write and read these bytes.
    [Fact]
    public void TheNotesAreTheseBytes()
    {
        Assert.Equal("OpenBlade.NativeSetAside.v1\n0123456789abcdef0123456789abcdef\n2026-12-30T10:00:00Z\ndamaged:Retired.bin\n",
            Encoding.ASCII.GetString(Note.Encode()));
        Assert.Equal("OpenBlade.NativeSetAsideDone.v1\n0123456789abcdef0123456789abcdef\n" + NativeCanonical.Digest(Note.Encode()) + "\n",
            Encoding.ASCII.GetString(Note.EncodeDone()));
    }

    [Fact]
    public void BothNotesAloneStartManagedWithTheNoteAndNoHistory()
    {
        Write(Note);
        using ManagedMailboxStartup.Admission admission = Admit();
        Assert.Equal(Note, admission.NativeHandbacks.SetAside);
        Assert.Empty(admission.NativeHandbacks.Commitments);
        Assert.Null(admission.NativeHandbacks.Open);
        Assert.Equal([NativeSetAsideNote.DoneFileName, NativeSetAsideNote.FileName],
            Directory.EnumerateFileSystemEntries(files.Root).Select(System.IO.Path.GetFileName).Order(StringComparer.Ordinal));
    }

    // The product's own opens, on a private folder in place of ProgramData.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void TheServiceFindsTheNotesInTheInstalledStore(bool complete)
    {
        using var data = new PrivateMachineData();
        foreach (string file in new[] { "root.bin", "writer.lock" }) { File.Delete(System.IO.Path.Combine(PrivateMachineData.Store, file)); }
        Directory.Delete(System.IO.Path.Combine(PrivateMachineData.Store, "owner"), recursive: true);
        using (var store = PrivateMachineData.OpenStore())
        {
            store.Publish(System.IO.Path.Combine(store.Root, NativeSetAsideNote.FileName), Note.Encode());
            if (complete) { store.Publish(System.IO.Path.Combine(store.Root, NativeSetAsideNote.DoneFileName), Note.EncodeDone()); }
        }
        string[] before = [.. Directory.EnumerateFileSystemEntries(PrivateMachineData.Store).Order(StringComparer.Ordinal)];
        ManagedMailboxStartup.Admission Start() => PrivateMachineData.StartService(RefusingNativePackageAuthenticator.Instance);
        for (int start = 0; start < 2; start++)
        {
            if (complete)
            {
                using var admission = Start();
                Assert.Equal(Note, admission.NativeHandbacks.SetAside);
                Assert.Empty(admission.NativeHandbacks.Commitments);
                using var custody = ManagedMailboxNativeCustody.Acquire(RefusingNativePackageAuthenticator.Instance, PrivateMachineData.Store);
                Assert.Equal(Note, custody.HandbackBinding.SetAside);
                using var asked = ManagedMailboxNativeCustody.AcquireForReading(WindowsNativeEpochFiles.OpenProductForReading(PrivateMachineData.Store), RefusingNativePackageAuthenticator.Instance);
                Assert.Equal(Note, asked.HandbackBinding.SetAside);
            }
            else { Assert.Contains("Run Setup again", Assert.IsType<NativeSetAsideUnfinishedException>(Record.Exception(() => Start().Dispose())).Message, StringComparison.Ordinal); }
            Assert.Equal(before, Directory.EnumerateFileSystemEntries(PrivateMachineData.Store).Order(StringComparer.Ordinal));
        }
    }

    [Fact]
    public void AStoreWithoutNotesHasNoNote() => Assert.Null(NativeSetAsideNote.Read(files));

    [Theory]
    [InlineData("first only")]
    [InlineData("second only")]
    [InlineData("second of another")]
    [InlineData("second cut")]
    [InlineData("first empty")]
    [InlineData("first of a later version")]
    [InlineData("bad id")]
    [InlineData("bad time")]
    [InlineData("no reason")]
    [InlineData("blank reason")]
    [InlineData("a record beside them")]
    [InlineData("a folder beside them")]
    public void AnythingElseKeepsManagedStopped(string found)
    {
        void Raw(byte[]? first, byte[]? second)
        {
            if (first is not null) { files.Publish(Path(NativeSetAsideNote.FileName), first); }
            if (second is not null) { files.Publish(Path(NativeSetAsideNote.DoneFileName), second); }
        }
        switch (found)
        {
            case "first only": Raw(Note.Encode(), null); break;
            case "second only": Raw(null, Note.EncodeDone()); break;
            case "second of another": Raw(Note.Encode(), (Note with { Time = "2026-12-31T10:00:00Z" }).EncodeDone()); break;
            case "second cut": Raw(Note.Encode(), Note.EncodeDone()[..^1]); break;
            case "first empty": File.WriteAllBytes(Path(NativeSetAsideNote.FileName), []); Raw(null, Note.EncodeDone()); break;
            case "first of a later version":
                byte[] later = NativeCanonical.Lines("OpenBlade.NativeSetAside.v2", Note.Id, Note.Time, Note.Reason);
                Raw(later, NativeCanonical.Lines("OpenBlade.NativeSetAsideDone.v1", Note.Id, NativeCanonical.Digest(later)));
                break;
            case "bad id": Write(Note with { Id = "0123" }); break;
            case "bad time": Write(Note with { Time = "yesterday" }); break;
            case "no reason": Write(Note with { Reason = "" }); break;
            case "blank reason": Write(Note with { Reason = "  " }); break;
            case "a record beside them": Write(Note); files.Publish(Path("root.bin"), [1]); break;
            case "a folder beside them": Write(Note); Directory.CreateDirectory(Path("owner")); break;
        }
        // Setup's question has the Service's answer and changes nothing.
        string[] Entries() => [.. Directory.EnumerateFileSystemEntries(files.Root).Order(StringComparer.Ordinal)];
        string[] before = Entries();
        // Setup only finishes a move whose first note is whole and alone.
        Type expected = found == "first only" ? typeof(NativeSetAsideUnfinishedException) : typeof(NativeSetAsideNoteException);
        Assert.Throws(expected, () => { ManagedMailboxNativeCustody.AcquireForReading(files.RetainFixtureView(), RefusingNativePackageAuthenticator.Instance); });
        Assert.Equal(before, Entries());
        var fence = Assert.Throws<NativeCustodyFenceException>(() => Admit());
        Assert.IsType(expected, fence.InnerException);
    }
}
