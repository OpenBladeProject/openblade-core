using System.Runtime.Versioning;
using System.Security.Principal;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// A private folder in place of ProgramData for as long as this lives. The
// product's own opens, which take no root from a caller, then run on it, so a
// test can compare the Service's whole start with what Setup asks. Only the
// test that creates it, and what that test calls, sees it.
[SupportedOSPlatform("windows")]
internal sealed class PrivateMachineData : IDisposable
{
    private readonly SecurityIdentifier owner;

    // With OpenBlade's own folder and a native store that never held a version.
    internal PrivateMachineData(bool interrupted = false)
    {
        using var identity = WindowsIdentity.GetCurrent();
        owner = identity.User!;
        Root = Path.Combine(Path.GetTempPath(), "OpenBlade.PrivateMachineData-" + Guid.NewGuid().ToString("N"));
        new DirectoryInfo(Root).Create(WindowsNativeEpochFiles.PrivateDirectorySecurity(owner));
        WindowsNativeEpochFiles.MachineDataForTests.Value = new(Root, owner);
        CreateFolder(WindowsNativeEpochFiles.ManagedHandoffAnchor);
        CreateFolder(WindowsNativeEpochFiles.ProductRoot);
        using var store = OpenStore();
        store.Publish(Path.Combine(store.Root, "root.bin"), NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent"));
        if (interrupted) { store.CrashBoundaryForTests = NativeFileBoundary.OwnerDirectoryCreated; }
        try { store.EnsureOwnerStore(); }
        catch (IOException) when (interrupted) { }
    }

    internal string Root { get; }
    internal static string Anchor => WindowsNativeEpochFiles.ManagedHandoffAnchor;
    internal static string Store => WindowsNativeEpochFiles.ProductRoot;
    internal static string Handoff => WindowsNativeEpochFiles.ManagedHandoffRoot;
    internal static string LegacyHandoff => WindowsNativeEpochFiles.LegacyManagedHandoffRoot;

    internal static WindowsNativeEpochFiles OpenStore() => WindowsNativeEpochFiles.OpenProtected(Store);
    internal static void CreateHandoff() => WindowsNativeEpochFiles.CreateOrOpenManagedHandoff().Dispose();
    internal void CreateFolder(string path) => new DirectoryInfo(path).Create(WindowsNativeEpochFiles.PrivateDirectorySecurity(owner));

    // The managed Service's own start (ServiceMailboxHandoff), without an
    // enrolled image, up to the point where it may open the laptop.
    internal static ManagedMailboxStartup.Admission StartService(INativePackageAuthenticator trust) =>
        ManagedMailboxStartup.Open(() => ManagedMailboxNativeCustody.AcquireForService(trust),
            native => WindowsManagedMailboxRun.AcquireLegacyExclusion(native, ManagedMailboxStorage.Product), _ => null,
            native => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(native, ManagedMailboxStorage.Product));

    public void Dispose()
    {
        WindowsNativeEpochFiles.MachineDataForTests.Value = null;
        NativeFixtureRoots.Remove(Root);
    }
}
