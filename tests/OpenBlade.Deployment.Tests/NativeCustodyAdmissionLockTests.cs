using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;
using OpenBlade.NativeCustody;
using LockDescriptor = OpenBlade.NativeCustody.WindowsNativeEpochFiles.AdmissionLockDescriptor;

namespace OpenBlade.Deployment.Tests;

// Admission locks a standard user could otherwise open and hold (#1022).
public sealed partial class ManagedMailboxCorrectionTests
{
    // Every admission lock is created with the private recipe, never its
    // directory's inherited DACL, so only its trusted principals can open it.
    [Fact]
    public void AdmissionLocksAreCreatedWithThePrivateRecipe()
    {
        using var identity = WindowsIdentity.GetCurrent();
        using var epochs = Bootstrap();
        using var anchor = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var child = anchor.CreateOrOpenManagedHandoffChild();
        foreach (string path in new[]
        {
            Path.Combine(epochs.Root, "writer.lock"), Path.Combine(epochs.Root, "owner", "writer.lock"),
            Path.Combine(anchor.Root, "writer.lock"), Path.Combine(child.Root, "writer.lock"), Path.Combine(child.Root, "exclusion.lock"),
        })
        {
            var descriptor = Descriptor(path);
            Assert.True(WindowsNativeEpochFiles.AcceptsPrivateCustody(descriptor, identity.User), path);
            Assert.All(descriptor.DiscretionaryAcl!.Cast<GenericAce>(), ace => Assert.Equal(AceFlags.None, ace.AceFlags));
        }
    }

    // The product recipe grants full control to exactly SYSTEM and
    // Administrators behind a protected DACL: Users and every other principal
    // are granted nothing, so a standard user cannot open the lock at all.
    [Fact]
    public void ProductPrivateRecipeGrantsOnlySystemAndAdministrators()
    {
        var descriptor = new RawSecurityDescriptor(WindowsNativeEpochFiles.PrivateFileSecurity(null).GetSecurityDescriptorBinaryForm(), 0);
        Assert.Equal("S-1-5-32-544", descriptor.Owner!.Value);
        Assert.True(descriptor.ControlFlags.HasFlag(ControlFlags.DiscretionaryAclProtected));
        var grants = descriptor.DiscretionaryAcl!.Cast<CommonAce>()
            .Select(ace => (ace.AceQualifier, ace.SecurityIdentifier.Value, ace.AccessMask, ace.AceFlags))
            .OrderBy(grant => grant.Value, StringComparer.Ordinal).ToArray();
        Assert.Equal(new[]
        {
            (AceQualifier.AccessAllowed, "S-1-5-18", (int)FileSystemRights.FullControl, AceFlags.None),
            (AceQualifier.AccessAllowed, "S-1-5-32-544", (int)FileSystemRights.FullControl, AceFlags.None),
        }, grants);
        Assert.True(WindowsNativeEpochFiles.AcceptsPrivateCustody(descriptor));
        Assert.Equal(LockDescriptor.Private, WindowsNativeEpochFiles.ClassifyAdmissionLock(descriptor));
    }

