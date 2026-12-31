#if OPENBLADE_NATIVE_PACKAGE_TESTS
using System.Security.AccessControl;
using System.Security.Principal;
using OpenBlade.Deployment.Tests;
using OpenBlade.NativeCustody;

namespace OpenBlade.Setup.Tests;

// The other tests of the check before a managed install replace how Setup looks
// for the native records and opens them. These run what an installed Setup
// uses, on a private folder in place of ProgramData, and compare the answer
// with the start of the Service on the same folder.
public sealed class NativeEarlyRefusalDefaultsTests
{
    [Theory]
    [InlineData("a new store", true)]
    // The Service creates its handoff folder. Setup only looks for it.
    [InlineData("a handoff folder", true)]
    // The Service adds the missing lock. Setup leaves it missing.
    [InlineData("an interrupted creation", true)]
    [InlineData("a store in the older location", false)]
    [InlineData("an unreadable selection", false)]
    [InlineData("an unreadable handoff", false)]
    [InlineData("a missing record", false)]
    [InlineData("a record that others may change", false, true)]
    // The Service starts without a handoff folder that it cannot trust.
    [InlineData("a handoff folder that others may change", true)]
    public async Task TheCheckOfAnInstalledSetupMatchesTheServiceAndChangesNothing(string records, bool admitted, bool access = false)
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        using var data = new PrivateMachineData(interrupted: records == "an interrupted creation");
        switch (records)
        {
            case "a handoff folder": PrivateMachineData.CreateHandoff(); break;
            case "a store in the older location": data.CreateFolder(WindowsNativeEpochFiles.LegacyProductRoot); break;
            case "an unreadable selection": File.WriteAllBytes(Path.Combine(PrivateMachineData.Store, "current.bin"), [1]); break;
            case "an unreadable handoff":
                PrivateMachineData.CreateHandoff();
                File.WriteAllBytes(Path.Combine(PrivateMachineData.Handoff, "transfer-current.bin"), [1]);
                break;
            case "a missing record": File.Delete(Path.Combine(PrivateMachineData.Store, "root.bin")); break;
            case "a record that others may change":
                var record = new FileInfo(Path.Combine(PrivateMachineData.Store, "root.bin"));
                FileSecurity opened = record.GetAccessControl();
                opened.AddAccessRule(new(new SecurityIdentifier(WellKnownSidType.WorldSid, null), FileSystemRights.Modify, AccessControlType.Allow));
                record.SetAccessControl(opened);
                break;
            case "a handoff folder that others may change":
                PrivateMachineData.CreateHandoff();
                var folder = new DirectoryInfo(PrivateMachineData.Handoff);
                DirectorySecurity shared = folder.GetAccessControl();
                shared.AddAccessRule(new(new SecurityIdentifier(WellKnownSidType.WorldSid, null), FileSystemRights.Modify, AccessControlType.Allow));
                folder.SetAccessControl(shared);
                break;
        }
        string[] before = Entries(data.Root);

        Exception? refused = await CheckAsync(tree, data);

        Assert.Equal(before, Entries(data.Root));
        Assert.Equal(admitted ? null : typeof(SetupNativeRecordsRefusedException), refused?.GetType());
        var trust = RefusingNativePackageAuthenticator.Instance;
        Exception? blocked = Record.Exception(() => PrivateMachineData.StartService(trust).Dispose());
        Assert.Equal(admitted, blocked is null);
        if (blocked is null) { return; }
        // The Service takes its reason from the same rule.
        Assert.Equal(access, NativeCustodyAdmission.IsAccessFailure(blocked));
        Assert.StartsWith(access ? "Setup could not check OpenBlade's records on this computer." : "This version of OpenBlade cannot start on this computer",
            refused!.Message, StringComparison.Ordinal);
    }

    // Whoever owns an entry can keep others from reading that. Setup, as an
    // administrator, reads the owner all the same: its own store is checked, and
    // an entry of another program or of an unknown owner is left alone.
    [Theory]
    [InlineData("setup", true)]
    [InlineData("another program", false)]
    [InlineData("unknown", false)]
    public async Task AStoreThatDeniesItsOwnerIsCheckedOnlyWhenItIsSetups(string owner, bool refuses)
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        using var data = new PrivateMachineData();
        using var identity = WindowsIdentity.GetCurrent();
        Directory.Delete(PrivateMachineData.Store, recursive: true);
        // OWNER RIGHTS replaces the owner's implicit right to read the
        // descriptor. Delete stays for cleanup.
        var hidden = new DirectorySecurity();
        hidden.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
        hidden.AddAccessRule(new(new SecurityIdentifier("S-1-3-4"), FileSystemRights.Delete | FileSystemRights.Synchronize, AccessControlType.Allow));
        new DirectoryInfo(PrivateMachineData.Store).Create(hidden);
        SecurityIdentifier? found = owner == "setup" ? identity.User : owner == "unknown" ? null : new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null);
        NativeStoreDeniedOwner.SetupForTests.Value = new(() => true, NativeStoreDeniedOwner.DuplicateOwnToken, _ => found);
        try
        {
            Exception? refused = await CheckAsync(tree, data);
            Assert.Equal(refuses, refused is SetupNativeRecordsRefusedException);
            if (refuses) { Assert.StartsWith("Setup could not check OpenBlade's records on this computer.", refused!.Message, StringComparison.Ordinal); }
        }
        finally
        {
            NativeStoreDeniedOwner.SetupForTests.Value = null;
            Directory.Delete(PrivateMachineData.Store);
        }
    }

    private static async Task<Exception?> CheckAsync(SetupPayloadTransactionTests.TestTree tree, PrivateMachineData data)
    {
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            paths: SetupPaths.Create(tree.ProgramFiles, data.Root, Path.Combine(tree.Root, "LocalData"), Path.Combine(tree.Root, "Startup")));
        _ = await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);
        return await Record.ExceptionAsync(() => platform.RequireManagedServiceCanStartAsync(CancellationToken.None));
    }

    private static string[] Entries(string root) => Directory.EnumerateFileSystemEntries(root, "*", SearchOption.AllDirectories)
        .Select(path => Path.GetRelativePath(root, path) + (File.Exists(path) ? " " + Convert.ToHexString(File.ReadAllBytes(path)) : ""))
        .Order(StringComparer.Ordinal).ToArray();
}
#endif
