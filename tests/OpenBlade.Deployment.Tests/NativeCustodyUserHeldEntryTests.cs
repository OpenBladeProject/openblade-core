using System.Runtime.InteropServices;
using System.Security.Principal;
using OpenBlade.NativeCustody;
using Failure = OpenBlade.NativeCustody.NativeCustodyAdmission.Failure;

namespace OpenBlade.Deployment.Tests;

// Entries a standard user can open (#1022). The holds below are the ones a
// user's read access allows: a listing that shares nothing, or, for a trusted
// principal, a delete-sharing open. Share accounting does not depend on who
// holds the handle, so the test token holds them.
public sealed partial class ManagedMailboxCorrectionTests
{
    private const int AccessDenied = 5;

    // C:\ and ProgramData grant Users read, so a user can list them sharing
    // nothing. Every lease holds an ancestor attribute-only, which no share
    // mode can refuse, so admission does not wait for it.
    [Theory]
    [InlineData("share-none")]
    [InlineData("delete")]
    public void HeldOutOfScopeAncestorDoesNotDelayAdmission(string mode)
    {
        using var outer = WindowsNativeEpochFiles.CreatePrivateFixture();
        string ancestor = Path.Combine(outer.Root, "ancestor");
        Directory.CreateDirectory(ancestor);
        using var files = Handoff(); using var epochs = NestedBootstrap(ancestor);
        var waits = new List<TimeSpan>();
        int attempts = 0;
        using var held = HoldDirectory(ancestor, mode);
        using (ReleaseAdmit(() => { attempts++; return ReleaseAdmission(files, epochs); }, waits.Add))
        {
            Assert.Equal(1, attempts);
            Assert.Empty(waits);
        }
        // A delete holder is not waited for, and still cannot rename the
        // ancestor while custody holds a pin below it.
        if (mode == "delete") { Assert.Equal(AccessDenied, RenameError(held, ancestor + "-moved")); }
    }

    // The protection an ancestor's share-participating pin gave is kept: NTFS
    // refuses to rename a directory while any handle below it is open, and the
    // pinned leaf still denies delete sharing.
    [Fact]
    public void PinnedLeafRefusesDeleteSharingAndItsAncestorsRefuseRename()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string middle = Path.Combine(files.Root, "middle"), leaf = Path.Combine(middle, "leaf");
        Directory.CreateDirectory(leaf);
        using (files.RetainDirectory(leaf))
        {
            Assert.Equal(AccessDenied, MoveError(middle, middle + "-moved"));
            Assert.Equal(NativeCustodyAdmission.SharingViolation, MoveError(leaf, leaf + "-moved"));
        }
        Assert.Equal(0, MoveError(leaf, leaf + "-moved"));
    }

    // An in-scope ancestor, such as the Users-readable native root above an
    // epoch, is held attribute-only too. The leaf keeps its pin, so a hold on
    // the leaf itself is still trusted contention, which admission retries.
    [Fact]
    public void HeldInScopeAncestorDoesNotDelayAPinButAHeldLeafIsContention()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string middle = Path.Combine(files.Root, "middle"), leaf = Path.Combine(middle, "leaf");
        Directory.CreateDirectory(leaf);
        using (HoldDirectory(middle, "share-none")) { files.RetainDirectory(leaf).Dispose(); }
        using (HoldDirectory(leaf, "share-none"))
        {
            var held = Assert.IsType<IOException>(Record.Exception(() => files.RetainDirectory(leaf).Dispose()));
            Assert.Equal(Failure.Contention, ReleaseClassify(held));
        }
    }

    // Install's lease on ProgramData has no custody scope, so even its leaf is
    // attribute-only; install checks the same ancestors again under the root pin.
    [Fact]
    public void UnscopedLeaseIsNotRefusedByAHeldLeaf()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string shared = Path.Combine(files.Root, "shared");
        Directory.CreateDirectory(shared);
        using (HoldDirectory(shared, "share-none")) { WindowsNativeEpochFiles.PinUnscoped(shared).Dispose(); }
    }

    // An attribute-only ancestor handle does not stop its own rename, so the
    // ancestor check refuses a held ancestor that no longer has its path.
    [Fact]
    public void SharedAncestorCheckRefusesAnAncestorThatMovedAfterItWasOpened()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string shared = Path.Combine(files.Root, "shared");
        Directory.CreateDirectory(shared);
        using var lease = WindowsNativeEpochFiles.PinUnscoped(shared);
        Assert.Equal(0, MoveError(shared, shared + "-moved"));
        var moved = Assert.Throws<IOException>(() => WindowsNativeEpochFiles.VerifySharedAncestors(lease, shared, lease.Handles.Count));
        Assert.Equal("A native root ancestor moved while it was checked: " + shared, moved.Message);
    }

    // A bootstrapped native store whose root sits below the given directory,
    // which is then an ancestor outside its custody scope.
    private static WindowsNativeEpochFiles NestedBootstrap(string parent)
    {
        using var identity = WindowsIdentity.GetCurrent();
        var files = WindowsNativeEpochFiles.CreateSuppliedPrivateFixture(
            Path.Combine(parent, "OpenBlade.NativeEpochFixture-" + Guid.NewGuid().ToString("N")), identity.User!.Value);
        files.Publish(Path.Combine(files.Root, "root.bin"), NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent"));
        files.EnsureOwnerStore();
        return files;
    }

    private static int MoveError(string from, string to) =>
        MoveFileExW(from, to, 0) ? 0 : Marshal.GetLastPInvokeError();

    // Renames through an existing handle, as its holder would.
    private static int RenameError(Microsoft.Win32.SafeHandles.SafeFileHandle handle, string destination)
    {
        int nameOffset = (int)Marshal.OffsetOf<RenameInformation>(nameof(RenameInformation.FileName));
        int lengthOffset = (int)Marshal.OffsetOf<RenameInformation>(nameof(RenameInformation.FileNameLength));
        byte[] name = System.Text.Encoding.Unicode.GetBytes(destination + '\0');
        nint information = Marshal.AllocHGlobal(nameOffset + name.Length);
        try
        {
            Marshal.Copy(new byte[nameOffset], 0, information, nameOffset);
            Marshal.WriteInt32(information, lengthOffset, name.Length - sizeof(char));
            Marshal.Copy(name, 0, information + nameOffset, name.Length);
            const int fileRenameInfo = 3;
            return SetFileInformationByHandle(handle, fileRenameInfo, information, (uint)(nameOffset + name.Length))
                ? 0 : Marshal.GetLastPInvokeError();
        }
        finally { Marshal.FreeHGlobal(information); }
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct RenameInformation
    {
        internal uint Flags;
        internal nint RootDirectory;
        internal uint FileNameLength;
        internal char FileName;
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool MoveFileExW(string existing, string destination, uint flags);

    [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetFileInformationByHandle(Microsoft.Win32.SafeHandles.SafeFileHandle handle, int informationClass,
        nint information, uint size);
}
