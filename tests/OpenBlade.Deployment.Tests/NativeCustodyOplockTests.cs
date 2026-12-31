using System.ComponentModel;
using System.Security.AccessControl;
using System.Security.Principal;
using OpenBlade.NativeCustody;
using Failure = OpenBlade.NativeCustody.NativeCustodyAdmission.Failure;

namespace OpenBlade.Deployment.Tests;

// Users-readable entries a standard user can still hold (#1028): read sharing
// nothing, a byte-range lock, or an oplock it never acknowledges. The lock
// refuses no read (NativeEpochStreamTests). No admission open waits for the
// holder beyond a short bound: a hold on a trusted entry is contention, which
// admission retries within its bound, and a hold on an untrusted entry fences. A holder that acknowledges promptly is admitted.
// The test token holds them; share, lock and oplock rules do not depend on who
// holds the handle. Each test removes its own fixture.
public sealed partial class ManagedMailboxCorrectionTests
{
    // Far longer than any open that does not wait; an open that waits for an
    // unacknowledged break does not return while its holder lives.
    private static readonly TimeSpan HeldOpenBound = TimeSpan.FromSeconds(10);
    private const string HeldEpoch = "0123456789abcdef0123456789abcdef";

    // Each entry the Service reads and the native Session Agent reads as the
    // signed-in user, by the admission open that reads it, with every hold a
    // user's read access allows on it.
    public static TheoryData<string, string> HeldEntries()
    {
        var data = new TheoryData<string, string>();
        foreach (string entry in new[] { "root.bin", "current.bin", "frontier", "epoch-record", "package.exe", "agent.exe", "legacy-writer.lock" })
        {
            foreach (string hold in new[] { "share-none", "oplock", "oplock-share-none" }) { data.Add(entry, hold); }
        }
        // The lock's own open shares nothing, so any other handle refuses it.
        data.Add("legacy-writer.lock", "byte-range");
        foreach (string entry in new[] { "root", "epoch", "app" })
        {
            foreach (string hold in new[] { "share-none", "oplock-share-none" }) { data.Add(entry, hold); }
        }
        return data;
    }

