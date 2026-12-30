using System.Text.Encodings.Web;
using System.Text.Json;
using OpenBlade.NativeCustody;
using OpenBlade.NativeInventoryTool;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// One whole package, made as the build makes it and taken as Setup takes it: the
// inventory tool writes and verifies the native folder of a bundle, the production
// extractor reads its roles, and the custody publishes an epoch.
// native-package-built-v1.json holds the files of one such epoch, and
// tools/openblade-windows-host native_package/built_package_tests.rs reads them
// with the Rust reader. The signature and the public key in it are recorded, so
// every other byte must be made again exactly. The images are inert; nothing starts.
// After a deliberate change, set OPENBLADE_REGENERATE_NATIVE_BUILT_PACKAGE to
// tools/openblade-windows-host/tests/data and run this test.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class NativeBuiltPackageTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();

    private const string VectorsFile = "native-package-built-v1.json";
    private const string RegenerateVariable = "OPENBLADE_REGENERATE_NATIVE_BUILT_PACKAGE";
    private const string ProductVersion = "65535.1.2.3";
    private const string Request = "aaaaaaaa-bbbb-cccc-dddd-000000000046";
    private const string ServiceEntry = "app/OpenBlade.Service.exe", AgentEntry = "app/OpenBlade.SessionAgent.exe";

    // The files of an epoch that a reader takes, apart from the two records that name the run.
    private static readonly string[] Repeatable =
        ["release.json", "release.sig", "verification.bin", "package.bin", "roles.bin", "package.exe", ServiceEntry, AgentEntry];
    private static readonly string[] Records = ["origin.bin", "Committed.bin"];
    private static readonly string Source = new('a', 40);

    private readonly string root = Path.Combine(Path.GetTempPath(), "openblade-built-package-" + Guid.NewGuid().ToString("N"));

    public void Dispose()
    {
        fixtures.Dispose();
        if (Directory.Exists(root)) { Directory.Delete(root, recursive: true); }
    }

    [Fact]
    public async Task ABuiltPackageIsTakenIntoCustodyAsTheRustReaderReadsIt()
    {
        byte[] installer = BuildVerifiedInstaller(root, ProductVersion);
        string? regenerate = Environment.GetEnvironmentVariable(RegenerateVariable);
        Dictionary<string, byte[]>? recorded = string.IsNullOrEmpty(regenerate) ? ReadRecorded() : null;
        var (manifest, signature, projection) = recorded is null
            ? Sign(installer)
            : (recorded["release.json"], recorded["release.sig"], recorded["verification.bin"]);
        // The recorded signature covers this installer, so a changed byte is named here and not as a refused signature.
        if (recorded is not null) { Assert.Equal(recorded["package.exe"], installer); }

        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.OpenSigned(files, installer, manifest, signature,
            NativeLocalDevEnrollment.FromProtectedProjection(projection));
        var published = Publish(files, package);

        // What Setup reads back under the retained key is this epoch.
        using (var selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(
            LocalDevNativePackageTrust.Default, files.RetainFixtureView(), default))
        {
            Assert.Equal(NativeEpochPhase.Committed, selection!.Record.Phase);
        }

        if (recorded is null)
        {
            Record(Path.Combine(regenerate!, VectorsFile), published);
            return;
        }

        RequireRecorded(recorded, published);
    }

    // Commits the package in the store and returns the files of its epoch.
    internal static Dictionary<string, byte[]> Publish(WindowsNativeEpochFiles files, WindowsNativePackage package)
    {
        string directory;
        using (var epoch = WindowsNativeEpochTransaction.Begin(files, package, Guid.Parse(Request)))
        {
            epoch.CommitAfterBoundReadiness(new string('e', 64));
            directory = epoch.GenerationDirectory;
        }
        var published = Repeatable.Concat(Records).ToDictionary(name => name, name => File.ReadAllBytes(Path.Combine(directory, name)));
        Assert.Equal(published["Committed.bin"], files.ReadCurrent());
        Assert.Equal(["OpenBlade.Service.exe", "OpenBlade.SessionAgent.exe"],
            Directory.EnumerateFileSystemEntries(Path.Combine(directory, "app")).Select(Path.GetFileName).Order(StringComparer.Ordinal));
        return published;
    }

    internal static void RequireRecorded(IReadOnlyDictionary<string, byte[]> recorded, IReadOnlyDictionary<string, byte[]> published)
    {
        foreach (string name in Repeatable) { Assert.Equal(recorded[name], published[name]); }
        foreach (string name in Records)
        {
            // Only the epoch's random id and the owner process differ from run to run.
            var expected = NativeEpochRecord.Parse(recorded[name]);
            var actual = NativeEpochRecord.Parse(published[name]);
            Assert.Equal(expected, actual with { Epoch = expected.Epoch, Owner = expected.Owner });
        }
    }

    // The build's two commands around a bundle that holds what the tool wrote.
    // `version` is the one the build registers in the installer.
    internal static byte[] BuildVerifiedInstaller(string root, string version, char nonce = 'b')
    {
        string images = Path.Combine(root, "images"), bundle = Path.Combine(root, "bundle");
        var paths = WindowsNativePayloadPaths.Separate;
        var managed = new Dictionary<string, byte[]>
        {
            ["OpenBlade.Service.exe"] = "managed service"u8.ToArray(),
            ["OpenBlade.Service.dll"] = "library"u8.ToArray(),
            ["OpenBlade.Service.deps.json"] = "{}"u8.ToArray(),
            ["OpenBlade.Service.runtimeconfig.json"] = "{ }"u8.ToArray(),
        };
        Put(Path.Combine(images, WindowsNativeRoleInventory.FileName(WindowsNativeRole.Service)),
            WindowsNativeEpochTests.Image("service", nonce, schema: 2));
        Put(Path.Combine(images, WindowsNativeRoleInventory.FileName(WindowsNativeRole.SessionAgent)),
            WindowsNativeEpochTests.Image("agent", nonce, marker: 2, schema: 2));
        Put(Path.Combine(bundle, "OpenBlade.Setup.exe"), "abc"u8.ToArray());
        foreach (var (name, bytes) in managed) { Put(Path.Combine(bundle, "payload", name), bytes); }
        Tool("write", images, bundle, version);

        byte[] Staged(string path) => File.ReadAllBytes(Path.Combine(bundle, path));
        byte[] installer = WindowsNativeInventoryBurnExtractorTests.SeparateBundle(Staged(paths.Inventory),
            Staged(paths.Role(WindowsNativeRole.Service)), Staged(paths.Role(WindowsNativeRole.SessionAgent)), managed,
            WindowsNativeInventoryBurnExtractorTests.Registered(version));
        string file = Path.Combine(root, "OpenBlade-Setup.exe");
        Put(file, installer);
        Tool("verify", file, bundle, version);
        return installer;
    }

    private static void Tool(string command, string input, string bundle, string version)
    {
        using var error = new StringWriter();
        Assert.True(NativeInventoryToolApplication.Run([command, input, bundle, Source, version], TextWriter.Null, error) == 0,
            error.ToString());
    }

    // A new public test key and its signature, for a new recording only.
    private static (byte[] Manifest, byte[] Signature, byte[] Projection) Sign(byte[] installer)
    {
        using var release = OpenBladeSignedReleaseVerifierTests.TestRelease.CreateWithInstallerBytes(installer, Source, ProductVersion);
        var verified = OpenBladeSignedReleaseVerifier.Verify(release.ManifestBytes, release.SignatureBytes, release.Policy);
        using var enrollment = NativeLocalDevEnrollment.ForAlgorithmTests(verified.Manifest.InstallationId, release.Policy);
        return (release.ManifestBytes, release.SignatureBytes, enrollment.Projection);
    }

    private static Dictionary<string, byte[]> ReadRecorded()
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, VectorsFile)));
        return vector.RootElement.GetProperty("files").EnumerateObject()
            .ToDictionary(file => file.Name, file => file.Value.GetBytesFromBase64());
    }

    private static void Record(string path, Dictionary<string, byte[]> files) => File.WriteAllText(path, JsonSerializer.Serialize(new
    {
        note = "The files of one epoch that the managed custody published from a package the inventory tool made. "
            + "Inert PE32+ images, a public test key. Recorded by NativeBuiltPackageTests.",
        files = files.ToDictionary(file => file.Key, file => Convert.ToBase64String(file.Value)),
    }, new JsonSerializerOptions { WriteIndented = true, NewLine = "\n", Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping }) + "\n");

    private static void Put(string path, byte[] bytes)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        File.WriteAllBytes(path, bytes);
    }
}
