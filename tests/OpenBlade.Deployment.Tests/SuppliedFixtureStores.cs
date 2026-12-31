using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// Where the native stores of one test are made. A test class declares this as
// its first field and disposes it from Dispose.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed class SuppliedFixtureStores : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();

    private readonly string? ownedRoot;

    // The fixture runner supplies both the root and the SID; a plain run uses a
    // fresh own-user temp root, as NativeThermalHistoryTests does.
    public SuppliedFixtureStores()
    {
        string? root = Environment.GetEnvironmentVariable("OPENBLADE_HISTORY_MANAGED_FIXTURE_ROOT");
        string? sid = Environment.GetEnvironmentVariable("OPENBLADE_THERMAL_FIXTURE_SID");
        if (root is null && sid is null)
        {
            ownedRoot = root = Directory.CreateTempSubdirectory("obh").FullName;
            using var identity = System.Security.Principal.WindowsIdentity.GetCurrent();
            sid = identity.User!.Value;
        }
        if (root is null) { throw new InvalidOperationException("Explicit fixture root required."); }
        if (sid is null) { throw new InvalidOperationException("Explicit supplied own SID required."); }
        if (!Path.IsPathFullyQualified(root)) { throw new InvalidOperationException("Absolute fixture root required."); }
        // The oplock tests cover the product's bound; a busy host may need longer.
        WindowsNativeEpochFiles.PublicationOplockWaitForTests.Value = TimeSpan.FromSeconds(30);
        WindowsNativeEpochFiles.FixtureFactoryForTests.Value = () => WindowsNativeEpochFiles.CreateSuppliedPrivateFixture(Path.Combine(root, "OpenBlade.NativeEpochFixture-" + Guid.NewGuid().ToString("N")), sid);
    }
    public void Dispose()
    {
        WindowsNativeEpochFiles.PublicationOplockWaitForTests.Value = null;
        WindowsNativeEpochFiles.FixtureFactoryForTests.Value = null;
        fixtures.Dispose();
        if (ownedRoot is null) { return; }
        // Fixture views a test did not dispose still pin directories until finalized.
        GC.Collect();
        GC.WaitForPendingFinalizers();
        try { Directory.Delete(ownedRoot, recursive: true); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
    }
}
