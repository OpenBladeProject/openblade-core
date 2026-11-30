using System.Security.AccessControl;
using System.Security.Principal;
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
