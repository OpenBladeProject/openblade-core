using System.Security.Cryptography;
using System.Xml.Linq;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// Bundles that carry the native and the managed images together. The extractor tests cover the
// shared layouts, which stay readable.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class WindowsNativePayloadPathsTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    private const string Version = "65535.1.2.3";
    private const string ServicePath = @"payload\native\openblade-windows-service-candidate.exe";
    private const string AgentPath = @"payload\native\openblade-windows-agent-candidate.exe";
    private const string InventoryPath = @"payload\native\OpenBlade.WindowsNativeRoleInventory.bin";
    private const string Extra = "Extra.dll";
    private const string LayoutRule = @"payload\native selects the separate native layout";
    private static readonly XNamespace Burn = "http://wixtoolset.org/schemas/v4/2008/Burn";

    // Managed files take the payload IDs Managed0, Managed1, ... in this order.
    private static readonly Dictionary<string, byte[]> Managed = new()
    {
        [Extra] = [1],
        ["OpenBlade.Service.exe"] = [2],
        ["OpenBlade.SessionAgent.exe"] = [3],
        ["OpenBlade.FanStop.Guardian.exe"] = [4],
        ["OpenBlade.Service.dll"] = [5],
        ["OpenBlade.Service.deps.json"] = [6],
        ["OpenBlade.Service.runtimeconfig.json"] = [7],
    };

    [Fact]
    public void PathsAreFixedForEachLayout()
    {
        Assert.Equal((InventoryPath, ServicePath, AgentPath), Paths(WindowsNativePayloadPaths.Separate));
        Assert.Equal((@"payload\OpenBlade.WindowsNativeRoleInventory.bin", @"payload\OpenBlade.Service.exe",
            @"payload\OpenBlade.SessionAgent.exe"), Paths(WindowsNativePayloadPaths.SharedAuthored));
        Assert.Equal((@"payload\OpenBlade.WindowsNativeRoleInventory.bin",
            @"payload\openblade-windows-service-candidate.exe", @"payload\openblade-windows-agent-candidate.exe"),
            Paths(WindowsNativePayloadPaths.SharedFixture));

        static (string, string, string) Paths(WindowsNativePayloadPaths paths) => (paths.Inventory,
            paths.Role(WindowsNativeRole.Service), paths.Role(WindowsNativeRole.SessionAgent));
    }

    [Fact]
    public void OneBundleCarriesBothBackendsUnderTheirOwnNames()
    {
        byte[] bundle = Separate();
        var roles = ReadRoles(bundle);

        Assert.Equal((ServicePath, Sha256("service"u8)), (roles.Service.PayloadPath, roles.Service.Sha256));
        Assert.Equal((AgentPath, Sha256("agent"u8)), (roles.SessionAgent.PayloadPath, roles.SessionAgent.Sha256));
        Assert.Equal(WindowsNativeInventoryBurnExtractorTests.Resource(), roles.Resource.AsSpan().ToArray());

        // The managed closure is the whole managed payload with the bytes of the managed images.
        var expected = Managed.Append(new("OpenBlade.Setup.exe", "abc"u8.ToArray()))
            .Select(file => (file.Key, Convert.ToHexStringLower(SHA512.HashData(file.Value))))
            .OrderBy(file => file.Key, StringComparer.Ordinal);
        Assert.Equal(expected, ReadManaged(bundle).Select(file => (file.Path, file.Sha512)));
    }

    [Fact]
    [System.Runtime.Versioning.SupportedOSPlatform("windows")]
    public async Task PackageReaderTakesItsRolesFromTheSeparateFolder()
    {
        byte[] service = WindowsNativeEpochTests.Image("service"), agent = WindowsNativeEpochTests.Image("agent", marker: 2);
        var build = new WindowsNativeBuildIdentity(new string('a', 40), System.Version.Parse(Version));
        byte[] inventory = [.. WindowsNativeRoleInventory.CreateResource(build,
            file => [.. file == WindowsNativeRoleInventory.FileName(WindowsNativeRole.Service) ? service : agent])];
        byte[] bundle = WindowsNativeInventoryBurnExtractorTests.SeparateBundle(inventory, service, agent, Managed);
        using var signed = OpenBladeSignedReleaseVerifierTests.TestRelease.CreateWithInstallerBytes(bundle, build.SourceRevision);
        var release = OpenBladeSignedReleaseVerifier.Verify(signed.ManifestBytes, signed.SignatureBytes, signed.Policy);
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string path = Path.Combine(files.Root, "package.exe");
        File.WriteAllBytes(path, bundle);

        using var package = await WindowsNativePackage.OpenLocalDevAsync(files.OpenFile(path), files, signed.ManifestBytes,
            signed.SignatureBytes, NativeLocalDevEnrollment.ForAlgorithmTests(release.Manifest.InstallationId, signed.Policy),
            CancellationToken.None);

        Assert.Equal(service, package.ServiceImage.AsSpan().ToArray());
        Assert.Equal(agent, package.AgentImage.AsSpan().ToArray());
        Assert.Equal(inventory, package.Inventory);

        // Setup leaves this folder out, which the offline candidate receipt has to know.
        string proofPath = Path.Combine(files.Root, OpenBladeReleaseManifestCodec.InstallerFileName);
        File.WriteAllBytes(proofPath, bundle);
        var proof = await WindowsNativePackageRoleProof.ReadFixtureAsync(proofPath, signed.ManifestBytes,
            signed.SignatureBytes, signed.Policy,
            new(release.Manifest.InstallerSha256, build), WindowsNativeBurnProfile.AuthoredOpenBlade);
        Assert.True(proof.KeepsRolesInNativeFolder);
    }

    [Fact]
    public void FixtureProfileReadsTheSeparateFolder()
    {
        byte[] bundle = WindowsNativeInventoryBurnExtractorTests.SeparateFixtureBundle();
        Assert.Equal(InventoryPath, ReadInventory(bundle).FilePath);
        var roles = ReadRoles(bundle, WindowsNativeBurnProfile.SinglePackageFixture);
        Assert.Equal((ServicePath, AgentPath), (roles.Service.PayloadPath, roles.SessionAgent.PayloadPath));

        byte[] mixed = WindowsNativeInventoryBurnExtractorTests.SeparateFixtureBundle(root => Payload(root, "Agent")
            .SetAttributeValue("FilePath", WindowsNativePayloadPaths.SharedFixture.Role(WindowsNativeRole.SessionAgent)));
        foreach (var failure in new[]
        {
            Assert.Throws<InvalidDataException>(() => ReadInventory(mixed)),
            Assert.Throws<InvalidDataException>(() => ReadRoles(mixed, WindowsNativeBurnProfile.SinglePackageFixture)),
        })
        {
            Assert.Contains("canonical and unique", failure.Message, StringComparison.Ordinal);
            Assert.Contains(LayoutRule, failure.Message, StringComparison.Ordinal);
        }
    }

    [Theory]
    // Missing.
    [InlineData("Service", @"payload\Other.exe", "and both native roles")]
    [InlineData("Agent", @"payload\Other.exe", "and both native roles")]
    [InlineData("Inventory", @"payload\Other.bin", "no native role inventory")]
    // At a shared or otherwise wrong path.
    [InlineData("Inventory", @"payload\OpenBlade.WindowsNativeRoleInventory.bin", "canonical and unique")]
    [InlineData("Service", @"payload\openblade-windows-service-candidate.exe", "canonical and unique")]
    [InlineData("Service", @"payload\NATIVE\openblade-windows-service-candidate.exe", "canonical and unique")]
    [InlineData("Agent", @"payload\native\nested\openblade-windows-agent-candidate.exe", "canonical and unique")]
    [InlineData("Service", @"payload\native\OpenBlade.Service.exe", "unexpected file")]
    // Extra.
    [InlineData("Managed0", @"payload\native\Extra.dll", "unexpected file")]
    [InlineData("Managed0", @"payload\Native\Extra.dll", "unexpected file")]
    [InlineData("Managed0", @"payload\native\openblade-fan-stop-guardian.exe", "unexpected file")]
    [InlineData("Managed0", @"payload\native", "unexpected file")]
    [InlineData("Managed0", @"payload\NATIVE", "unexpected file")]
    [InlineData("UX1", @"payload\native\Extra.dll", "UX payload mapping")]
    // Duplicate.
    [InlineData("Managed0", @"payload\openblade-windows-agent-candidate.exe", "canonical and unique")]
    [InlineData("Managed0", @"payload\copy\OpenBlade.WindowsNativeRoleInventory.bin", "canonical and unique")]
    public void RefusesANativeFolderThatIsNotExact(string id, string path, string diagnostic)
    {
        string message = RefusalAfterMoving(id, path);
        Assert.Contains(diagnostic, message, StringComparison.Ordinal);
        // The author learns which layout was selected and what it needs.
        Assert.Contains(LayoutRule, message, StringComparison.Ordinal);
    }

    [Theory]
    // Escaping or not a plain relative path.
    [InlineData("Service", @"payload\native\..\openblade-windows-service-candidate.exe")]
    [InlineData("Service", @"..\payload\native\openblade-windows-service-candidate.exe")]
    [InlineData("Service", @"C:\payload\native\openblade-windows-service-candidate.exe")]
    [InlineData("Service", @"\payload\native\openblade-windows-service-candidate.exe")]
    [InlineData("Service", "payload/native/openblade-windows-service-candidate.exe")]
    // Another spelling of the payload root or of a declared path.
    [InlineData("Managed0", @"PAYLOAD\Extra.dll")]
    [InlineData("Managed0", @"payload\native\OPENBLADE-WINDOWS-SERVICE-CANDIDATE.exe")]
    public void RefusesAnInvalidOrAliasedPath(string id, string path) =>
        Assert.Contains("invalid or aliased", RefusalAfterMoving(id, path), StringComparison.Ordinal);

    [Fact]
    public void RefusesAnInventoryVersionThatProductionDoesNotAdmit()
    {
        byte[] three = [.. WindowsNativeInventoryBurnExtractorTests.Resource(), .. SHA256.HashData("guardian"u8)];
        three[three.AsSpan().IndexOf("v1"u8) + 1] = (byte)'2';
        byte[] bundle = WindowsNativeInventoryBurnExtractorTests.SeparateBundle(
            three, "service"u8.ToArray(), "agent"u8.ToArray(), Managed);

        var failure = Assert.Throws<InvalidDataException>(() => ReadRoles(bundle));
        Assert.Contains("size of the admitted version", failure.Message, StringComparison.Ordinal);
        Assert.Throws<InvalidDataException>(() => ReadManaged(bundle));
    }

    [Fact]
    public void OneFileInTheFolderNeverFallsBackToTheSharedLayout()
    {
        var files = new Dictionary<string, byte[]>
        {
            ["OpenBlade.Service.dll"] = [5],
            ["OpenBlade.Service.deps.json"] = [6],
            ["OpenBlade.Service.runtimeconfig.json"] = [7],
        };
        byte[] resource = WindowsNativeInventoryBurnExtractorTests.Resource();
        Assert.Equal(@"payload\OpenBlade.Service.exe", ReadRoles(
            WindowsNativeInventoryBurnExtractorTests.SharedBundle(resource, files)).Service.PayloadPath);
        Assert.NotEmpty(ReadManaged(WindowsNativeInventoryBurnExtractorTests.ManagedOnlyBundle(files)));

        files[@"native\openblade-windows-service-candidate.exe"] = [8];
        byte[] mixed = WindowsNativeInventoryBurnExtractorTests.SharedBundle(resource, files);
        Assert.Contains(LayoutRule, Assert.Throws<InvalidDataException>(() => ReadRoles(mixed)).Message, StringComparison.Ordinal);
        Assert.Throws<InvalidDataException>(() => ReadManaged(mixed));
        Assert.Throws<InvalidDataException>(() =>
            ReadManaged(WindowsNativeInventoryBurnExtractorTests.ManagedOnlyBundle(files)));
    }

    [Fact]
    public void AFolderThatOnlyStartsWithTheNameStaysManaged()
    {
        byte[] bundle = Separate(root =>
            Payload(root, "Managed0").SetAttributeValue("FilePath", @"payload\native-tools\Extra.dll"));

        Assert.Contains(ReadManaged(bundle), file => file.Path == @"native-tools\Extra.dll");
        Assert.Equal(ServicePath, ReadRoles(bundle).Service.PayloadPath);
    }

    private static byte[] Separate(Action<XElement>? editManifest = null) =>
        WindowsNativeInventoryBurnExtractorTests.SeparateBundle(WindowsNativeInventoryBurnExtractorTests.Resource(),
            "service"u8.ToArray(), "agent"u8.ToArray(), Managed, editManifest);

    private static string RefusalAfterMoving(string id, string path)
    {
        byte[] bundle = Separate(root => Payload(root, id).SetAttributeValue("FilePath", path));
        // The managed closure of the same bundle is not usable on its own.
        Assert.Throws<InvalidDataException>(() => ReadManaged(bundle));
        return Assert.Throws<InvalidDataException>(() => ReadRoles(bundle)).Message;
    }

    private static XElement Payload(XElement root, string id) =>
        root.Descendants(Burn + "Payload").Single(element => (string?)element.Attribute("Id") == id);

    private static WindowsNativeInventoryEntry ReadInventory(byte[] bundle)
    {
        using var snapshot = new MemoryStream(bundle, writable: false);
        return Assert.Single(WindowsNativeInventoryBurnExtractor.Extract(snapshot, default));
    }

    private static WindowsNativeInventoryBurnExtractor.RoleExtraction ReadRoles(byte[] bundle,
        WindowsNativeBurnProfile profile = WindowsNativeBurnProfile.AuthoredOpenBlade)
    {
        using var snapshot = new MemoryStream(bundle, writable: false);
        return WindowsNativeInventoryBurnExtractor.ExtractRoles(snapshot, profile, Version, default);
    }

    private static IEnumerable<WindowsNativeInventoryBurnExtractor.ManagedDeclaration> ReadManaged(byte[] bundle)
    {
        using var snapshot = new MemoryStream(bundle, writable: false);
        return WindowsNativeInventoryBurnExtractor.ReadManagedDeclarations(snapshot, Version, default);
    }

    private static string Sha256(ReadOnlySpan<byte> bytes) => Convert.ToHexStringLower(SHA256.HashData(bytes));
}
