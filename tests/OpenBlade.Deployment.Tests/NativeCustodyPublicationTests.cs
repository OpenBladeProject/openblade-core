using System.ComponentModel;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
using OpenBlade.NativeCustody;
using Failure = OpenBlade.NativeCustody.NativeCustodyAdmission.Failure;

namespace OpenBlade.Deployment.Tests;

// Setup's record publication with a standard user's oplock it never
// acknowledges (#1036). The rename by handle breaks a batch or handle-caching
// oplock on the unpublished file or on the record it replaces and waits for
// the holder. A user who can open the entry for its attributes only, which no
// share mode refuses, can take one. Publish cancels a rename still waiting at
// PublicationOplockWait; the record stays as it was and Publish fails as
// contention.
public sealed partial class ManagedMailboxCorrectionTests
{
    // Every hold a user's read access to a public record allows that makes
    // the rename wait: an attribute-only handle's read and handle-caching
    // oplock, or its batch oplock as the only open, and a reader's batch
    // oplock sharing delete.
    [Theory]
    [InlineData("attribute-read-handle")]
    [InlineData("attribute-batch")]
    [InlineData("oplock-share-delete")]
    public void UnacknowledgedOplockOnTheReplacedRecordFailsThePublicationWithinTheBound(string hold)
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        try
        {
            string path = HeldEntry(files, "current.bin");
            byte[] before = File.ReadAllBytes(path);
            byte[] bytes = NativeCanonical.Lines("OpenBlade.HeldEntryFixture.v1", "replacement");
            var clock = System.Diagnostics.Stopwatch.StartNew();
            Exception? error;
            bool broken;
            using (var holder = HoldPublished(path, hold))
            {
                error = HeldOpen(() => files.Publish(path, bytes, replace: true));
                broken = holder.BreakRequested;
            }
            TimeSpan elapsed = clock.Elapsed;
            Assert.True(broken);
            Assert.InRange(elapsed, WindowsNativeEpochFiles.PublicationOplockWait - TimeSpan.FromMilliseconds(50), TimeSpan.FromSeconds(3));
            var failure = Assert.IsType<IOException>(error);
            Assert.Equal("The record was not published in time, because a program is using the file or the disk is slow: " + path, failure.Message);
            Assert.Equal(NativeCustodyAdmission.OplockBreakInProgress, Assert.IsType<Win32Exception>(failure.InnerException).NativeErrorCode);
            Assert.Equal(Failure.Contention, ReleaseClassify(failure));
            Assert.Equal(before, File.ReadAllBytes(path));
            Assert.Empty(Directory.EnumerateFiles(root, "receipt-*.tmp"));
            // Once the holder closes, the same publication succeeds.
            files.Publish(path, bytes, replace: true);
            Assert.Equal(bytes, File.ReadAllBytes(path));
        }
        finally { RemoveFixture(files, root); }
    }

    // A holder of the unpublished file, which a user who learns its name can
    // open once it has its record's DACL, between then and the rename. The
    // rename is cancelled at the bound, nothing is published, and the cleanup
    // does not wait for the holder either: it keeps the file, as a power loss
    // would, but in the private staging directory, so the record folder holds
    // only known names and admission is not fenced (#1041).
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void UnacknowledgedOplockOnTheUnpublishedFileFailsThePublicationWithinTheBound(bool replace)
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        AttributeOnlyOplock? holder = null;
        try
        {
            string path = replace ? HeldEntry(files, "current.bin") : Path.Combine(root, "selection-00000000000000000002-1.bin");
            byte[]? before = replace ? File.ReadAllBytes(path) : null;
            byte[] bytes = NativeCanonical.Lines("OpenBlade.HeldEntryFixture.v1", "publication");
            files.RenamingForTests = temporary => holder = new AttributeOnlyOplock(temporary, readHandle: true);
            var clock = System.Diagnostics.Stopwatch.StartNew();
            Exception? error = HeldOpen(() => files.Publish(path, bytes, replace));
            TimeSpan elapsed = clock.Elapsed;
            files.RenamingForTests = null;
            Assert.True(holder!.BreakRequested);
            // The rename and the cleanup's delete each wait out the bound.
            Assert.InRange(elapsed, 2 * WindowsNativeEpochFiles.PublicationOplockWait - TimeSpan.FromMilliseconds(100), TimeSpan.FromSeconds(5));
            var failures = Assert.IsType<AggregateException>(error).InnerExceptions;
            Assert.Equal("The record was not published in time, because a program is using the file or the disk is slow: " + path, failures[0].Message);
            Assert.All(failures, failure => Assert.Equal(NativeCustodyAdmission.OplockBreakInProgress,
                Assert.IsType<Win32Exception>(failure.InnerException).NativeErrorCode));
            if (replace) { Assert.Equal(before, File.ReadAllBytes(path)); } else { Assert.False(File.Exists(path)); }
            holder.Dispose();
            Assert.Empty(Directory.EnumerateFiles(root, "receipt-*.tmp", SearchOption.AllDirectories));
            Assert.Single(Directory.EnumerateFiles(files.Staging!, "receipt-*.tmp"));
        }
        finally { holder?.Dispose(); RemoveFixture(files, root); }
    }

    // An indexer, backup or antivirus holder acknowledges the break within
    // milliseconds, which the rename waits for.
    [Fact]
    public void PromptlyAcknowledgedOplockOnTheReplacedRecordLetsThePublicationFinish()
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        try
        {
            string path = HeldEntry(files, "current.bin");
            byte[] bytes = NativeCanonical.Lines("OpenBlade.HeldEntryFixture.v1", "replacement");
            Exception? error;
            bool broken;
            using (var holder = new UnacknowledgedOplock(path, FileShare.Read | FileShare.Delete, acknowledgeAfter: TimeSpan.FromMilliseconds(20)))
            {
                error = HeldOpen(() => files.Publish(path, bytes, replace: true));
                broken = holder.BreakRequested;
            }
            Assert.Null(error);
            Assert.True(broken);
            Assert.Equal(bytes, File.ReadAllBytes(path));
        }
        finally { RemoveFixture(files, root); }
    }

    // A read and handle-caching oplock on the folder itself, which a user's
    // list access allows, does not hold up adding or replacing a record in it.
    [Fact]
    public void UnacknowledgedFolderOplockDoesNotStallPublication()
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        try
        {
            string path = HeldEntry(files, "current.bin");
            byte[] bytes = NativeCanonical.Lines("OpenBlade.HeldEntryFixture.v1", "replacement");
            Exception? error;
            using (new AttributeOnlyOplock(root, readHandle: true, directory: true))
            {
                error = HeldOpen(() =>
                {
                    files.Publish(Path.Combine(root, "selection-00000000000000000002-1.bin"), bytes);
                    files.Publish(path, bytes, replace: true);
                });
            }
            Assert.Null(error);
            Assert.Equal(bytes, File.ReadAllBytes(path));
        }
        finally { RemoveFixture(files, root); }
    }

    private static IOplockHolder HoldPublished(string path, string hold) => hold switch
    {
        "attribute-read-handle" => new AttributeOnlyOplock(path, readHandle: true),
        "attribute-batch" => new AttributeOnlyOplock(path, readHandle: false),
        "oplock-share-delete" => new UnacknowledgedOplock(path, FileShare.Read | FileShare.Delete),
        _ => throw new ArgumentOutOfRangeException(nameof(hold)),
    };

    private interface IOplockHolder : IDisposable
    {
        bool BreakRequested { get; }
    }

    // An oplock taken through a handle opened for attributes only, read and
    // handle caching or batch, that its holder never acknowledges. Disposing
    // it closes the handle, which ends the break.
    private sealed class AttributeOnlyOplock : IOplockHolder
    {
        private const uint ReadAttributes = 0x80, Synchronize = 0x00100000, OpenExisting = 3, Overlapped = 0x40000000, BackupSemantics = 0x02000000;
        private const uint RequestBatchOplock = 0x00090008, RequestOplock = 0x00090240;
        private const int IoPending = 997, InputSize = 12, OutputSize = 32;
        private readonly SafeFileHandle handle;
        private readonly ManualResetEvent completed = new(false);
        private readonly nint overlapped = Marshal.AllocHGlobal(Marshal.SizeOf<NativeOverlapped>());
        private readonly nint input = Marshal.AllocHGlobal(InputSize), output = Marshal.AllocHGlobal(OutputSize);
        private readonly bool pending;
        private bool disposed;

        internal AttributeOnlyOplock(string path, bool readHandle, bool directory = false) : this(Open(path, directory), readHandle) { }

        // Takes over a handle that somebody else could open.
        internal AttributeOnlyOplock(SafeFileHandle opened, bool readHandle)
        {
            handle = opened;
            Marshal.StructureToPtr(new NativeOverlapped { EventHandle = completed.SafeWaitHandle.DangerousGetHandle() }, overlapped, false);
            Marshal.Copy(new byte[InputSize], 0, input, InputSize);
            Marshal.Copy(new byte[OutputSize], 0, output, OutputSize);
            const int readAndHandle = 1 | 2, request = 1;
            Marshal.WriteInt16(input, 0, 1); Marshal.WriteInt16(input, 2, InputSize);
            Marshal.WriteInt32(input, 4, readAndHandle); Marshal.WriteInt32(input, 8, request);
            Marshal.WriteInt16(output, 0, 1); Marshal.WriteInt16(output, 2, OutputSize);
            pending = !(readHandle
                ? DeviceIoControl(handle, RequestOplock, input, InputSize, output, OutputSize, 0, overlapped)
                : DeviceIoControl(handle, RequestBatchOplock, 0, 0, 0, 0, 0, overlapped)) && Marshal.GetLastPInvokeError() == IoPending;
            if (!pending) { Dispose(); }
            Assert.True(pending, "The oplock was not granted.");
        }

        private static SafeFileHandle Open(string path, bool directory)
        {
            var opened = AttributeHandle(path, ReadAttributes | Synchronize, FileShare.ReadWrite | FileShare.Delete, 0, OpenExisting,
                Overlapped | (directory ? BackupSemantics : 0), 0);
            Assert.False(opened.IsInvalid);
            return opened;
        }

        public bool BreakRequested => completed.WaitOne(0);

        public void Dispose()
        {
            if (disposed) { return; }
            disposed = true;
            handle.Dispose();
            if (!pending || completed.WaitOne(TimeSpan.FromSeconds(10)))
            {
                Marshal.FreeHGlobal(overlapped); Marshal.FreeHGlobal(input); Marshal.FreeHGlobal(output);
            }
            completed.Dispose();
        }

        [DllImport("kernel32.dll", EntryPoint = "CreateFileW", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
        private static extern SafeFileHandle AttributeHandle(string path, uint access, FileShare share, nint security, uint creation, uint flags, nint template);

        [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool DeviceIoControl(SafeFileHandle handle, uint code, nint input, uint inputSize, nint output, uint outputSize,
            nint returned, nint overlapped);
    }
}
