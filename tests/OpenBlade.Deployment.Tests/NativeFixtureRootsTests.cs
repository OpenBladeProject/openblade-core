using System.Runtime.Versioning;
using System.Security.AccessControl;
using System.Security.Principal;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

[SupportedOSPlatform("windows")]
public sealed class NativeFixtureRootsTests
{
    [Fact]
    public void RemovesItsOwnFoldersPastRulesPinsAndLinksAndNothingElse()
    {
        using var identity = WindowsIdentity.GetCurrent();
        var user = identity.User!;
        string outside = Directory.CreateTempSubdirectory("obr").FullName;
        string kept = Path.Combine(outside, "kept.bin");
        File.WriteAllBytes(kept, [1]);
        var bystander = WindowsNativeEpochFiles.CreatePrivateFixture();
        try
        {
            // Disposed again if the setup below fails; a second pass finds nothing.
            using var roots = new NativeFixtureRoots();
            var files = WindowsNativeEpochFiles.CreatePrivateFixture();
            string root = files.Root;
            Directory.CreateDirectory(root + ".staging");
            Directory.CreateDirectory(root + ".abandoned");
            var locked = Directory.CreateDirectory(Path.Combine(root, "locked"));
            string planted = Path.Combine(locked.FullName, "planted.bin");
            File.WriteAllBytes(planted, [1]);
            File.SetAttributes(planted, FileAttributes.ReadOnly);
            ManagedMailboxCorrectionTests.CreateJunction(Path.Combine(root, "link"), outside);
            var denied = locked.GetAccessControl();
            denied.AddAccessRule(new FileSystemAccessRule(user,
                FileSystemRights.Delete | FileSystemRights.DeleteSubdirectoriesAndFiles | FileSystemRights.ListDirectory,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Deny));
            locked.SetAccessControl(denied);
            string before = Rules(kept);

            roots.Dispose();

            Assert.False(Directory.Exists(root));
            Assert.False(Directory.Exists(root + ".staging"));
            Assert.False(Directory.Exists(root + ".abandoned"));
            Assert.True(File.Exists(kept));
            Assert.Equal(before, Rules(kept));
            Assert.True(Directory.Exists(bystander.Root));
        }
        finally
        {
            bystander.Dispose();
            Directory.Delete(bystander.Root);
            Directory.Delete(outside, recursive: true);
        }
    }

    private static string Rules(string path) =>
        new FileInfo(path).GetAccessControl().GetSecurityDescriptorSddlForm(AccessControlSections.Access);
}