    // Setup moves only the exact descriptor earlier builds gave writer.lock,
    // the public root's three inherited grants, and refuses anything else.
    [Theory]
    [InlineData("O:BAG:SYD:(A;ID;FA;;;SY)(A;ID;FA;;;BA)(A;ID;0x1200a9;;;BU)", "LegacyInherited")]
    [InlineData("O:SYG:SYD:(A;ID;0x1200a9;;;BU)(A;ID;FA;;;BA)(A;ID;FA;;;SY)", "LegacyInherited")]
    [InlineData("O:BAG:SYD:P(A;;FA;;;SY)(A;;FA;;;BA)", "Private")]
    [InlineData("O:SYG:SYD:P(A;;FA;;;BA)(A;;FA;;;SY)", "Private")]
    // An untrusted owner, an extra or broader grant, a missing grant, an
    // explicit copy of the grants, a protected copy, or a deny.
    [InlineData("O:BUG:SYD:(A;ID;FA;;;SY)(A;ID;FA;;;BA)(A;ID;0x1200a9;;;BU)", "Unexpected")]
    [InlineData("O:BAG:SYD:(A;ID;FA;;;SY)(A;ID;FA;;;BA)(A;ID;0x1200a9;;;BU)(A;ID;0x1200a9;;;WD)", "Unexpected")]
    [InlineData("O:BAG:SYD:(A;ID;FA;;;SY)(A;ID;FA;;;BA)(A;ID;0x1301bf;;;BU)", "Unexpected")]
    [InlineData("O:BAG:SYD:(A;ID;FA;;;SY)(A;ID;FA;;;BA)", "Unexpected")]
    [InlineData("O:BAG:SYD:(A;;FA;;;SY)(A;;FA;;;BA)(A;;0x1200a9;;;BU)", "Unexpected")]
    [InlineData("O:BAG:SYD:P(A;ID;FA;;;SY)(A;ID;FA;;;BA)(A;ID;0x1200a9;;;BU)", "Unexpected")]
    [InlineData("O:BAG:SYD:(D;ID;FA;;;BU)(A;ID;FA;;;SY)(A;ID;FA;;;BA)", "Unexpected")]
    [InlineData("O:BAG:SYD:(A;ID;FA;;;SY)(A;ID;FA;;;SY)(A;ID;0x1200a9;;;BU)", "Unexpected")]
    // An inherit-only or container/object-inheriting copy of an inherited grant.
    [InlineData("O:BAG:SYD:(A;IOID;FA;;;SY)(A;ID;FA;;;BA)(A;ID;0x1200a9;;;BU)", "Unexpected")]
    [InlineData("O:BAG:SYD:(A;OICIID;FA;;;SY)(A;ID;FA;;;BA)(A;ID;0x1200a9;;;BU)", "Unexpected")]
    public void SetupMovesOnlyTheExactLegacyWriterLockDescriptor(string sddl, string expected) =>
        Assert.Equal(Enum.Parse<LockDescriptor>(expected), WindowsNativeEpochFiles.ClassifyAdmissionLock(new RawSecurityDescriptor(sddl)));

    // A user may already hold the legacy lock: the move opens it for its
    // descriptor only, which the hold cannot refuse, and a rerun changes nothing.
    [Fact]
    public void SetupMovesAHeldLegacyWriterLockToThePrivateRecipeOnce()
    {
        using var identity = WindowsIdentity.GetCurrent();
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string path = LegacyWriterLock(files);
        Assert.Equal(LockDescriptor.LegacyInherited, WindowsNativeEpochFiles.ClassifyAdmissionLock(Descriptor(path), identity.User));
        using (HoldFile(path)) { files.ProtectLegacyWriterLock(); }
        byte[] moved = DescriptorBytes(path);
        Assert.Equal(LockDescriptor.Private, WindowsNativeEpochFiles.ClassifyAdmissionLock(Descriptor(path), identity.User));
        files.ProtectLegacyWriterLock();
        Assert.Equal(moved, DescriptorBytes(path));
        files.AcquireWriter().Dispose();
    }

    // Any other descriptor is not guessed at: Setup refuses and preserves it.
    [Fact]
    public void SetupRefusesAndPreservesAnUnexpectedWriterLockDescriptor()
    {
        using var identity = WindowsIdentity.GetCurrent();
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string path = LegacyWriterLock(files);
        var lockFile = new FileInfo(path);
        var security = lockFile.GetAccessControl();
        security.AddAccessRule(new FileSystemAccessRule(identity.User!, FileSystemRights.FullControl, AccessControlType.Allow));
        lockFile.SetAccessControl(security);
        byte[] before = DescriptorBytes(path);
        Assert.Equal(LockDescriptor.Unexpected, WindowsNativeEpochFiles.ClassifyAdmissionLock(Descriptor(path), identity.User));
        var refusal = Assert.Throws<UnauthorizedAccessException>(files.ProtectLegacyWriterLock);
        Assert.Equal("The native writer lock has an unexpected owner or DACL; it was preserved: " + path, refusal.Message);
        Assert.Equal(before, DescriptorBytes(path));
    }

    // A user can take a batch oplock on the legacy lock and never acknowledge
    // its break. The move's open breaks it but does not wait for it.
    [Fact]
    public async Task SetupMovesALegacyWriterLockWhoseHolderNeverAcknowledgesAnOplockBreak()
    {
        using var identity = WindowsIdentity.GetCurrent();
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string path = LegacyWriterLock(files);
        Task move;
        bool finished, broken;
        using (var oplock = new UnacknowledgedOplock(path))
        {
            move = Task.Run(files.ProtectLegacyWriterLock);
            finished = await Task.WhenAny(move, Task.Delay(TimeSpan.FromSeconds(10))) == move;
            broken = oplock.BreakRequested;
        }
        // Closing the holder ends any stall, so the move has finished either way.
        await move;
        Assert.True(finished, "The move waited for the oplock break.");
        Assert.True(broken);
        Assert.Equal(LockDescriptor.Private, WindowsNativeEpochFiles.ClassifyAdmissionLock(Descriptor(path), identity.User));
    }

