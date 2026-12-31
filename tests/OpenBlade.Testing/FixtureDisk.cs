using System.Runtime.CompilerServices;
using System.Runtime.Versioning;
using OpenBlade.NativeCustody;

namespace OpenBlade.Testing;

// The store waits for the disk after every record. A test makes hundreds of
// them in a private folder that it deletes again, and a hosted runner's disk can
// take 5 ms for each, so the fixtures of a test host leave that wait out.
// NativeStoreDiskTests keeps the real wait and shows which files ask for it.
//
// A busy host's disk can also take longer for one rename than the product
// allows, which fails a test of something else. The oplock tests, whose holders
// never let go, keep the product's bound (HeldOpen).
[SupportedOSPlatform("windows")]
internal static class FixtureDisk
{
#pragma warning disable CA2255 // It must run before the assembly's first test creates a fixture.
    [ModuleInitializer]
#pragma warning restore CA2255
    internal static void Initialize()
    {
        WindowsNativeEpochFiles.FixturesSkipTheDiskForTests = true;
        WindowsNativeEpochFiles.HostPublicationWaitForTests = TimeSpan.FromSeconds(30);
    }
}