    [Theory]
    [MemberData(nameof(HeldEntries))]
    public void HeldPublicEntryIsBoundedContentionAndAdmitsOnceReleased(string entry, string hold)
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        try
        {
            string path = HeldEntry(files, entry);
            Action admit = AdmissionOpen(files, entry, path);
            if (entry == "root") { files.Dispose(); }
            Exception? error;
            using (HoldEntry(path, hold)) { error = HeldOpen(admit); }
            Assert.NotNull(error);
            Assert.Equal(Failure.Contention, ReleaseClassify(error));
            // A read-sharing oplock on a record lets the open start the break
            // it does not wait for; a holder that shares nothing, or the
            // writer lock's own share-none open, meets a sharing violation.
            int code = hold == "oplock" && entry != "legacy-writer.lock"
                ? NativeCustodyAdmission.OplockBreakInProgress : NativeCustodyAdmission.SharingViolation;
            Assert.EndsWith("(Win32 error " + code.ToString(System.Globalization.CultureInfo.InvariantCulture) + ")",
                NativeCustodyAdmission.Detail(error), StringComparison.Ordinal);
            admit();
        }
        finally { RemoveFixture(files, root); }
    }

    // A user who locks every byte of an entry delays nothing: admission reads
    // it on its first open.
    [Theory]
    [InlineData("root.bin")]
    [InlineData("current.bin")]
    [InlineData("frontier")]
    [InlineData("epoch-record")]
    [InlineData("package.exe")]
    [InlineData("agent.exe")]
    public void LockedEntryIsReadOnTheFirstOpen(string entry)
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        try
        {
            string path = HeldEntry(files, entry);
            using (HoldEntry(path, "byte-range"))
            {
                Assert.ThrowsAny<IOException>(() => File.ReadAllBytes(path));
                Assert.Null(HeldOpen(AdmissionOpen(files, entry, path)));
            }
        }
        finally { RemoveFixture(files, root); }
    }

    // An unacknowledged oplock on an untrusted entry is not contention: the
    // open checks the descriptor through the handle the break left it, or,
    // when the holder shares nothing, through an attribute-only probe that
    // does not wait either, and refuses as untrusted on the first attempt.
    [Theory]
    [InlineData("oplock")]
    [InlineData("oplock-share-none")]
    public void UnacknowledgedOplockOnAnUntrustedEntryFencesWithoutWaiting(string hold)
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        try
        {
            string path = HeldEntry(files, "epoch-record");
            var record = new FileInfo(path);
            var security = record.GetAccessControl();
            security.AddAccessRule(new FileSystemAccessRule(new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null),
                FileSystemRights.Read, AccessControlType.Allow));
            record.SetAccessControl(security);
            Assert.IsType<UnauthorizedAccessException>(Record.Exception(() => files.OpenFile(path).Dispose()));
            Exception? error;
            using (HoldEntry(path, hold)) { error = HeldOpen(() => files.OpenFile(path).Dispose()); }
            var refusal = Assert.IsType<UnauthorizedAccessException>(error);
            Assert.Equal("The held native epoch path is untrusted: " + path, refusal.Message);
            Assert.Equal(Failure.Fence, ReleaseClassify(refusal));
        }
        finally { RemoveFixture(files, root); }
    }

    // The release Service's whole admission: an unacknowledged oplock on the
    // root marker is retried for the bound and then fails without a fence,
    // naming the path and the unawaited break.
    [Fact]
    public void UnacknowledgedOplockThroughTheBoundFailsAdmissionWithoutAFence()
    {
        using var handoff = Handoff(); var epochs = Bootstrap();
        string root = epochs.Root;
        try
        {
            var waits = new List<TimeSpan>();
            int attempts = 0;
            Exception? error;
            using (new UnacknowledgedOplock(Path.Combine(root, "root.bin")))
            {
                error = HeldOpen(() => ReleaseAdmit(() => { attempts++; return ReleaseAdmission(handoff, epochs); }, waits.Add).Dispose());
            }
            var contention = Assert.IsType<NativeCustodyContentionException>(error);
            Assert.Equal(NativeCustodyAdmission.ContentionWaits, waits);
            Assert.Equal(waits.Count + 1, attempts);
            Assert.Contains("root.bin", contention.Message, StringComparison.Ordinal);
            Assert.EndsWith("(Win32 error 742)", contention.Message, StringComparison.Ordinal);
            // Once the holder closes, a fresh admission succeeds at once.
            attempts = 0; waits.Clear();
            ReleaseAdmit(() => { attempts++; return ReleaseAdmission(handoff, epochs); }, waits.Add).Dispose();
            Assert.Equal(1, attempts);
            Assert.Empty(waits);
        }
        finally { RemoveFixture(epochs, root); }
    }

    // An indexer, backup or antivirus holder acknowledges a break within
    // milliseconds. Each record open waits for that and reads the entry on
    // its first attempt; Setup, which does not retry, admits it too.
    [Theory]
    [InlineData("root.bin")]
    [InlineData("current.bin")]
    [InlineData("frontier")]
    [InlineData("epoch-record")]
    [InlineData("package.exe")]
    [InlineData("agent.exe")]
    public void PromptlyAcknowledgedOplockIsReadOnTheFirstOpen(string entry)
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        try
        {
            string path = HeldEntry(files, entry);
            Action admit = AdmissionOpen(files, entry, path);
            Exception? error;
            bool broken;
            using (var holder = new UnacknowledgedOplock(path, acknowledgeAfter: TimeSpan.FromMilliseconds(20)))
            {
                error = HeldOpen(admit);
                broken = holder.BreakRequested;
            }
            Assert.Null(error);
            Assert.True(broken);
        }
        finally { RemoveFixture(files, root); }
    }

    // The release Service's whole admission with a promptly acknowledging
    // holder on the root marker succeeds on its first attempt, with no wait.
    [Fact]
    public void PromptlyAcknowledgedOplockAdmitsWithoutARetry()
    {
        using var handoff = Handoff(); var epochs = Bootstrap();
        string root = epochs.Root;
        try
        {
            var waits = new List<TimeSpan>();
            int attempts = 0;
            Exception? error;
            using (new UnacknowledgedOplock(Path.Combine(root, "root.bin"), acknowledgeAfter: TimeSpan.FromMilliseconds(20)))
            {
                error = HeldOpen(() => ReleaseAdmit(() => { attempts++; return ReleaseAdmission(handoff, epochs); }, waits.Add).Dispose());
            }
            Assert.Null(error);
            Assert.Equal(1, attempts);
            Assert.Empty(waits);
        }
        finally { RemoveFixture(epochs, root); }
    }

    // A holder that never acknowledges costs one open its bounded wait, not
    // more, and the open then reports the unawaited break.
    [Fact]
    public void NeverAcknowledgedOplockEndsItsWaitAtTheBound()
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        try
        {
            string path = HeldEntry(files, "root.bin");
            var clock = System.Diagnostics.Stopwatch.StartNew();
            Exception? error;
            using (new UnacknowledgedOplock(path)) { error = HeldOpen(() => ReadHeld(files, path)); }
            TimeSpan elapsed = clock.Elapsed;
            Assert.EndsWith("(Win32 error 742)", NativeCustodyAdmission.Detail(error!), StringComparison.Ordinal);
            // A Windows wait can end up to one timer tick before its timeout.
            Assert.InRange(elapsed, WindowsNativeEpochFiles.OplockBreakWait - TimeSpan.FromMilliseconds(50), TimeSpan.FromSeconds(2));
        }
        finally { RemoveFixture(files, root); }
    }

    // Publish's cleanup of its own unpublished file meets the holder's
    // break too, and does not wait for it beyond the bound either. A batch
    // holder that shares delete fails the reopen with the unawaited break, and
    // the cleanup's POSIX delete then removes the file's name at once. One
    // that does not share delete refuses the cleanup too, so the file is kept,
    // as a power loss would keep it. A holder that acknowledges lets Publish
    // finish.
    [Theory]
    [InlineData(FileShare.Read | FileShare.Delete, false)]
    [InlineData(FileShare.Read, false)]
    [InlineData(FileShare.Read | FileShare.Delete, true)]
    public void PublishDoesNotWaitForAnOplockOnItsUnpublishedFile(FileShare share, bool acknowledges)
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        UnacknowledgedOplock? holder = null;
        try
        {
            string path = Path.Combine(root, "current.bin");
            byte[] bytes = NativeCanonical.Lines("OpenBlade.HeldEntryFixture.v1", "publication");
            files.UnpublishedForTests = temporary =>
                holder = new UnacknowledgedOplock(temporary, share, acknowledgeAfter: acknowledges ? TimeSpan.FromMilliseconds(20) : null);
            Exception? error = HeldOpen(() => files.Publish(path, bytes, replace: true));
            files.UnpublishedForTests = null;
            Assert.True(holder!.BreakRequested);
            if (acknowledges)
            {
                Assert.Null(error);
                using var published = files.OpenFile(path);
                Assert.Equal(bytes, WindowsNativeEpochFiles.ReadBounded(published));
                return;
            }
            holder.Dispose();
            Assert.False(File.Exists(path));
            if (share.HasFlag(FileShare.Delete))
            {
                var failure = Assert.IsType<IOException>(error);
                Assert.Equal(NativeCustodyAdmission.OplockBreakInProgress, Assert.IsType<Win32Exception>(failure.InnerException).NativeErrorCode);
                Assert.Empty(Directory.EnumerateFiles(root, "receipt-*.tmp"));
                Assert.Empty(Directory.EnumerateFiles(files.Staging!, "receipt-*.tmp"));
                return;
            }
            var failures = Assert.IsType<AggregateException>(error).InnerExceptions;
            Assert.All(failures, failure => Assert.Equal(NativeCustodyAdmission.SharingViolation,
                Assert.IsType<Win32Exception>(failure.InnerException).NativeErrorCode));
            // The kept file is in the private staging directory, never in the
            // record folder (#1041).
            Assert.Empty(Directory.EnumerateFiles(root, "receipt-*.tmp"));
            Assert.Single(Directory.EnumerateFiles(files.Staging!, "receipt-*.tmp"));
        }
        finally { holder?.Dispose(); RemoveFixture(files, root); }
    }

    // The entry's path in a private fixture, created as Setup publishes it.
    private static string HeldEntry(WindowsNativeEpochFiles files, string entry)
    {
        string epoch = Path.Combine(files.Root, HeldEpoch), app = Path.Combine(epoch, "app");
        Directory.CreateDirectory(app);
        byte[] bytes = NativeCanonical.Lines("OpenBlade.HeldEntryFixture.v1", entry);
        string? record = entry switch
        {
            "root.bin" or "current.bin" => Path.Combine(files.Root, entry),
            "frontier" => Path.Combine(files.Root, "selection-00000000000000000001-1.bin"),
            "epoch-record" => Path.Combine(epoch, "origin.bin"),
            "package.exe" => Path.Combine(epoch, "package.exe"),
            "agent.exe" => Path.Combine(app, "OpenBlade.SessionAgent.exe"),
            _ => null,
        };
        if (record is not null) { files.Publish(record, bytes); return record; }
        return entry switch
        {
            "legacy-writer.lock" => LegacyWriterLock(files),
            "root" => files.Root,
            "epoch" => epoch,
            "app" => app,
            _ => throw new ArgumentOutOfRangeException(nameof(entry)),
        };
    }

    // The open and read admission performs on the entry.
    private static Action AdmissionOpen(WindowsNativeEpochFiles files, string entry, string path) => entry switch
    {
        "current.bin" => () => Assert.NotNull(files.ReadCurrent()),
        "legacy-writer.lock" => () => files.AcquireWriter().Dispose(),
        "root" => () => files.RetainFixtureView().Dispose(),
        "epoch" or "app" => () => files.RetainDirectory(path).Dispose(),
        _ => () => ReadHeld(files, path),
    };

    private static void ReadHeld(WindowsNativeEpochFiles files, string path)
    {
        using var stream = files.OpenFile(path);
        WindowsNativeEpochFiles.ReadBounded(stream);
    }

    private static IDisposable HoldEntry(string path, string hold)
    {
        bool directory = Directory.Exists(path);
        switch (hold)
        {
            case "share-none":
                return directory ? HoldDirectory(path, "share-none") : new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.None);
            case "byte-range":
                var locked = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
                locked.Lock(0, long.MaxValue);
                return locked;
            case "oplock":
                return new UnacknowledgedOplock(path);
            case "oplock-share-none":
                return new UnacknowledgedOplock(path, FileShare.None, directory);
            default:
                throw new ArgumentOutOfRangeException(nameof(hold));
        }
    }

    // Runs one admission open on its own thread and fails if it waits for the
    // holder. A stalled open is released when the holder is disposed. A
    // publication in it has the product's wait, not the test host's.
    private static Exception? HeldOpen(Action open)
    {
        var task = Task.Run(() =>
        {
            WindowsNativeEpochFiles.PublicationWaitForTests.Value = WindowsNativeEpochFiles.PublicationOplockWait;
            return Record.Exception(open);
        });
        Assert.True(task.Wait(HeldOpenBound), "The admission open waited for its holder.");
        return task.Result;
    }

    private static void RemoveFixture(WindowsNativeEpochFiles files, string root)
    {
        string? staging = files.Staging;
        files.Dispose();
        foreach (string directory in staging is null ? [root] : new[] { root, staging })
        {
            try { if (Directory.Exists(directory)) { Directory.Delete(directory, recursive: true); } }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
        }
    }
}
