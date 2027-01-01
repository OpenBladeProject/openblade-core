using System.ComponentModel;
using System.Runtime.Versioning;
using System.Security.Principal;
using OpenBlade.NativeCustody;

namespace OpenBlade.Testing;

// Hosted runners are elevated; developer sessions are not. These pin the token
// default owner that private native epoch fixtures rely on in both.
[SupportedOSPlatform("windows")]
public sealed class CurrentUserDefaultOwnerTests
{
    [Fact]
    public void TestProcessDefaultsNewObjectsToTheTokenUser()
    {
        using WindowsIdentity identity = WindowsIdentity.GetCurrent();
        Assert.Equal(identity.User, identity.Owner);

        WindowsNativeEpochFiles files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = files.Root;
        try
        {
            // Planted without a descriptor, as tests and native children do.
            string child = Path.Combine(root, "planted.bin");
            File.WriteAllBytes(child, [1]);
            Assert.Equal(identity.User, new FileInfo(child).GetAccessControl().GetOwner(typeof(SecurityIdentifier)));
            using FileStream opened = files.OpenFile(child);
            Assert.Equal(1, opened.Length);
        }
        finally
        {
            files.Dispose();
            Directory.Delete(root, recursive: true);
        }
    }

    [Fact]
    public void DefaultOwnerAdmitsTheTokenUserAndRefusesAnUnownableSid()
    {
        using WindowsIdentity identity = WindowsIdentity.GetCurrent();
        SecurityIdentifier user = identity.User!;
        try
        {
            CurrentUserDefaultOwner.Set(user);
            var refused = Assert.Throws<Win32Exception>(
                () => CurrentUserDefaultOwner.Set(new SecurityIdentifier(WellKnownSidType.WorldSid, null)));
            Assert.Equal(1307, refused.NativeErrorCode); // ERROR_INVALID_OWNER
        }
        finally
        {
            CurrentUserDefaultOwner.Ensure();
        }

        using WindowsIdentity confirmed = WindowsIdentity.GetCurrent();
        Assert.Equal(user, confirmed.Owner);
    }
}