    // A user can also take a read and handle-caching oplock on the legacy lock
    // through an attribute-only open, which the move's open leaves in place
    // and its DACL write breaks. A holder that never acknowledges fails the
    // move within the bound as contention and leaves the legacy descriptor,
    // and a rerun after the holder closes moves it.
    [Fact]
    public void SetupMoveOfAHeldLegacyWriterLockIsBounded()
    {
        using var identity = WindowsIdentity.GetCurrent();
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string path = LegacyWriterLock(files);
        byte[] legacy = DescriptorBytes(path);
        Exception? error;
        using (var holder = new AttributeOnlyOplock(path, readHandle: true))
        {
            var clock = System.Diagnostics.Stopwatch.StartNew();
            error = HeldOpen(files.ProtectLegacyWriterLock);
            Assert.InRange(clock.Elapsed, WindowsNativeEpochFiles.PublicationOplockWait - TimeSpan.FromMilliseconds(100), TimeSpan.FromSeconds(5));
            Assert.True(holder.BreakRequested);
        }
        var failure = Assert.IsType<IOException>(error);
        Assert.Equal("The native writer lock was not moved to its private DACL in time, because a program is using the file or the disk is slow: "
            + path, failure.Message);
        Assert.Equal(NativeCustodyAdmission.OplockBreakInProgress, Assert.IsType<System.ComponentModel.Win32Exception>(failure.InnerException).NativeErrorCode);
        Assert.Equal(legacy, DescriptorBytes(path));
        files.ProtectLegacyWriterLock();
        Assert.Equal(LockDescriptor.Private, WindowsNativeEpochFiles.ClassifyAdmissionLock(Descriptor(path), identity.User));
    }

