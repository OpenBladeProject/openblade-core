using System.Buffers.Binary;
using System.Runtime.Versioning;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// This exact-name class is an offline allowlist: algorithmic crypto, inert PE/CAB
// bytes, and private current-token filesystem only. No product/child/IPC/SCM calls.
[SupportedOSPlatform("windows")]
public sealed class WindowsNativeEpochTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    private const string Features = "installed-service-candidate,native-agent-entry-compile-check,startup-custody-v1";

    private static string AgentCapabilities(bool battery, bool display, bool brightness, bool hdr, bool refresh = false, bool color = false, bool profile = false)
    {
        string[] markers = [.. new (bool Selected, string Marker)[]
        {
            (battery, "agent-battery-report-v1"),
            (display, "session-display-query-partial-v1"),
            (brightness, "session-display-brightness-write-partial-v1"),
            (hdr, "session-display-hdr-write-partial-v1"),
            (refresh, "session-display-refresh-write-partial-v1"),
            (color, "session-display-color-write-partial-v1"),
            (profile, "session-display-profile-apply-partial-v1"),
        }.Where(entry => entry.Selected).Select(entry => entry.Marker)];
        return markers.Length == 0 ? "none" : string.Join(',', markers);
    }

    internal static byte[] Image(string role, char nonce = 'b', byte marker = 1, int schema = 1, string? capabilities = null, bool mailbox = false, string? sourceRevision = null, bool mutation = false, bool fan = false, bool battery = false, bool temporary = false, bool agentBattery = false, bool agentDisplay = false, bool agentWrite = false, bool agentHdr = false, bool agentRefresh = false, bool agentColor = false, string[]? imports = null, bool agentProfile = false, bool agentGpu = false, string? features = null)
    {
        byte[] bytes = new byte[imports is null ? 0xA00 : 0xC00];
        void U16(int n, ushort v) => BinaryPrimitives.WriteUInt16LittleEndian(bytes.AsSpan(n), v);
        void U32(int n, uint v) => BinaryPrimitives.WriteUInt32LittleEndian(bytes.AsSpan(n), v);
        "MZ"u8.CopyTo(bytes); U32(60, 0x80); "PE\0\0"u8.CopyTo(bytes.AsSpan(0x80));
        U16(0x84, 0x8664); U16(0x86, 2); U16(0x94, 240); U16(0x96, 2); U16(0x98, 0x20b);
        U32(0x98 + 32, 0x1000); U32(0x98 + 36, 0x200); U32(0x98 + 56, 0x3000); U32(0x98 + 60, 0x400); U32(0x98 + 108, 16);
        U32(0x98 + 120, 0x2000); U32(0x98 + 124, 40);
        string[] fields = [new string(nonce, 64) + "-" + role, role, "x86_64-pc-windows-msvc", sourceRevision ?? new string('a', 40),
            schema == 1 ? Features : battery ? "controller-admission-compile-check,firmware-performance-compile-check,installed-service-candidate,native-agent-entry-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-thermal-mutation-v1,startup-custody-v1" : fan ? "controller-admission-compile-check,firmware-performance-compile-check,installed-service-candidate,native-agent-entry-compile-check,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-thermal-mutation-v1,startup-custody-v1" : mutation ? "controller-admission-compile-check,firmware-performance-compile-check,installed-service-candidate,native-agent-entry-compile-check,service-hardware-compile-check,service-mailbox-observation-v1,service-thermal-mutation-v1,startup-custody-v1" : mailbox ? "firmware-performance-compile-check,installed-service-candidate,native-agent-entry-compile-check,service-hardware-compile-check,service-mailbox-observation-v1,startup-custody-v1"
                : "installed-service-candidate,native-agent-entry-compile-check,service-metadata-only-v1,startup-custody-v1",
            "rustc 1.99.1 (inert test data)", "debug"];
        if (temporary) { fields[4] = "controller-admission-compile-check,firmware-performance-compile-check,installed-service-candidate,native-agent-entry-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1"; }
        if (features is not null) { fields[4] = features; }
        if (agentGpu) { fields[4] = "agent-gpu-v1," + fields[4]; }
        if (agentRefresh) { fields[4] = "agent-display-refresh-write-v1," + fields[4]; }
        if (agentDisplay) { fields[4] = "agent-display-query-v1," + fields[4]; }
        if (agentProfile) { fields[4] = "agent-display-profile-apply-v1," + fields[4]; }
        if (agentHdr) { fields[4] = "agent-display-hdr-write-v1," + fields[4]; }
        if (agentColor) { fields[4] = "agent-display-color-write-v1," + fields[4]; }
        if (agentWrite) { fields[4] = "agent-display-brightness-write-v1," + fields[4]; }
        if (agentBattery) { fields[4] = "agent-battery-report-v1," + fields[4]; }
        if (role == "agent" && (agentDisplay || agentWrite || agentHdr || agentRefresh || agentColor || agentProfile) && capabilities is null)
        { capabilities = AgentCapabilities(agentBattery, display: true, agentWrite, agentHdr, agentRefresh, agentColor, agentProfile); }
        byte[] metadata = NativeCanonical.Lines($"OpenBlade.NativeArtifact.v{schema}", schema == 1 ? fields
            : [.. fields, capabilities ?? (role == "service" ? temporary ? "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1" : battery ? "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1" : fan ? "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2" : mutation ? "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1" : mailbox ? "private-service-custody-v1,service-mailbox-observation-v1" : "private-service-custody-v1,service-metadata-only-v1" : agentBattery ? "agent-battery-report-v1" : "none")]);
        int section = 0x98 + 240;
        ".obid"u8.CopyTo(bytes.AsSpan(section)); U32(section + 8, (uint)metadata.Length); U32(section + 12, 0x1000); U32(section + 16, 0x400); U32(section + 20, 0x400); U32(section + 36, 0x40000040);
        ".idata"u8.CopyTo(bytes.AsSpan(section + 40)); U32(section + 48, imports is null ? 0x200u : 0x400u); U32(section + 52, 0x2000); U32(section + 56, imports is null ? 0x200u : 0x400u); U32(section + 60, 0x800); U32(section + 76, 0x40000040);
        metadata.CopyTo(bytes, 0x400); bytes[^1] = marker;
        if (imports is null) { U32(0x800 + 12, 0x2040); "KERNEL32.dll\0"u8.CopyTo(bytes.AsSpan(0x840)); }
        else
        {
            // One descriptor per name, the terminator, then the names.
            int name = 0x800 + 20 * (imports.Length + 1);
            for (int i = 0; i < imports.Length; i++)
            {
                U32(0x800 + 20 * i + 12, (uint)(0x2000 + name - 0x800));
                name += Encoding.ASCII.GetBytes(imports[i] + "\0", bytes.AsSpan(name));
            }
            U32(0x98 + 124, (uint)(20 * (imports.Length + 1)));
        }
        return bytes;
    }

    internal static void SeedRoot(WindowsNativeEpochFiles files)
    {
        if (!File.Exists(Path.Combine(files.Root, "root.bin")))
        {
            files.Publish(Path.Combine(files.Root, "root.bin"), NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent"));
            Directory.CreateDirectory(Path.Combine(files.Root, "owner"));
            if (!File.Exists(Path.Combine(files.Root, "owner", "writer.lock"))) { File.WriteAllBytes(Path.Combine(files.Root, "owner", "writer.lock"), []); }
        }
    }

    internal static Task<WindowsNativePackage> Package(WindowsNativeEpochFiles files, char nonce = 'b', byte marker = 1, int schema = 1, bool mailbox = false, string? sourceRevision = null, bool mutation = false, long? sequence = null) =>
        Package(files, Image("service", nonce, marker, schema, mailbox: mailbox, sourceRevision: sourceRevision, mutation: mutation),
            Image("agent", nonce, 2, schema, mailbox: mailbox, sourceRevision: sourceRevision, mutation: mutation), sourceRevision, sequence);

    internal static Task<WindowsNativePackage> Package(WindowsNativeEpochFiles files, byte[] service, byte[] agent, string? sourceRevision = null, long? sequence = null) =>
        Open(files, WindowsNativeInventoryBurnExtractorTests.NativeEpochBundle(service, agent, sourceRevision), sourceRevision, sequence);

    // Each package is newer than those made before it, unless a test says otherwise.
    private static long lastSequence;
    internal static long NextSequence() => Interlocked.Increment(ref lastSequence);

    internal static async Task<WindowsNativePackage> Open(WindowsNativeEpochFiles files, byte[] bytes, string? sourceRevision = null, long? sequence = null)
    {
        using var signed = OpenBladeSignedReleaseVerifierTests.TestRelease.CreateWithInstallerBytes(bytes, sourceRevision ?? new string('a', 40),
            sequence: sequence ?? NextSequence());
        var release = OpenBladeSignedReleaseVerifier.Verify(signed.ManifestBytes, signed.SignatureBytes, signed.Policy);
        return await OpenSigned(files, bytes, signed.ManifestBytes, signed.SignatureBytes,
            NativeLocalDevEnrollment.ForAlgorithmTests(release.Manifest.InstallationId, signed.Policy));
    }

    // Holds the installer as a file of its own, as Setup does, and opens it with the given release.
    internal static Task<WindowsNativePackage> OpenSigned(WindowsNativeEpochFiles files, byte[] bytes, byte[] manifest,
        byte[] signature, NativeLocalDevEnrollment enrollment)
    {
        SeedRoot(files);
        var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        string path = Path.Combine(source.Root, "package.exe");
        File.WriteAllBytes(path, bytes);
        return WindowsNativePackage.OpenLocalDevAsync(source.OpenFile(path), source, manifest, signature, enrollment, CancellationToken.None);
    }

    [Fact]
    public void CompiledIdentityBindsRoleTargetFeaturesAndFullDigest()
    {
        byte[] bytes = Image("service");
        var artifact = NativeArtifact.Inspect([.. bytes], "service", new string('a', 40));
        Assert.EndsWith("-service", artifact.Id);
        Assert.Equal("kernel32.dll", artifact.Imports);
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. bytes], "agent", new string('a', 40)));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. bytes], "service", new string('c', 40)));
        bytes[^1] ^= 1;
        Assert.NotEqual(artifact.Sha256, NativeArtifact.Inspect([.. bytes], "service", new string('a', 40)).Sha256);
    }

    // The import descriptors of a real bound Agent (static CRT, every Agent
    // feature), read from the image without executing it.
    // native_package/tests.rs pins the same set for the Rust inspector.
    internal static readonly string[] RealAgentImports = ["kernel32.dll", "wtsapi32.dll", "shell32.dll",
        "combase.dll", "webservices.dll", "bcrypt.dll", "advapi32.dll", "ntdll.dll", "ole32.dll",
        "api-ms-win-core-synch-l1-2-0.dll", "user32.dll", "oleaut32.dll", "mscms.dll", "bcryptprimitives.dll",
        "KERNEL32.dll"];

    [Fact]
    public void RealAgentImportSetIsAdmittedAndAnUnreviewedDllIsNot()
    {
        string source = new('a', 40);
        byte[] Agent(string[] imports) => Image("agent", schema: 2, agentBattery: true, agentDisplay: true,
            agentWrite: true, agentHdr: true, agentRefresh: true, agentColor: true, imports: imports);
        var artifact = NativeArtifact.Inspect([.. Agent(RealAgentImports)], "agent", source);
        Assert.Equal("advapi32.dll,api-ms-win-core-synch-l1-2-0.dll,bcrypt.dll,bcryptprimitives.dll,combase.dll,"
            + "kernel32.dll,mscms.dll,ntdll.dll,ole32.dll,oleaut32.dll,shell32.dll,user32.dll,webservices.dll,wtsapi32.dll",
            artifact.Imports);
        foreach (string unreviewed in new[] { "winhttp.dll", "wininet.dll", "mscms.dll.evil" })
        {
            var refused = Assert.Throws<InvalidDataException>(
                () => NativeArtifact.Inspect([.. Agent([.. RealAgentImports, unreviewed])], "agent", source));
            Assert.Equal("Unreviewed external import contract.", refused.Message);
        }
    }

    // native_package::tests checks the Rust allowlist against the same rows.
    public static TheoryData<string, bool> ApiSetImports()
    {
        using var data = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "native-api-set-imports-v1.json")));
        var rows = new TheoryData<string, bool>();
        foreach (var row in data.RootElement.GetProperty("cases").EnumerateArray())
        {
            rows.Add(row.GetProperty("name").GetString()!, row.GetProperty("admitted").GetBoolean());
        }
        return rows;
    }

    [Theory]
    [MemberData(nameof(ApiSetImports))]
    public void ApiSetImportsFollowTheSharedTable(string name, bool admitted)
    {
        byte[] image = Image("agent", imports: [name]);
        if (admitted)
        {
            Assert.Equal(name, NativeArtifact.Inspect([.. image], "agent", new string('a', 40)).Imports);
        }
        else
        {
            Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. image], "agent", new string('a', 40)));
        }
    }

    [Fact]
    public void BatteryReportAgentCapabilityRequiresExplicitSelectionAndExactRole()
    {
        string source = new('a', 40);
        var ordinary = NativeArtifact.Inspect([.. Image("agent", schema: 2)], "agent", source);
        Assert.Equal("none", ordinary.Capabilities);
        var selected = NativeArtifact.Inspect([.. Image("agent", schema: 2, agentBattery: true)], "agent", source);
        Assert.Equal("agent-battery-report-v1", selected.Capabilities);
        Assert.False(selected.PrivateCustody);
        Assert.False(selected.MetadataOnly);
        Assert.False(selected.RequiresMailboxHandoff);
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, capabilities: "agent-battery-report-v1")], "agent", source));
        foreach (string forged in new[] { "none", "agent-battery-report-v1,private-service-custody-v1", "private-service-custody-v1" })
        {
            Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, agentBattery: true, capabilities: forged)], "agent", source));
        }
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 1, agentBattery: true)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, agentBattery: true, capabilities: "agent-battery-report-v1")], "service", source));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void CombinedBatteryReportFeaturePreservesSeparateAgentAndServiceCapabilities(bool hardware)
    {
        string source = new('a', 40);
        var agent = NativeArtifact.Inspect([.. Image("agent", schema: 2, agentBattery: true, temporary: hardware)], "agent", source);
        var service = NativeArtifact.Inspect([.. Image("service", schema: 2, agentBattery: true, temporary: hardware)], "service", source);
        Assert.Equal(agent.Features, service.Features);
        Assert.Equal("agent-battery-report-v1", agent.Capabilities);
        Assert.False(agent.PrivateCustody);
        Assert.False(agent.RequiresMailboxHandoff);
        Assert.True(service.PrivateCustody);
        Assert.Equal(!hardware, service.MetadataOnly);
        Assert.Equal(hardware, service.TemporaryChargeMutation);
        Assert.DoesNotContain("agent-battery-report-v1", service.Capabilities, StringComparison.Ordinal);
        Assert.Equal(hardware, service.RequiresMailboxHandoff);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void PartialDisplayQueryCapabilityIsExactAndComposesWithBattery(bool agentBattery)
    {
        string source = new('a', 40);
        string expected = agentBattery ? "agent-battery-report-v1,session-display-query-partial-v1" : "session-display-query-partial-v1";
        var agent = NativeArtifact.Inspect([.. Image("agent", schema: 2, agentBattery: agentBattery, agentDisplay: true)], "agent", source);
        var service = NativeArtifact.Inspect([.. Image("service", schema: 2, agentBattery: agentBattery, agentDisplay: true)], "service", source);
        Assert.Equal(expected, agent.Capabilities);
        Assert.False(agent.PrivateCustody);
        Assert.False(agent.RequiresMailboxHandoff);
        Assert.Equal("private-service-custody-v1,service-metadata-only-v1", service.Capabilities);
        foreach (string forged in new[] { "none", "agent-display-query-v1", "session-display-v1", expected + ",session-display-query-partial-v1", "session-display-query-partial-v1,agent-battery-report-v1" })
        {
            Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, capabilities: forged, agentBattery: agentBattery, agentDisplay: true)], "agent", source));
        }
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, capabilities: expected, agentBattery: agentBattery)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 1, agentBattery: agentBattery, agentDisplay: true)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, capabilities: expected, agentBattery: agentBattery, agentDisplay: true)], "service", source));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void PartialDisplayBrightnessWriteCapabilityIsExactAndQueryOnlyBuildsCannotClaimIt(bool agentBattery)
    {
        string source = new('a', 40);
        const string query = "session-display-query-partial-v1";
        string expected = agentBattery ? "agent-battery-report-v1," + query + ",session-display-brightness-write-partial-v1" : query + ",session-display-brightness-write-partial-v1";
        var agent = NativeArtifact.Inspect([.. Image("agent", schema: 2, agentBattery: agentBattery, agentDisplay: true, agentWrite: true)], "agent", source);
        Assert.Equal(expected, agent.Capabilities);
        Assert.False(agent.PrivateCustody);
        Assert.False(agent.RequiresMailboxHandoff);
        string queryOnly = agentBattery ? "agent-battery-report-v1," + query : query;
        foreach (string forged in new[] { "none", queryOnly, "session-display-brightness-write-partial-v1", expected + ",session-display-brightness-write-partial-v1", "session-display-brightness-write-partial-v1," + query })
        {
            Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, capabilities: forged, agentBattery: agentBattery, agentDisplay: true, agentWrite: true)], "agent", source));
        }
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, capabilities: expected, agentBattery: agentBattery, agentDisplay: true)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, agentBattery: agentBattery, agentWrite: true)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 1, agentBattery: agentBattery, agentDisplay: true, agentWrite: true)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, capabilities: expected, agentBattery: agentBattery, agentDisplay: true, agentWrite: true)], "service", source));
    }

    [Theory]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void PartialDisplayHdrWriteCapabilityIsExactAndOtherBuildsCannotClaimIt(bool agentBattery, bool agentWrite)
    {
        string source = new('a', 40);
        const string hdr = "session-display-hdr-write-partial-v1";
        string expected = AgentCapabilities(agentBattery, display: true, agentWrite, hdr: true);
        var agent = NativeArtifact.Inspect([.. Image("agent", schema: 2, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite, agentHdr: true)], "agent", source);
        Assert.Equal(expected, agent.Capabilities);
        Assert.False(agent.PrivateCustody);
        Assert.False(agent.MetadataOnly);
        string withoutHdr = AgentCapabilities(agentBattery, display: true, agentWrite, hdr: false);
        foreach (string forged in new[] { "none", withoutHdr, hdr, expected + "," + hdr, hdr + "," + withoutHdr })
        {
            Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, capabilities: forged, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite, agentHdr: true)], "agent", source));
        }
        // Query-only and brightness-only builds cannot claim the HDR marker.
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, capabilities: expected, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, agentBattery: agentBattery, agentWrite: agentWrite, agentHdr: true)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 1, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite, agentHdr: true)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, capabilities: expected, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite, agentHdr: true)], "service", source));
    }

    [Theory]
    [InlineData(false, false, false)]
    [InlineData(true, false, false)]
    [InlineData(false, true, false)]
    [InlineData(false, false, true)]
    [InlineData(true, true, true)]
    public void PartialDisplayRefreshWriteCapabilityIsExactAndOtherBuildsCannotClaimIt(bool agentBattery, bool agentWrite, bool agentHdr)
    {
        string source = new('a', 40);
        const string refresh = "session-display-refresh-write-partial-v1";
        string expected = AgentCapabilities(agentBattery, display: true, agentWrite, agentHdr, refresh: true);
        var agent = NativeArtifact.Inspect([.. Image("agent", schema: 2, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite, agentHdr: agentHdr, agentRefresh: true)], "agent", source);
        Assert.Equal(expected, agent.Capabilities);
        Assert.False(agent.PrivateCustody);
        Assert.False(agent.MetadataOnly);
        string withoutRefresh = AgentCapabilities(agentBattery, display: true, agentWrite, agentHdr);
        foreach (string forged in new[] { "none", withoutRefresh, refresh, expected + "," + refresh, refresh + "," + withoutRefresh })
        {
            Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, capabilities: forged, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite, agentHdr: agentHdr, agentRefresh: true)], "agent", source));
        }
        // Builds without the refresh write cannot claim its marker.
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, capabilities: expected, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite, agentHdr: agentHdr)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, agentBattery: agentBattery, agentWrite: agentWrite, agentHdr: agentHdr, agentRefresh: true)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 1, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite, agentHdr: agentHdr, agentRefresh: true)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, capabilities: expected, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite, agentHdr: agentHdr, agentRefresh: true)], "service", source));
        // The refresh write requires the display query: a build without it cannot
        // claim the refresh marker alone under either schema.
        string alone = agentBattery ? "agent-battery-report-v1," + refresh : refresh;
        foreach (int schema in new[] { 1, 2 })
        {
            Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: schema, capabilities: alone, agentBattery: agentBattery, agentRefresh: true)], "agent", source));
        }
    }

    [Theory]
    [InlineData(false, false, false, false)]
    [InlineData(true, false, false, false)]
    [InlineData(false, true, false, false)]
    [InlineData(false, false, true, false)]
    [InlineData(false, false, false, true)]
    [InlineData(true, true, true, true)]
    public void PartialDisplayColorWriteCapabilityIsExactAndOtherBuildsCannotClaimIt(bool agentBattery, bool agentWrite, bool agentHdr, bool agentRefresh)
    {
        string source = new('a', 40);
        const string color = "session-display-color-write-partial-v1";
        string expected = AgentCapabilities(agentBattery, display: true, agentWrite, agentHdr, agentRefresh, color: true);
        var agent = NativeArtifact.Inspect([.. Image("agent", schema: 2, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite, agentHdr: agentHdr, agentRefresh: agentRefresh, agentColor: true)], "agent", source);
        Assert.Equal(expected, agent.Capabilities);
        Assert.False(agent.PrivateCustody);
        Assert.False(agent.MetadataOnly);
        string withoutColor = AgentCapabilities(agentBattery, display: true, agentWrite, agentHdr, agentRefresh);
        foreach (string forged in new[] { "none", withoutColor, color, expected + "," + color, color + "," + withoutColor })
        {
            Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, capabilities: forged, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite, agentHdr: agentHdr, agentRefresh: agentRefresh, agentColor: true)], "agent", source));
        }
        // Builds without the color write cannot claim its marker.
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, capabilities: expected, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite, agentHdr: agentHdr, agentRefresh: agentRefresh)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 1, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite, agentHdr: agentHdr, agentRefresh: agentRefresh, agentColor: true)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, capabilities: expected, agentBattery: agentBattery, agentDisplay: true, agentWrite: agentWrite, agentHdr: agentHdr, agentRefresh: agentRefresh, agentColor: true)], "service", source));
    }

    [Theory]
    [InlineData(false, 1)]
    [InlineData(false, 2)]
    [InlineData(true, 1)]
    [InlineData(true, 2)]
    public void ColorWriteRequiresTheDisplayQuery(bool agentBattery, int schema)
    {
        // A build selecting the color write without the display query is refused
        // whatever it claims: its own marker alone, or with the query marker it lacks.
        string source = new('a', 40);
        const string color = "session-display-color-write-partial-v1";
        string battery = agentBattery ? "agent-battery-report-v1," : string.Empty;
        foreach (string claimed in new[] { battery + color, battery + "session-display-query-partial-v1," + color })
        {
            var error = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: schema, capabilities: claimed, agentBattery: agentBattery, agentColor: true)], "agent", source));
            Assert.Equal("Color-profile write requires the display query contract.", error.Message);
        }
        // The same composition with the query is admitted (schema 2 only), so
        // the refusal above is the missing query, not the color write itself.
        if (schema == 2)
        {
            var admitted = NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, agentBattery: agentBattery, agentDisplay: true, agentColor: true)], "agent", source);
            Assert.Equal(battery + "session-display-query-partial-v1," + color, admitted.Capabilities);
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void PartialDisplayProfileCapabilityIsExactAndOtherBuildsCannotClaimIt(bool agentBattery)
    {
        string source = new('a', 40);
        const string profile = "session-display-profile-apply-partial-v1";
        string expected = AgentCapabilities(agentBattery, display: true, brightness: true, hdr: true, refresh: true, color: true, profile: true);
        byte[] Agent(int schema = 2, string? capabilities = null, bool agentProfile = true) => Image("agent", schema: schema, capabilities: capabilities,
            agentBattery: agentBattery, agentDisplay: true, agentWrite: true, agentHdr: true, agentRefresh: true, agentColor: true, agentProfile: agentProfile);
        var agent = NativeArtifact.Inspect([.. Agent()], "agent", source);
        Assert.Equal(expected, agent.Capabilities);
        Assert.Contains("agent-display-profile-apply-v1", agent.Features.Split(','));
        Assert.False(agent.PrivateCustody);
        Assert.False(agent.MetadataOnly);
        string withoutProfile = AgentCapabilities(agentBattery, display: true, brightness: true, hdr: true, refresh: true, color: true);
        foreach (string forged in new[] { "none", withoutProfile, profile, expected + "," + profile, profile + "," + withoutProfile })
        {
            Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. Agent(capabilities: forged)], "agent", source));
        }
        // A build with every write but without the profile cannot claim its marker.
        Assert.Equal(withoutProfile, NativeArtifact.Inspect([.. Agent(agentProfile: false)], "agent", source).Capabilities);
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. Agent(capabilities: expected, agentProfile: false)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. Agent(schema: 1)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, capabilities: expected, agentBattery: agentBattery, agentDisplay: true, agentWrite: true, agentHdr: true, agentRefresh: true, agentColor: true, agentProfile: true)], "service", source));
    }

    [Theory]
    [InlineData(0, 1)]
    [InlineData(0, 2)]
    [InlineData(1, 2)]
    [InlineData(2, 2)]
    [InlineData(3, 1)]
    [InlineData(3, 2)]
    public void ProfileApplyRequiresEveryDisplayWriteItComposes(int missing, int schema)
    {
        // A build selecting the profile without one of its four writes is
        // refused whatever it claims, even the markers it would have.
        string source = new('a', 40);
        bool[] writes = [missing != 0, missing != 1, missing != 2, missing != 3];
        string claimed = AgentCapabilities(battery: false, display: true, writes[0], writes[1], writes[2], writes[3], profile: true);
        var error = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: schema, capabilities: claimed, agentDisplay: true, agentWrite: writes[0], agentHdr: writes[1], agentRefresh: writes[2], agentColor: writes[3], agentProfile: true)], "agent", source));
        Assert.Equal("Display profile apply requires every display write it composes.", error.Message);
    }

    [Theory]
    [InlineData(false, false)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public void SessionGpuCapabilityIsExactAndOtherBuildsCannotClaimIt(bool agentBattery, bool agentDisplay)
    {
        string source = new('a', 40);
        const string gpu = "session-gpu-apps-v1";
        string without = AgentCapabilities(agentBattery, agentDisplay, brightness: false, hdr: false);
        string expected = without == "none" ? gpu : without + "," + gpu;
        byte[] Agent(int schema = 2, string? capabilities = null, bool agentGpu = true) => Image("agent", schema: schema,
            capabilities: capabilities ?? expected, agentBattery: agentBattery, agentDisplay: agentDisplay, agentGpu: agentGpu);
        var agent = NativeArtifact.Inspect([.. Agent()], "agent", source);
        Assert.Equal(expected, agent.Capabilities);
        Assert.Contains("agent-gpu-v1", agent.Features.Split(','));
        Assert.False(agent.PrivateCustody);
        foreach (string forged in new[] { "none", without, gpu + "," + gpu, gpu + "," + without, expected + "," + gpu })
        {
            if (forged != expected)
            {
                Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. Agent(capabilities: forged)], "agent", source));
            }
        }
        // A build without the GPU feature cannot claim its marker.
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. Agent(agentGpu: false)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. Agent(schema: 1)], "agent", source));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, capabilities: expected, agentBattery: agentBattery, agentDisplay: agentDisplay, agentGpu: true)], "service", source));
    }

    [Fact]
    public void ProfileServingServiceIsNotAdmittedAsAnyComposition()
    {
        // The features and the capability build.rs gives a build with
        // service-profiles-v1. Packaging has not admitted that capability, so
        // the image is refused rather than taken for the temporary-charge
        // composition it extends.
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-profiles-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string temporary = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        const string profiles = temporary + ",service-profiles-v1";
        var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: profiles)], "service", new string('a', 40)));
        Assert.Equal("Profile serving is not admitted for packaging.", refused.Message);
        // Refused by name: an image that keeps the feature but claims only the
        // temporary-charge capabilities, in either role, is no better.
        refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: temporary)], "service", new string('a', 40)));
        Assert.Equal("Profile serving is not admitted for packaging.", refused.Message);
        // The Agent of the same build carries the Service features beside its own entry.
        string paired = features.Replace("lifecycle-evidence-compile-check,", "lifecycle-evidence-compile-check,native-agent-entry-compile-check,", StringComparison.Ordinal);
        refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, features: paired, capabilities: "none")], "agent", new string('a', 40)));
        Assert.Equal("Profile serving is not admitted for packaging.", refused.Message);
        // The refusal is the profile capability: without it this is the admitted
        // temporary-charge composition, which cannot claim it either.
        string extended = features.Replace("service-profiles-v1,", "", StringComparison.Ordinal);
        var admitted = NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: extended, capabilities: temporary)], "service", new string('a', 40));
        Assert.Equal("service-temporary-charge-v1", admitted.StartupPolicy);
        refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: extended, capabilities: profiles)], "service", new string('a', 40)));
        Assert.Equal("Profile serving is not admitted for packaging.", refused.Message);
    }

    [Fact]
    public void KeyboardDriverModeReadIsNotAdmittedByFeatureOrMarker()
    {
        // The features and the marker build.rs gives each admitted Service composition
        // built with service-keyboard-driver-mode-read-v1. Packaging has not admitted the
        // 00/84 read, so the image is refused by name rather than taken for the
        // composition it extends.
        const string marker = "service-keyboard-driver-mode-read-v1";
        const string refusal = "The keyboard Driver-mode read is not admitted for packaging.";
        (string Features, string Admitted, string Policy)[] compositions =
        [
            ("firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-hardware-compile-check,service-mailbox-observation-v1,startup-custody-v1",
                "private-service-custody-v1,service-mailbox-observation-v1", "service-mailbox-observation-v1"),
            ("controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-hardware-compile-check,service-mailbox-observation-v1,service-thermal-mutation-v1,startup-custody-v1",
                "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1", "service-thermal-mutation-v1"),
            ("controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1",
                "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1", "service-temporary-charge-v1"),
        ];
        foreach ((string features, string admitted, string policy) in compositions)
        {
            // Without the feature this is an admitted composition.
            Assert.Equal(policy, NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: features, capabilities: admitted)], "service", new string('a', 40)).StartupPolicy);
            string built = features.Replace("service-mailbox-observation-v1,", marker + ",service-mailbox-observation-v1,", StringComparison.Ordinal);
            // The build's own record, and one that keeps the feature but claims only the
            // composition it extends.
            foreach (string claimed in new[] { admitted + "," + marker, admitted })
            {
                var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                    [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
                Assert.Equal(refusal, refused.Message);
            }

            // The Agent of the same build carries the Service features beside its own entry.
            string paired = built.Replace("lifecycle-evidence-compile-check,", "lifecycle-evidence-compile-check,native-agent-entry-compile-check,", StringComparison.Ordinal);
            var agent = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, features: paired, capabilities: "none")], "agent", new string('a', 40)));
            Assert.Equal(refusal, agent.Message);
            // A forged marker without the feature is no better.
            var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
            Assert.Equal(refusal, forged.Message);
        }
    }

    [Fact]
    public void KeyboardDriverModeOwnerIsNotAdmittedByFeatureOrMarker()
    {
        // Driver-mode ownership writes 00/04. The image is refused by its own name, before the
        // read feature it implies, even in a record that drops it and claims only
        // the admitted composition it would extend.
        string source = new('a', 40);
        const string owner = "service-keyboard-driver-mode-v1";
        const string refusal = "Keyboard Driver-mode ownership is not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        Assert.Equal("service-temporary-charge-v1", NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted)], "service", source).StartupPolicy);
        string forged = features.Replace("service-mailbox-observation-v1,", owner + ",service-mailbox-observation-v1,", StringComparison.Ordinal);
        string built = features.Replace("service-mailbox-observation-v1,", "service-keyboard-driver-mode-read-v1," + owner + ",service-mailbox-observation-v1,", StringComparison.Ordinal);
        string marked = admitted + ",service-keyboard-driver-mode-read-v1," + owner;
        foreach (string withFeature in new[] { forged, built })
        {
            foreach (string claimed in new[] { marked, admitted })
            {
                var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                    [.. Image("service", schema: 2, features: withFeature, capabilities: claimed)], "service", source));
                Assert.Equal(refusal, refused.Message);
            }
        }
        // A forged marker without the feature is no better.
        var marker = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + owner)], "service", source));
        Assert.Equal(refusal, marker.Message);
    }

    [Fact]
    public void ProfileTriggerServiceIsNotAdmittedByFeatureOrMarker()
    {
        string source = new('a', 40);
        const string message = "Automatic profile reconciliation is not admitted for packaging.";
        // The features and the capability build.rs gives a build with service-profile-triggers-v1.
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-profile-triggers-v1,service-profiles-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string temporary = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        const string marked = temporary + ",service-profiles-v1,service-profile-triggers-v1";
        // Refused by name, whatever the record claims.
        foreach (string capabilities in new[] { marked, temporary, "none" })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: features, capabilities: capabilities)], "service", source));
            Assert.Equal(message, refused.Message);
        }
        // Neither the feature nor the marker alone is admitted beside the admitted
        // temporary-charge composition.
        string extended = features.Replace("service-profile-triggers-v1,service-profiles-v1,", "", StringComparison.Ordinal);
        Assert.Equal("service-temporary-charge-v1", NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: extended, capabilities: temporary)], "service", source).StartupPolicy);
        string featureOnly = extended.Replace("service-temporary-charge-v1,", "service-profile-triggers-v1,service-temporary-charge-v1,", StringComparison.Ordinal);
        var feature = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: featureOnly, capabilities: temporary)], "service", source));
        Assert.Equal(message, feature.Message);
        var marker = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: extended, capabilities: temporary + ",service-profile-triggers-v1")], "service", source));
        Assert.Equal(message, marker.Message);
    }

    [Fact]
    public void ThermalConvergenceServiceIsNotAdmittedByFeatureOrMarker()
    {
        string source = new('a', 40);
        const string message = "Thermal convergence is not admitted for packaging.";
        // The features and the capability build.rs gives a build with service-thermal-convergence-v1.
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-profile-triggers-v1,service-profiles-v1,service-temporary-charge-v1,service-thermal-convergence-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string temporary = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        const string marked = temporary + ",service-profiles-v1,service-profile-triggers-v1,service-thermal-convergence-v1";
        // Refused by name before the triggers it extends, whatever the record claims.
        foreach (string capabilities in new[] { marked, temporary, "none" })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: features, capabilities: capabilities)], "service", source));
            Assert.Equal(message, refused.Message);
        }
        // Neither the feature nor the marker alone is admitted beside the admitted
        // temporary-charge composition.
        string extended = features.Replace("service-profile-triggers-v1,service-profiles-v1,", "", StringComparison.Ordinal)
            .Replace("service-thermal-convergence-v1,", "", StringComparison.Ordinal);
        Assert.Equal("service-temporary-charge-v1", NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: extended, capabilities: temporary)], "service", source).StartupPolicy);
        string featureOnly = extended.Replace("service-thermal-mutation-v1,", "service-thermal-convergence-v1,service-thermal-mutation-v1,", StringComparison.Ordinal);
        var feature = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: featureOnly, capabilities: temporary)], "service", source));
        Assert.Equal(message, feature.Message);
        var marker = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: extended, capabilities: temporary + ",service-thermal-convergence-v1")], "service", source));
        Assert.Equal(message, marker.Message);
    }

    [Fact]
    public void FanStopGuardianClientIsNotAdmittedByFeatureOrMarker()
    {
        string source = new('a', 40);
        const string message = "The Fan Stop guardian client is not admitted for packaging.";
        // The Service's guardian client extends Fan Stop with an owned Stop. No packaging stage has
        // admitted it: a record carrying its feature or its marker is refused by name.
        const string admitted = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string temporary = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        Assert.Equal("service-temporary-charge-v1", NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: admitted, capabilities: temporary)], "service", source).StartupPolicy);
        string feature = admitted.Replace("service-fan-mutation-v2,", "service-fan-mutation-v2,service-fan-stop-guardian-client-v1,", StringComparison.Ordinal);
        var byFeature = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: feature, capabilities: temporary)], "service", source));
        Assert.Equal(message, byFeature.Message);
        var byMarker = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: admitted, capabilities: temporary + ",service-fan-stop-guardian-client-v1")], "service", source));
        Assert.Equal(message, byMarker.Message);
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, features: feature, capabilities: temporary)], "agent", source));
    }

    [Fact]
    public void PowerObservationIsNotAdmittedByFeatureOrMarker()
    {
        string source = new('a', 40);
        const string message = "The periodic adapter classification is not admitted for packaging.";
        // The periodic adapter classification starts reconciliations. No packaging stage has admitted
        // it: a record carrying its feature or its marker is refused by name.
        const string admitted = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string temporary = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        Assert.Equal("service-temporary-charge-v1", NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: admitted, capabilities: temporary)], "service", source).StartupPolicy);
        string feature = admitted.Replace("service-temporary-charge-v1,", "service-power-observation-v1,service-temporary-charge-v1,", StringComparison.Ordinal);
        var byFeature = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: feature, capabilities: temporary)], "service", source));
        Assert.Equal(message, byFeature.Message);
        var byMarker = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: admitted, capabilities: temporary + ",service-power-observation-v1")], "service", source));
        Assert.Equal(message, byMarker.Message);
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, features: feature, capabilities: temporary)], "agent", source));
    }

    [Theory]
    [InlineData("service-fan-stop-guardian-v1")]
    [InlineData("service-fan-stop-guardian-host-v1")]
    public void FanStopGuardianIsNotAdmittedByFeatureOrMarker(string name)
    {
        string source = new('a', 40);
        const string message = "The Fan Stop guardian is not admitted for packaging.";
        // Neither feature of the guardian process can build beside either entry. A Service or
        // Agent record that claims one anyway is refused by name.
        const string admitted = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string temporary = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        Assert.Equal("service-temporary-charge-v1", NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: admitted, capabilities: temporary)], "service", source).StartupPolicy);
        string feature = admitted.Replace("service-fan-mutation-v2,", $"service-fan-mutation-v2,{name},", StringComparison.Ordinal);
        const string agent = "native-agent-entry-compile-check";
        Assert.Equal("none", NativeArtifact.Inspect([.. Image("agent", schema: 2, features: agent, capabilities: "none")], "agent", source).Capabilities);
        foreach (var (role, features, capabilities) in new[]
        {
            ("service", feature, temporary), ("service", admitted, $"{temporary},{name}"),
            ("agent", $"{agent},{name}", "none"), ("agent", agent, name),
        })
        {
            Assert.Equal(message, Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image(role, schema: 2, features: features, capabilities: capabilities)], role, source)).Message);
        }
    }

    [Fact]
    public void FanStopGuardianImageFitsItsOwnRoleOnly()
    {
        string source = new('a', 40);
        // What build.rs records for the guardian binary: its own role, and the host build's marker.
        const string features = "driver-api-trust,service-fan-stop-guardian-host-v1,service-fan-stop-guardian-v1";
        const string marker = "service-fan-stop-guardian-host-v1";
        const string unbound = "Native artifact build identity is unbound or differs from its authenticated role/build.";
        byte[] guardian = Image("guardian", schema: 2, features: features, capabilities: marker);
        Assert.Equal(new string('b', 64) + "-guardian", NativeArtifact.Inspect([.. guardian], "guardian", source).Id);
        foreach (string slot in (string[])["service", "agent"])
        {
            Assert.Equal(unbound, Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. guardian], slot, source)).Message);
            Assert.Equal(unbound, Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. Image(slot, schema: 2)], "guardian", source)).Message);
            // Nor does the guardian's build pass as one of the other roles.
            Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. Image(slot, schema: 2, features: features, capabilities: marker)], slot, source));
        }
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. guardian], "other", source));
        // No other feature set or capability is a guardian, however close.
        foreach (var (other, claimed) in new[]
        {
            (features, "none"),
            (features, "service-fan-stop-guardian-v1"),
            (features, marker + ",service-fan-stop-guardian-v1"),
            ("driver-api-trust,service-fan-stop-guardian-host-v1", marker),
            ("driver-api-trust,service-fan-stop-guardian-v1", marker),
            ("driver-api-trust,native-agent-entry-compile-check,service-fan-stop-guardian-host-v1,service-fan-stop-guardian-v1", marker),
            ("driver-api-trust,service-fan-stop-guardian-client-v1,service-fan-stop-guardian-host-v1,service-fan-stop-guardian-v1", marker),
        })
        {
            Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. Image("guardian", schema: 2, features: other, capabilities: claimed)], "guardian", source));
        }
    }

    [Fact]
    public void FanStopServiceIsNotAdmittedByFeatureOrMarker()
    {
        string source = new('a', 40);
        const string message = "Fan Stop is not admitted for packaging.";
        // The features and the capability build.rs gives a build with service-fan-stop-v1.
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-fan-stop-v1,service-hardware-compile-check,service-mailbox-observation-v1,service-profiles-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string temporary = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        const string marked = temporary + ",service-profiles-v1,service-fan-stop-v1";
        // Refused by name before the profiles it extends, whatever the record claims.
        foreach (string capabilities in new[] { marked, temporary, "none" })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: features, capabilities: capabilities)], "service", source));
            Assert.Equal(message, refused.Message);
        }
        // Neither the feature nor the marker alone is admitted beside the admitted
        // temporary-charge composition.
        string extended = features.Replace("service-profiles-v1,", "", StringComparison.Ordinal)
            .Replace("service-fan-stop-v1,", "", StringComparison.Ordinal);
        Assert.Equal("service-temporary-charge-v1", NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: extended, capabilities: temporary)], "service", source).StartupPolicy);
        string featureOnly = extended.Replace("service-fan-mutation-v2,", "service-fan-mutation-v2,service-fan-stop-v1,", StringComparison.Ordinal);
        var feature = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: featureOnly, capabilities: temporary)], "service", source));
        Assert.Equal(message, feature.Message);
        var marker = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: extended, capabilities: temporary + ",service-fan-stop-v1")], "service", source));
        Assert.Equal(message, marker.Message);
    }

    [Fact]
    public void GpuClockTuningServiceIsNotAdmittedByFeatureOrMarker()
    {
        string source = new('a', 40);
        const string message = "GPU clock tuning is not admitted for packaging.";
        // The features and the capability build.rs gives a build with service-gpu-clock-tuning-v1,
        // beside the triggers it implies.
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-gpu-clock-tuning-v1,service-hardware-compile-check,service-mailbox-observation-v1,service-profile-triggers-v1,service-profiles-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string temporary = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        const string marked = temporary + ",service-profiles-v1,service-profile-triggers-v1,service-gpu-clock-tuning-v1";
        // Refused by name before the triggers it extends, whatever the record claims.
        foreach (string capabilities in new[] { marked, temporary, "none" })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: features, capabilities: capabilities)], "service", source));
            Assert.Equal(message, refused.Message);
        }
        // Neither the feature nor the marker alone is admitted beside the admitted
        // temporary-charge composition.
        string extended = features.Replace("service-profile-triggers-v1,service-profiles-v1,", "", StringComparison.Ordinal)
            .Replace("service-gpu-clock-tuning-v1,", "", StringComparison.Ordinal);
        Assert.Equal("service-temporary-charge-v1", NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: extended, capabilities: temporary)], "service", source).StartupPolicy);
        string featureOnly = extended.Replace("service-fan-mutation-v2,", "service-fan-mutation-v2,service-gpu-clock-tuning-v1,", StringComparison.Ordinal);
        var feature = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: featureOnly, capabilities: temporary)], "service", source));
        Assert.Equal(message, feature.Message);
        var marker = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: extended, capabilities: temporary + ",service-gpu-clock-tuning-v1")], "service", source));
        Assert.Equal(message, marker.Message);
    }

    [Fact]
    public void LiveReadingReadIsNotAdmittedByFeatureOrMarker()
    {
        // The features and the marker build.rs gives each admitted Service composition
        // built with service-live-readings-v1. Packaging has not admitted the 0D/88 read,
        // so the image is refused by name rather than taken for the composition it extends.
        // The feature implies driver-api-trust for the CPU helper's PawnIO catalog check.
        const string marker = "service-live-readings-v1";
        const string refusal = "The live-reading read is not admitted for packaging.";
        (string Features, string Admitted, string Policy)[] compositions =
        [
            ("firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-hardware-compile-check,service-mailbox-observation-v1,startup-custody-v1",
                "private-service-custody-v1,service-mailbox-observation-v1", "service-mailbox-observation-v1"),
            ("controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1",
                "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1", "service-temporary-charge-v1"),
        ];
        foreach ((string features, string admitted, string policy) in compositions)
        {
            Assert.Equal(policy, NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: features, capabilities: admitted)], "service", new string('a', 40)).StartupPolicy);
            string built = string.Join(',', features.Split(',').Append("driver-api-trust").Append(marker).Order(StringComparer.Ordinal));
            foreach (string claimed in new[] { admitted + "," + marker, admitted })
            {
                var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                    [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
                Assert.Equal(refusal, refused.Message);
            }

            var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
            Assert.Equal(refusal, forged.Message);
        }
    }

    [Fact]
    public void DiagnosticExportIsNotAdmittedByFeatureOrMarker()
    {
        // The features and the marker build.rs gives each admitted Service composition
        // built with service-diagnostics-export-v1. Packaging has not admitted exportDiagnostics,
        // so the image is refused by name rather than taken for the composition it extends.
        const string marker = "service-diagnostics-export-v1";
        const string refusal = "The diagnostic export is not admitted for packaging.";
        (string Features, string Admitted, string Policy)[] compositions =
        [
            ("firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-hardware-compile-check,service-mailbox-observation-v1,startup-custody-v1",
                "private-service-custody-v1,service-mailbox-observation-v1", "service-mailbox-observation-v1"),
            ("controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1",
                "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1", "service-temporary-charge-v1"),
        ];
        foreach ((string features, string admitted, string policy) in compositions)
        {
            Assert.Equal(policy, NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: features, capabilities: admitted)], "service", new string('a', 40)).StartupPolicy);
            string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
            foreach (string claimed in new[] { admitted + "," + marker, admitted })
            {
                var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                    [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
                Assert.Equal(refusal, refused.Message);
            }

            var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
            Assert.Equal(refusal, forged.Message);
        }
    }

    [Fact]
    public void PerformanceShortcutIsNotAdmittedByFeatureOrMarker()
    {
        // The features and the marker build.rs gives the admitted temporary-charge composition
        // built with service-performance-shortcut-v1. Packaging has not admitted the shortcut or its
        // preview, so the image is refused by name rather than taken for the composition it extends.
        const string marker = "service-performance-shortcut-v1";
        const string refusal = "The performance shortcut is not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        Assert.Equal("service-temporary-charge-v1", NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted)], "service", new string('a', 40)).StartupPolicy);
        string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void HyperBoostExitIsNotAdmittedByFeatureOrMarker()
    {
        // The features and the marker build.rs gives the admitted temporary-charge composition
        // built with service-thermal-hyperboost-exit-v1. Packaging has not admitted the restore pair in
        // HyperBoost, so the image is refused by name rather than taken for the composition it extends.
        const string marker = "service-thermal-hyperboost-exit-v1";
        const string refusal = "The HyperBoost exit is not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        Assert.Equal("service-temporary-charge-v1", NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted)], "service", new string('a', 40)).StartupPolicy);
        string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void OwnedHyperBoostIsNotAdmittedByFeatureOrMarker()
    {
        // The features and markers build.rs gives the admitted temporary-charge composition built with
        // service-hyperboost-v1, which implies the exit. Packaging has not admitted the enable pair, so the
        // image is refused, and the owned feature or marker is refused by its own name without the exit.
        const string exit = "service-thermal-hyperboost-exit-v1";
        const string marker = "service-hyperboost-v1";
        const string refusal = "Owned HyperBoost is not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        string built = string.Join(',', features.Split(',').Append(exit).Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + exit + "," + marker, admitted + "," + marker, admitted })
        {
            Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
        }
        string owned = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: owned, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void ManualFanCurveIsNotAdmittedByFeatureOrMarker()
    {
        // The admitted temporary-charge composition with the feature and marker build.rs gives
        // service-fan-curve-v1. Packaging has not admitted the curve loop or its v4 fan record, so the image
        // is refused by name rather than taken for the composition it extends.
        const string marker = "service-fan-curve-v1";
        const string refusal = "The manual fan curve is not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        Assert.Equal("service-temporary-charge-v1", NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted)], "service", new string('a', 40)).StartupPolicy);
        string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void CoolingPadIsNotAdmittedByFeatureOrMarker()
    {
        // The features and marker build.rs gives the admitted temporary-charge composition built with
        // service-cooling-pad-v1. Packaging has not admitted the pad, so the image is refused by name, and the feature or a forged marker alone is refused too.
        const string marker = "service-cooling-pad-v1";
        const string refusal = "The cooling pad is not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void KeyboardLightingIsNotAdmittedByFeatureOrMarker()
    {
        // The features and marker build.rs gives the admitted temporary-charge composition built with
        // service-lighting-v1. Packaging has not admitted the lighting setters, so the image is refused by
        // name, and the feature or a forged marker alone is refused too.
        const string marker = "service-lighting-v1";
        const string refusal = "Keyboard lighting is not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void KeyboardLightingPolicyIsNotAdmittedByFeatureOrMarker()
    {
        // The features and marker build.rs gives the admitted temporary-charge composition built with
        // service-lighting-policy-v1. Packaging has not admitted the lighting policy, so the image is refused
        // by name, and the feature or a forged marker alone is refused too.
        //
        // A real build also carries the implied service-lighting-v1, which Inspect refuses by name first with its
        // own message (its own test). The list leaves it out on purpose, so this
        // refusal can only come from the policy feature or marker.
        const string marker = "service-lighting-policy-v1";
        const string refusal = "Keyboard lighting policy is not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void HostRenderedLightingEffectsAreNotAdmittedByFeatureOrMarker()
    {
        // The features and marker build.rs gives the admitted temporary-charge composition built with
        // service-lighting-effects-v2. Packaging has not admitted the host-rendered lighting effects, so the image is refused
        // by name, and the feature or a forged marker alone is refused too.
        //
        // A real build also carries the implied service-lighting-v1, which Inspect refuses by name first
        // with its own message (its own test). The list leaves it out on purpose, so this
        // refusal can only come from the effects feature or marker.
        const string marker = "service-lighting-effects-v2";
        const string refusal = "Host-rendered keyboard lighting effects are not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void HostLightingInputIsNotAdmittedByFeatureOrMarker()
    {
        // Same shape as the effects test: the input feature and its marker are refused by name with their own message.
        // The list leaves the implied lighting features out on purpose, so the refusal can only come from this one.
        const string marker = "service-lighting-input-v1";
        const string refusal = "Host lighting input is not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void LightingRestoreIsNotAdmittedByFeatureOrMarker()
    {
        // Same shape as the input test: the restore feature and its marker are refused by name with their own message.
        // The list leaves the implied lighting features out on purpose, so the refusal can only come from this one.
        const string marker = "service-lighting-restore-v1";
        const string refusal = "Keyboard lighting ownership and restore is not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void DynamicLightingAdvisoryIsNotAdmittedByFeatureOrMarker()
    {
        // Same shape as the restore test: the advisory feature and its marker are refused by name with their own message.
        // The list leaves the implied lighting features out on purpose, so the refusal can only come from this one.
        const string marker = "service-dynamic-lighting-v1";
        const string refusal = "The Windows Dynamic Lighting advisory is not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void SpecialKeyBindingCapabilityIsNotAdmittedByFeatureOrMarker()
    {
        // Same shape as the restore test: the feature and its marker are refused by name with their own message.
        // The list leaves the implied lighting feature out on purpose, so the refusal can only come from this one.
        const string marker = "service-special-key-bindings-v1";
        const string refusal = "The special-key binding capability is not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void OneShotLaptopControlsAreNotAdmittedByFeatureOrMarker()
    {
        // The features and marker build.rs gives the admitted temporary-charge composition built with
        // service-one-shot-laptop-controls-v1. Packaging has not admitted its setters, so the image is
        // refused by name, and the feature or a forged marker alone is refused too.
        const string marker = "service-one-shot-laptop-controls-v1";
        const string refusal = "One-shot laptop controls are not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void FirmwareCompatibilityOverrideIsNotAdmittedByFeatureOrMarker()
    {
        // A reduced stand-in for a build with service-firmware-override-v1: a real build also carries
        // service-profiles-v1, which this omits so the override's own refusal is asserted. Packaging has
        // not admitted a native Service that saves the user's configuration, so the image is refused by
        // name, and the feature or a forged marker alone is refused too.
        const string marker = "service-firmware-override-v1";
        const string refusal = "The firmware compatibility override is not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void DisplayBrightnessInputIsNotAdmittedByFeatureOrMarker()
    {
        // The features and marker build.rs gives the admitted temporary-charge composition built with
        // service-brightness-hid-usage-v1. Its IOCTLs have no readback and no capture evidence, so the
        // image is refused by name, and the marker alone is refused too.
        const string marker = "service-brightness-hid-usage-v1";
        const string refusal = "Native display-brightness input is not admitted for packaging.";
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        string built = string.Join(',', features.Split(',').Append("driver-api-trust").Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Theory]
    [InlineData("service-lifecycle-shutdown-v1", "The native shutdown operation is not admitted for packaging.")]
    [InlineData("service-session-power-relay-v1", "The native session power relay is not admitted for packaging.")]
    public void LifecycleOperationsAreNotAdmittedByFeatureOrMarker(string marker, string refusal)
    {
        // The features and marker build.rs gives the admitted temporary-charge composition built with each
        // lifecycle operation. Neither has an attended validation, so the image is refused by name, and the
        // marker alone is refused too.
        const string features = "controller-admission-compile-check,firmware-performance-compile-check,hid-identity-compile-check,installed-service-candidate,lifecycle-evidence-compile-check,service-battery-policy-v1,service-fan-mutation-v2,service-hardware-compile-check,service-mailbox-observation-v1,service-temporary-charge-v1,service-thermal-mutation-v1,startup-custody-v1";
        const string admitted = "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1";
        string built = string.Join(',', features.Split(',').Append(marker).Order(StringComparer.Ordinal));
        foreach (string claimed in new[] { admitted + "," + marker, admitted })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("service", schema: 2, features: built, capabilities: claimed)], "service", new string('a', 40)));
            Assert.Equal(refusal, refused.Message);
        }

        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, features: features, capabilities: admitted + "," + marker)], "service", new string('a', 40)));
        Assert.Equal(refusal, forged.Message);
    }

    [Fact]
    public void ApplicationReporterAgentIsNotAdmittedUntilPackagingAdmitsIt()
    {
        string source = new('a', 40);
        const string message = "The application reporter is not admitted for packaging.";
        // The feature and the marker build.rs gives a build with agent-application-reporter-v1.
        const string features = "agent-application-reporter-v1,native-agent-entry-compile-check";
        // Refused by name, whatever the record claims: the marker, the feature name,
        // neither, or the marker beside an admitted contract.
        foreach (string capabilities in new[]
        {
            "session-application-reporter-v1",
            "agent-application-reporter-v1",
            "none",
            "agent-battery-report-v1,session-application-reporter-v1",
        })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, features: features, capabilities: capabilities)], "agent", source));
            Assert.Equal(message, refused.Message);
            refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, features: "agent-application-reporter-v1,agent-battery-report-v1,native-agent-entry-compile-check", capabilities: capabilities)], "agent", source));
            Assert.Equal(message, refused.Message);
        }
        // A forged marker without the feature is no better.
        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, features: "native-agent-entry-compile-check", capabilities: "session-application-reporter-v1")], "agent", source));
        Assert.Equal(message, forged.Message);
        // The same build without the reporter is still the admitted battery composition.
        var admitted = NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, features: "native-agent-entry-compile-check", agentBattery: true)], "agent", source);
        Assert.NotNull(admitted);
    }

    [Fact]
    public void FunctionRowAgentIsNotAdmittedUntilPackagingAdmitsIt()
    {
        string source = new('a', 40);
        const string message = "The function-row hook is not admitted for packaging.";
        // The feature and the marker build.rs gives a build with agent-function-row-v1.
        const string features = "agent-function-row-v1,native-agent-entry-compile-check";
        // Refused by name, whatever the record claims: the marker, the feature name,
        // neither, or the marker beside an admitted contract.
        foreach (string capabilities in new[]
        {
            "session-function-row-v1",
            "agent-function-row-v1",
            "none",
            "agent-battery-report-v1,session-function-row-v1",
        })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, features: features, capabilities: capabilities)], "agent", source));
            Assert.Equal(message, refused.Message);
            refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, features: "agent-battery-report-v1,agent-function-row-v1,native-agent-entry-compile-check", capabilities: capabilities)], "agent", source));
            Assert.Equal(message, refused.Message);
        }
        // A forged marker without the feature is no better.
        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, features: "native-agent-entry-compile-check", capabilities: "session-function-row-v1")], "agent", source));
        Assert.Equal(message, forged.Message);
        // The same build without the hook is still the admitted battery composition.
        var admitted = NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, features: "native-agent-entry-compile-check", agentBattery: true)], "agent", source);
        Assert.NotNull(admitted);
    }

    [Fact]
    public void DisplayAutomationAgentIsNotAdmittedUntilPackagingAdmitsIt()
    {
        string source = new('a', 40);
        const string message = "Display automation is not admitted for packaging.";
        // The feature and the marker build.rs gives a build with agent-display-automation-v1.
        const string features = "agent-display-automation-v1,native-agent-entry-compile-check";
        // Refused by name, whatever the record claims: the marker, the feature name,
        // neither, or the marker beside an admitted contract.
        foreach (string capabilities in new[]
        {
            "session-display-automation-v1",
            "agent-display-automation-v1",
            "none",
            "agent-battery-report-v1,session-display-automation-v1",
        })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, features: features, capabilities: capabilities)], "agent", source));
            Assert.Equal(message, refused.Message);
            refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, features: "agent-battery-report-v1,agent-display-automation-v1,native-agent-entry-compile-check", capabilities: capabilities)], "agent", source));
            Assert.Equal(message, refused.Message);
        }
        // A forged marker without the feature is no better.
        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, features: "native-agent-entry-compile-check", capabilities: "session-display-automation-v1")], "agent", source));
        Assert.Equal(message, forged.Message);
    }

    [Theory]
    [InlineData("agent-power-mode-automation-v1", "session-power-mode-automation-v1", "Power-mode automation is not admitted for packaging.")]
    [InlineData("agent-session-power-relay-v1", "session-power-relay-v1", "The session power relay is not admitted for packaging.")]
    [InlineData("agent-lighting-policy-v1", "session-lighting-policy-v1", "Lighting suppression is not admitted for packaging.")]
    [InlineData("agent-lighting-input-v1", "session-lighting-input-v1", "Lighting input is not admitted for packaging.")]
    [InlineData("agent-lighting-reactive-v1", "session-lighting-reactive-v1", "Key-triggered lighting is not admitted for packaging.")]
    [InlineData("agent-microphone-mute-v1", "session-microphone-mute-v1", "The microphone mute indicator is not admitted for packaging.")]
    [InlineData("agent-dynamic-lighting-v1", "session-dynamic-lighting-v1", "The Dynamic Lighting observation is not admitted for packaging.")]
    [InlineData("agent-special-keys-v1", "session-special-keys-v1", "The special keys are not admitted for packaging.")]
    [InlineData("agent-performance-shortcut-v1", "session-performance-shortcut-v1", "The performance shortcuts are not admitted for packaging.")]
    [InlineData("agent-snap-tap-windows-v1", "session-snap-tap-windows-v1", "SnapTap is not admitted for packaging.")]
    [InlineData("agent-snap-tap-driver-v1", "session-snap-tap-driver-v1", "SnapTap's Razer-driver backend is not admitted for packaging.")]
    [InlineData("agent-thx-audio-v1", "session-thx-audio-v1", "The THX audio endpoint is not admitted for packaging.")]
    public void UnadmittedAgentRoleIsRefusedByFeatureAndMarker(string feature, string marker, string message)
    {
        string source = new('a', 40);
        // The feature and the marker build.rs gives a build with that feature.
        string features = $"{feature},native-agent-entry-compile-check";
        // Refused by name, whatever the record claims: the marker, the feature name,
        // neither, or the marker beside an admitted contract.
        foreach (string capabilities in new[] { marker, feature, "none", $"agent-battery-report-v1,{marker}" })
        {
            var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, features: features, capabilities: capabilities)], "agent", source));
            Assert.Equal(message, refused.Message);
            refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
                [.. Image("agent", schema: 2, features: $"agent-battery-report-v1,{feature},native-agent-entry-compile-check", capabilities: capabilities)], "agent", source));
            Assert.Equal(message, refused.Message);
        }
        // A forged marker without the feature is no better.
        var forged = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("agent", schema: 2, features: "native-agent-entry-compile-check", capabilities: marker)], "agent", source));
        Assert.Equal(message, forged.Message);
    }

    [Fact]
    public void ExplicitThermalMutationRoleRequiresSignedCapabilityAndMailboxCustody()
    {
        var artifact = NativeArtifact.Inspect([.. Image("service", schema: 2, mutation: true)], "service", new string('a', 40));
        Assert.True(artifact.ThermalMutation);
        Assert.True(artifact.RequiresMailboxHandoff);
        Assert.False(artifact.ReadOnlyMailbox);
        Assert.Equal("service-thermal-mutation-v1", artifact.StartupPolicy);
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, mutation: true, capabilities: "private-service-custody-v1,service-mailbox-observation-v1")], "service", new string('a', 40)));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect(
            [.. Image("service", schema: 2, mailbox: true, capabilities: "private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1")], "service", new string('a', 40)));
        var readOnly = NativeArtifact.Inspect([.. Image("service", schema: 2, mailbox: true)], "service", new string('a', 40));
        Assert.True(readOnly.ReadOnlyMailbox);
        Assert.False(readOnly.ThermalMutation);
    }

    [Fact]
    public void SameSourceBuildsHaveDistinctArtifactIdentities()
    {
        var a = NativeArtifact.Inspect([.. Image("service", 'b')], "service", new string('a', 40));
        var b = NativeArtifact.Inspect([.. Image("service", 'c')], "service", new string('a', 40));
        Assert.NotEqual(a.Id, b.Id); Assert.NotEqual(a.Sha256, b.Sha256);
    }

    [Fact]
    public void UnboundIdentityAndAdditionalLoaderContractsDeny()
    {
        byte[] bytes = Image("service");
        bytes[0x400] ^= 1;
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. bytes], "service", new string('a', 40)));
        bytes = Image("service");
        "foreignx.dll\0"u8.CopyTo(bytes.AsSpan(0x840));
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. bytes], "service", new string('a', 40)));
        bytes = Image("service"); BinaryPrimitives.WriteUInt32LittleEndian(bytes.AsSpan(0x98 + 216), 1);
        Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. bytes], "service", new string('a', 40)));
    }

    [Fact]
    public async Task RealAuthenticatedPackageYieldsArtifactAndClosureCommitment()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        var f = NativeCanonical.ParseLines(package.Record, "OpenBlade.NativePackage.v2", 13);
        Assert.Equal("LocalDev", f[0]); Assert.Equal(package.Release.Manifest.InstallerSha256, f[2]);
        Assert.Equal(package.Service.Encode(), Convert.FromBase64String(f[8]));
        Assert.Equal(package.Agent.Encode(), Convert.FromBase64String(f[9]));
        Assert.Equal("two-executables-static-crt-system-imports-v2", f[10]);
    }

    // native-identity-bound-v1.json: identities padded to 1025 bytes, the
    // shared bound, and one byte over it. native_package::tests checks the Rust
    // readers against the same images and records.
    private static JsonElement[] IdentityBoundCases(out int bound)
    {
        using var data = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "native-identity-bound-v1.json")));
        bound = data.RootElement.GetProperty("bound").GetInt32();
        return [.. data.RootElement.GetProperty("cases").EnumerateArray().Select(c => c.Clone())];
    }

    internal static byte[] Base64(JsonElement item, string name) => Convert.FromBase64String(item.GetProperty(name).GetString()!);

    [Fact]
    public void CompiledIdentityIsAdmittedUpToTheSharedBoundAndNoFurther()
    {
        var cases = IdentityBoundCases(out int bound);
        Assert.Equal(NativeArtifact.MaximumIdentityBytes, bound);
        Assert.Equal(new[] { 1025, bound, bound, bound + 1 }, cases.Select(c => c.GetProperty("identityBytes").GetInt32()));
        foreach (var item in cases)
        {
            byte[] image = Base64(item, "image");
            string role = item.GetProperty("role").GetString()!;
            int section = 0x98 + 240;
            Assert.Equal(item.GetProperty("identityBytes").GetInt32(), BinaryPrimitives.ReadInt32LittleEndian(image.AsSpan(section + 8)));
            if (!item.GetProperty("accepted").GetBoolean())
            {
                var refused = Assert.Throws<InvalidDataException>(() => NativeArtifact.Inspect([.. image], role, new string('a', 40)));
                Assert.Equal("Native artifact has no unique compiled build identity.", refused.Message);
                continue;
            }
            var artifact = NativeArtifact.Inspect([.. image], role, new string('a', 40));
            Assert.Equal(Base64(item, "record"), artifact.Encode());
            Assert.Contains("agent-display-color-write-v1", artifact.Features.Split(','));
        }
    }

    [Fact]
    public async Task PackageCarriesBothRolesAtTheIdentityBound()
    {
        var cases = IdentityBoundCases(out _);
        byte[] Role(string name) => Base64(cases.Single(c => c.GetProperty("name").GetString() == name), "image");
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files, Role("service-at-bound"), Role("agent-at-bound"));
        byte[] record = package.Record;
        Assert.InRange(record.Length, 1, 16384);
        var f = NativeCanonical.ParseLines(record, "OpenBlade.NativePackage.v2", 13);
        Assert.Equal(package.Service.Encode(), Convert.FromBase64String(f[8]));
        Assert.Equal(package.Agent.Encode(), Convert.FromBase64String(f[9]));
        // Each base64 record exceeds the general 2048-character field bound.
        Assert.All(f[8..10], field => Assert.InRange(field.Length, 2049, NativeArtifact.MaximumRecordBase64));
    }

    // Every field of the artifact and package records, with the limit it must
    // have: the widened fields named here, 2048 for all others, and no
    // widening of v1 artifact records.
    public static TheoryData<string, int, int, int> RecordFieldLimits()
    {
        var rows = new TheoryData<string, int, int, int>();
        foreach (var (header, count, widened) in new (string, int, Dictionary<int, int>)[]
        {
            ("OpenBlade.NativeArtifactRecord.v2", 11, new() { [4] = NativeArtifact.MaximumIdentityBytes, [10] = NativeArtifact.MaximumIdentityBytes }),
            ("OpenBlade.NativeArtifactRecord.v1", 10, new()),
            ("OpenBlade.NativePackage.v2", 12, new() { [8] = NativeArtifact.MaximumRecordBase64, [9] = NativeArtifact.MaximumRecordBase64 }),
            ("OpenBlade.NativePackage.v3", 13, new() { [8] = NativeArtifact.MaximumRecordBase64, [9] = NativeArtifact.MaximumRecordBase64, [12] = NativeArtifact.MaximumRecordBase64 }),
        })
        {
            for (int index = 0; index < count; index++) { rows.Add(header, count, index, widened.GetValueOrDefault(index, 2048)); }
        }
        return rows;
    }

    [Theory]
    [MemberData(nameof(RecordFieldLimits))]
    public void RecordFieldsAdmitTheirLimitAndNoMore(string header, int count, int index, int limit)
    {
        string[] Fields(int length)
        {
            string[] fields = [.. Enumerable.Repeat("x", count)];
            fields[index] = new string('x', length);
            return fields;
        }
        Assert.Equal(header.Length + 1 + 2 * (count - 1) + limit + 1, NativeCanonical.Lines(header, Fields(limit)).Length);
        var refused = Assert.Throws<InvalidDataException>(() => NativeCanonical.Lines(header, Fields(limit + 1)));
        Assert.Equal("Canonical native records require bounded ASCII fields.", refused.Message);
    }

    // Encode never produces a record whose base64 the package field must refuse.
    [Fact]
    public void EncoderRefusesARecordThePackageCannotCarry()
    {
        var artifact = NativeArtifact.Inspect([.. Image("agent", schema: 2, agentBattery: true)], "agent", new string('a', 40)) with
        {
            Features = new string('f', NativeArtifact.MaximumIdentityBytes),
            Imports = new string('i', 2048),
            Capabilities = "",
        };
        var atBound = artifact with { Capabilities = new string('c', NativeArtifact.MaximumRecordBytes - artifact.Encode().Length) };
        byte[] record = atBound.Encode();
        Assert.Equal(NativeArtifact.MaximumRecordBytes, record.Length);
        Assert.Equal(NativeArtifact.MaximumRecordBase64, Convert.ToBase64String(record).Length);
        // The limit is the longest record whose base64 the package field admits:
        // 8191 to 8193 bytes all encode to the same 10924 characters.
        Assert.Equal(NativeArtifact.MaximumRecordBase64, Convert.ToBase64String(new byte[NativeArtifact.MaximumRecordBytes]).Length);
        Assert.True(Convert.ToBase64String(new byte[NativeArtifact.MaximumRecordBytes + 1]).Length > NativeArtifact.MaximumRecordBase64);
        var refused = Assert.Throws<InvalidDataException>(() => (atBound with { Capabilities = atBound.Capabilities + "c" }).Encode());
        Assert.Equal("Native artifact record exceeds the package bound.", refused.Message);
    }

    [Fact]
    public async Task ProvisionalOwnerLossPersistsDeniedPhaseAndRequiresExplicitRecovery()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        string epoch;
        using (var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid())) { epoch = tx.Record.Epoch; }
        var record = NativeEpochRecord.Parse(files.ReadCurrent()!);
        Assert.Equal(epoch, record.Epoch); Assert.Equal(NativeEpochPhase.Provisional, record.Phase);
        Assert.Throws<InvalidDataException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()));
        WindowsNativeEpochTransaction.RecoverUnresolvedPublication(files, NativeCanonical.Digest(files.ReadCurrent()!));
        Assert.Equal(NativeEpochPhase.Unresolved, NativeEpochRecord.Parse(files.ReadCurrent()!).Phase);
    }

    [Fact]
    public async Task CommitRetireAndIdenticalByteRollbackUseFreshEpochAndPredecessor()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        string prior; byte[] committed;
        using (var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
        {
            prior = tx.Record.Epoch;
            Assert.Throws<InvalidDataException>(() => tx.CommitAfterBoundReadiness(new string('0', 64)));
            tx.CommitAfterBoundReadiness(new string('e', 64)); committed = files.ReadCurrent()!;
            Assert.Equal(NativeEpochPhase.Committed, NativeEpochRecord.Parse(committed).Phase);
            tx.RetirePackageSelection();
        }
        byte[] retired = files.ReadCurrent()!;
        using var rollback = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        Assert.NotEqual(prior, rollback.Record.Epoch); Assert.Equal(2, rollback.Record.Ordinal);
        Assert.Equal(NativeCanonical.Digest(retired), rollback.Record.Predecessor);
        Assert.Equal(NativeEpochRecord.Parse(committed).Package, rollback.Record.Package);
    }

    [Fact]
    public async Task ConflictingArtifactMappingDeniesEvenAcrossAbandonedPreparations()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var first = await Package(files);
        Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(files, first, Guid.NewGuid(), testCrashBoundary:
            reached => { if (reached == NativeEpochBoundary.PackageWritten) { throw new IOException("abandoned preparation"); } }));
        using var conflicting = await Package(files, marker: 9);
        Assert.Throws<NativeRecoveryException>(() => WindowsNativeEpochTransaction.Begin(files, conflicting, Guid.NewGuid()));
        Assert.Single(Directory.EnumerateFiles(files.Root, "package.bin", SearchOption.AllDirectories));
        // The abandoned preparation is of the identical package and stopped
        // before its frontier write, so the same package supersedes it (#1062);
        // the conflicting one never does.
        var before = AbandonedPreparation(files, out string abandoned);
        using var retry = WindowsNativeEpochTransaction.Begin(files, first, Guid.NewGuid());
        Assert.NotEqual(abandoned, retry.Record.Epoch);
        Preserved(files, abandoned, before);
        Assert.Equal(2, Directory.EnumerateFiles(files.Root, "package.bin", SearchOption.AllDirectories).Count());
    }

    // Every file of the one abandoned epoch folder and its reservation.
    private static Dictionary<string, byte[]> AbandonedPreparation(WindowsNativeEpochFiles files, out string epoch, string? except = null)
    {
        string directory = Directory.EnumerateDirectories(files.Root).Single(p => Path.GetFileName(p) is not "owner" && Path.GetFileName(p) != except);
        epoch = Path.GetFileName(directory);
        return Directory.EnumerateFiles(directory, "*", SearchOption.AllDirectories).Append(directory + ".reserved")
            .ToDictionary(path => path, File.ReadAllBytes, StringComparer.Ordinal);
    }

    private static void Preserved(WindowsNativeEpochFiles files, string epoch, Dictionary<string, byte[]> before)
    {
        string directory = Path.Combine(files.Root, epoch);
        Assert.Equal(before.Keys.Order(StringComparer.Ordinal),
            Directory.EnumerateFiles(directory, "*", SearchOption.AllDirectories).Append(directory + ".reserved").Order(StringComparer.Ordinal));
        foreach (var (path, bytes) in before) { Assert.Equal(bytes, File.ReadAllBytes(path)); }
    }

    [Theory]
    [InlineData((int)NativeEpochBoundary.Reserved)]
    [InlineData((int)NativeEpochBoundary.PackageWritten)]
    [InlineData((int)NativeEpochBoundary.OriginWritten)]
    [InlineData((int)NativeEpochBoundary.PhaseWritten)]
    [InlineData((int)NativeEpochBoundary.FrontierWritten)]
    [InlineData((int)NativeEpochBoundary.SelectionPublished)]
    public async Task EveryPreparationCrashBoundaryPreservesEvidenceWithoutReplay(int injectedBoundary)
    {
        NativeEpochBoundary boundary = (NativeEpochBoundary)injectedBoundary;
        await CheckBoundary(boundary);
    }

    private static async Task CheckBoundary(NativeEpochBoundary boundary)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid(), testCrashBoundary:
            reached => { if (reached == boundary) { throw new IOException("injected crash"); } }));
        var reservations = Directory.EnumerateFiles(files.Root, "*.reserved").ToArray(); Assert.Single(reservations);
        if (boundary == NativeEpochBoundary.SelectionPublished)
        {
            Assert.Equal(NativeEpochPhase.Provisional, NativeEpochRecord.Parse(files.ReadCurrent()!).Phase);
            Assert.Throws<InvalidDataException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()));
        }
        else
        {
            Assert.Null(files.ReadCurrent());
            if (boundary == NativeEpochBoundary.FrontierWritten)
            {
                Assert.Equal("Native publication is interrupted or selection was replayed; explicit recovery is required.",
                    Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid())).Message);
            }
            else
            {
                var before = AbandonedPreparation(files, out string abandoned);
                if (boundary == NativeEpochBoundary.Reserved)
                {
                    // No package.bin names a package yet, so this stays history.
                    Assert.Equal(NativeRecoveryReason.UnknownBootstrapHistory,
                        Assert.Throws<NativeRecoveryException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid())).Reason);
                }
                else
                {
                    // Before its frontier write, an abandoned preparation of
                    // this identical package is superseded and kept (#1062).
                    Assert.Null(await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files.RetainFixtureView(), CancellationToken.None, incoming: package));
                    using var retry = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
                    Assert.NotEqual(abandoned, retry.Record.Epoch);
                    Assert.Equal(1, retry.Record.Ordinal); Assert.Equal(new string('0', 64), retry.Record.Predecessor);
                }
                Preserved(files, abandoned, before);
            }
        }
    }

    [Theory]
    [InlineData("startup-owner.bin")]
    [InlineData("custody.lock")]
    [InlineData("startup-policy.bin")]
    [InlineData("origin.bin")]
    [InlineData("Provisional.bin")]
    // As an earlier build left it.
    [InlineData("custody.lock", true)]
    [InlineData("Provisional.bin", true)]
    public async Task FirstInstallSupersedesSamePackagePreparationAbandonedAtAPublishedRecord(string record, bool listable = false)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        // A held record fails its publication (742) like this, at any record
        // after package.bin; the injected failure follows the rename.
        files.PublishedForTests = path => { if (Path.GetFileName(path) == record) { throw new IOException("held record"); } };
        Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()));
        files.PublishedForTests = null;
        Assert.Null(files.ReadCurrent());
        var before = AbandonedPreparation(files, out string abandoned);
        if (listable) { ManagedMailboxCorrectionTests.MakeListable(Path.Combine(files.Root, abandoned, "attempts")); }
        Assert.Null(await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files.RetainFixtureView(), CancellationToken.None, incoming: package));
        using (var retry = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
        {
            Assert.NotEqual(abandoned, retry.Record.Epoch);
            Assert.Equal(1, retry.Record.Ordinal);
            retry.CommitAfterBoundReadiness(new string('e', 64));
        }
        Preserved(files, abandoned, before);
        // The kept folder never becomes a selection or frontier.
        Assert.Equal(NativeInstallationState.Selected, WindowsNativeRecoveryState.Inspect(files).State);
        Assert.DoesNotContain(Directory.EnumerateFiles(files.Root, "selection-*.bin"),
            path => NativeEpochRecord.Parse(File.ReadAllBytes(path)).Epoch == abandoned);
    }

    [Theory]
    [InlineData("different-package")]
    [InlineData("unknown-entry")]
    [InlineData("unknown-app-entry")]
    [InlineData("changed-evidence")]
    [InlineData("partial-package")]
    [InlineData("orphan-reservation")]
    [InlineData("before-package-record")]
    public async Task AbandonedPreparationThatIsNotTheSamePackageStillFences(string variant)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        using var other = await Package(files, nonce: 'c');
        if (variant == "before-package-record")
        {
            files.CrashBoundaryForTests = NativeFileBoundary.Verified;
            Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()));
            files.CrashBoundaryForTests = null;
        }
        else
        {
            Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid(), testCrashBoundary:
                reached => { if (reached == NativeEpochBoundary.OriginWritten) { throw new IOException("abandoned preparation"); } }));
        }
        string directory = Directory.EnumerateDirectories(files.Root).Single(p => Path.GetFileName(p) != "owner");
        switch (variant)
        {
            case "unknown-entry": File.WriteAllBytes(Path.Combine(directory, "receipt-abandoned.tmp"), [1, 2]); break;
            case "unknown-app-entry": File.WriteAllBytes(Path.Combine(directory, "app", "extra.dll"), [1]); break;
            case "changed-evidence": File.WriteAllBytes(Path.Combine(directory, "roles.bin"), [.. File.ReadAllBytes(Path.Combine(directory, "roles.bin")), 10]); break;
            case "partial-package":
                using (var exe = new FileStream(Path.Combine(directory, "package.exe"), FileMode.Open, FileAccess.Write)) { exe.SetLength(exe.Length / 2); }
                break;
            case "orphan-reservation": File.WriteAllBytes(Path.Combine(files.Root, new string('d', 32) + ".reserved"), []); break;
        }
        var before = AbandonedPreparation(files, out string abandoned);
        var incoming = variant == "different-package" ? other : package;
        Assert.Equal(NativeRecoveryReason.UnknownBootstrapHistory,
            Assert.Throws<NativeRecoveryException>(() => WindowsNativeEpochTransaction.Begin(files, incoming, Guid.NewGuid())).Reason);
        Assert.Equal(NativeRecoveryReason.UnknownBootstrapHistory, (await Assert.ThrowsAsync<NativeRecoveryException>(() =>
            WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files.RetainFixtureView(), CancellationToken.None, incoming: incoming))).Reason);
        Assert.Null(files.ReadCurrent());
        Preserved(files, abandoned, before);
    }

    // One change to an otherwise superseded preparation (#1062) keeps it
    // fenced. Each case breaks exactly one check: a changed record that other
    // records commit to is re-chained, so origin.bin, Provisional.bin and the
    // policy's origin digest still agree and only the field under test differs.
    [Theory]
    [InlineData("epoch-reservation")]
    [InlineData("app-reservation")]
    [InlineData("attempts-reservation")]
    [InlineData("custody-lock")]
    [InlineData("owner-epoch")]
    [InlineData("policy-epoch")]
    [InlineData("policy-service")]
    [InlineData("policy-startup")]
    [InlineData("policy-origin-digest")]
    [InlineData("origin-phase")]
    [InlineData("origin-epoch")]
    [InlineData("origin-ordinal")]
    [InlineData("origin-predecessor")]
    [InlineData("origin-installation")]
    [InlineData("origin-package")]
    [InlineData("origin-request")]
    [InlineData("origin-service")]
    [InlineData("origin-agent")]
    [InlineData("origin-owner")]
    [InlineData("provisional")]
    [InlineData("verification.bin")]
    [InlineData("release.json")]
    [InlineData("release.sig")]
    [InlineData("package.bin")]
    [InlineData("package.exe")]
    [InlineData(@"app\OpenBlade.Service.exe")]
    [InlineData(@"app\OpenBlade.SessionAgent.exe")]
    public async Task OneChangeToAnOtherwiseSupersededPreparationStillFences(string tamper)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid(), testCrashBoundary:
            reached => { if (reached == NativeEpochBoundary.PhaseWritten) { throw new IOException("abandoned preparation"); } }));
        string directory = Directory.EnumerateDirectories(files.Root).Single(p => Path.GetFileName(p) != "owner");
        string epoch = Path.GetFileName(directory);
        byte[] Read(string name) => File.ReadAllBytes(Path.Combine(directory, name));
        void Put(string name, byte[] bytes) => File.WriteAllBytes(Path.Combine(directory, name), bytes);
        string[] Policy() => NativeCanonical.ParseLines(Read("startup-policy.bin"), "OpenBlade.NativeStartupPolicy.v1", 5);
        void PutPolicy(string[] fields) => Put("startup-policy.bin", NativeCanonical.Lines("OpenBlade.NativeStartupPolicy.v1", fields));
        void Rechain(Func<NativeEpochRecord, NativeEpochRecord> change)
        {
            byte[] origin = change(NativeEpochRecord.Parse(Read("origin.bin"))).Encode();
            Put("origin.bin", origin); Put("Provisional.bin", origin);
            string[] policy = Policy(); policy[1] = NativeCanonical.Digest(origin); PutPolicy(policy);
        }
        // A value of the same shape that differs from the one written.
        static string Differ(string value) => (value[0] == 'a' ? "b" : "a") + value[1..];
        void Flip(string name) { byte[] bytes = Read(name); bytes[^1] ^= 1; Put(name, bytes); }
        string[] fields;
        switch (tamper)
        {
            case "epoch-reservation": File.WriteAllBytes(directory + ".reserved", [1]); break;
            case "app-reservation": Put("app.reserved", [1]); break;
            case "attempts-reservation": Put("attempts.reserved", [1]); break;
            case "custody-lock": Put(@"attempts\custody.lock", NativeCanonical.Lines("OpenBlade.NativeServiceCustody.v1", Differ(epoch))); break;
            case "owner-epoch":
                byte[] owner = (NativeStartupOwner.Parse(Read("startup-owner.bin")) with { Epoch = Differ(epoch) }).Encode();
                Put("startup-owner.bin", owner);
                Rechain(r => r with { Owner = NativeCanonical.Digest(owner) });
                break;
            case "policy-epoch": fields = Policy(); fields[0] = Differ(fields[0]); PutPolicy(fields); break;
            case "policy-service": fields = Policy(); fields[2] = Differ(fields[2]); PutPolicy(fields); break;
            case "policy-startup":
                fields = Policy();
                fields[3] = fields[3] == "service-metadata-only-v1" ? "service-hardware-compile-check" : "service-metadata-only-v1";
                PutPolicy(fields);
                break;
            case "policy-origin-digest": fields = Policy(); fields[1] = Differ(fields[1]); PutPolicy(fields); break;
            case "origin-phase": Rechain(r => r with { Phase = NativeEpochPhase.Unresolved }); break;
            case "origin-epoch": Rechain(r => r with { Epoch = Differ(r.Epoch) }); break;
            case "origin-ordinal": Rechain(r => r with { Ordinal = 2 }); break;
            case "origin-predecessor": Rechain(r => r with { Predecessor = Differ(r.Predecessor) }); break;
            case "origin-installation": Rechain(r => r with { Installation = Differ(r.Installation) }); break;
            case "origin-package": Rechain(r => r with { Package = Differ(r.Package) }); break;
            case "origin-request": Rechain(r => r with { Request = Differ(r.Request) }); break;
            case "origin-service": Rechain(r => r with { ServiceId = Differ(r.ServiceId) }); break;
            case "origin-agent": Rechain(r => r with { AgentId = Differ(r.AgentId) }); break;
            case "origin-owner": Rechain(r => r with { Owner = Differ(r.Owner) }); break;
            case "provisional":
                var provisional = NativeEpochRecord.Parse(Read("origin.bin"));
                Put("Provisional.bin", (provisional with { Request = Differ(provisional.Request) }).Encode());
                break;
            default: Flip(tamper); break;
        }
        var before = AbandonedPreparation(files, out _);
        Assert.Equal(NativeRecoveryReason.UnknownBootstrapHistory,
            Assert.Throws<NativeRecoveryException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid())).Reason);
        Assert.Null(files.ReadCurrent());
        Preserved(files, epoch, before);
    }

    [Fact]
    public async Task UpgradeStillPassesAnAbandonedPreparation()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        string committed; byte[] selection;
        using (var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
        { committed = tx.Record.Epoch; tx.CommitAfterBoundReadiness(new string('e', 64)); selection = files.ReadCurrent()!; }
        Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid(), testCrashBoundary:
            reached => { if (reached == NativeEpochBoundary.PhaseWritten) { throw new IOException("abandoned preparation"); } }));
        Assert.Equal(selection, files.ReadCurrent());
        var before = AbandonedPreparation(files, out string abandoned, except: committed);
        using var next = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        Assert.Equal(2, next.Record.Ordinal);
        Assert.Equal(NativeCanonical.Digest(selection), next.Record.Predecessor);
        Preserved(files, abandoned, before);
    }

    [Fact]
    public async Task ReplayedSelectionAndInterruptedFrontierDenyBeforeNewPublication()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        byte[] provisional;
        using (var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
        { provisional = files.ReadCurrent()!; tx.CommitAfterBoundReadiness(new string('e', 64)); }
        files.PublishCurrent(provisional);
        Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()));
        string latest = Directory.EnumerateFiles(files.Root, "selection-*.bin").Order(StringComparer.Ordinal).Last();
        string frontier = NativeCanonical.Digest(File.ReadAllBytes(latest));
        WindowsNativeEpochTransaction.RecoverUnresolvedPublication(files, frontier);
        byte[] unresolved = files.ReadCurrent()!;
        using var recovery = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid(), NativeCanonical.Digest(unresolved));
        Assert.Equal(2, recovery.Record.Ordinal);
    }

    [Fact]
    public async Task ImmutableFilesRemainWriteAndDeleteExcludedThroughTransaction()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        using var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        Assert.Throws<IOException>(() => File.Open(tx.ServicePath, FileMode.Open, FileAccess.Write, FileShare.Read));
        Assert.Throws<IOException>(() => File.Delete(tx.ServicePath));
        Assert.Throws<IOException>(() => Directory.Move(tx.GenerationDirectory, tx.GenerationDirectory + "-moved"));
    }

    // The reviewer's experiment on #1062: readers that open Begin's evidence
    // files for read sharing nothing. Each file is held by Begin from its
    // creation, so they can never open one while Begin runs, and Begin never
    // fails through them. Published records and the epoch and app folders are
    // not opened here: a hold on one of them can still fail Begin before its
    // frontier write. After package.bin a same-package retry supersedes that
    // preparation; before it (the folders at creation, or the package.bin
    // publication itself) the preparation still needs explicit recovery.
    [Fact]
    public async Task ReadersSharingNothingCannotFailBeginThroughItsEvidence()
    {
        using var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(source);
        string[] names = ["verification.bin", "release.json", "release.sig", "roles.bin", "package.exe",
            @"app\OpenBlade.Service.exe", @"app\OpenBlade.SessionAgent.exe"];
        for (int run = 0; run < 40; run++)
        {
            using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
            SeedRoot(files);
            using var stop = new CancellationTokenSource();
            var readers = Enumerable.Range(0, 3).Select(_ => Task.Run(() =>
            {
                while (!stop.IsCancellationRequested)
                {
                    string[] epochs;
                    try { epochs = Directory.GetDirectories(files.Root); }
                    catch (IOException) { continue; }
                    foreach (string epoch in epochs)
                    {
                        foreach (string name in names)
                        {
                            try { using var held = new FileStream(Path.Combine(epoch, name), FileMode.Open, FileAccess.Read, FileShare.None); }
                            catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
                        }
                    }
                }
            })).ToArray();
            try
            {
                using var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
                Assert.Equal(1, tx.Record.Ordinal);
            }
            finally
            {
                stop.Cancel();
                await Task.WhenAll(readers);
            }
        }
    }

    // RetainEvidence checks every handle Begin kept again, so an entry that
    // changed after Begin opened it fails Begin there. Once the frontier
    // exists, a kept file gains a second hard link, so it is no longer the
    // record's only link, or the app folder gets a DACL Begin never gave it.
    [Theory]
    [InlineData("roles.bin")]
    [InlineData("origin.bin")]
    [InlineData("app")]
    public async Task RetainEvidenceRefusesAKeptEntryThatChangedAfterItsOpen(string name)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        string link = Path.Combine(Path.GetDirectoryName(files.Root)!, Guid.NewGuid().ToString("N") + ".link");
        var reached = new List<NativeEpochBoundary>();
        DirectoryInfo? app = null;
        System.Security.AccessControl.DirectorySecurity? original = null;
        try
        {
            Assert.ThrowsAny<Exception>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid(), testCrashBoundary: boundary =>
            {
                reached.Add(boundary);
                if (boundary == NativeEpochBoundary.FrontierWritten)
                {
                    string epoch = Directory.EnumerateDirectories(files.Root).Single(p => Path.GetFileName(p) != "owner");
                    if (name == "app")
                    {
                        app = new DirectoryInfo(Path.Combine(epoch, name));
                        original = System.IO.FileSystemAclExtensions.GetAccessControl(app);
                        // An added ACE that children do not inherit, so only the
                        // folder itself differs.
                        var changed = System.IO.FileSystemAclExtensions.GetAccessControl(app);
                        changed.AddAccessRule(new System.Security.AccessControl.FileSystemAccessRule(
                            new System.Security.Principal.SecurityIdentifier(System.Security.Principal.WellKnownSidType.BuiltinUsersSid, null),
                            System.Security.AccessControl.FileSystemRights.Modify, System.Security.AccessControl.AccessControlType.Allow));
                        System.IO.FileSystemAclExtensions.SetAccessControl(app, changed);
                    }
                    else if (!CreateHardLinkW(link, Path.Combine(epoch, name), 0))
                    { throw new InvalidOperationException("The test link could not be created.", new System.ComponentModel.Win32Exception()); }
                }
            }));
            Assert.Contains(NativeEpochBoundary.SelectionPublished, reached);
            Assert.DoesNotContain(NativeEpochBoundary.EvidenceRetained, reached);
            Assert.True(name == "app" ? original is not null : File.Exists(link));
        }
        finally
        {
            File.Delete(link);
            if (app is not null && original is not null) { System.IO.FileSystemAclExtensions.SetAccessControl(app, original); }
        }
    }

    // The review's follow-up on #1062: a holder that keeps a record
    // RetainEvidence retains (package.bin, startup-owner.bin, origin.bin), or
    // the app folder once the package is written, open sharing nothing. Begin
    // opened those by name after its frontier write, so a hold left an
    // interrupted publication that needed explicit recovery. Now it holds
    // each from its creation or right after its publication, before the
    // frontier: a holder that wins that short race fails Begin with no
    // frontier or selection, and otherwise cannot open the entry at all.
    // After a failure, the same package passes the preparation when
    // package.bin was published, and it stays fenced when it was not.
    [Theory]
    [InlineData("package.bin")]
    [InlineData("startup-owner.bin")]
    [InlineData("origin.bin")]
    [InlineData("app")]
    public async Task HoldersSharingNothingCannotFailBeginAfterItsFrontier(string target)
    {
        using var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(source);
        for (int run = 0; run < 5; run++)
        {
            using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
            SeedRoot(files);
            using var stop = new CancellationTokenSource();
            IDisposable? held = null;
            var holder = Task.Run(() =>
            {
                while (!stop.IsCancellationRequested && held is null)
                {
                    string[] epochs;
                    try { epochs = Directory.GetDirectories(files.Root); }
                    catch (IOException) { continue; }
                    foreach (string epoch in epochs.Where(p => Path.GetFileName(p) != "owner"))
                    {
                        // Begin itself needs the app folder until its images are written.
                        if (target == "app" && !File.Exists(Path.Combine(epoch, "startup-owner.bin"))) { continue; }
                        string path = Path.Combine(epoch, target);
                        try
                        {
                            held = target == "app"
                                ? ManagedMailboxCorrectionTests.HoldDirectory(path, "share-none")
                                : new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.None);
                            break;
                        }
                        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
                    }
                }
            });
            Exception? failure = null;
            try
            {
                using var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
                Assert.Equal(1, tx.Record.Ordinal);
            }
            catch (Exception error) when (error is IOException or UnauthorizedAccessException or AggregateException) { failure = error; }
            finally
            {
                stop.Cancel();
                await holder;
                held?.Dispose();
            }
            if (failure is null) { continue; }
            Assert.Null(files.ReadCurrent());
            Assert.Empty(Directory.EnumerateFiles(files.Root, "selection-*.bin"));
            var before = AbandonedPreparation(files, out string abandoned);
            if (File.Exists(Path.Combine(files.Root, abandoned, "package.bin")))
            {
                using var retry = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
                Assert.NotEqual(abandoned, retry.Record.Epoch);
                Assert.Equal(1, retry.Record.Ordinal);
            }
            else
            {
                Assert.Equal(NativeRecoveryReason.UnknownBootstrapHistory,
                    Assert.Throws<NativeRecoveryException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid())).Reason);
            }
            Preserved(files, abandoned, before);
        }
    }

    [Fact]
    public void CrossLanguageCanonicalEpochVectorIsExactAndRejectsTrailingOrPhaseMutation()
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "native-package-v1.json")));
        byte[] bytes = Convert.FromBase64String(vector.RootElement.GetProperty("epoch").GetString()!);
        var record = NativeEpochRecord.Parse(bytes);
        Assert.Equal(bytes, record.Encode()); Assert.Equal(NativeEpochPhase.Committed, record.Phase);
        Assert.Throws<InvalidDataException>(() => NativeEpochRecord.Parse([.. bytes, 10]));
        Assert.Throws<InvalidDataException>(() => NativeEpochRecord.Parse(Encoding.ASCII.GetBytes(Encoding.ASCII.GetString(bytes).Replace("Committed", "Provisional", StringComparison.Ordinal))));
    }

    [Fact]
    public void CrossLanguageSignatureAndArtifactVectorUseActualCSharpContracts()
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "native-package-v1.json")));
        byte[] Bytes(string name) => Convert.FromBase64String(vector.RootElement.GetProperty(name).GetString()!);
        byte[] spki = Bytes("spki");
        var policy = new OpenBladeReleaseTrustPolicy(true, [new(NativeCanonical.Digest(spki), Convert.ToBase64String(spki))]);
        var release = OpenBladeSignedReleaseVerifier.Verify(Bytes("manifest"), Bytes("signature"), policy);
        Assert.Equal("LocalDev", release.Manifest.Channel);
        Assert.Throws<OpenBladeReleaseVerificationException>(() => OpenBladeSignedReleaseVerifier.Verify(Bytes("manifest"), Bytes("wrongDomain"), policy));
        Assert.Equal(Bytes("serviceRecord"), NativeArtifact.Inspect([.. Bytes("serviceImage")], "service", release.Manifest.SourceRevision).Encode());
        Assert.Equal(Bytes("agentRecord"), NativeArtifact.Inspect([.. Bytes("agentImage")], "agent", release.Manifest.SourceRevision).Encode());
    }

    [Theory]
    [InlineData((int)NativeEpochBoundary.PhaseWritten)]
    [InlineData((int)NativeEpochBoundary.FrontierWritten)]
    [InlineData((int)NativeEpochBoundary.SelectionPublished)]
    public async Task EveryCommitCrashBoundaryHasIndependentRecoveryMeaning(int injectedBoundary)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        using var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        Assert.Throws<IOException>(() => tx.CommitAfterBoundReadiness(new string('e', 64), reached =>
        { if ((int)reached == injectedBoundary) { throw new IOException("injected commit crash"); } }));
        var current = NativeEpochRecord.Parse(files.ReadCurrent()!);
        Assert.Equal(injectedBoundary == (int)NativeEpochBoundary.SelectionPublished ? NativeEpochPhase.Committed : NativeEpochPhase.Provisional, current.Phase);
        Assert.Throws<IOException>(() => tx.RequireProvisional());
    }

    [Fact]
    public void CompiledNativeBinariesExposeMetadataWhenReadOnlyDataInputsAreSupplied()
    {
        string? service = Environment.GetEnvironmentVariable("OPENBLADE_NATIVE_SERVICE_DATA");
        string? agent = Environment.GetEnvironmentVariable("OPENBLADE_NATIVE_AGENT_DATA");
        if (service is null || agent is null) { return; }
        string source = Environment.GetEnvironmentVariable("OPENBLADE_NATIVE_SOURCE") ?? throw new InvalidDataException();
        var a = NativeArtifact.Inspect([.. File.ReadAllBytes(service)], "service", source);
        var b = NativeArtifact.Inspect([.. File.ReadAllBytes(agent)], "agent", source);
        Assert.NotEqual(a.Id, b.Id); Assert.NotEqual(a.Sha256, b.Sha256);
        Assert.Equal(2, a.Schema); Assert.Equal(2, b.Schema);
        Assert.True(a.PrivateCustody);
        Assert.Equal(Environment.GetEnvironmentVariable("OPENBLADE_NATIVE_COMPOSITION") != "hardware", a.MetadataOnly);
        bool agentBattery = b.Features.Split(',').Contains("agent-battery-report-v1", StringComparer.Ordinal);
        bool agentDisplay = b.Features.Split(',').Contains("agent-display-query-v1", StringComparer.Ordinal);
        bool agentWrite = b.Features.Split(',').Contains("agent-display-brightness-write-v1", StringComparer.Ordinal);
        bool agentHdr = b.Features.Split(',').Contains("agent-display-hdr-write-v1", StringComparer.Ordinal);
        bool agentRefresh = b.Features.Split(',').Contains("agent-display-refresh-write-v1", StringComparer.Ordinal);
        bool agentColor = b.Features.Split(',').Contains("agent-display-color-write-v1", StringComparer.Ordinal);
        bool agentProfile = b.Features.Split(',').Contains("agent-display-profile-apply-v1", StringComparer.Ordinal);
        string expectedAgentCapabilities = AgentCapabilities(agentBattery, agentDisplay, agentWrite, agentHdr, agentRefresh, agentColor, agentProfile);
        Assert.Equal(expectedAgentCapabilities, b.Capabilities); Assert.False(b.PrivateCustody); Assert.False(b.MetadataOnly);
        if (Environment.GetEnvironmentVariable("OPENBLADE_NATIVE_COMPOSITION") == "combined")
        { Assert.Equal(a.Features, b.Features); Assert.Contains("service-metadata-only-v1", b.Features); }
    }

    [Theory]
    [InlineData((int)NativeEpochBoundary.PhaseWritten)]
    [InlineData((int)NativeEpochBoundary.FrontierWritten)]
    [InlineData((int)NativeEpochBoundary.SelectionPublished)]
    public async Task ExplicitRecoveryReconcilesEachCrashBoundaryWithoutReplayingNativeWork(int injectedBoundary)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        using (var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid())) { }
        string Frontier() => NativeCanonical.Digest(File.ReadAllBytes(Directory.EnumerateFiles(files.Root, "selection-*.bin").Order(StringComparer.Ordinal).Last()));
        Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.RecoverUnresolvedPublication(files, Frontier(), reached =>
        { if ((int)reached == injectedBoundary) { throw new IOException("injected recovery crash"); } }));
        WindowsNativeEpochTransaction.RecoverUnresolvedPublication(files, Frontier());
        Assert.Equal(NativeEpochPhase.Unresolved, NativeEpochRecord.Parse(files.ReadCurrent()!).Phase);
        using var fresh = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid(), NativeCanonical.Digest(files.ReadCurrent()!));
        Assert.Equal(2, fresh.Record.Ordinal);
    }

    [Theory]
    [InlineData((int)NativeFileBoundary.Created)]
    [InlineData((int)NativeFileBoundary.Written)]
    [InlineData((int)NativeFileBoundary.Flushed)]
    [InlineData((int)NativeFileBoundary.Verified)]
    [InlineData((int)NativeFileBoundary.Renamed)]
    public async Task AtomicPackageRecordCannotPoisonFutureEpochsAtAnyFilePublicationBoundary(int injectedBoundary)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        files.CrashBoundaryForTests = (NativeFileBoundary)injectedBoundary;
        Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()));
        foreach (string record in Directory.EnumerateFiles(files.Root, "package.bin", SearchOption.AllDirectories))
        { Assert.Equal(package.Record, File.ReadAllBytes(record)); }
        files.CrashBoundaryForTests = null;
        // A real crash may leave a partial file/reservation. Keep every byte;
        // null selection cannot reset that history into a clean ordinal 1.
        string abandoned = Directory.EnumerateDirectories(files.Root).Single(p => Path.GetFileName(p) != "owner");
        File.WriteAllBytes(Path.Combine(abandoned, "receipt-abandoned.tmp"), [1, 2]);
        Assert.Throws<NativeRecoveryException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()));
        Assert.Null(files.ReadCurrent());
        Assert.True(Directory.Exists(abandoned));
    }

    [Theory]
    [InlineData((int)NativeEpochBoundary.PhaseWritten)]
    [InlineData((int)NativeEpochBoundary.FrontierWritten)]
    [InlineData((int)NativeEpochBoundary.SelectionPublished)]
    public async Task InterruptedRetirementRequiresFreshAuthenticatedCustodyAndIsIdempotent(int retirementBoundary)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        string epoch;
        using (var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
        {
            epoch = tx.Record.Epoch; tx.MarkStartupSubmitted();
            NativeRecoveryTests.AddAttempt(files, tx.Record, 17, 1, true);
            tx.CommitAfterBoundReadiness(new string('e', 64));
            Assert.Throws<IOException>(() => tx.RetirePackageSelection(reached =>
            { if ((int)reached == retirementBoundary) { throw new IOException("retirement interrupted"); } }));
            Assert.Throws<IOException>(() => tx.RequireProvisional());
        }
        string Frontier() => NativeCanonical.Digest(File.ReadAllBytes(Directory.EnumerateFiles(files.Root, "selection-*.bin").Order(StringComparer.Ordinal).Last()));
        byte[] before = files.ReadCurrent()!;
        Assert.Equal(NativeRecoveryReason.RetirementPublicationFailed,
            Assert.Throws<NativeRecoveryException>(() => WindowsNativeEpochTransaction.RecoverUnresolvedPublication(files, Frontier())).Reason);
        Assert.Equal(before, files.ReadCurrent());
        using (var recovery = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files, CancellationToken.None))
        { recovery!.RetireRecoverableSelection(); }
        byte[] retired = files.ReadCurrent()!;
        using (var recovery = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files, CancellationToken.None))
        { recovery!.RetireRecoverableSelection(); }
        Assert.Equal(retired, files.ReadCurrent());
        Assert.Equal(NativeEpochPhase.Retired, NativeEpochRecord.Parse(retired).Phase);
        using var fresh = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        Assert.NotEqual(epoch, fresh.Record.Epoch);
        Assert.Equal(2, fresh.Record.Ordinal);
        Assert.Equal(NativeCanonical.Digest(retired), fresh.Record.Predecessor);
    }

    [Fact]
    public async Task HeldDeleteSharingCurrentKeepsOldBytesButFreshSelectionAndFrontierRejectOldGeneration()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        using var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        tx.MarkStartupSubmitted(); NativeRecoveryTests.AddAttempt(files, tx.Record, 17, 1, true);
        tx.CommitAfterBoundReadiness(new string('e', 64));
        byte[] committed = files.ReadCurrent()!;
        // Same NT access/share/options as native_package::open_file(current,true).
        using var old = OpenNativeCurrent(Path.Combine(files.Root, "current.bin"));
        tx.RetirePackageSelection();
        byte[] retired = files.ReadCurrent()!;
        Assert.Equal(committed, WindowsNativeEpochFiles.ReadBounded(old, 16384));
        Assert.NotEqual(committed, retired);
        string frontier = Directory.EnumerateFiles(files.Root, "selection-*.bin").Order(StringComparer.Ordinal).Last();
        Assert.Equal(retired, File.ReadAllBytes(frontier));
        // Actual transaction admission reopens the current path and frontier;
        // retaining/replaying the old committed object cannot select it again.
        tx.Dispose();
        files.PublishCurrent(committed);
        Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()));
        using var recovery = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files, CancellationToken.None);
        Assert.Equal(retired, files.ReadCurrent());
    }

    [Theory]
    [InlineData((int)NativeFileBoundary.Created)]
    [InlineData((int)NativeFileBoundary.Written)]
    [InlineData((int)NativeFileBoundary.Flushed)]
    [InlineData((int)NativeFileBoundary.Verified)]
    [InlineData((int)NativeFileBoundary.Renamed)]
    public async Task RetirementFileFailureRecoversOnlyDurableIntent(int boundary)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        using (var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
        {
            tx.MarkStartupSubmitted(); NativeRecoveryTests.AddAttempt(files, tx.Record, 17, 1, true);
            tx.CommitAfterBoundReadiness(new string('e', 64));
            files.CrashBoundaryForTests = (NativeFileBoundary)boundary;
            Assert.Throws<IOException>(() => tx.RetirePackageSelection());
            Assert.Throws<IOException>(() => tx.RequireProvisional());
        }
        files.CrashBoundaryForTests = null;
        string Frontier() => NativeCanonical.Digest(File.ReadAllBytes(Directory.EnumerateFiles(files.Root, "selection-*.bin").Order(StringComparer.Ordinal).Last()));
        if (boundary == (int)NativeFileBoundary.Renamed)
        {
            using var recovery = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files, CancellationToken.None);
            recovery!.RetireRecoverableSelection();
        }
        else { WindowsNativeEpochTransaction.RecoverUnresolvedPublication(files, Frontier()); }
        var phase = NativeEpochRecord.Parse(files.ReadCurrent()!).Phase;
        Assert.Equal(boundary == (int)NativeFileBoundary.Renamed ? NativeEpochPhase.Retired : NativeEpochPhase.Unresolved, phase);
        byte[] recovered = files.ReadCurrent()!;
        using (var recovery = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files, CancellationToken.None))
        { Assert.Equal(phase, recovery!.Record.Phase); }
        Assert.Equal(recovered, files.ReadCurrent());
    }

    [Fact]
    public async Task RejectedConflictCannotPoisonCommittedOriginalAndItsFreshEpoch()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var first = await Package(files);
        using (var tx = WindowsNativeEpochTransaction.Begin(files, first, Guid.NewGuid()))
        { tx.CommitAfterBoundReadiness(new string('e', 64)); }
        using var conflict = await Package(files, marker: 9);
        byte[] committed = files.ReadCurrent()!;
        Assert.Throws<InvalidDataException>(() => WindowsNativeEpochTransaction.Begin(files, conflict, Guid.NewGuid()));
        Assert.Equal(committed, files.ReadCurrent());
        Assert.Single(Directory.EnumerateFiles(files.Root, "package.bin", SearchOption.AllDirectories));
        using var retried = WindowsNativeEpochTransaction.Begin(files, first, Guid.NewGuid());
        Assert.NotEqual(NativeEpochRecord.Parse(committed).Epoch, retried.Record.Epoch);
        Assert.Equal(2, retried.Record.Ordinal);
    }

    [Fact]
    public void PublicProjectionComesFromSameHeldEnrollmentAndMatchesRustCanonicalVector()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var v = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "native-package-v1.json")));
        byte[] enrollment = Convert.FromBase64String(v.RootElement.GetProperty("enrollment").GetString()!);
        string path = Path.Combine(files.Root, "enrollment.json");
        File.WriteAllBytes(path, enrollment);
        using var held = files.OpenFile(path);
        using var source = NativeLocalDevEnrollment.FromHeld(held);
        using var expected = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "native-verification-v1.json")));
        Assert.Equal(Convert.FromBase64String(expected.RootElement.GetProperty("projection").GetString()!), source.Projection);
        Assert.Equal(expected.RootElement.GetProperty("sha256").GetString(), NativeCanonical.Digest(source.Projection));
        string text = Encoding.ASCII.GetString(source.Projection);
        Assert.DoesNotContain("enrolledAccountSid", text);
        Assert.DoesNotContain("cpuVoltage", text);
        using var reconstructed = NativeLocalDevEnrollment.FromProtectedProjection(source.Projection);
        Assert.Equal(source.InstallationId, reconstructed.InstallationId);
        Assert.Equal(source.Policy.TrustedKeys, reconstructed.Policy.TrustedKeys);
        Assert.Throws<InvalidDataException>(() => NativeLocalDevEnrollment.FromProtectedProjection(Encoding.ASCII.GetBytes(text.Replace("LocalDev", "Stable"))));
        // The product's installation cannot be enrolled.
        string product = Path.Combine(files.Root, "product.json");
        File.WriteAllText(product, Encoding.UTF8.GetString(enrollment).Replace(source.InstallationId.ToString("D"), NativeReleaseTrust.Installation, StringComparison.Ordinal));
        using var productHeld = files.OpenFile(product);
        Assert.Equal("Native LocalDev enrollment is unavailable.",
            Assert.Throws<InvalidDataException>(() => NativeLocalDevEnrollment.FromHeld(productHeld)).Message);
    }

    [Theory]
    [InlineData("0x1200a9", true)]
    [InlineData("FA", false)]
    [InlineData("WD", false)]
    [InlineData("WO", false)]
    [InlineData("DC", false)]
    [InlineData("SD", false)]
    public void PublicRootRequiresExactProtectedUsersReadExecuteWithoutMutation(string rights, bool accepted)
    {
        var descriptor = new System.Security.AccessControl.RawSecurityDescriptor($"O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;{rights};;;BU)");
        Assert.Equal(accepted, WindowsNativeEpochFiles.AcceptsPublicRoot(descriptor));
        Assert.False(WindowsNativeEpochFiles.AcceptsPublicRoot(new System.Security.AccessControl.RawSecurityDescriptor("O:BAG:BAD:(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)")));
    }

    [Fact]
    public async Task PublicProjectionIsCommittedBeforeSelectionAndRetainedWithImmutableGeneration()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        using var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid(), testCrashBoundary: reached =>
        {
            if (reached == NativeEpochBoundary.SelectionPublished)
            {
                var record = NativeEpochRecord.Parse(files.ReadCurrent()!);
                string root = Path.Combine(files.Root, record.Epoch);
                Assert.Equal(package.VerificationProjection, File.ReadAllBytes(Path.Combine(root, "verification.bin")));
                Assert.Equal(record.Owner, NativeCanonical.Digest(File.ReadAllBytes(Path.Combine(root, "startup-owner.bin"))));
            }
        });
        Assert.Throws<IOException>(() => File.Open(Path.Combine(tx.GenerationDirectory, "verification.bin"), FileMode.Open, FileAccess.Write, FileShare.ReadWrite));
        tx.CommitAfterBoundReadiness(new string('e', 64));
    }

    [Fact]
    public async Task ActualSignedCleanupNeedsItsLaunchHistoryAndCannotClearFirmwareOwnerHistory()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await Package(files);
        string epoch;
        using (var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
        { epoch = tx.Record.Epoch; tx.CommitAfterBoundReadiness(new string('e', 64)); }
        using var cleanup = await WindowsNativeInstalledSelection.OpenAsync(LocalDevNativePackageTrust.Default, files, CancellationToken.None);
        Assert.Equal(Path.Combine(files.Root, epoch, "app", "OpenBlade.Service.exe"), cleanup.ServicePath);
        Assert.Equal(NativeRecoveryReason.UnknownAttemptHistory, Assert.Throws<NativeRecoveryException>(() => cleanup.RetireRecoverableSelection(17, 1)).Reason);
        string owner = Path.Combine(files.Root, "owner");
        files.Publish(Path.Combine(owner, "owner-00000000000000000001.bin"), NativeCanonical.Lines("OpenBlade.NativeOwner.v1", "Active", "1", new string('0', 64), cleanup.Record.Installation, epoch,
            package.Service.Id, "17:1", new string('f', 64)));
        Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, Assert.Throws<NativeRecoveryException>(() => cleanup.RetireRecoverableSelection(17, 1)).Reason);
        Assert.Equal(NativeEpochPhase.Committed, NativeEpochRecord.Parse(files.ReadCurrent()!).Phase);
    }

    [Fact]
    public void FixedRootPresenceRequiresExplicitAbsenceAndPreservesUnknownHistory()
    {
        Assert.True(WindowsNativeEpochFiles.ObserveDirectoryPresence(() => FileAttributes.Directory));
        Assert.False(WindowsNativeEpochFiles.ObserveDirectoryPresence(() => throw new FileNotFoundException()));
        Assert.False(WindowsNativeEpochFiles.ObserveDirectoryPresence(() => throw new DirectoryNotFoundException()));
        Assert.Throws<UnauthorizedAccessException>(() => WindowsNativeEpochFiles.ObserveDirectoryPresence(() => throw new UnauthorizedAccessException("denied")));
        Assert.Throws<IOException>(() => WindowsNativeEpochFiles.ObserveDirectoryPresence(() => throw new IOException("unknown history")));
        Assert.Throws<UnauthorizedAccessException>(() => WindowsNativeEpochFiles.ObserveDirectoryPresence(() => FileAttributes.Directory | FileAttributes.ReparsePoint));
        Assert.Throws<UnauthorizedAccessException>(() => WindowsNativeEpochFiles.ObserveDirectoryPresence(() => FileAttributes.Normal));
    }

    [Fact]
    public void UnknownOwnerEntryCannotBecomeAnEmptyHistoryRetirementCertificate()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string owner = Path.Combine(files.Root, "owner");
        files.CreateDirectoryOnce(owner);
        File.WriteAllBytes(Path.Combine(owner, "writer.lock"), []);
        NativeOwnerCustody.RequireOwnerRetired(files);
        files.Publish(Path.Combine(owner, "unrecognized.bin"), NativeCanonical.Lines("unknown-owner-state", "retain"));
        Assert.Throws<NativeRecoveryException>(() => NativeOwnerCustody.RequireOwnerRetired(files));
    }

    private static FileStream OpenNativeCurrent(string path)
    {
        var handle = CreateFileW(path, 0x00120089, 5, 0, 3, 0x00200000, 0);
        if (handle.IsInvalid) { throw new IOException("Exact native reader open failed.", new System.ComponentModel.Win32Exception()); }
        return new FileStream(handle, FileAccess.Read);
    }

    [System.Runtime.InteropServices.DllImport("kernel32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    private static extern Microsoft.Win32.SafeHandles.SafeFileHandle CreateFileW(string path, uint access, uint share,
        nint security, uint creation, uint flags, nint template);

    [System.Runtime.InteropServices.DllImport("kernel32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    [return: System.Runtime.InteropServices.MarshalAs(System.Runtime.InteropServices.UnmanagedType.Bool)]
    private static extern bool CreateHardLinkW(string fileName, string existingFileName, nint security);

    private sealed class EmptyLease : IDisposable { public void Dispose() { } }
}
