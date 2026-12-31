using System.Globalization;
using System.Text;
using System.Text.Json;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// Private-root/SID closure: the fixture runner supplies both values; a plain run uses a
// fresh own-user temp root. No product discovery, service process, pipe, firmware,
// helper or default-root supplier is executed.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class NativeThermalHistoryTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();

    private readonly string? ownedRoot;
    public NativeThermalHistoryTests()
    {
        string? root = Environment.GetEnvironmentVariable("OPENBLADE_HISTORY_MANAGED_FIXTURE_ROOT");
        string? sid = Environment.GetEnvironmentVariable("OPENBLADE_THERMAL_FIXTURE_SID");
        if (root is null && sid is null)
        {
            // Plain lane: the fixture creates its own protected own-user directory below this root.
            ownedRoot = root = Directory.CreateTempSubdirectory("obh").FullName;
            using var identity = System.Security.Principal.WindowsIdentity.GetCurrent();
            sid = identity.User!.Value;
        }
        if (root is null) { throw new InvalidOperationException("Explicit fixture root required."); }
        if (sid is null) { throw new InvalidOperationException("Explicit supplied own SID required."); }
        if (!Path.IsPathFullyQualified(root)) { throw new InvalidOperationException("Absolute fixture root required."); }
        WindowsNativeEpochFiles.FixtureFactoryForTests.Value = () => WindowsNativeEpochFiles.CreateSuppliedPrivateFixture(Path.Combine(root, "OpenBlade.NativeEpochFixture-" + Guid.NewGuid().ToString("N")), sid);
    }
    public void Dispose()
    {
        WindowsNativeEpochFiles.FixtureFactoryForTests.Value = null;
        fixtures.Dispose();
        if (ownedRoot is null) { return; }
        // Fixture views a test did not dispose still pin directories until finalized.
        GC.Collect();
        GC.WaitForPendingFinalizers();
        try { Directory.Delete(ownedRoot, recursive: true); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException) { }
    }
    private static byte[] Bytes(string text) => Encoding.UTF8.GetBytes(text);
    private static byte[] Rows(string nonce, int first, int count, bool confirmed = false)
    {
        using var stream = new MemoryStream();
        for (int n = first; n < first + count; n++)
        {
            foreach (int progress in confirmed ? new[] { 0, 1, 2, 3, 4, 5 } : new[] { 0, 6 })
            {
                byte[] row = JsonSerializer.SerializeToUtf8Bytes(new { request = $"aaaaaaaa-bbbb-cccc-dddd-{n:D12}", owner = nonce, user_sid = "S-1-5-21-111-222-333-1002", caller_pid = 42, session = 7, requested = (object?)null, destination = 1, intent = NativeCanonical.Digest("null"u8), progress });
                stream.Write(row); stream.WriteByte(10);
            }
        }
        return stream.ToArray();
    }
    private static byte[] Owner(WindowsNativeEpochFiles files, NativeEpochRecord record, string nonce, ulong start = 1, string? previous = null, string process = "17:1")
    {
        byte[] active = [];
        foreach (string phase in new[] { "Reserved", "Active", "Retiring", "Retired" })
        {
            byte[] bytes = NativeCanonical.Lines("OpenBlade.NativeOwner.v1", phase, start.ToString(CultureInfo.InvariantCulture), previous ?? new string('0', 64), record.Installation, record.Epoch, record.ServiceId, process, nonce);
            files.Publish(Path.Combine(files.Root, "owner", $"owner-{start:D20}.bin"), bytes);
            if (phase == "Active") { active = bytes; }
            start++; previous = NativeCanonical.Digest(bytes);
        }
        return active;
    }
    private static void Thermal(WindowsNativeEpochFiles files, byte[] tail) => File.WriteAllBytes(Path.Combine(files.Root, "owner", "thermal-mutation.journal"), tail);
    private static void Drain(WindowsNativeEpochFiles files, NativeEpochRecord record)
    {
        NativeRecoveryTests.AddAttempt(files, record, 17, 1, false);
        byte[] launch = File.ReadAllBytes(Path.Combine(files.Root, record.Epoch, "attempts", "launch-17-1.bin"));
        files.Publish(Path.Combine(files.Root, record.Epoch, "attempts", "drain-17-1.bin"), NativeCanonical.Lines("OpenBlade.NativeTransportDrain.v1", record.Epoch, NativeCanonical.Digest(launch), "17", "1"));
    }
    internal static void Roll(WindowsNativeEpochFiles files, byte[] segment, byte[] tail)
    {
        string directory = Path.Combine(files.Root, "owner", "thermal-history");
        // Controlled private fixture construction; production uses original native
        // handle-relative metadata writer, tested independently in Rust.
        Directory.CreateDirectory(directory);
        ulong rows = (ulong)segment.Count(b => b == 10);
        byte[] cp = NativeCanonical.Lines("OpenBlade.ThermalCheckpoint.v1", "1", new string('0', 64), NativeCanonical.Digest(segment), segment.Length.ToString(CultureInfo.InvariantCulture), rows.ToString(CultureInfo.InvariantCulture), WindowsNativeThermalHistory.Contract);
        byte[] empty = WindowsNativeThermalHistory.Envelope(1, NativeCanonical.Digest(cp), []);
        File.WriteAllBytes(Path.Combine(directory, WindowsNativeThermalHistory.Name("segment", 1)), segment);
        files.Publish(Path.Combine(directory, WindowsNativeThermalHistory.Name("checkpoint", 1)), cp);
        files.Publish(Path.Combine(directory, WindowsNativeThermalHistory.Name("roll", 1)), NativeCanonical.Lines("OpenBlade.ThermalRoll.v1", NativeCanonical.Digest(segment), NativeCanonical.Digest(empty), NativeCanonical.Digest(cp), WindowsNativeThermalHistory.Contract));
        Thermal(files, WindowsNativeThermalHistory.Envelope(1, NativeCanonical.Digest(cp), tail));
    }
    [Fact]
    public void CanonicalRustManagedVectorsAndMalformedRowsUseProductionReader()
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "thermal-history-v1.json")));
        var v = vector.RootElement;
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        string[] f = NativeCanonical.ParseLines(Bytes(v.GetProperty("owner").GetString()!), "OpenBlade.NativeOwner.v1", 9);
        var original = new NativeOwnerCustody.OwnerReference(f[3], f[4], f[5], f[6], f[7], NativeCanonical.Digest(Bytes(v.GetProperty("owner").GetString()!)));
        byte[] segment = Bytes(v.GetProperty("segment").GetString()!);
        Thermal(files, segment);
        var legacy = WindowsNativeThermalHistory.Read(files, [original]);
        var record = new NativeEpochRecord(NativeEpochPhase.Retired, f[4], new string('0', 64), 1, f[3], new string('a', 64), new string('b', 32), f[5], new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
        var service = NativeArtifact.Inspect([.. WindowsNativeEpochTests.Image("service", nonce: '3', schema: 2, mutation: true)], "service", new string('a', 40));
        var launches = new Dictionary<string, byte[]> { ["17-1.bin"] = [] };
        Assert.Equal(v.GetProperty("generation").GetString(), legacy.Generation(record, service, [original], launches));
        // Every admitted RZ09-0581 pair destination is a valid row with its own
        // requested value; Custom without its settings and out-of-range values
        // stay denied.
        string[] names = ["Silent", "Balanced", "Performance", "BatterySaver", "BatteryBalanced"];
        foreach (var (key, admitted) in new[] { ("admitted", true), ("refused", false) })
        {
            foreach (var row in v.GetProperty("presetRows").GetProperty(key).EnumerateArray())
            {
                string value = row.GetProperty("value").GetInt32().ToString(CultureInfo.InvariantCulture);
                string text = Encoding.UTF8.GetString(segment)
                    .Replace("\"requested\":{\"value\":1,", "\"requested\":{\"value\":" + value + ",", StringComparison.Ordinal)
                    .Replace(v.GetProperty("intent").GetString()!, row.GetProperty("intent").GetString()!, StringComparison.Ordinal)
                    .Replace("\"destination\":1", "\"destination\":" + row.GetProperty("destination").GetInt32().ToString(CultureInfo.InvariantCulture), StringComparison.Ordinal);
                using (var requested = JsonDocument.Parse(row.GetProperty("requested").GetString()!))
                {
                    if (admitted) { Assert.Equal(row.GetProperty("intent").GetString(), NativeCanonical.Digest(WindowsNativeThermalHistory.Intent(requested.RootElement))); }
                    else { Assert.ThrowsAny<IOException>(() => WindowsNativeThermalHistory.Intent(requested.RootElement)); }
                }
                Thermal(files, Bytes(text));
                if (admitted) { _ = WindowsNativeThermalHistory.Read(files, [original]); Assert.Equal(names[row.GetProperty("value").GetInt32()], WindowsNativeThermalHistory.PresetName(row.GetProperty("value").GetInt32())); }
                else { Assert.ThrowsAny<IOException>(() => WindowsNativeThermalHistory.Read(files, [original])); }
            }
        }
        // Custom (5) rows carry their settings and four setters (customRows);
        // a pair-shaped journal names no destination beyond the reviewed ones.
        foreach (int destination in new[] { 6, -1 })
        {
            Thermal(files, Bytes(Encoding.UTF8.GetString(segment).Replace("\"destination\":1", "\"destination\":" + destination.ToString(CultureInfo.InvariantCulture), StringComparison.Ordinal)));
            Assert.ThrowsAny<IOException>(() => WindowsNativeThermalHistory.Read(files, [original]));
        }
        var custom = v.GetProperty("customRows");
        using (var requested = JsonDocument.Parse(custom.GetProperty("requested").GetString()!))
        {
            byte[] intent = WindowsNativeThermalHistory.Intent(requested.RootElement);
            Assert.Equal(custom.GetProperty("requested").GetString(), Encoding.UTF8.GetString(intent));
            Assert.Equal(custom.GetProperty("intent").GetString(), NativeCanonical.Digest(intent));
        }
        foreach (var (key, admitted) in new[] { ("admitted", true), ("refused", false) })
        {
            foreach (var journal in custom.GetProperty(key).EnumerateArray())
            {
                Thermal(files, Bytes(journal.GetProperty("journal").GetString()!));
                if (admitted) { _ = WindowsNativeThermalHistory.Read(files, [original]); }
                else { Assert.ThrowsAny<IOException>(() => WindowsNativeThermalHistory.Read(files, [original])); }
            }
        }
        // CPU Boost, GPU High and maximum fans are settings native writes.
        var boundary = custom.GetProperty("boundary");
        string settings = boundary.GetProperty("requested").GetString()!;
        using (var requested = JsonDocument.Parse(settings))
        {
            byte[] intent = WindowsNativeThermalHistory.Intent(requested.RootElement);
            Assert.Equal(settings, Encoding.UTF8.GetString(intent));
            Assert.Equal(boundary.GetProperty("intent").GetString(), NativeCanonical.Digest(intent));
        }
        string complete = custom.GetProperty("admitted")[0].GetProperty("journal").GetString()!
            .Replace(custom.GetProperty("requested").GetString()!, settings, StringComparison.Ordinal)
            .Replace(custom.GetProperty("intent").GetString()!, boundary.GetProperty("intent").GetString()!, StringComparison.Ordinal);
        Assert.Contains("\"cpu\":3", complete, StringComparison.Ordinal);
        Thermal(files, Bytes(complete));
        _ = WindowsNativeThermalHistory.Read(files, [original]);
        Assert.Equal("Custom", WindowsNativeThermalHistory.PresetName(5));
        // Leaving HyperBoost for a battery preset journals the restore pair as
        // 80-83 before the battery pair (hyperBoostExitRows). An unsettled
        // journal is classified for handback; only a complete one is settled.
        foreach (var (key, admitted) in new[] { ("admitted", true), ("refused", false) })
        {
            foreach (var journal in v.GetProperty("hyperBoostExitRows").GetProperty(key).EnumerateArray())
            {
                string text = journal.GetProperty("journal").GetString()!;
                Thermal(files, Bytes(text));
                bool settled = text.EndsWith("\"progress\":5}\n", StringComparison.Ordinal);
                if (admitted) { Assert.NotNull(WindowsNativeThermalHistory.Read(files, [original], original).Handback); }
                else { Assert.ThrowsAny<IOException>(() => WindowsNativeThermalHistory.Read(files, [original], original)); }
                if (admitted && settled) { _ = WindowsNativeThermalHistory.Read(files, [original]); }
                else { Assert.ThrowsAny<IOException>(() => WindowsNativeThermalHistory.Read(files, [original])); }
            }
        }
        // Owned HyperBoost journals the enable pair as destination 100 with no
        // requested override (hyperBoostRows); the same rule as the Rust reader.
        foreach (var (key, admitted) in new[] { ("admitted", true), ("refused", false) })
        {
            int journals = 0;
            foreach (var journal in v.GetProperty("hyperBoostRows").GetProperty(key).EnumerateArray())
            {
                string text = journal.GetProperty("journal").GetString()!;
                Thermal(files, Bytes(text));
                bool settled = text.EndsWith("\"progress\":5}\n", StringComparison.Ordinal) || text.EndsWith("\"progress\":6}\n", StringComparison.Ordinal);
                if (admitted) { Assert.NotNull(WindowsNativeThermalHistory.Read(files, [original], original).Handback); }
                else { Assert.ThrowsAny<IOException>(() => WindowsNativeThermalHistory.Read(files, [original], original)); }
                if (admitted && settled) { _ = WindowsNativeThermalHistory.Read(files, [original]); }
                else { Assert.ThrowsAny<IOException>(() => WindowsNativeThermalHistory.Read(files, [original])); }
                journals++;
            }
            Assert.True(journals > 1);
        }
        Thermal(files, segment);
        Roll(files, segment, []);
        var segmented = WindowsNativeThermalHistory.Read(files, [original]);
        Assert.Equal(v.GetProperty("global").GetString(), segmented.Commitment);
        Thermal(files, WindowsNativeThermalHistory.Envelope(1, NativeCanonical.Digest(Bytes(v.GetProperty("checkpoint").GetString()!)), segment));
        Assert.ThrowsAny<IOException>(() => WindowsNativeThermalHistory.Read(files, [original]));
        Thermal(files, WindowsNativeThermalHistory.Envelope(1, NativeCanonical.Digest(Bytes(v.GetProperty("checkpoint").GetString()!)), []));
        Assert.Equal(legacy.Generation(record, service, [original], launches), segmented.Generation(record, service, [original], launches));
        Assert.ThrowsAny<IOException>(() => WindowsNativeThermalHistory.Read(files, []));
        foreach (var bad in v.GetProperty("rejectedRows").EnumerateArray())
        {
            using var badFiles = ManagedMailboxCorrectionTests.Bootstrap(); Thermal(badFiles, Bytes(bad.GetString()!));
            Assert.ThrowsAny<Exception>(() => WindowsNativeThermalHistory.Read(badFiles, [original]));
        }
    }
    [Fact]
    public void HyperBoostExitRowsRequireTheirProducingArtifact()
    {
        // Rows 80-83 come only from a Service built with
        // service-thermal-hyperboost-exit-v1, whose build.rs capability marker
        // retirement binds as it binds the fan, battery and temporary-charge
        // families. Any other artifact is denied the generation, settled or
        // handed back. Packaging refuses the marker for now, so the producer
        // here is the inspected artifact with the marker added.
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "thermal-history-v1.json")));
        var v = vector.RootElement;
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        string[] f = NativeCanonical.ParseLines(Bytes(v.GetProperty("owner").GetString()!), "OpenBlade.NativeOwner.v1", 9);
        var original = new NativeOwnerCustody.OwnerReference(f[3], f[4], f[5], f[6], f[7], NativeCanonical.Digest(Bytes(v.GetProperty("owner").GetString()!)));
        var record = new NativeEpochRecord(NativeEpochPhase.Retired, f[4], new string('0', 64), 1, f[3], new string('a', 64), new string('b', 32), f[5], new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
        var launches = new Dictionary<string, byte[]> { ["17-1.bin"] = [] };
        var old = NativeArtifact.Inspect([.. WindowsNativeEpochTests.Image("service", nonce: '3', schema: 2, mutation: true)], "service", new string('a', 40));
        var producer = old with { Capabilities = old.Capabilities + ",service-thermal-hyperboost-exit-v1" };
        Assert.False(old.HyperBoostExitMutation);
        Assert.True(producer.HyperBoostExitMutation);
        int journals = 0;
        foreach (var journal in v.GetProperty("hyperBoostExitRows").GetProperty("admitted").EnumerateArray())
        {
            Thermal(files, Bytes(journal.GetProperty("journal").GetString()!));
            var history = WindowsNativeThermalHistory.Read(files, [original], original);
            Assert.Throws<IOException>(() => history.Generation(record, old, [original], launches));
            Assert.NotEmpty(history.Generation(record, producer, [original], launches));
            journals++;
        }
        Assert.True(journals > 1);
        // A pair-only history needs no exit producer.
        Thermal(files, Bytes(v.GetProperty("segment").GetString()!));
        Assert.Equal(v.GetProperty("generation").GetString(), WindowsNativeThermalHistory.Read(files, [original]).Generation(record, old, [original], launches));
    }
    [Fact]
    public void OwnedHyperBoostRowsRequireTheirProducingArtifact()
    {
        // Destination-100 rows come only from a Service built with
        // service-hyperboost-v1, whose build.rs marker retirement binds as it
        // binds the exit's rows. Any other artifact, the exit's producer
        // included, is denied the generation. Packaging refuses the marker for
        // now, so the producer here is the inspected artifact with both markers.
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "thermal-history-v1.json")));
        var v = vector.RootElement;
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        string[] f = NativeCanonical.ParseLines(Bytes(v.GetProperty("owner").GetString()!), "OpenBlade.NativeOwner.v1", 9);
        var original = new NativeOwnerCustody.OwnerReference(f[3], f[4], f[5], f[6], f[7], NativeCanonical.Digest(Bytes(v.GetProperty("owner").GetString()!)));
        var record = new NativeEpochRecord(NativeEpochPhase.Retired, f[4], new string('0', 64), 1, f[3], new string('a', 64), new string('b', 32), f[5], new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
        var launches = new Dictionary<string, byte[]> { ["17-1.bin"] = [] };
        var old = NativeArtifact.Inspect([.. WindowsNativeEpochTests.Image("service", nonce: '3', schema: 2, mutation: true)], "service", new string('a', 40));
        var exit = old with { Capabilities = old.Capabilities + ",service-thermal-hyperboost-exit-v1" };
        var producer = exit with { Capabilities = exit.Capabilities + ",service-hyperboost-v1" };
        Assert.False(exit.HyperBoostMutation);
        Assert.True(producer.HyperBoostMutation);
        int journals = 0;
        foreach (var journal in v.GetProperty("hyperBoostRows").GetProperty("admitted").EnumerateArray())
        {
            Thermal(files, Bytes(journal.GetProperty("journal").GetString()!));
            var history = WindowsNativeThermalHistory.Read(files, [original], original);
            Assert.Throws<IOException>(() => history.Generation(record, old, [original], launches));
            Assert.Throws<IOException>(() => history.Generation(record, exit, [original], launches));
            Assert.NotEmpty(history.Generation(record, producer, [original], launches));
            journals++;
        }
        Assert.True(journals > 1);
        // A pair-only history needs no owned-HyperBoost producer.
        Thermal(files, Bytes(v.GetProperty("segment").GetString()!));
        Assert.Equal(v.GetProperty("generation").GetString(), WindowsNativeThermalHistory.Read(files, [original]).Generation(record, old, [original], launches));
    }
    [Theory]
    [InlineData("pending")]
    [InlineData("empty")]
    [InlineData("orphan-rollover")]
    [InlineData("unsettled")]
    [InlineData("foreign")]
    [InlineData("wrong-process")]
    [InlineData("missing-segment")]
    [InlineData("unknown")]
    [InlineData("producer")]
    public async Task OriginalEvidenceAndIndependentDrainAreMandatoryBeforeRetirement(string fault)
    {
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap(); using var managed = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages(mutation: fault != "producer");
        var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
        using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(managed, packages, run, '6');
        var storage = new ManagedMailboxStorage(() => false, () => throw new InvalidOperationException("No legacy root"), () => managed.RetainFixtureView());
        NativeEpochRecord record;
        using (var tx = WindowsNativeEpochTransaction.Begin(epochs.RetainFixtureView(), packages.Native, Guid.ParseExact(new string('6', 32), "N"), managedTransfer: transfer, storage: storage))
        { record = tx.Record; tx.MarkStartupSubmitted(); Drain(epochs, record); tx.CommitAfterBoundReadiness(new string('e', 64)); }
        string nonce = new('4', 64); _ = Owner(epochs, record, nonce, process: fault == "wrong-process" ? "18:2" : "17:1");
        byte[] rows = Rows(fault == "foreign" ? new string('5', 64) : nonce, 1, 1, confirmed: true);
        if (fault == "unsettled") { rows = rows[..(Array.LastIndexOf(rows, (byte)10, rows.Length - 2) + 1)]; }
        Thermal(epochs, rows);
        if (fault == "empty") { Thermal(epochs, []); }
        if (fault == "orphan-rollover") { File.WriteAllBytes(Path.Combine(epochs.Root, "owner", "thermal-mutation.journal.rollover"), "partial metadata"u8.ToArray()); }
        if (fault == "pending") { epochs.Publish(Path.Combine(epochs.Root, "owner", "thermal-mutation.journal.pending"), rows); }
        if (fault == "missing-segment") { Roll(epochs, rows, []); File.Delete(Path.Combine(epochs.Root, "owner", "thermal-history", WindowsNativeThermalHistory.Name("segment", 1))); }
        if (fault == "unknown") { epochs.Publish(Path.Combine(epochs.Root, "owner", "unknown.bin"), "unknown"u8.ToArray()); }
        byte[] before = File.ReadAllBytes(Path.Combine(epochs.Root, "owner", "thermal-mutation.journal"));
        using var selection = await WindowsNativeInstalledSelection.OpenAsync(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView(), default);
        Assert.ThrowsAny<IOException>(() => selection.RetireRecoverableSelection(17, 1));
        Assert.Equal(before, File.ReadAllBytes(Path.Combine(epochs.Root, "owner", "thermal-mutation.journal")));
        Assert.False(File.Exists(Path.Combine(epochs.Root, record.Epoch, "Retired.bin")));
    }
    [Fact]
    public async Task PositiveManagedNativeManagedGrowthKeepsOldGenerationProofAndCompatibleRollbackFresh()
    {
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap(); using var managed = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages(mutation: true);
        var storage = new ManagedMailboxStorage(() => false, () => throw new InvalidOperationException("No legacy root"), () => managed.RetainFixtureView());
        var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
        using var firstTransfer = ManagedMailboxCorrectionTests.SignedTransfer(managed, packages, run, '6');
        NativeEpochRecord first;
        using (var tx = WindowsNativeEpochTransaction.Begin(epochs.RetainFixtureView(), packages.Native, Guid.ParseExact(new string('6', 32), "N"), managedTransfer: firstTransfer, storage: storage))
        { first = tx.Record; tx.MarkStartupSubmitted(); Drain(epochs, first); tx.CommitAfterBoundReadiness(new string('e', 64)); }
        string nonce = new('4', 64); _ = Owner(epochs, first, nonce);
        byte[] segment = [.. Rows(nonce, 0, 999), .. Rows(nonce, 999, 1, confirmed: true)]; Assert.InRange(segment.Length, 1, WindowsNativeThermalHistory.SegmentBytes);
        Thermal(epochs, segment);
        using (var selection = await WindowsNativeInstalledSelection.OpenAsync(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView(), default)) { selection.RetireRecoverableSelection(17, 1); first = selection.Record; }
        Assert.ThrowsAny<IOException>(() => PinnedPredecessorThermalTrustLifecycle.RequireOwnerRetired(epochs));
        var firstManaged = ManagedMailboxRecovery.Selected(managed)!;
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView())) { ManagedMailboxRecovery.Resolve(managed, native, _ => { }); }
        string[] originalProof;
        using (var owner = NativeOwnerCustody.AcquireRetiredOwner(epochs))
        { originalProof = ManagedMailboxNativeCustody.ParseRetirement(WindowsNativeAttemptHistory.RequireDrained(epochs, first, Path.Combine(epochs.Root, first.Epoch), packages.Native.Service, owner)); }
        Assert.Equal(8, originalProof.Length);
        byte[] oldTerminal = File.ReadAllBytes(ManagedMailboxRecovery.PathFor(managed, firstManaged, "native-proof"));
        using var secondTransfer = ManagedMailboxCorrectionTests.SignedTransfer(managed, packages, run with { Run = new string('9', 32), Process = "18:101" }, 'a');
        NativeEpochRecord second;
        using (var tx = WindowsNativeEpochTransaction.Begin(epochs.RetainFixtureView(), packages.Native, Guid.ParseExact(new string('a', 32), "N"), managedTransfer: secondTransfer, storage: storage))
        { second = tx.Record; tx.MarkStartupSubmitted(); Drain(epochs, second); tx.CommitAfterBoundReadiness(new string('e', 64)); }
        string predecessor = NativeCanonical.Digest(File.ReadAllBytes(Path.Combine(epochs.Root, "owner", "owner-00000000000000000004.bin")));
        _ = Owner(epochs, second, new string('5', 64), 5, predecessor);
        // Keep both per-file bounds while total retained history crosses 1 MiB.
        byte[] tail = Rows(new string('5', 64), 2000, 1000);
        Assert.InRange(tail.Length, 1, WindowsNativeThermalHistory.SegmentBytes); Assert.True(segment.Length + tail.Length > WindowsNativeThermalHistory.SegmentBytes);
        Roll(epochs, segment, tail);
        using (var selection = await WindowsNativeInstalledSelection.OpenAsync(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView(), default)) { selection.RetireRecoverableSelection(17, 1); }
        using (var owner = NativeOwnerCustody.AcquireRetiredOwner(epochs))
        {
            var fresh = ManagedMailboxNativeCustody.ParseRetirement(WindowsNativeAttemptHistory.RequireDrained(epochs, first, Path.Combine(epochs.Root, first.Epoch), packages.Native.Service, owner));
            Assert.Equal(originalProof[7], fresh[7]); Assert.NotEqual(originalProof[6], fresh[6]);
        }
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView()))
        { native.RequirePreservedResolution(firstManaged, first, oldTerminal, "consumed-and-retired"); ManagedMailboxRecovery.Resolve(managed, native, _ => { }); }
        Assert.Equal(oldTerminal, File.ReadAllBytes(ManagedMailboxRecovery.PathFor(managed, firstManaged, "native-proof")));
        // Same authenticated package, fresh compatible reader, new rollback epoch.
        using var rollback = ManagedMailboxCorrectionTests.SignedTransfer(managed, packages, run with { Run = new string('c', 32), Process = "19:102" }, 'c');
        using var next = WindowsNativeEpochTransaction.Begin(epochs.RetainFixtureView(), packages.Native, Guid.ParseExact(new string('c', 32), "N"), managedTransfer: rollback, storage: storage);
        Assert.Equal(3, next.Record.Ordinal); Assert.NotEqual(first.Epoch, next.Record.Epoch);
    }
    [Fact]
    public async Task GenuinePredecessorV2NoThermalTerminalRequiresFreshEmptyGenerationAndNeverAttestsLaterRows()
    {
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap(); using var managed = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages(mutation: true);
        var storage = new ManagedMailboxStorage(() => false, () => throw new InvalidOperationException("No legacy root"), () => managed.RetainFixtureView());
        var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
        using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(managed, packages, run, '6');
        NativeEpochRecord record;
        using (var tx = WindowsNativeEpochTransaction.Begin(epochs.RetainFixtureView(), packages.Native, Guid.ParseExact(new string('6', 32), "N"), managedTransfer: transfer, storage: storage))
        { record = tx.Record; tx.MarkStartupSubmitted(); Drain(epochs, record); tx.CommitAfterBoundReadiness(new string('e', 64)); }
        string nonce = new('4', 64); _ = Owner(epochs, record, nonce);
        using (var selection = await WindowsNativeInstalledSelection.OpenAsync(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView(), default)) { selection.RetireRecoverableSelection(17, 1); record = selection.Record; }
        byte[] predecessor;
        using (var oldOwner = PinnedPredecessorThermalTrustLifecycle.AcquireRetiredOwner(epochs))
        { predecessor = PinnedPredecessorThermalAttemptHistory.RequireDrained(epochs, record, Path.Combine(epochs.Root, record.Epoch), packages.Native.Service, oldOwner.Commitment); }
        Assert.Equal(7, ManagedMailboxNativeCustody.ParseRetirement(predecessor).Length);
        var selected = ManagedMailboxRecovery.Selected(managed)!;
        byte[] legacyResolution;
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView()))
        {
            var outer = NativeCanonical.ParseLines(native.Resolve(selected, record).Proof, "OpenBlade.ManagedNativeResolution.v2", 7);
            var generation = NativeCanonical.ParseLines(Convert.FromBase64String(outer[5]), "OpenBlade.ManagedNativeGenerationProof.v2", 5);
            var space = NativeCanonical.ParseLines(Convert.FromBase64String(generation[3]), "OpenBlade.ManagedNativeNamespace.v2", 4);
            // Exact predecessor single-generation namespace commitment uses its
            // actual v2 proof, not the current fresh v3 proof's content address.
            byte[] oldSpace = NativeCanonical.Lines("OpenBlade.ManagedNativeNamespace.v2", space[0], space[1], NativeCanonical.Digest(Bytes(NativeCanonical.Digest(predecessor))));
            byte[] evidence = NativeCanonical.Lines("OpenBlade.ManagedNativeGenerationProof.v2", generation[0], Convert.ToBase64String(predecessor), generation[2], Convert.ToBase64String(oldSpace));
            legacyResolution = NativeCanonical.Lines("OpenBlade.ManagedNativeResolution.v2", outer[0], outer[1], outer[2], NativeCanonical.Digest(evidence), outer[4], Convert.ToBase64String(evidence));
            managed.Publish(ManagedMailboxRecovery.PathFor(managed, selected, "native-proof"), legacyResolution);
            using var exclusion = managed.AcquireServiceCustody(Path.Combine(managed.Root, "exclusion.lock"));
            PinnedPredecessorMailboxRecovery.Resolve(managed, native, _ => { });
        }
        byte[] terminal = File.ReadAllBytes(ManagedMailboxRecovery.PathFor(managed, selected, "terminal"));
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView()))
        { ManagedMailboxRecovery.Resolve(managed, native, _ => { }); }
        Assert.Equal(legacyResolution, File.ReadAllBytes(ManagedMailboxRecovery.PathFor(managed, selected, "native-proof")));
        Assert.Equal(terminal, File.ReadAllBytes(ManagedMailboxRecovery.PathFor(managed, selected, "terminal")));
        Thermal(epochs, Rows(nonce, 1, 1, confirmed: true));
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView()))
        { Assert.ThrowsAny<IOException>(() => ManagedMailboxRecovery.Resolve(managed, native, _ => { })); }
        Assert.Equal(legacyResolution, File.ReadAllBytes(ManagedMailboxRecovery.PathFor(managed, selected, "native-proof")));
        Assert.Equal(terminal, File.ReadAllBytes(ManagedMailboxRecovery.PathFor(managed, selected, "terminal")));
    }


    [Fact]
    public void FanV2CanonicalVectorRequiresModeProofAndOwnedAutomaticHandback()
    {
        using var v = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "fan-history-v2.json")));
        var vector = v.RootElement;
        Assert.Equal(vector.GetProperty("canonical").GetString(), Encoding.UTF8.GetString(WindowsNativeFanHistory.Canonical(vector.GetProperty("fan"))));
        Assert.Equal(vector.GetProperty("intent").GetString(), NativeCanonical.Digest(WindowsNativeFanHistory.Canonical(vector.GetProperty("fan"))));
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        var original = new NativeOwnerCustody.OwnerReference(new string('1', 32), new string('2', 32), new string('3', 64) + "-service", "17:1", new string('7', 64), new string('8', 64));
        Thermal(files, Bytes(vector.GetProperty("owned").GetString()!));
        Assert.Throws<IOException>(() => WindowsNativeThermalHistory.Read(files, [original]));
        Thermal(files, Bytes(vector.GetProperty("released").GetString()!));
        var history = WindowsNativeThermalHistory.Read(files, [original]);
        var record = new NativeEpochRecord(NativeEpochPhase.Retired, original.Epoch, new string('0', 64), 1, original.Installation, new string('a', 64), new string('b', 32), original.Service, new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
        var old = NativeArtifact.Inspect([.. WindowsNativeEpochTests.Image("service", nonce: '3', schema: 2, mutation: true)], "service", new string('a', 40));
        var compatible = NativeArtifact.Inspect([.. WindowsNativeEpochTests.Image("service", nonce: '3', schema: 2, fan: true)], "service", new string('a', 40));
        var launches = new Dictionary<string, byte[]> { ["17-1.bin"] = [] };
        Assert.Throws<IOException>(() => history.Generation(record, old, [original], launches));
        Assert.NotEmpty(history.Generation(record, compatible, [original], launches));
        Assert.Equal("service-fan-mutation-v2", compatible.StartupPolicy);
        // A later Prepared-only retired request cannot erase the old owner's
        // obligation; only its exact retained release may resume afterward.
        string owned = vector.GetProperty("owned").GetString()!;
        using var first = JsonDocument.Parse(owned.Split('\n')[0]);
        var next = System.Text.Json.Nodes.JsonNode.Parse(first.RootElement.GetRawText())!;
        next["request"] = "aaaaaaaa-bbbb-cccc-dddd-000000000002";
        next["progress"] = 0;
        string prepared = owned + next.ToJsonString() + "\n";
        next["progress"] = 6;
        string retired = prepared + next.ToJsonString() + "\n";
        Thermal(files, Bytes(retired)); Assert.Throws<IOException>(() => WindowsNativeThermalHistory.Read(files, [original]));
        string release = string.Join('\n', vector.GetProperty("released").GetString()!.Split('\n').Skip(10));
        Thermal(files, Bytes(retired + release)); _ = WindowsNativeThermalHistory.Read(files, [original]);
        Thermal(files, Bytes(prepared + release)); Assert.Throws<IOException>(() => WindowsNativeThermalHistory.Read(files, [original]));

        string raw = vector.GetProperty("released").GetString()!;
        foreach (string invalid in new[] { raw.Replace("linked-v1", "linked-v9", StringComparison.Ordinal), raw.Replace("\"progress\":50", "\"progress\":30", StringComparison.Ordinal), raw.Replace("\"rpm\":3700", "\"rpm\":3701", StringComparison.Ordinal) })
        {
            Thermal(files, Bytes(invalid)); Assert.ThrowsAny<Exception>(() => WindowsNativeThermalHistory.Read(files, [original]));
        }
    }
    [Theory]
    [InlineData("sameScope", true)]
    [InlineData("foreignSid", false)]
    [InlineData("foreignSession", false)]
    public void CompleteFanCallerScopeHistoryMustPassBothPublicReadAndRetiredOwner(string key, bool valid)
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "fan-history-v2.json")));
        byte[] raw = Bytes(vector.RootElement.GetProperty(key).GetString()!);
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        var record = new NativeEpochRecord(NativeEpochPhase.Retired, new string('2', 32), new string('0', 64), 1, new string('1', 32), new string('a', 64), new string('b', 32), new string('3', 64) + "-service", new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
        byte[] active = Owner(files, record, new string('7', 64));
        var original = new NativeOwnerCustody.OwnerReference(record.Installation, record.Epoch, record.ServiceId, "17:1", new string('7', 64), NativeCanonical.Digest(active));
        Thermal(files, raw);
        if (valid)
        {
            _ = WindowsNativeThermalHistory.Read(files, [original]);
            using var retired = NativeOwnerCustody.AcquireRetiredOwner(files);
        }
        else
        {
            Assert.Throws<IOException>(() => WindowsNativeThermalHistory.Read(files, [original]));
            Assert.Throws<NativeRecoveryException>(() => NativeOwnerCustody.AcquireRetiredOwner(files));
        }
        Assert.Equal(raw, File.ReadAllBytes(Path.Combine(files.Root, "owner", "thermal-mutation.journal")));
    }
    [Fact]
    public void FanV3ObservedAutomaticProofPreservesLegacyBytesAndExactOwner()
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "fan-history-v3.json")));
        var v = vector.RootElement;
        Assert.Equal(v.GetProperty("canonical").GetString(), Encoding.UTF8.GetString(WindowsNativeFanHistory.Canonical(v.GetProperty("fan"))));
        Assert.Equal(v.GetProperty("intent").GetString(), NativeCanonical.Digest(WindowsNativeFanHistory.Canonical(v.GetProperty("fan"))));
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        var original = new NativeOwnerCustody.OwnerReference(new string('1', 32), new string('2', 32), new string('3', 64) + "-service", "17:1", new string('7', 64), new string('8', 64));
        foreach (string key in new[] { "released", "observedAutomatic", "retiredThenObservedAutomatic" })
        {
            string raw = v.GetProperty(key).GetString()!;
            Thermal(files, Bytes(raw)); _ = WindowsNativeThermalHistory.Read(files, [original]);
            var rows = raw.Split('\n', StringSplitOptions.RemoveEmptyEntries);
            var last = System.Text.Json.Nodes.JsonNode.Parse(rows[^1])!;
            last["caller_pid"] = 99;
            rows[^1] = last.ToJsonString();
            Thermal(files, Bytes(string.Join('\n', rows) + "\n"));
            Assert.Throws<IOException>(() => WindowsNativeThermalHistory.Read(files, [original]));
        }
        using var legacy = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "fan-history-v2.json")));
        Assert.False(WindowsNativeFanHistory.ValidProgress(legacy.RootElement.GetProperty("fan"), 51));
        Assert.True(WindowsNativeFanHistory.ValidProgress(v.GetProperty("fan"), 51));
        Assert.False(WindowsNativeFanHistory.Follows(v.GetProperty("fan"), 31, 51));
    }

    // v4 curve owners: an owned row at 30 is a ManualCurve firmware obligation, the release
    // settles it, and the retired owner reads; the Rust reader replays the same vector.
    [Fact]
    public void FanV4CurveOwnersReadClassifyAndRelease()
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "fan-history-v4.json")));
        foreach (var c in vector.RootElement.GetProperty("cases").EnumerateArray())
        {
            using var files = ManagedMailboxCorrectionTests.Bootstrap();
            var record = new NativeEpochRecord(NativeEpochPhase.Retired, new string('2', 32), new string('0', 64), 1, new string('1', 32), new string('a', 64), new string('b', 32), new string('3', 64) + "-service", new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
            byte[] active = Owner(files, record, new string('7', 64));
            var original = new NativeOwnerCustody.OwnerReference(record.Installation, record.Epoch, record.ServiceId, "17:1", new string('7', 64), NativeCanonical.Digest(active));
            Thermal(files, Bytes(c.GetProperty("owned").GetString()!));
            var owned = WindowsNativeThermalHistory.Read(files, [original], original).Handback!;
            Assert.Equal(("fan", 30, "ManualCurve"), (owned.OwnedFan!.Family, owned.OwnedFan.Progress, owned.OwnedFan.FanMode));
            Assert.Throws<IOException>(() => WindowsNativeThermalHistory.Read(files, [original]));
            Thermal(files, Bytes(c.GetProperty("released").GetString()!));
            Assert.True(WindowsNativeThermalHistory.Read(files, [original], original).Handback!.IsEmpty);
            _ = WindowsNativeThermalHistory.Read(files, [original]);
            using var retired = NativeOwnerCustody.AcquireRetiredOwner(files);
        }
    }

    // The Rust FanRecord consumes the same vector, so the two readers cannot drift.
    // Source 2 is limited and 3 unclassified external power.
    [Theory]
    [InlineData("fan-history-v3-limited-source.json", 2)]
    [InlineData("fan-history-v3-unclassified-source.json", 3)]
    public void PerformanceSelectorOnExternalPowerPassesReadAndRetiredOwner(string name, int source)
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, name)));
        var v = vector.RootElement;
        Assert.Equal(source, v.GetProperty("fan").GetProperty("source").GetInt32());
        Assert.Equal(v.GetProperty("canonical").GetString(), Encoding.UTF8.GetString(WindowsNativeFanHistory.Canonical(v.GetProperty("fan"))));
        Assert.Equal(v.GetProperty("intent").GetString(), NativeCanonical.Digest(WindowsNativeFanHistory.Canonical(v.GetProperty("fan"))));
        foreach (var rejected in v.GetProperty("rejected").EnumerateArray())
        {
            Assert.Throws<IOException>(() => WindowsNativeFanHistory.Canonical(rejected.GetProperty("fan")));
        }
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        var record = new NativeEpochRecord(NativeEpochPhase.Retired, new string('2', 32), new string('0', 64), 1, new string('1', 32), new string('a', 64), new string('b', 32), new string('3', 64) + "-service", new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
        byte[] active = Owner(files, record, new string('7', 64));
        var original = new NativeOwnerCustody.OwnerReference(record.Installation, record.Epoch, record.ServiceId, "17:1", new string('7', 64), NativeCanonical.Digest(active));
        Thermal(files, Bytes(v.GetProperty("released").GetString()!));
        _ = WindowsNativeThermalHistory.Read(files, [original]);
        using var retired = NativeOwnerCustody.AcquireRetiredOwner(files);
    }

    // A return to Automatic that writes the saved destination directly: Silent, Battery
    // Saver or Battery Balanced as one pair, or Custom with its two level setters. The Rust
    // FanRecord consumes the same vector.
    [Fact]
    public void DestinationReturnRecordsPassReadAndRetiredOwner()
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "fan-history-v3-destination-return.json")));
        var v = vector.RootElement;
        foreach (var c in v.GetProperty("cases").EnumerateArray())
        {
            var fan = c.GetProperty("fan");
            Assert.Equal(c.GetProperty("canonical").GetString(), Encoding.UTF8.GetString(WindowsNativeFanHistory.Canonical(fan)));
            Assert.Equal(c.GetProperty("intent").GetString(), NativeCanonical.Digest(WindowsNativeFanHistory.Canonical(fan)));
            int end = fan.TryGetProperty("custom", out _) ? 17 : 13;
            Assert.True(WindowsNativeFanHistory.ValidProgress(fan, (byte)end));
            Assert.False(WindowsNativeFanHistory.ValidProgress(fan, (byte)(end + 1)));
            Assert.True(WindowsNativeFanHistory.Follows(fan, (byte)end, 50));
            Assert.False(WindowsNativeFanHistory.Follows(fan, (byte)(end - 2), 50));
            using var files = ManagedMailboxCorrectionTests.Bootstrap();
            var record = new NativeEpochRecord(NativeEpochPhase.Retired, new string('2', 32), new string('0', 64), 1, new string('1', 32), new string('a', 64), new string('b', 32), new string('3', 64) + "-service", new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
            byte[] active = Owner(files, record, new string('7', 64));
            var original = new NativeOwnerCustody.OwnerReference(record.Installation, record.Epoch, record.ServiceId, "17:1", new string('7', 64), NativeCanonical.Digest(active));
            Thermal(files, Bytes(c.GetProperty("released").GetString()!));
            _ = WindowsNativeThermalHistory.Read(files, [original]);
            using var retired = NativeOwnerCustody.AcquireRetiredOwner(files);
        }
        foreach (var rejected in v.GetProperty("rejected").EnumerateArray())
        {
            Assert.Throws<IOException>(() => WindowsNativeFanHistory.Canonical(rejected.GetProperty("fan")));
        }
    }

    // Fan records on battery, under the battery selectors and under Silent: an owned row at
    // 30 is a firmware obligation with its mode, and the settled chain retires.
    [Fact]
    public void BatteryFanRecordsReadClassifyAndRelease()
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "fan-history-v3-battery-source.json")));
        foreach (var c in vector.RootElement.GetProperty("cases").EnumerateArray())
        {
            using var files = ManagedMailboxCorrectionTests.Bootstrap();
            var record = new NativeEpochRecord(NativeEpochPhase.Retired, new string('2', 32), new string('0', 64), 1, new string('1', 32), new string('a', 64), new string('b', 32), new string('3', 64) + "-service", new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
            byte[] active = Owner(files, record, new string('7', 64));
            var original = new NativeOwnerCustody.OwnerReference(record.Installation, record.Epoch, record.ServiceId, "17:1", new string('7', 64), NativeCanonical.Digest(active));
            string? mode = c.GetProperty("fan").GetProperty("intent").GetProperty("mode").GetInt32() switch { 1 => "Fixed", 2 => "ManualCurve", 3 => "Maximum", _ => null };
            if (mode is not null)
            {
                Thermal(files, Bytes(c.GetProperty("owned").GetString()!));
                var owned = WindowsNativeThermalHistory.Read(files, [original], original).Handback!;
                Assert.Equal(("fan", 30, mode), (owned.OwnedFan!.Family, owned.OwnedFan.Progress, owned.OwnedFan.FanMode));
                Assert.Throws<IOException>(() => WindowsNativeThermalHistory.Read(files, [original]));
            }
            Thermal(files, Bytes(c.GetProperty("settled").GetString()!));
            Assert.True(WindowsNativeThermalHistory.Read(files, [original], original).Handback!.IsEmpty);
            _ = WindowsNativeThermalHistory.Read(files, [original]);
            using var retired = NativeOwnerCustody.AcquireRetiredOwner(files);
        }
    }

    // Rows that close an interrupted fan, performance or battery change after a read-only
    // look; the Rust reader (fan_history.rs) consumes the same vector. Manual fans it proves
    // are an obligation to hand back exactly as a row at 30, and every other history retires.
    [Fact]
    public void ReconciledRowsReadAndClassifyAsTheRustReaderReadsThem()
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "thermal-reconcile-v1.json")));
        var v = vector.RootElement;
        string Journal(JsonElement c) => string.Concat(c.GetProperty("rows").EnumerateArray().Select(row => v.GetProperty("rows").GetProperty(row.GetString()!).GetString() + "\n"));
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        var record = new NativeEpochRecord(NativeEpochPhase.Retired, new string('2', 32), new string('0', 64), 1, new string('1', 32), new string('a', 64), new string('b', 32), new string('3', 64) + "-service", new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
        byte[] active = Owner(files, record, new string('7', 64));
        var original = new NativeOwnerCustody.OwnerReference(record.Installation, record.Epoch, record.ServiceId, "17:1", new string('7', 64), NativeCanonical.Digest(active));
        var accepted = v.GetProperty("accepted").EnumerateArray().ToArray();
        Assert.True(accepted.Length >= 46);
        foreach (var c in accepted)
        {
            string name = c.GetProperty("name").GetString()!;
            Thermal(files, Bytes(Journal(c)));
            Exception? failure = Record.Exception(() => WindowsNativeThermalHistory.Read(files, [original], original));
            Assert.True(failure is null, $"{name}: {failure}");
            var history = WindowsNativeThermalHistory.Read(files, [original], original);
            var handback = history.Handback!;
            Assert.True(handback.Pending is null && handback.AbandonedPrepared is null, name);
            // Schema 2 hands back HyperBoost that a look proved OpenBlade's own.
            bool entered = c.TryGetProperty("hyperBoost", out var hyperBoost) && hyperBoost.GetBoolean();
            Assert.True(history.OwnedHyperBoost is null != entered && history.OwnedHyperBoost is null or { Family: "hyperBoost", Progress: 5 }, name);
            // Who owns HyperBoost after each of its rows, as the Rust reader says it.
            if (c.TryGetProperty("hyperBoostAfter", out var after))
            {
                byte[] all = Bytes(Journal(c));
                int end = 0;
                foreach (var owns in after.EnumerateArray())
                {
                    end += all.AsSpan(end).IndexOf((byte)'\n') + 1;
                    Thermal(files, all[..end]);
                    Assert.True(WindowsNativeThermalHistory.Read(files, [original], original).OwnedHyperBoost is null != owns.GetBoolean(), $"{name}: {end}");
                }
                Assert.Equal(all.Length, end);
            }
            if (c.GetProperty("owned").GetBoolean())
            {
                Assert.True(handback.OwnedFan is { Family: "fan", Progress: 30, FanMode: "Fixed" }, name);
                Assert.Throws<IOException>(() => WindowsNativeThermalHistory.Read(files, [original]));
                Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, Assert.Throws<NativeRecoveryException>(() => NativeOwnerCustody.AcquireRetiredOwner(files)).Reason);
            }
            else
            {
                Assert.True(handback.IsEmpty, name);
                _ = WindowsNativeThermalHistory.Read(files, [original]);
                using var retired = NativeOwnerCustody.AcquireRetiredOwner(files);
            }
        }
        // The rows that close an entry on HyperBoost of nobody known come in one append. A cut of its
        // stage at any byte leaves the open row, and never an owner.
        string stage = Path.Combine(files.Root, "owner", "thermal-mutation.journal.pending");
        foreach ((string name, int added, int progress) in new[] { ("HyperBoost that may be somebody else's after an entry", 3, 4), ("HyperBoost after an entry cut in its last setter", 1, 3) })
        {
            byte[] unowned = Bytes(Journal(accepted.Single(c => c.GetProperty("name").GetString() == name)));
            int open = unowned.Length;
            for (int row = 0; row < added; row++) { open = unowned.AsSpan(0, open - 1).LastIndexOf((byte)'\n') + 1; }
            Thermal(files, unowned[..open]);
            for (int cut = 0; cut <= unowned.Length; cut++)
            {
                File.WriteAllBytes(stage, unowned[..cut]);
                var history = WindowsNativeThermalHistory.Read(files, [original], original);
                Assert.True(history.OwnedHyperBoost is null && history.Handback is { Pending: { Family: "hyperBoost" } pending, AbandonedPrepared: null } && pending.Progress == progress, $"{name}: {cut}");
            }
            File.Delete(stage);
        }
        var refused = v.GetProperty("refused").EnumerateArray().ToArray();
        Assert.True(refused.Length >= 61);
        foreach (var c in refused)
        {
            string name = c.GetProperty("name").GetString()!;
            Thermal(files, Bytes(Journal(c)));
            Assert.True(Record.Exception(() => WindowsNativeThermalHistory.Read(files, [original], original)) is IOException, name);
            Assert.True(Record.Exception(() => WindowsNativeThermalHistory.Read(files, [original])) is IOException, name);
        }
    }

    // A reader without a row refuses it as this one refuses the rejected rows, and what it
    // cannot read stays: the journal keeps its bytes and the owner is not retired.
    [Fact]
    public void RefusedFanRecordsKeepTheirJournalAndFenceTheOwner()
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "fan-history-v3-battery-source.json")));
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        var record = new NativeEpochRecord(NativeEpochPhase.Retired, new string('2', 32), new string('0', 64), 1, new string('1', 32), new string('a', 64), new string('b', 32), new string('3', 64) + "-service", new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
        byte[] active = Owner(files, record, new string('7', 64));
        var original = new NativeOwnerCustody.OwnerReference(record.Installation, record.Epoch, record.ServiceId, "17:1", new string('7', 64), NativeCanonical.Digest(active));
        byte[] Prepared(JsonElement c)
        {
            string fan = c.GetProperty("fan").GetRawText();
            byte[] row = Bytes(NativeFanCurveHistoryTests.Row(fan, NativeCanonical.Digest(Bytes(fan)), 0));
            Thermal(files, row);
            return row;
        }
        foreach (var c in vector.RootElement.GetProperty("cases").EnumerateArray())
        {
            _ = Prepared(c);
            _ = WindowsNativeThermalHistory.Read(files, [original], original);
        }
        foreach (var c in vector.RootElement.GetProperty("rejected").EnumerateArray())
        {
            byte[] row = Prepared(c);
            Assert.Throws<IOException>(() => WindowsNativeThermalHistory.Read(files, [original], original));
            Assert.ThrowsAny<IOException>(() => NativeOwnerCustody.AcquireRetiredOwner(files));
            Assert.Equal(row, File.ReadAllBytes(Path.Combine(files.Root, "owner", "thermal-mutation.journal")));
        }
    }

    // The Rust host producer writes these exact bytes and the Rust domain reader
    // consumes the same vector: an owner recorded under Balanced, closed by 51
    // while firmware reports Automatic fans under Performance.
    [Fact]
    public void ForeignSelectorAutomaticCloseSettlesReadClassifyAndRetiredOwner()
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "fan-history-v3-foreign-selector-automatic.json")));
        var v = vector.RootElement;
        string nonce = v.GetProperty("owner").GetString()!;
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        var record = new NativeEpochRecord(NativeEpochPhase.Retired, new string('2', 32), new string('0', 64), 1, new string('1', 32), new string('a', 64), new string('b', 32), new string('3', 64) + "-service", new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
        byte[] active = Owner(files, record, nonce);
        var original = new NativeOwnerCustody.OwnerReference(record.Installation, record.Epoch, record.ServiceId, "17:1", nonce, NativeCanonical.Digest(active));
        // The stuck journal: the owner row at 30 remains a firmware handback obligation.
        Thermal(files, Bytes(v.GetProperty("owned").GetString()!));
        var owned = WindowsNativeThermalHistory.Read(files, [original], original).Handback!;
        Assert.Equal(("fan", 30, "Fixed"), (owned.OwnedFan!.Family, owned.OwnedFan.Progress, owned.OwnedFan.FanMode));
        Assert.Throws<IOException>(() => WindowsNativeThermalHistory.Read(files, [original]));
        Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, Assert.Throws<NativeRecoveryException>(() => NativeOwnerCustody.AcquireRetiredOwner(files)).Reason);
        // Either no-setter close leaves nothing to hand back and no retirement fence.
        Thermal(files, Bytes(v.GetProperty("closed").GetString()!));
        Assert.True(WindowsNativeThermalHistory.Read(files, [original], original).Handback!.IsEmpty);
        var history = WindowsNativeThermalHistory.Read(files, [original]);
        using var retired = NativeOwnerCustody.AcquireRetiredOwner(files);
        Assert.Equal(history.Commitment, retired.Thermal.Commitment);
    }

    public static IEnumerable<object[]> RetainedFanCallerScopeCases()
    {
        using var vectors = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "fan-caller-scope-chains.json")));
        foreach (var item in vectors.RootElement.GetProperty("cases").EnumerateArray())
        {
            yield return [item.GetProperty("name").GetString()!, item.GetProperty("valid").GetBoolean()];
        }
    }
    [Theory]
    [MemberData(nameof(RetainedFanCallerScopeCases))]
    public void RetainedFanCallerScopeSurvivesRetiredRequestChains(string name, bool valid)
    {
        using var vectors = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "fan-caller-scope-chains.json")));
        var item = vectors.RootElement.GetProperty("cases").EnumerateArray().Single(c => c.GetProperty("name").GetString() == name);
        byte[] raw = Bytes(item.GetProperty("journal").GetString()!);
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        var record = new NativeEpochRecord(NativeEpochPhase.Retired, new string('2', 32), new string('0', 64), 1, new string('1', 32), new string('a', 64), new string('b', 32), new string('3', 64) + "-service", new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
        byte[] active = Owner(files, record, new string('7', 64));
        var original = new NativeOwnerCustody.OwnerReference(record.Installation, record.Epoch, record.ServiceId, "17:1", new string('7', 64), NativeCanonical.Digest(active));
        Thermal(files, raw);
        if (valid)
        {
            var history = WindowsNativeThermalHistory.Read(files, [original]);
            using var retired = NativeOwnerCustody.AcquireRetiredOwner(files);
            Assert.Equal(history.Commitment, retired.Thermal.Commitment);
        }
        else
        {
            Assert.Throws<IOException>(() => WindowsNativeThermalHistory.Read(files, [original]));
            Assert.Equal(raw, File.ReadAllBytes(Path.Combine(files.Root, "owner", "thermal-mutation.journal")));
            Assert.Throws<NativeRecoveryException>(() => NativeOwnerCustody.AcquireRetiredOwner(files));
        }
        Assert.Equal(raw, File.ReadAllBytes(Path.Combine(files.Root, "owner", "thermal-mutation.journal")));
    }


    [Fact]
    public void BatteryV1CanonicalRowsRequireOriginalSignedFamilyAndPreserveFanHandback()
    {
        using var v = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "battery-history-v1.json")));
        var vector = v.RootElement;
        Assert.Equal(vector.GetProperty("canonical").GetString(), Encoding.UTF8.GetString(WindowsNativeBatteryHistory.Canonical(vector.GetProperty("battery"))));
        Assert.Equal(vector.GetProperty("intent").GetString(), NativeCanonical.Digest(WindowsNativeBatteryHistory.Canonical(vector.GetProperty("battery"))));
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        var original = new NativeOwnerCustody.OwnerReference(new string('1', 32), new string('2', 32), new string('3', 64) + "-service", "17:1", new string('7', 64), new string('8', 64));
        var record = new NativeEpochRecord(NativeEpochPhase.Retired, original.Epoch, new string('0', 64), 1, original.Installation, new string('a', 64), new string('b', 32), original.Service, new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
        var old = NativeArtifact.Inspect([.. WindowsNativeEpochTests.Image("service", nonce: '3', schema: 2, fan: true)], "service", new string('a', 40));
        var producer = NativeArtifact.Inspect([.. WindowsNativeEpochTests.Image("service", nonce: '3', schema: 2, battery: true)], "service", new string('a', 40));
        Assert.Equal("service-battery-policy-v1", producer.StartupPolicy);
        var launches = new Dictionary<string, byte[]> { { "17-1.bin", [] } };
        foreach (string key in new[] { "standalone", "released" })
        {
            Thermal(files, Bytes(vector.GetProperty(key).GetString()!)); var history = WindowsNativeThermalHistory.Read(files, [original]);
            Assert.Throws<IOException>(() => history.Generation(record, old, [original], launches)); Assert.NotEmpty(history.Generation(record, producer, [original], launches));
        }
        foreach (string key in new[] { "interleaved", "legacyRejected" }) { Thermal(files, Bytes(vector.GetProperty(key).GetString()!)); Assert.ThrowsAny<IOException>(() => WindowsNativeThermalHistory.Read(files, [original])); }
        // The invalid byte has a matching canonical payload digest, so rejection
        // must enforce the byte range rather than merely detect a stale hash.
        string oversized = vector.GetProperty("oversizedBaselineRejected").GetString()!;
        using (var row = JsonDocument.Parse(oversized.Split('\n')[0]))
        {
            Assert.Equal(454, row.RootElement.GetProperty("battery").GetProperty("baseline").GetInt32());
            Assert.Equal(row.RootElement.GetProperty("intent").GetString(), NativeCanonical.Digest(Bytes(row.RootElement.GetProperty("battery").GetRawText())));
        }
        Thermal(files, Bytes(oversized));
        Assert.Throws<IOException>(() => WindowsNativeThermalHistory.Read(files, [original]));
        string released = vector.GetProperty("released").GetString()!;
        foreach (string bad in new[] { released.Replace("\"caller_pid\":44", "\"caller_pid\":0", StringComparison.Ordinal), released.Replace("\"progress\":62", "\"progress\":5", StringComparison.Ordinal), released.Replace("\"target\":198", "\"target\":-0", StringComparison.Ordinal) }) { Thermal(files, Bytes(bad)); Assert.ThrowsAny<Exception>(() => WindowsNativeThermalHistory.Read(files, [original])); }
    }
    public static IEnumerable<object[]> BatteryCorrectionCases()
    {
        using var v = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "battery-history-v1.json")));
        foreach (var item in v.RootElement.GetProperty("corrections").EnumerateArray())
        {
            foreach (bool rolled in new[] { false, true }) { yield return [item.GetProperty("name").GetString()!, item.GetProperty("valid").GetBoolean(), rolled]; }
        }
    }
    [Theory]
    [MemberData(nameof(BatteryCorrectionCases))]
    public void BatteryCorrectionCompleteRehashedVectorsUseOriginalProof(string name, bool valid, bool rolled)
    {
        using var v = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "battery-history-v1.json")));
        var item = v.RootElement.GetProperty("corrections").EnumerateArray().Single(c => c.GetProperty("name").GetString() == name);
        byte[] raw = Bytes(item.GetProperty("journal").GetString()!);
        Assert.Equal(item.GetProperty("sha256").GetString(), NativeCanonical.Digest(raw));
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        var record = new NativeEpochRecord(NativeEpochPhase.Retired, new string('2', 32), new string('0', 64), 1, new string('1', 32), new string('a', 64), new string('b', 32), new string('3', 64) + "-service", new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
        byte[] active = Owner(files, record, new string('7', 64));
        var original = new NativeOwnerCustody.OwnerReference(record.Installation, record.Epoch, record.ServiceId, "17:1", new string('7', 64), NativeCanonical.Digest(active));
        var producer = NativeArtifact.Inspect([.. WindowsNativeEpochTests.Image("service", nonce: '3', schema: 2, battery: true)], "service", new string('a', 40));
        var launches = new Dictionary<string, byte[]> { { "17-1.bin", [] } };
        if (rolled) { Roll(files, Bytes(item.GetProperty("archivedJournal").GetString()!), []); } else { Thermal(files, raw); }
        var before = Directory.EnumerateFiles(Path.Combine(files.Root, "owner"), "*", SearchOption.AllDirectories).ToDictionary(p => p, File.ReadAllBytes);
        if (valid)
        {
            var history = WindowsNativeThermalHistory.Read(files, [original]);
            Assert.NotEmpty(history.Generation(record, producer, [original], launches));
            using var retired = NativeOwnerCustody.AcquireRetiredOwner(files);
            Assert.Equal(history.Commitment, retired.Thermal.Commitment);
        }
        else
        {
            Assert.Throws<IOException>(() => WindowsNativeThermalHistory.Read(files, [original]));
            Assert.Throws<NativeRecoveryException>(() => NativeOwnerCustody.AcquireRetiredOwner(files));
        }
        foreach (var pair in before) { Assert.Equal(pair.Value, File.ReadAllBytes(pair.Key)); }
    }

    [Fact]
    public void TemporaryChargeV1RehashedHistoriesRequireOwnProducerAndPreserveOriginalCreator()
    {
        using var v = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "temporary-charge-history-v1.json")));
        var vector = v.RootElement;
        Assert.Equal(vector.GetProperty("canonical").GetString(), Encoding.UTF8.GetString(WindowsNativeTemporaryChargeHistory.Canonical(vector.GetProperty("tfc"))));
        Assert.Equal(vector.GetProperty("intent").GetString(), NativeCanonical.Digest(WindowsNativeTemporaryChargeHistory.Canonical(vector.GetProperty("tfc"))));
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        var original = new NativeOwnerCustody.OwnerReference(new string('1', 32), new string('2', 32), new string('3', 64) + "-service", "17:1", new string('7', 64), new string('8', 64));
        var epoch = new NativeEpochRecord(NativeEpochPhase.Retired, original.Epoch, new string('0', 64), 1, original.Installation, new string('a', 64), new string('b', 32), original.Service, new string('c', 64) + "-agent", new string('0', 64), new string('d', 64));
        var old = NativeArtifact.Inspect([.. WindowsNativeEpochTests.Image("service", nonce: '3', schema: 2, battery: true)], "service", new string('a', 40));
        var producer = NativeArtifact.Inspect([.. WindowsNativeEpochTests.Image("service", nonce: '3', schema: 2, temporary: true)], "service", new string('a', 40));
        Assert.Equal("service-temporary-charge-v1", producer.StartupPolicy);
        var agent = NativeArtifact.Inspect([.. WindowsNativeEpochTests.Image("agent", nonce: '3', schema: 2, temporary: true)], "agent", new string('a', 40));
        Assert.False(agent.TemporaryChargeMutation); Assert.Equal("none", agent.Capabilities);
        var launches = new Dictionary<string, byte[]> { { "17-1.bin", [] } };
        foreach (var item in vector.GetProperty("cases").EnumerateArray())
        {
            byte[] raw = Bytes(item.GetProperty("journal").GetString()!); Thermal(files, raw);
            if (item.GetProperty("valid").GetBoolean())
            {
                var history = WindowsNativeThermalHistory.Read(files, [original]);
                Assert.Throws<IOException>(() => history.Generation(epoch, old, [original], launches));
                Assert.NotEmpty(history.Generation(epoch, producer, [original], launches));
                // Re-check after the compatible proof: no cached broadening.
                Assert.Throws<IOException>(() => history.Generation(epoch, old, [original], launches));
            }
            else { Assert.ThrowsAny<Exception>(() => WindowsNativeThermalHistory.Read(files, [original])); }
            Assert.Equal(raw, File.ReadAllBytes(Path.Combine(files.Root, "owner", "thermal-mutation.journal")));
        }
    }
    // One owner run of a process: the listed phases as consecutive records after previous.
    private static byte[]? Run(WindowsNativeEpochFiles files, NativeEpochRecord record, string nonce, string process, ulong start, byte[]? previous, params string[] phases)
    {
        foreach (string phase in phases)
        {
            byte[] bytes = NativeCanonical.Lines("OpenBlade.NativeOwner.v1", phase, start.ToString(CultureInfo.InvariantCulture), previous is null ? new string('0', 64) : NativeCanonical.Digest(previous), record.Installation, record.Epoch, record.ServiceId, process, nonce);
            files.Publish(Path.Combine(files.Root, "owner", $"owner-{start++:D20}.bin"), bytes);
            previous = bytes;
        }
        return previous;
    }
    private static void Launch(WindowsNativeEpochFiles files, NativeEpochRecord record, uint pid, long created, bool drain)
    {
        string attempts = Path.Combine(files.Root, record.Epoch, "attempts");
        if (!File.Exists(Path.Combine(attempts, $"launch-{pid}-{created}.bin"))) { NativeRecoveryTests.AddAttempt(files, record, pid, created, false); }
        if (!drain) { return; }
        byte[] launch = File.ReadAllBytes(Path.Combine(attempts, $"launch-{pid}-{created}.bin"));
        files.Publish(Path.Combine(attempts, $"drain-{pid}-{created}.bin"), NativeCanonical.Lines("OpenBlade.NativeTransportDrain.v1", record.Epoch, NativeCanonical.Digest(launch), pid.ToString(CultureInfo.InvariantCulture), created.ToString(CultureInfo.InvariantCulture)));
    }
    // The histories durable_owner.rs judges from the same file
    // (both_readers_judge_the_shared_owner_histories_alike): what loads there
    // is walked here, and Setup finds a retired owner exactly where a later
    // native process finds a clean end.
    [Fact]
    public void SharedOwnerHistoriesAreJudgedAsTheNativeReaderJudgesThem()
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "native-owner-chain-v1.json")));
        var runs = vector.RootElement.GetProperty("runs");
        int cases = 0;
        foreach (var test in vector.RootElement.GetProperty("cases").EnumerateArray())
        {
            string name = test.GetProperty("name").GetString()!;
            using var files = ManagedMailboxCorrectionTests.Bootstrap();
            (int At, string Kind)? fault = test.TryGetProperty("fault", out var f) ? (f.GetProperty("at").GetInt32(), f.GetProperty("kind").GetString()!) : null;
            var written = new List<byte[]>();
            int active = 0;
            foreach (var run in test.GetProperty("history").EnumerateArray())
            {
                var identity = runs.GetProperty(run[0].GetString()!);
                // An unretired last owner is looked up in its epoch's attempts.
                Directory.CreateDirectory(Path.Combine(files.Root, identity.GetProperty("epoch").GetString()!, "attempts"));
                foreach (string phase in run[1].GetString()!.Split(' '))
                {
                    int at = written.Count;
                    string? kind = fault is { } applied && applied.At <= at ? applied.Kind : null;
                    int prior = kind == "fork" && fault!.Value.At == at ? at - 2 : at - 1;
                    ulong sequence = (ulong)at + 1 + (kind == "gap" ? 1UL : 0UL);
                    byte[] bytes = NativeCanonical.Lines("OpenBlade.NativeOwner.v1", phase, sequence.ToString(CultureInfo.InvariantCulture), prior < 0 ? new string('0', 64) : NativeCanonical.Digest(written[prior]),
                        identity.GetProperty("installation").GetString()!, identity.GetProperty("epoch").GetString()!, identity.GetProperty("artifact").GetString()!, identity.GetProperty("process").GetString()!, identity.GetProperty("nonce").GetString()!);
                    files.Publish(Path.Combine(files.Root, "owner", $"owner-{sequence:D20}.bin"), kind == "torn" && fault!.Value.At == at ? bytes[..(bytes.Length / 2)] : bytes);
                    written.Add(bytes);
                    if (phase == "Active") { active++; }
                }
            }
            Assert.True(fault is null || fault.Value.At < written.Count, name);
            bool loads = test.GetProperty("loads").GetBoolean(), retired = test.GetProperty("retired").GetBoolean();
            if (retired)
            {
                using var owner = NativeOwnerCustody.AcquireRetiredOwner(files);
                Assert.True(loads, name);
                Assert.Equal(active, owner.References.Length);
            }
            else
            {
                var error = Assert.Throws<NativeRecoveryException>(() => NativeOwnerCustody.AcquireRetiredOwner(files));
                Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, error.Reason);
                // A history that loads is refused only for its unretired last owner.
                Assert.True(loads == (error.InnerException?.Message == "Native ownership drain remains unresolved; enrollment was preserved."), name + ": " + error.InnerException?.Message);
            }
            cases++;
        }
        Assert.Equal(43, cases);
        Assert.Equal(4096, NativeOwnerCustody.MaximumRecords);
    }
    // The bound is a comparison, not only a number: a history of exactly
    // MaximumRecords loads and retires, and one record more is refused for
    // its length, as durable_owner.rs refuses it.
    [Fact]
    public void AnOwnerHistoryLoadsAtItsBoundAndNotPastIt()
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        string artifact = new string('3', 64) + "-service";
        string[] whole = ["Reserved", "Active", "Retiring", "Retired"];
        byte[]? previous = null;
        int sequence = 0;
        void Append(string phase, int run)
        {
            byte[] bytes = NativeCanonical.Lines("OpenBlade.NativeOwner.v1", phase, (++sequence).ToString(CultureInfo.InvariantCulture), previous is null ? new string('0', 64) : NativeCanonical.Digest(previous),
                new string('1', 32), new string('2', 32), artifact, $"{run}:1", run.ToString("x64", CultureInfo.InvariantCulture));
            // Written directly: the reader checks each file as it finds it, and
            // 4,097 guarded publications would take most of the run.
            File.WriteAllBytes(Path.Combine(files.Root, "owner", $"owner-{sequence:D20}.bin"), bytes);
            previous = bytes;
        }
        // Successive processes of one generation, each a whole run.
        int runs = NativeOwnerCustody.MaximumRecords / whole.Length;
        for (int run = 1; run <= runs; run++) { foreach (string phase in whole) { Append(phase, run); } }
        Assert.Equal(NativeOwnerCustody.MaximumRecords, sequence);
        using (var owner = NativeOwnerCustody.AcquireRetiredOwner(files)) { Assert.Equal(runs, owner.References.Length); }
        Append("Reserved", runs + 1);
        var error = Assert.Throws<NativeRecoveryException>(() => NativeOwnerCustody.AcquireRetiredOwner(files));
        Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, error.Reason);
        Assert.Equal("Native owner history exceeds its bound.", error.InnerException?.Message);
    }
    // A Service that stopped cleanly and started again in the same generation
    // leaves two launches and two owner runs of one epoch. Retirement, the
    // generation proof, managed resolution and the next epoch take them as one
    // generation, and refuse each partial form of the restart.
    [Fact]
    public async Task ARestartedServiceRetiresAsOneGeneration()
    {
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap(); using var managed = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages(mutation: true);
        var storage = new ManagedMailboxStorage(() => false, () => throw new InvalidOperationException("No legacy root"), () => managed.RetainFixtureView());
        var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
        using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(managed, packages, run, '6');
        NativeEpochRecord record;
        using (var tx = WindowsNativeEpochTransaction.Begin(epochs.RetainFixtureView(), packages.Native, Guid.ParseExact(new string('6', 32), "N"), managedTransfer: transfer, storage: storage))
        { record = tx.Record; tx.MarkStartupSubmitted(); Launch(epochs, record, 17, 1, drain: true); tx.CommitAfterBoundReadiness(new string('e', 64)); }
        string directory = Path.Combine(epochs.Root, record.Epoch);
        string first = new('4', 64), second = new('5', 64);
        string[] whole = ["Reserved", "Active", "Retiring", "Retired"];
        byte[] retired = Run(epochs, record, first, "17:1", 1, null, whole)!;
        Thermal(epochs, Rows(first, 0, 2, confirmed: true));
        byte[] proofOfOne;
        using (var owner = NativeOwnerCustody.AcquireRetiredOwner(epochs))
        { proofOfOne = WindowsNativeAttemptHistory.RequireDrained(epochs, record, directory, packages.Native.Service, owner); }
        // The second process: launched, still the owner.
        Launch(epochs, record, 18, 2, drain: false);
        byte[] active = Run(epochs, record, second, "18:2", 5, retired, "Reserved", "Active")!;
        Thermal(epochs, [.. Rows(first, 0, 2, confirmed: true), .. Rows(second, 2, 3)]);
        Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, Assert.Throws<NativeRecoveryException>(() => NativeOwnerCustody.AcquireRetiredOwner(epochs)).Reason);
        // It retired its owner but has not drained.
        _ = Run(epochs, record, second, "18:2", 7, active, "Retiring", "Retired");
        using (var owner = NativeOwnerCustody.AcquireRetiredOwner(epochs))
        {
            Assert.Equal(2, owner.References.Length);
            Assert.Equal(NativeRecoveryReason.MissingAttemptDrain, Assert.Throws<NativeRecoveryException>(() => WindowsNativeAttemptHistory.RequireDrained(epochs, record, directory, packages.Native.Service, owner)).Reason);
        }
        Launch(epochs, record, 18, 2, drain: true);
        using (var selection = await WindowsNativeInstalledSelection.OpenAsync(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView(), default)) { selection.RetireRecoverableSelection(18, 2); record = selection.Record; }
        using (var owner = NativeOwnerCustody.AcquireRetiredOwner(epochs))
        {
            byte[] proof = WindowsNativeAttemptHistory.RequireDrained(epochs, record, directory, packages.Native.Service, owner);
            Assert.Equal(8, ManagedMailboxNativeCustody.ParseRetirement(proof).Length);
            // Both runs and both launches are in the proof.
            Assert.NotEqual(proofOfOne, proof);
            // An owner run whose process this generation never launched is not its own.
            File.Move(Path.Combine(directory, "attempts", "launch-18-2.bin"), Path.Combine(epochs.Root, "launch-18-2.bin"));
            File.Move(Path.Combine(directory, "attempts", "drain-18-2.bin"), Path.Combine(epochs.Root, "drain-18-2.bin"));
            Assert.ThrowsAny<IOException>(() => WindowsNativeAttemptHistory.RequireDrained(epochs, record, directory, packages.Native.Service, owner));
            File.Move(Path.Combine(epochs.Root, "launch-18-2.bin"), Path.Combine(directory, "attempts", "launch-18-2.bin"));
            File.Move(Path.Combine(epochs.Root, "drain-18-2.bin"), Path.Combine(directory, "attempts", "drain-18-2.bin"));
            Assert.Equal(proof, WindowsNativeAttemptHistory.RequireDrained(epochs, record, directory, packages.Native.Service, owner));
        }
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView())) { ManagedMailboxRecovery.Resolve(managed, native, _ => { }); }
        // The next generation follows the restarted one's second run.
        using var later = ManagedMailboxCorrectionTests.SignedTransfer(managed, packages, run with { Run = new string('c', 32), Process = "19:102" }, 'c');
        using var next = WindowsNativeEpochTransaction.Begin(epochs.RetainFixtureView(), packages.Native, Guid.ParseExact(new string('c', 32), "N"), managedTransfer: later, storage: storage);
        Assert.Equal(2, next.Record.Ordinal); Assert.NotEqual(record.Epoch, next.Record.Epoch);
        // The pinned predecessor reader never saw a restart: it refuses the history whole.
        Assert.ThrowsAny<IOException>(() => PinnedPredecessorThermalTrustLifecycle.RequireOwnerRetired(epochs));
    }
}