    // Setup's open of the store moves a legacy lock; the Service's open never
    // changes a DACL.
    [Fact]
    public void SetupOpenMovesALegacyWriterLockAndTheServiceOpenLeavesIt()
    {
        using var identity = WindowsIdentity.GetCurrent();
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        files.Publish(Path.Combine(files.Root, "root.bin"), NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent"));
        string path = LegacyWriterLock(files);
        byte[] legacy = DescriptorBytes(path);
        Assert.Same(files, WindowsNativeEpochFiles.OpenProduct(files, protectLegacyWriterLock: false));
        Assert.Equal(legacy, DescriptorBytes(path));
        Assert.Same(files, WindowsNativeEpochFiles.OpenProduct(files, protectLegacyWriterLock: true));
        Assert.Equal(LockDescriptor.Private, WindowsNativeEpochFiles.ClassifyAdmissionLock(Descriptor(path), identity.User));
    }

    // Install checks the root's ancestors again under the root pin, before it
    // publishes anything. A fixture's ancestors include its user-owned outer
    // fixture directory, which that check refuses.
    [Fact]
    public void InstallOpenChecksTheRootAncestorsUnderTheRootPin()
    {
        using var outer = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var identity = WindowsIdentity.GetCurrent();
        using var files = WindowsNativeEpochFiles.CreateSuppliedPrivateFixture(
            Path.Combine(outer.Root, "OpenBlade.NativeEpochFixture-" + Guid.NewGuid().ToString("N")), identity.User!.Value);
        Assert.Throws<UnauthorizedAccessException>(() => WindowsNativeEpochFiles.CompleteInstallOpen(files));
        Assert.Empty(Directory.EnumerateFileSystemEntries(files.Root));
    }

    // An oplock that its holder never acknowledges, as a standard user's could
    // be: a batch oplock on a file opened for reading with the given sharing,
    // or a read and handle-caching oplock on a directory listed sharing
    // nothing. Disposing it closes the handle, which ends the break.
    private sealed class UnacknowledgedOplock : IOplockHolder
    {
        private const uint GenericRead = 0x80000000, ListDirectory = 0x00000001, OpenExisting = 3, Overlapped = 0x40000000, BackupSemantics = 0x02000000;
        private const uint RequestBatchOplock = 0x00090008, RequestOplock = 0x00090240;
        private const int IoPending = 997, InputSize = 12, OutputSize = 32;
        private readonly SafeFileHandle handle;
        private readonly ManualResetEvent completed = new(false);
        private readonly nint overlapped = Marshal.AllocHGlobal(Marshal.SizeOf<NativeOverlapped>());
        // REQUEST_OPLOCK_INPUT_BUFFER and REQUEST_OPLOCK_OUTPUT_BUFFER, which
        // the request uses until it completes.
        private readonly nint input = Marshal.AllocHGlobal(InputSize), output = Marshal.AllocHGlobal(OutputSize);
        private readonly bool pending;
        private readonly Task? acknowledger;
        private bool disposed;

        // acknowledgeAfter makes it a holder that does acknowledge, as an
        // indexer or backup holder does: it closes its handle that long after
        // the break starts.
        internal UnacknowledgedOplock(string path, FileShare share = FileShare.Read, bool directory = false, TimeSpan? acknowledgeAfter = null)
        {
            Marshal.StructureToPtr(new NativeOverlapped { EventHandle = completed.SafeWaitHandle.DangerousGetHandle() }, overlapped, false);
            Marshal.Copy(new byte[InputSize], 0, input, InputSize);
            Marshal.Copy(new byte[OutputSize], 0, output, OutputSize);
            handle = directory
                ? CreateFileW(path, ListDirectory, FileShare.None, 0, OpenExisting, Overlapped | BackupSemantics, 0)
                : CreateFileW(path, GenericRead, share, 0, OpenExisting, Overlapped, 0);
            Assert.False(handle.IsInvalid);
            if (directory)
            {
                const int readAndHandle = 1 | 2, request = 1;
                Marshal.WriteInt16(input, 0, 1); Marshal.WriteInt16(input, 2, InputSize);
                Marshal.WriteInt32(input, 4, readAndHandle); Marshal.WriteInt32(input, 8, request);
                Marshal.WriteInt16(output, 0, 1); Marshal.WriteInt16(output, 2, OutputSize);
            }
            pending = !(directory
                ? DeviceIoControl(handle, RequestOplock, input, InputSize, output, OutputSize, 0, overlapped)
                : DeviceIoControl(handle, RequestBatchOplock, 0, 0, 0, 0, 0, overlapped)) && Marshal.GetLastPInvokeError() == IoPending;
            if (!pending) { Dispose(); }
            Assert.True(pending, "The oplock was not granted.");
            if (acknowledgeAfter is TimeSpan delay)
            {
                // On its own thread, already running: other tests can hold every
                // pool thread for longer than the product waits for a break.
                using var running = new ManualResetEventSlim();
                acknowledger = Task.Factory.StartNew(() =>
                {
                    running.Set();
                    if (completed.WaitOne(TimeSpan.FromSeconds(10))) { Thread.Sleep(delay); }
                    handle.Dispose();
                }, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
                running.Wait();
            }
        }

        // The oplock request completes when its break starts.
        public bool BreakRequested => completed.WaitOne(0);

        public void Dispose()
        {
            if (disposed) { return; }
            disposed = true;
            handle.Dispose();
            acknowledger?.Wait();
            // The request completes by the time its handle has closed. Free its
            // buffers only once it has, and otherwise leak them.
            if (!pending || completed.WaitOne(TimeSpan.FromSeconds(10)))
            {
                Marshal.FreeHGlobal(overlapped); Marshal.FreeHGlobal(input); Marshal.FreeHGlobal(output);
            }
            completed.Dispose();
        }

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
        private static extern SafeFileHandle CreateFileW(string path, uint access, FileShare share, nint security, uint creation, uint flags, nint template);

        [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool DeviceIoControl(SafeFileHandle handle, uint code, nint input, uint inputSize, nint output, uint outputSize,
            nint returned, nint overlapped);
    }

    // writer.lock as earlier builds created it: inheriting its directory's DACL.
    private static string LegacyWriterLock(WindowsNativeEpochFiles files)
    {
        string path = Path.Combine(files.Root, "writer.lock");
        using (var created = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None)) { created.Flush(true); }
        return path;
    }

    private static byte[] DescriptorBytes(string path) =>
        new FileInfo(path).GetAccessControl(AccessControlSections.Owner | AccessControlSections.Access).GetSecurityDescriptorBinaryForm();

    private static RawSecurityDescriptor Descriptor(string path) => new(DescriptorBytes(path), 0);
}
