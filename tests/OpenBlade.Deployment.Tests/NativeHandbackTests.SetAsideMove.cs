using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

public sealed partial class NativeHandbackTests
{
    // The move over a store that Setup and the native Service really left, with
    // one torn record in it, and then the start of the managed Service.
    [Fact]
    public async Task ARealStoreWithOneTornRecordIsSetAsideWhole()
    {
        using var identity = System.Security.Principal.WindowsIdentity.GetCurrent();
        string root = Path.Combine(ownedRoot ?? Path.GetTempPath(), "machine");
        new DirectoryInfo(root).Create(WindowsNativeEpochFiles.PrivateDirectorySecurity(identity.User!));
        try
        {
            string made;
            using (var ended = await EveryRecord()) { made = ended.Epochs.Root; ended.Epochs.Dispose(); }
            WindowsNativeEpochFiles.MachineDataForTests.Value = new(root, identity.User!);
            // Views that the store's own helpers did not dispose pin it until then.
            GC.Collect();
            GC.WaitForPendingFinalizers();
            Directory.Move(made, WindowsNativeEpochFiles.ProductRoot);
            new DirectoryInfo(WindowsNativeEpochFiles.ManagedHandoffAnchor).Create(WindowsNativeEpochFiles.PrivateDirectorySecurity(identity.User!));
            string store = WindowsNativeEpochFiles.ProductRoot;
            File.WriteAllBytes(Path.Combine(store, "current.bin"), []);
            string[] Tree(string folder) => [.. Directory.EnumerateFileSystemEntries(folder, "*", SearchOption.AllDirectories).Select(path => Path.GetRelativePath(folder, path)
                + (File.Exists(path) ? " " + NativeCanonical.Digest(File.ReadAllBytes(path)) : "")).Order(StringComparer.Ordinal)];
            string[] before = Tree(store);
            using var files = WindowsNativeEpochFiles.OpenProtected(store);
            string kept = WindowsNativeSetAside.Begin(files, LocalDevNativePackageTrust.Default, "current.bin", DateTimeOffset.UtcNow);
            Assert.Equal(before, Tree(kept));
            using var admission = PrivateMachineData.StartService(RefusingNativePackageAuthenticator.Instance);
            Assert.Equal(kept, files.SetAside(admission.NativeHandbacks.SetAside!.Id));
            Assert.Empty(admission.NativeHandbacks.Commitments);
        }
        finally { WindowsNativeEpochFiles.MachineDataForTests.Value = null; }
    }
}
