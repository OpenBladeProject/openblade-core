using System.Buffers.Binary;
using System.Text.Json;
using OpenBlade.NativeInventoryTool;

namespace OpenBlade.Deployment.Tests;

// The build tool behind build/Publish-NativePackage.ps1. The images and bundles are inert bytes.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class NativeInventoryToolTests : IDisposable
{
    private const string ProductVersion = "65535.1.2.3";
    private const string ServiceName = "openblade-windows-service-candidate.exe";
    private const string AgentName = "openblade-windows-agent-candidate.exe";
    private const string InventoryName = "OpenBlade.WindowsNativeRoleInventory.bin";
    private static readonly string Source = new('a', 40);
    private static readonly byte[] Service = WindowsNativeEpochTests.Image("service");
    private static readonly byte[] Agent = WindowsNativeEpochTests.Image("agent", marker: 2);

    // The bundle builder supplies its own managed Setup, "abc", and one attached prerequisite.
    private static readonly Dictionary<string, byte[]> Managed = new()
    {
        ["OpenBlade.Service.exe"] = "managed service"u8.ToArray(),
        ["OpenBlade.Service.dll"] = "library"u8.ToArray(),
        ["OpenBlade.Service.deps.json"] = "{}"u8.ToArray(),
        ["OpenBlade.Service.runtimeconfig.json"] = "{ }"u8.ToArray(),
        // Equal files share one copy in the cabinet.
        ["OpenBlade.Tray.runtimeconfig.json"] = "{ }"u8.ToArray(),
        ["Notice.txt"] = "notice"u8.ToArray(),
    };

    private readonly string root = Path.Combine(Path.GetTempPath(), "openblade-inventory-tool-" + Guid.NewGuid().ToString("N"));

    public NativeInventoryToolTests()
    {
        Put(Path.Combine(Images, ServiceName), Service);
        Put(Path.Combine(Images, AgentName), Agent);
        Put(Path.Combine(Bundle, "OpenBlade.Setup.exe"), "abc"u8.ToArray());
        foreach (var (name, bytes) in Managed)
        {
            Put(Path.Combine(Bundle, "payload", name), bytes);
        }
    }

    private string Images => Path.Combine(root, "images");
    private string Bundle => Path.Combine(root, "bundle");
    private string Native => Path.Combine(Bundle, "payload", "native");
    private string Installer => Path.Combine(root, "OpenBlade-Setup.exe");

    public void Dispose() => Directory.Delete(root, recursive: true);

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void WritesTheNativeFolderAndReadsItBackFromTheBundle(bool signed)
    {
        JsonElement written = Accept("write", Images);
        BuildInstaller();
        if (signed)
        {
            Put(Installer, WindowsNativeInventoryBurnExtractorTests.WithCertificateTables(File.ReadAllBytes(Installer)));
        }

        JsonElement verified = Accept("verify", Installer);

        Assert.Equal([InventoryName, AgentName, ServiceName],
            Directory.GetFiles(Native).Select(path => Path.GetFileName(path)).Order(StringComparer.Ordinal));
        Assert.Equal(Service, File.ReadAllBytes(Path.Combine(Native, ServiceName)));
        Assert.Equal(Agent, File.ReadAllBytes(Path.Combine(Native, AgentName)));
        Assert.Equal(3, written.GetArrayLength());
        Assert.Equal(2, verified.GetProperty("roles").GetArrayLength());
        foreach (JsonElement role in verified.GetProperty("roles").EnumerateArray())
        {
            JsonElement file = written.EnumerateArray().Single(file => Text(file, "path") == Text(role, "path"));
            Assert.Equal(Text(file, "sha256"), Text(role, "sha256"));
        }

        Assert.Equal(new FileInfo(Installer).Length, verified.GetProperty("size").GetInt64());
        // Setup and the five managed files that carry or steer code.
        Assert.Equal(6, verified.GetProperty("managedFiles").GetInt32());
        long[] sizes = [.. Directory.GetFiles(Bundle, "*", SearchOption.AllDirectories).Select(path => new FileInfo(path).Length), 1];
        Assert.Equal(sizes.Length, Limit(verified, "files in the cabinet"));
        Assert.Equal(sizes.Sum(), Limit(verified, "expanded bytes"));
        Assert.Equal(sizes.Max(), Limit(verified, "bytes of the largest file"));
        Assert.Equal(Math.Max(Service.Length, Agent.Length), Limit(verified, "bytes of the largest role image"));
        Assert.InRange(Limit(verified, "cabinet bytes"), sizes.Sum() - 3, new FileInfo(Installer).Length);
    }

    [Fact]
    public void WriteRefusesAnIncompleteOrLargerRoleSet()
    {
        string agent = Path.Combine(Images, AgentName), guardian = Path.Combine(Images, "openblade-fan-stop-guardian.exe");
        Put(guardian, Service);
        Assert.Contains("do not admit a role for openblade-fan-stop-guardian.exe", Refuse("write", Images), StringComparison.Ordinal);
        File.Delete(guardian);

        Put(agent, Service);
        Assert.Contains("distinct", Refuse("write", Images), StringComparison.Ordinal);
        File.Delete(agent);
        Assert.Contains(AgentName, Refuse("write", Images), StringComparison.Ordinal);
        Assert.False(Path.Exists(Native));
    }

    [Fact]
    public void WriteRefusesANativeFolderFromTheManagedPayload()
    {
        Directory.CreateDirectory(Native);
        Assert.Contains(@"already has payload\native", Refuse("write", Images), StringComparison.Ordinal);
        Assert.Empty(Directory.GetFileSystemEntries(Native));
    }

    [Theory]
    [InlineData(@"payload\native\" + ServiceName, @"does not hold the staged payload\native\" + ServiceName)]
    [InlineData(@"payload\native\" + InventoryName, @"does not hold the staged payload\native\" + InventoryName)]
    [InlineData(@"payload\native\extra.bin", @"does not hold the staged payload\native\extra.bin")]
    [InlineData(@"payload\OpenBlade.Service.exe", "OpenBlade.Service.exe in the bundle differs")]
    [InlineData("OpenBlade.Setup.exe", "OpenBlade.Setup.exe in the bundle differs")]
    [InlineData(@"payload\added.txt", "holds 11 files; 11 were staged")]
    public void VerifyRefusesAStagedFileThatTheBundleDoesNotHold(string file, string expected)
    {
        _ = Accept("write", Images);
        BuildInstaller();
        Put(Path.Combine(Bundle, file), [1, 2, 3]);
        Assert.Contains(expected, Refuse("verify", Installer), StringComparison.Ordinal);
    }

    [Theory]
    [InlineData(@"payload\native\" + AgentName, @"payload\native\" + AgentName + " is in the bundle but was not staged")]
    [InlineData(@"payload\OpenBlade.Service.dll", "OpenBlade.Service.dll in the bundle differs")]
    [InlineData(@"payload\Notice.txt", "holds 11 files; 9 were staged")]
    public void VerifyRefusesABundleFileThatWasNotStaged(string file, string expected)
    {
        _ = Accept("write", Images);
        BuildInstaller();
        File.Delete(Path.Combine(Bundle, file));
        Assert.Contains(expected, Refuse("verify", Installer), StringComparison.Ordinal);
    }

    [Fact]
    public void VerifyRefusesAnImageThatTheBundledInventoryDoesNotName()
    {
        _ = Accept("write", Images);
        BuildInstaller(service: WindowsNativeEpochTests.Image("service", marker: 3));
        Assert.Contains($@"payload\native\{ServiceName} differs from the inventory", Refuse("verify", Installer), StringComparison.Ordinal);
        BuildInstaller(agent: WindowsNativeEpochTests.Image("agent", marker: 3));
        Assert.Contains($@"payload\native\{AgentName} differs from the inventory", Refuse("verify", Installer), StringComparison.Ordinal);
    }

    [Fact]
    public void VerifyRefusesAnotherBuildIdentity()
    {
        _ = Accept("write", Images);
        BuildInstaller();
        Assert.Contains("selected Windows x64 build", Refuse("verify", Installer, source: new string('b', 40)), StringComparison.Ordinal);
        Assert.Contains("identity and version", Refuse("verify", Installer, version: "65535.1.2.4"), StringComparison.Ordinal);
    }

    [Fact]
    public void VerifyNamesTheLimitThatABundleExceeds()
    {
        _ = Accept("write", Images);
        BuildInstaller();
        byte[] bundle = File.ReadAllBytes(Installer);
        byte[] tooLarge = [.. bundle];
        BinaryPrimitives.WriteUInt32LittleEndian(tooLarge.AsSpan(512 + 52), (128 * 1024 * 1024) + 1);
        File.WriteAllBytes(Installer, tooLarge);
        Assert.Contains("refuse this bundle: cabinet bytes: 134217729, at most 134217728.", Refuse("verify", Installer), StringComparison.Ordinal);

        var many = new Dictionary<string, byte[]>(Managed);
        for (int file = 0; file < 508; file++)
        {
            many.Add($"file{file}.txt", [1]);
        }

        BuildInstaller(managed: many);
        Assert.Contains("refuse this bundle: files in the cabinet: 519, at most 512.", Refuse("verify", Installer), StringComparison.Ordinal);

        File.WriteAllBytes(Installer, bundle);
        using (FileStream role = File.OpenWrite(Path.Combine(Native, AgentName)))
        {
            role.SetLength((64 * 1024 * 1024) + 1);
        }

        Assert.Contains("refuse this bundle: bytes of the largest role image: 67108865, at most 67108864.", Refuse("verify", Installer), StringComparison.Ordinal);
    }

    [Fact]
    public void EveryLimitIsTheOneThatTheExtractorApplies()
    {
        _ = Accept("write", Images);
        BuildInstaller();
        using FileStream bundle = File.OpenRead(Installer);
        Assert.Equal(
            [("cabinet bytes", 128L << 20), ("files in the cabinet", 512), ("expanded bytes", 256L << 20),
                ("bytes of the largest file", 128L << 20), ("bytes of the largest role image", 64L << 20)],
            BundleLimits.Measure(bundle, Bundle).Select(limit => (limit.Name, limit.Maximum)));

        BundleLimits.Require([new("one", 5, 5)]);
        var failure = Assert.Throws<InvalidDataException>(() => BundleLimits.Require([new("one", 6, 5), new("two", 5, 5), new("three", 9, 1)]));
        Assert.Contains("one: 6, at most 5; three: 9, at most 1.", failure.Message, StringComparison.Ordinal);
    }

    [Theory]
    [InlineData("")]
    [InlineData("write images bundle source")]
    [InlineData("write images bundle source one")]
    [InlineData("sign images bundle source 1.2.3.4")]
    public void AnyOtherCommandIsRefused(string command)
    {
        using var error = new StringWriter();
        Assert.Equal(1, NativeInventoryToolApplication.Run(command.Split(' '), TextWriter.Null, error));
        Assert.StartsWith("Usage: write", error.ToString(), StringComparison.Ordinal);
    }

    [Fact]
    public void AFileThatIsNoBundleIsRefused()
    {
        _ = Accept("write", Images);
        Put(Installer, Service);
        Assert.Contains("not a Burn bundle", Refuse("verify", Installer), StringComparison.Ordinal);
        Put(Installer, [1, 2, 3]);
        Assert.NotEmpty(Refuse("verify", Installer));
    }

    private void BuildInstaller(byte[]? service = null, byte[]? agent = null, Dictionary<string, byte[]>? managed = null) =>
        Put(Installer, WindowsNativeInventoryBurnExtractorTests.SeparateBundle(
            File.ReadAllBytes(Path.Combine(Native, InventoryName)), service ?? Service, agent ?? Agent, managed ?? Managed));

    private JsonElement Accept(string command, string input)
    {
        using var output = new StringWriter();
        using var error = new StringWriter();
        int exitCode = NativeInventoryToolApplication.Run([command, input, Bundle, Source, ProductVersion], output, error);
        Assert.True(exitCode == 0, error.ToString());
        return JsonDocument.Parse(output.ToString()).RootElement;
    }

    private string Refuse(string command, string input, string? source = null, string version = ProductVersion)
    {
        using var output = new StringWriter();
        using var error = new StringWriter();
        Assert.Equal(1, NativeInventoryToolApplication.Run([command, input, Bundle, source ?? Source, version], output, error));
        Assert.Empty(output.ToString());
        return error.ToString();
    }

    private static void Put(string path, byte[] bytes)
    {
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        File.WriteAllBytes(path, bytes);
    }

    private static string? Text(JsonElement element, string name) => element.GetProperty(name).GetString();

    private static long Limit(JsonElement verified, string name) => verified.GetProperty("limits").EnumerateArray()
        .Single(limit => Text(limit, "name") == name).GetProperty("actual").GetInt64();
}
