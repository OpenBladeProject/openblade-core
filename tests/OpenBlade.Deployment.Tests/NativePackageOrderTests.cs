using System.Security.Cryptography;
using System.Text;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// No native package starts below the highest signed sequence that ran in the
// store, and history that cannot be checked refuses every one. Private
// filesystem only; nothing is started.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class NativePackageOrderTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    private static readonly LocalDevNativePackageTrust Trust = LocalDevNativePackageTrust.Default;

    private static NativeEpochRecord Current(WindowsNativeEpochFiles files) => NativeEpochRecord.Parse(files.ReadCurrent()!);

    private static string Commit(WindowsNativeEpochFiles files, WindowsNativePackage package)
    {
        using var epoch = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        epoch.MarkStartupSubmitted();
        epoch.CommitAfterBoundReadiness(new string('e', 64));
        return epoch.GenerationDirectory;
    }

    private static Dictionary<string, string> Snapshot(WindowsNativeEpochFiles files) =>
        Directory.EnumerateFileSystemEntries(files.Root, "*", SearchOption.AllDirectories).ToDictionary(path => path,
            path => Directory.Exists(path) ? "" : Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(path))), StringComparer.Ordinal);

    private static async Task<NativeRecoveryReason> RefusedAsync(WindowsNativeEpochFiles files, WindowsNativePackage incoming)
    {
        var before = Snapshot(files);
        // Setup's judgement before it changes anything, and Begin's own.
        var early = await Assert.ThrowsAsync<NativeRecoveryException>(() =>
            WindowsNativeInstalledSelection.OpenForSetupAsync(Trust, files.RetainFixtureView(), default, incoming));
        var reservation = new NativeEpochReservation();
        var late = Assert.Throws<NativeRecoveryException>(() => WindowsNativeEpochTransaction.Begin(files, incoming, Guid.NewGuid(), reservation: reservation));
        Assert.Equal(early.Reason, late.Reason);
        Assert.Null(reservation.Epoch);
        Assert.Equal(before, Snapshot(files));
        return early.Reason;
    }

    [Fact]
    public async Task OnlyANewerPackageOrTheSameOneFollowsWhatRan()
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var ran = await WindowsNativeEpochTests.Package(files, schema: 2, sequence: 20);
        Commit(files, ran);

        using var older = await WindowsNativeEpochTests.Package(files, nonce: 'c', schema: 2, sequence: 19);
        Assert.Equal(NativeRecoveryReason.OlderThanHistory, await RefusedAsync(files, older));
        using var other = await WindowsNativeEpochTests.Package(files, nonce: 'c', schema: 2, sequence: 20);
        Assert.Equal(NativeRecoveryReason.OlderThanHistory, await RefusedAsync(files, other));

        // A repair, then an update.
        using var newer = await WindowsNativeEpochTests.Package(files, nonce: 'c', schema: 2, sequence: 21);
        foreach (var next in new[] { ran, newer })
        {
            using (var selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(Trust, files.RetainFixtureView(), default, next))
            { Assert.Equal(NativeCanonical.Digest(ran.Record), selection!.Record.Package); }
            Commit(files, next);
            Assert.Equal(NativeCanonical.Digest(next.Record), Current(files).Package);
        }
        // The highest one counts, not the last or the first.
        Assert.Equal(NativeRecoveryReason.OlderThanHistory, await RefusedAsync(files, ran));
    }

    // Power was lost while a version was being committed. Setup would finish that
    // first, so an older package is refused before it and the store stays as it was.
    [Theory]
    [InlineData((int)NativeEpochBoundary.PhaseWritten)]
    [InlineData((int)NativeEpochBoundary.FrontierWritten)]
    public async Task AnInterruptedPublicationIsOrderedBeforeItIsFinished(int cut)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var ran = await WindowsNativeEpochTests.Package(files, schema: 2, sequence: 20);
        using var older = await WindowsNativeEpochTests.Package(files, nonce: 'c', schema: 2, sequence: 19);
        using var newer = await WindowsNativeEpochTests.Package(files, nonce: 'c', schema: 2, sequence: 21);
        using (var epoch = WindowsNativeEpochTransaction.Begin(files, ran, Guid.NewGuid()))
        {
            epoch.MarkStartupSubmitted();
            Assert.Throws<IOException>(() => epoch.CommitAfterBoundReadiness(new string('e', 64),
                boundary => { if ((int)boundary == cut) { throw new IOException("power lost"); } }));
        }
        Assert.Equal(cut == (int)NativeEpochBoundary.FrontierWritten ? NativeInstallationState.InterruptedPublication : NativeInstallationState.Selected,
            WindowsNativeRecoveryState.Inspect(files).State);
        var before = Snapshot(files);
        Assert.Equal(NativeRecoveryReason.OlderThanHistory, (await Assert.ThrowsAsync<NativeRecoveryException>(() =>
            WindowsNativeInstalledSelection.OpenForSetupAsync(Trust, files.RetainFixtureView(), default, older))).Reason);
        Assert.Equal(before, Snapshot(files));
        using var selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(Trust, files.RetainFixtureView(), default, newer);
        Assert.Equal(NativeCanonical.Digest(ran.Record), selection!.Record.Package);
    }

    [Fact]
    public async Task ASetupThatInstallsNoNativePackageIsNotOrdered()
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var ran = await WindowsNativeEpochTests.Package(files, schema: 2, sequence: 20);
        Commit(files, ran);
        using var selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(Trust, files.RetainFixtureView(), default);
        Assert.Equal(20, ran.Sequence);
        Assert.Equal(NativeEpochPhase.Committed, selection!.Record.Phase);
    }

    [Theory]
    [InlineData("none", true)]
    [InlineData("never-started", true)]
    [InlineData("submission", false)]
    [InlineData("committed", false)]
    [InlineData("attempt", false)]
    [InlineData("no-attempts-folder", false)]
    public async Task OnlyAPackageThatMayHaveRunCounts(string evidence, bool admitted)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var first = await WindowsNativeEpochTests.Package(files, schema: 2, sequence: 20);
        using var older = await WindowsNativeEpochTests.Package(files, nonce: 'c', schema: 2, sequence: 19);
        string directory;
        var request = Guid.NewGuid();
        var reservation = new NativeEpochReservation();
        using (var epoch = WindowsNativeEpochTransaction.Begin(files, first, request, reservation: reservation)) { directory = epoch.GenerationDirectory; }
        string attempts = Path.Combine(directory, "attempts");
        switch (evidence)
        {
            case "none": break;
            case "never-started": await WindowsNativeUnstartedEpoch.RetireAsync(files, first, request, reservation, null, default); break;
            case "submission": files.Publish(Path.Combine(directory, "submission.bin"), "submitted"u8.ToArray()); break;
            case "committed": files.Publish(Path.Combine(directory, "Committed.bin"), "committed"u8.ToArray()); break;
            case "attempt": files.Publish(Path.Combine(attempts, "launch-1.bin"), "launched"u8.ToArray()); break;
            case "no-attempts-folder": Directory.Delete(attempts, recursive: true); break;
            default: throw new ArgumentOutOfRangeException(nameof(evidence));
        }
        using var writer = files.AcquireWriter();
        var error = Record.Exception(() => NativePackageOrder.RequireNotOlder(files, Trust, older));
        if (admitted) { Assert.Null(error); }
        else { Assert.Equal(NativeRecoveryReason.OlderThanHistory, Assert.IsType<NativeRecoveryException>(error).Reason); }
    }

    // Unknown is not absent: a newer package is refused too.
    [Theory]
    [InlineData("origin.bin", false)]
    [InlineData("package.bin", false)]
    [InlineData("release.json", false)]
    [InlineData("release.sig", false)]
    [InlineData("verification.bin", false)]
    [InlineData("origin.bin", true)]
    [InlineData("package.bin", true)]
    [InlineData("release.json", true)]
    [InlineData("release.sig", true)]
    [InlineData("verification.bin", true)]
    public async Task HistoryThatCannotBeCheckedRefusesEveryNativePackage(string record, bool missing)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var ran = await WindowsNativeEpochTests.Package(files, schema: 2, sequence: 20);
        string path = Path.Combine(Commit(files, ran), record);
        if (missing) { File.Delete(path); }
        else
        {
            byte[] bytes = File.ReadAllBytes(path);
            bytes[0] ^= 1;
            File.WriteAllBytes(path, bytes);
        }
        using var newer = await WindowsNativeEpochTests.Package(files, nonce: 'c', schema: 2, sequence: 21);
        Assert.Equal(NativeRecoveryReason.PackageHistoryUnreadable, await RefusedAsync(files, newer));
        Assert.Equal(NativeRecoveryReason.PackageHistoryUnreadable, await RefusedAsync(files, ran));
    }

    [Theory]
    [InlineData("lost")]
    [InlineData("unknown-folder")]
    [InlineData("selection")]
    [InlineData("older-release")]
    [InlineData("older-package")]
    [InlineData("older-generation")]
    [InlineData("other-installation")]
    [InlineData("changed-release")]
    public async Task HistoryThatIsIncompleteOrSwappedRefusesEveryNativePackage(string fault)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var first = await WindowsNativeEpochTests.Package(files, schema: 2, sequence: 10);
        using var second = await WindowsNativeEpochTests.Package(files, nonce: 'c', schema: 2, sequence: 20);
        string older = Commit(files, first), newer = Commit(files, second);
        void Take(params string[] names) { foreach (string name in names) { File.Copy(Path.Combine(older, name), Path.Combine(newer, name), overwrite: true); } }
        switch (fault)
        {
            case "lost": Directory.Delete(newer, recursive: true); break;
            case "unknown-folder": Directory.CreateDirectory(Path.Combine(files.Root, "somewhere")); break;
            case "selection": File.WriteAllBytes(Directory.EnumerateFiles(files.Root, "selection-*.bin").Order(StringComparer.Ordinal).First(), "cut"u8.ToArray()); break;
            // An authentic older release behind the newer package's record.
            case "older-release": Take("release.json", "release.sig", "verification.bin"); break;
            case "older-package": Take("release.json", "release.sig", "verification.bin", "package.bin"); break;
            // Every record of the folder agrees, and only the selection knows better.
            case "older-generation":
                Take("release.json", "release.sig", "verification.bin", "package.bin");
                var origin = NativeEpochRecord.Parse(File.ReadAllBytes(Path.Combine(newer, "origin.bin")));
                File.WriteAllBytes(Path.Combine(newer, "origin.bin"), (origin with { Package = NativeCanonical.Digest(first.Record) }).Encode());
                break;
            case "other-installation": RewriteEpoch(files, newer, record => record with { Installation = new string('2', 32) }); break;
            // Every digest agrees, and only the signature knows better.
            case "changed-release":
                RewriteRelease(files, newer, Encoding.UTF8.GetString(second.Manifest).Replace("\"sequence\":20,", "\"sequence\":11,", StringComparison.Ordinal));
                break;
            default: throw new ArgumentOutOfRangeException(nameof(fault));
        }
        using var between = await WindowsNativeEpochTests.Package(files, nonce: 'd', schema: 2, sequence: 15);
        using var newest = await WindowsNativeEpochTests.Package(files, nonce: 'd', schema: 2, sequence: 30);
        using var writer = files.AcquireWriter();
        foreach (var incoming in new[] { between, newest })
        {
            Assert.Equal(NativeRecoveryReason.PackageHistoryUnreadable,
                Assert.Throws<NativeRecoveryException>(() => NativePackageOrder.RequireNotOlder(files, Trust, incoming)).Reason);
        }
    }

    // Puts another manifest into a generation and makes every digest follow it.
    private static void RewriteRelease(WindowsNativeEpochFiles files, string directory, string manifest)
    {
        byte[] bytes = Encoding.UTF8.GetBytes(manifest), record = File.ReadAllBytes(Path.Combine(directory, "package.bin"));
        string[] fields = NativeCanonical.ParseLines(record, "OpenBlade.NativePackage.v2", 13);
        fields[4] = NativeCanonical.Digest(bytes);
        record = NativeCanonical.Lines("OpenBlade.NativePackage.v2", fields);
        File.WriteAllBytes(Path.Combine(directory, "release.json"), bytes);
        File.WriteAllBytes(Path.Combine(directory, "package.bin"), record);
        RewriteEpoch(files, directory, value => value with { Package = NativeCanonical.Digest(record) });
    }

    private static void RewriteEpoch(WindowsNativeEpochFiles files, string directory, Func<NativeEpochRecord, NativeEpochRecord> change)
    {
        foreach (string path in Directory.EnumerateFiles(files.Root, "selection-*.bin").Append(Path.Combine(directory, "origin.bin")))
        {
            var value = NativeEpochRecord.Parse(File.ReadAllBytes(path));
            if (value.Epoch == Path.GetFileName(directory)) { File.WriteAllBytes(path, change(value).Encode()); }
        }
    }

    [Fact]
    public async Task AnotherInstallationIsNeverOrdered()
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        using var ran = await WindowsNativeEpochTests.Package(files, schema: 2, sequence: 20);
        Commit(files, ran);
        var foreign = new NativeSignedRelease(new string('2', 32), 21, "another"u8.ToArray());
        Assert.Contains("another installation", Assert.Throws<InvalidDataException>(() => NativePackageOrder.RequireNotOlder(files, Trust, foreign)).Message, StringComparison.Ordinal);
    }

    // The same order for releases: a store whose generation a Release key signed, read with that key.
    [Theory]
    [InlineData("release, nightly", false)]
    [InlineData("release, right key", false)]
    [InlineData("release, right key", true)]
    public void AReleaseGenerationIsOrderedInItsOwnDomainOnly(string name, bool recordsOnly)
    {
        var vectors = NativeReleaseTrustVectors.Read();
        var item = vectors.Case(name);
        var trust = new ReleaseNativePackageTrust(NativeReleaseTrust.ForTests((vectors.Keys["signing"], recordsOnly)));
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        byte[] manifest = Encoding.UTF8.GetBytes(item.Manifest), projection = Encoding.UTF8.GetBytes(item.Projection);
        string epoch = new('9', 32), installation = Guid.Parse(NativeReleaseTrust.Installation).ToString("N");
        byte[] package = NativeCanonical.Lines("OpenBlade.NativePackage.v2", "Release", installation, new string('1', 64), "1",
            NativeCanonical.Digest(manifest), NativeCanonical.Digest(item.Signature), new string('1', 64), new string('1', 64), "", "", "", NativeCanonical.Digest(projection));
        var origin = new NativeEpochRecord(NativeEpochPhase.Provisional, epoch, new string('0', 64), 1, installation, NativeCanonical.Digest(package),
            new string('8', 32), new string('b', 64) + "-service", new string('b', 64) + "-agent", new string('0', 64), new string('7', 64));
        string directory = Path.Combine(files.Root, epoch);
        Directory.CreateDirectory(directory);
        foreach (var (file, bytes) in new (string, byte[])[]
        {
            ("release.json", manifest), ("release.sig", item.Signature), ("verification.bin", projection), ("package.bin", package),
            ("origin.bin", origin.Encode()), ("submission.bin", "submitted"u8.ToArray()),
        }) { File.WriteAllBytes(Path.Combine(directory, file), bytes); }

        void Require(INativePackageAuthenticator domain, long sequence, byte[] incoming) =>
            NativePackageOrder.RequireNotOlder(files, domain, new NativeSignedRelease(installation, sequence, incoming));
        long ran = OpenBladeReleaseManifestCodec.ParseCanonical(manifest, NativeTrustDomain.Release).Sequence;
        Require(trust, ran, manifest);
        Require(trust, ran + 1, "another"u8.ToArray());
        Assert.Equal(NativeRecoveryReason.OlderThanHistory, Assert.Throws<NativeRecoveryException>(() => Require(trust, ran - 1, "another"u8.ToArray())).Reason);
        Assert.Equal(NativeRecoveryReason.OlderThanHistory, Assert.Throws<NativeRecoveryException>(() => Require(trust, ran, "another"u8.ToArray())).Reason);

        // The product's authenticators: LocalDev names both domains, and a build without a domain keeps its own refusal.
        var mixed = Assert.Throws<NativeRecoveryException>(() => Require(Trust, ran + 1, manifest));
        Assert.Equal(NativeRecoveryReason.PackageHistoryUnreadable, mixed.Reason);
        Assert.Contains("belongs to the Release trust domain, and LocalDev was expected", mixed.InnerException!.Message, StringComparison.Ordinal);
        Assert.Throws<NativePackageTrustRefusedException>(() => Require(RefusingNativePackageAuthenticator.Instance, ran + 1, manifest));
        var none = Assert.Throws<NativeRecoveryException>(() => Require(new ReleaseNativePackageTrust(NativeReleaseTrust.BuiltIn), ran + 1, manifest));
        Assert.Equal(NativeRecoveryReason.PackageHistoryUnreadable, none.Reason);
    }
}
