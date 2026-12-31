using System.Buffers.Binary;
using System.Runtime.Versioning;
using System.Text;
using OpenBlade.NativeCustody;
using TestReleaseKey = OpenBlade.Deployment.Tests.NativeReleasePackageTests.TestReleaseKey;

namespace OpenBlade.Deployment.Tests;

// One managed release, signed with a throwaway key: the installer that a user would start, and the Service files that
// Setup would install from it. The images are inert and nothing starts them.
[SupportedOSPlatform("windows")]
internal sealed class TestManagedRelease
{
    internal TestManagedRelease(TestReleaseKey key, string version, long sequence)
    {
        ServiceFiles = new Dictionary<string, byte[]>
        {
            ["OpenBlade.Service.exe"] = "service"u8.ToArray(),
            ["OpenBlade.Service.dll"] = WindowsNativeInventoryBurnExtractorTests.ManagedModule(),
            ["OpenBlade.Service.deps.json"] = "{}"u8.ToArray(),
            ["OpenBlade.Service.runtimeconfig.json"] = Encoding.UTF8.GetBytes($$"""{"fixture":"{{version}}"}"""),
            ["openblade_ffi.dll"] = WindowsNativeEpochTests.Image("service"),
        };
        Bundle = WindowsNativeInventoryBurnExtractorTests.ManagedOnlyBundle(ServiceFiles.Where(file => file.Key != "OpenBlade.Service.exe").ToDictionary(),
            WindowsNativeInventoryBurnExtractorTests.Registered(version));
        Digest = NativeCanonical.Digest(Bundle);
        Manifest = NativeReleasePackageTests.Manifest(key.Id, Bundle.Length, Digest, version, sequence);
        Signature = key.Sign(Manifest);
    }

    internal IReadOnlyDictionary<string, byte[]> ServiceFiles { get; }
    internal byte[] Bundle { get; }
    internal string Digest { get; }
    internal byte[] Manifest { get; }
    internal byte[] Signature { get; }

    internal byte[] Installer => WithTrailer(Signature);

    internal byte[] WithTrailer(byte[] signature)
    {
        byte[] footer = new byte[InstallerTrailer.FooterBytes];
        BinaryPrimitives.WriteInt64LittleEndian(footer, Bundle.Length);
        BinaryPrimitives.WriteInt32LittleEndian(footer.AsSpan(8), Manifest.Length);
        BinaryPrimitives.WriteInt32LittleEndian(footer.AsSpan(12), InstallerTrailer.FormatVersion);
        InstallerTrailer.Magic.CopyTo(footer.AsSpan(16));
        return [.. Bundle, .. Manifest, .. signature, .. footer];
    }

    // The files that Setup installs, in a folder that custody accepts.
    internal WindowsNativeEpochFiles Installed()
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        foreach (var (name, bytes) in ServiceFiles) { File.WriteAllBytes(Path.Combine(files.Root, name), bytes); }
        return files;
    }
}
