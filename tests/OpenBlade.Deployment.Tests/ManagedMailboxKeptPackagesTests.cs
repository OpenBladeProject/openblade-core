using System.Runtime.Versioning;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;
using TestReleaseKey = OpenBlade.Deployment.Tests.NativeReleasePackageTests.TestReleaseKey;

namespace OpenBlade.Deployment.Tests;

// The signed packages that the handoff store keeps, and the managed Service that enrolls with the selected one.
[SupportedOSPlatform("windows")]
public sealed class ManagedMailboxKeptPackagesTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    private readonly TestReleaseKey key = new();
    private readonly WindowsNativeEpochFiles files = ManagedMailboxCorrectionTests.Handoff(), epochs = ManagedMailboxCorrectionTests.Bootstrap();

    public void Dispose()
    {
        key.Dispose(); files.Dispose(); epochs.Dispose();
        fixtures.Dispose();
    }

    private ReleaseNativePackageTrust Trust => new(NativeReleaseTrust.ForTests(key.Spki));
    private TestManagedRelease Release(int number) => new(key, $"1.2.{number}", number);
    private string Folder(TestManagedRelease release) => ManagedMailboxKeptPackages.DirectoryOf(files, release.Digest);
    private Dictionary<string, byte[]> Files(TestManagedRelease release) => !Directory.Exists(Folder(release)) ? []
        : Directory.GetFiles(Folder(release)).ToDictionary(path => Path.GetFileName(path)!, File.ReadAllBytes);

    // The package comes from any stream, as it does from the part of a file that was signed.
    private async Task<WindowsManagedMailboxPackage> OpenAsync(TestManagedRelease release, byte[]? signature = null) =>
        await Trust.OpenIncomingManagedAsync(new MemoryStream(release.Bundle, writable: false), new HeldPackageResources(), release.Manifest,
            signature ?? release.Signature, default);

    private async Task KeepAsync(TestManagedRelease release, byte[]? signature = null)
    {
        using var package = await OpenAsync(release, signature);
        package.Preserve(files);
    }

    private static void RequireWhole(TestManagedRelease release, Dictionary<string, byte[]> kept, byte[]? signature = null)
    {
        Assert.Equal(["package.exe", "release.json", "release.sig", "verified.bin"], kept.Keys.Order(StringComparer.Ordinal));
        Assert.Equal(release.Bundle, kept["package.exe"]);
        Assert.Equal(release.Manifest, kept["release.json"]);
        Assert.Equal(signature ?? release.Signature, kept["release.sig"]);
    }

    // The managed Service's start, with its installed files read from a folder instead of the running process.
    private ManagedMailboxStartup.Admission Start(TestManagedRelease installed) => Start(Trust, null,
        package => ((WindowsManagedMailboxPackage)package).AuthenticateInstalled(installed.Installed()));

    // Without `authenticate` the build does not enroll, as one without a trust domain.
    private ManagedMailboxStartup.Admission Start(INativePackageAuthenticator trust, IAuthenticatedManagedPackage? incoming,
        Func<IAuthenticatedManagedPackage, ManagedServiceBuildIdentity>? authenticate) =>
        NativeCustodyAdmission.Admit(() => ManagedMailboxStartup.Open(() => ManagedMailboxNativeCustody.AcquireForTests(trust, epochs.RetainFixtureView()),
            native => WindowsManagedMailboxRun.AcquireLegacyExclusion(native, Storage),
            native => authenticate is null ? null : WindowsManagedMailboxRun.Start(files.RetainFixtureView(), native, incoming, authenticate),
            native => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(native, Storage)), trust, _ => { });

    private ManagedMailboxStorage Storage => new(() => false, () => throw new NotSupportedException(), files.RetainFixtureView);

    // The builds that take turns on one computer. LocalDev gets its package from the broker at every start.
    private sealed record Build(INativePackageAuthenticator Trust, IAuthenticatedManagedPackage? Incoming, Func<IAuthenticatedManagedPackage, ManagedServiceBuildIdentity>? Authenticate);

    private Build Keyed(TestManagedRelease release) => new(Trust, null, package => ((WindowsManagedMailboxPackage)package).AuthenticateInstalled(release.Installed()));
    private static Build LocalDev(IAuthenticatedManagedPackage upgrade) =>
        new(new LocalDevNativePackageTrust(() => NativeLocalDevEnrollment.FromProtectedProjection(upgrade.VerificationProjection)), upgrade,
            _ => new(new string('2', 64), new string('3', 64), new string('4', 32)));
    private static readonly Build Keyless = new(RefusingNativePackageAuthenticator.Instance, null, null);

    private bool Enrolls(Build build)
    {
        using var admission = Start(build.Trust, build.Incoming, build.Authenticate);
        return admission.Run is not null;
    }

    private string[] Everything() => [.. Directory.EnumerateFiles(files.Root, "*", SearchOption.AllDirectories).Where(path => !path.EndsWith(".lock", StringComparison.Ordinal))
        .Order(StringComparer.Ordinal).Select(path => Path.GetRelativePath(files.Root, path) + " " + NativeCanonical.Digest(File.ReadAllBytes(path)))];

    private void RequireAdmissible(INativePackageAuthenticator trust) => ManagedMailboxStartup.RequireAdmissible(
        () => ManagedMailboxNativeCustody.AcquireForTests(trust, epochs.RetainFixtureView()), Storage);

    // A test build and a release take turns on a developer's computer. A history of two domains would stop every Service, so
    // the one that comes second adds nothing. It runs without an enrollment at every start, and the first one enrolls again.
    [Theory]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public async Task ABuildOfTheOtherTrustDomainRunsUnenrolledAndRecordsNothing(bool releaseFirst, bool secondIsSelected)
    {
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        var release = Release(1);
        var (first, second) = releaseFirst ? (Keyed(release), LocalDev(packages.Managed)) : (LocalDev(packages.Managed), Keyed(release));
        if (releaseFirst) { await KeepAsync(release); }
        Assert.True(Enrolls(first));
        Assert.True(Enrolls(first));
        string? selection = ManagedMailboxKeptPackages.Selected(files);
        // An earlier Setup, or none, did not ask before it kept the second build's package.
        if (secondIsSelected) { if (releaseFirst) { packages.Managed.Preserve(files); } else { await KeepAsync(release); } }
        string[] before = Everything();

        for (int start = 1; start <= 4; start++)
        {
            var log = new List<string>();
            using (LogTo(log)) { Assert.False(Enrolls(second)); }
            string line = Assert.Single(log, line => line.Contains("Optional managed mailbox enrollment unavailable", StringComparison.Ordinal));
            string kept = releaseFirst ? "Release" : "LocalDev", own = releaseFirst ? "LocalDev" : "Release";
            Assert.Contains($"history of the {kept} trust domain, and this version is of the {own} trust domain", line, StringComparison.Ordinal);
            Assert.Equal(before, Everything());
            if (start == 2) { Assert.False(Enrolls(Keyless)); }
            RequireAdmissible(second.Trust);
            RequireAdmissible(first.Trust);
            RequireAdmissible(Keyless.Trust);
            Assert.Equal(before, Everything());
        }

        ManagedMailboxKeptPackages.Select(files, selection);
        Assert.True(Enrolls(first));
        Assert.False(Enrolls(second));
        Assert.True(Enrolls(first));
    }

    // A history that cannot be read is not "no history", and it says nothing about its domain.
    [Theory]
    [InlineData("the record is damaged")]
    [InlineData("the run is missing")]
    [InlineData("an unknown name")]
    public async Task AHistoryThatCannotBeReadStillStopsTheService(string wrong)
    {
        var release = Release(1);
        await KeepAsync(release);
        Assert.True(Enrolls(Keyed(release)));
        string history = Assert.Single(Directory.GetFiles(files.Root, "mailbox-history-run-*.bin"));
        switch (wrong)
        {
            case "the record is damaged": File.WriteAllBytes(history, "?"u8.ToArray()); break;
            case "the run is missing": File.Delete(history.Replace("mailbox-history-run-", "run-", StringComparison.Ordinal)); break;
            default: File.Move(history, history.Replace("run-", "run-x", StringComparison.Ordinal)); break;
        }
        string[] before = Everything();

        Assert.ThrowsAny<Exception>(() => ManagedMailboxHistory.RequireDomain(files, NativeTrustDomain.Release));
        Assert.ThrowsAny<Exception>(() => ManagedMailboxHistory.RequireDomain(files, NativeTrustDomain.LocalDev));
        Assert.Throws<NativeCustodyFenceException>(() => Enrolls(Keyed(release)));
        Assert.Throws<NativeCustodyFenceException>(() => Enrolls(Keyless));
        Assert.Equal(before, Everything());
    }

    private static LogListener LogTo(List<string> log)
    {
        var listener = new LogListener(log);
        System.Diagnostics.Trace.Listeners.Add(listener);
        return listener;
    }

    // Other tests log at the same time, so only this one's own flow counts.
    private sealed class LogListener(List<string> log) : System.Diagnostics.TraceListener
    {
        private readonly int thread = Environment.CurrentManagedThreadId;
        public override void Write(string? message) => WriteLine(message);
        public override void WriteLine(string? message) { if (Environment.CurrentManagedThreadId == thread) { log.Add(message ?? string.Empty); } }
        protected override void Dispose(bool disposing) { System.Diagnostics.Trace.Listeners.Remove(this); base.Dispose(disposing); }
    }

    public static TheoryData<string> Leftovers() => new("folder reserved", "folder made", "package half written", "manifest unpublished", "no signature", "no marker",
        "package damaged", "package missing", "manifest damaged", "signature damaged", "marker empty", "marker garbled", "marker cut off", "marker too large", "marker field damaged");

    [Theory]
    [MemberData(nameof(Leftovers))]
    public async Task APackageThatWasNotKeptWholeIsWrittenAgain(string leftover)
    {
        var release = Release(1);
        string folder = Folder(release);
        await KeepAsync(release);
        ManagedMailboxKeptPackages.Select(files, null);
        void Damage(string name)
        {
            byte[] bytes = File.ReadAllBytes(Path.Combine(folder, name));
            bytes[^1] ^= 1;
            File.WriteAllBytes(Path.Combine(folder, name), bytes);
        }
        switch (leftover)
        {
            case "folder reserved": Directory.Delete(folder, recursive: true); break;
            case "folder made": files.EmptyDirectory(folder, "verified.bin"); break;
            case "package half written":
                files.EmptyDirectory(folder, "verified.bin");
                File.WriteAllBytes(Path.Combine(folder, "package.exe"), release.Bundle[..100]);
                break;
            case "manifest unpublished":
                foreach (string name in new[] { "verified.bin", "release.sig", "release.json" }) { File.Delete(Path.Combine(folder, name)); }
                File.WriteAllBytes(Path.Combine(folder, "receipt-" + new string('1', 32) + ".tmp"), release.Manifest[..10]);
                break;
            case "no signature": File.Delete(Path.Combine(folder, "verified.bin")); File.Delete(Path.Combine(folder, "release.sig")); break;
            case "no marker": File.Delete(Path.Combine(folder, "verified.bin")); break;
            case "package missing": File.Delete(Path.Combine(folder, "package.exe")); break;
            case "marker empty": File.WriteAllBytes(Path.Combine(folder, "verified.bin"), []); break;
            case "marker garbled": File.WriteAllBytes(Path.Combine(folder, "verified.bin"), "?"u8.ToArray()); break;
            case "marker cut off": File.WriteAllBytes(Path.Combine(folder, "verified.bin"), File.ReadAllBytes(Path.Combine(folder, "verified.bin"))[..200]); break;
            case "marker too large": File.WriteAllBytes(Path.Combine(folder, "verified.bin"), new byte[100_000]); break;
            case "marker field damaged":
                string[] fields = NativeCanonical.ParseLines(File.ReadAllBytes(Path.Combine(folder, "verified.bin")), "OpenBlade.ManagedMailboxPackage.v1", 6);
                fields[4] = "x" + fields[4][1..];
                File.WriteAllBytes(Path.Combine(folder, "verified.bin"), NativeCanonical.Lines("OpenBlade.ManagedMailboxPackage.v1", fields));
                break;
            default: Damage(leftover[..leftover.IndexOf(' ')] switch { "package" => "package.exe", "manifest" => "release.json", _ => "release.sig" }); break;
        }

        await KeepAsync(release);

        RequireWhole(release, Files(release));
        Assert.Equal(release.Digest, ManagedMailboxKeptPackages.Selected(files));
        using var started = Start(release);
        Assert.NotNull(started.Run);
    }

    // The verifier accepts (r, s) and (r, n - s), so a release is not known by its signature.
    [Fact]
    public async Task AReleaseIsKnownByItsManifestAndNotByItsSignature()
    {
        var release = Release(1);
        byte[] second;
        do { second = key.Sign(release.Manifest); } while (second.AsSpan().SequenceEqual(release.Signature));
        await KeepAsync(release);
        var kept = Files(release);
        DateTime written = File.GetLastWriteTimeUtc(Path.Combine(Folder(release), "package.exe"));

        await KeepAsync(release, second);

        Assert.Equal(kept, Files(release));
        Assert.Equal(written, File.GetLastWriteTimeUtc(Path.Combine(Folder(release), "package.exe")));
        using var started = Start(release);
        Assert.NotNull(started.Run);
    }

    // A kept record can need the first manifest, so another one for the same installer never replaces it.
    [Fact]
    public async Task AnotherManifestOfTheSameInstallerDoesNotReplaceTheKeptOne()
    {
        var release = Release(1);
        await KeepAsync(release);
        var kept = Files(release);
        byte[] manifest = NativeReleasePackageTests.Manifest(key.Id, release.Bundle.Length, release.Digest, "1.2.1", sequence: 9);
        using var package = await Trust.OpenIncomingManagedAsync(new MemoryStream(release.Bundle, false), new HeldPackageResources(), manifest, key.Sign(manifest), default);
        Assert.Contains("another release", Assert.Throws<IOException>(() => package.Preserve(files)).Message, StringComparison.Ordinal);
        Assert.Equal(kept, Files(release));
    }

    // Whatever is wrong with the kept package, the managed Service starts, and it says why it did not enroll.
    [Theory]
    [InlineData("nothing selected")]
    [InlineData("folder missing")]
    [InlineData("package missing")]
    [InlineData("package damaged")]
    [InlineData("signature damaged")]
    [InlineData("selection damaged")]
    [InlineData("selection names no digest")]
    [InlineData("selection empty")]
    [InlineData("marker empty")]
    [InlineData("marker garbled")]
    [InlineData("another version installed")]
    public async Task AServiceWithoutAUsablePackageStartsWithoutAnEnrollment(string wrong)
    {
        var release = Release(1);
        await KeepAsync(release);
        using (var enrolled = Start(release)) { Assert.NotNull(enrolled.Run); }
        switch (wrong)
        {
            case "nothing selected": ManagedMailboxKeptPackages.Select(files, null); break;
            case "folder missing": Directory.Delete(Folder(release), recursive: true); break;
            case "package missing": File.Delete(Path.Combine(Folder(release), "package.exe")); break;
            case "package damaged": File.WriteAllBytes(Path.Combine(Folder(release), "package.exe"), release.Bundle[1..]); break;
            case "signature damaged": File.WriteAllBytes(Path.Combine(Folder(release), "release.sig"), new byte[64]); break;
            case "marker empty": File.WriteAllBytes(Path.Combine(Folder(release), "verified.bin"), []); break;
            case "marker garbled": File.WriteAllBytes(Path.Combine(Folder(release), "verified.bin"), "?"u8.ToArray()); break;
            case "selection empty": File.WriteAllBytes(Path.Combine(files.Root, "build-current.bin"), []); break;
            case "selection names no digest":
                File.WriteAllBytes(Path.Combine(files.Root, "build-current.bin"), NativeCanonical.Lines("OpenBlade.ManagedMailboxBuildSelection.v1", "nothing"));
                Assert.Throws<InvalidDataException>(() => ManagedMailboxKeptPackages.Selected(files));
                break;
            case "selection damaged": File.WriteAllBytes(Path.Combine(files.Root, "build-current.bin"), "?"u8.ToArray()); break;
        }
        using var started = Start(wrong == "another version installed" ? Release(2) : release);
        Assert.Null(started.Run);
    }

    // The Service still holds its lock while it runs, enrolled or not.
    [Fact]
    public async Task OnlyWhatNothingNamesIsRemoved()
    {
        var releases = Enumerable.Range(1, 6).Select(Release).ToArray();
        foreach (var release in releases) { await KeepAsync(release); }
        // 1: a finished transfer. 2: the last run. 3: the previous selection. 6: the selection.
        using (var package = await OpenAsync(releases[0]))
        {
            var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
            using var native = await NativeAsync();
            using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(files, new(native.Native, package), run, '6');
        }
        ManagedMailboxKeptPackages.Select(files, releases[1].Digest);
        PublishRun(releases[1]);
        ManagedMailboxKeptPackages.Select(files, releases[5].Digest);
        Directory.CreateDirectory(Path.Combine(files.Root, "build-notes"));

        ManagedMailboxKeptPackages.RemoveUnneeded(files, releases[2].Digest);

        Assert.Equal([true, true, true, false, false, true], releases.Select(release => Files(release).Count == 4));
        Assert.True(Directory.Exists(Path.Combine(files.Root, "build-notes")));
        // One that was removed can be kept again.
        await KeepAsync(releases[3]);
        RequireWhole(releases[3], Files(releases[3]));

        // A record that cannot be read names a package that nobody knows.
        File.WriteAllBytes(Path.Combine(files.Root, "transfer-" + new string('9', 20) + ".bin"), "?"u8.ToArray());
        Assert.ThrowsAny<Exception>(() => ManagedMailboxKeptPackages.RemoveUnneeded(files, null));
        Assert.Equal(5, releases.Count(release => Files(release).Count == 4));
    }

    private void PublishRun(TestManagedRelease release)
    {
        var run = new ManagedMailboxRun(new string('7', 32), "18:100", new string('2', 64), new string('3', 64), new string('4', 32));
        files.PublishCustody(Path.Combine(files.Root, "run-binding-" + run.Run + ".bin"),
            new ManagedMailboxBuildBinding(NativeCanonical.Digest(run.Encode()), new string('5', 32), release.Digest, new string('8', 64)).Encode());
        files.PublishCurrent(run.Encode());
    }

    private static Task<ManagedMailboxCorrectionTests.SignedPair> NativeAsync() => ManagedMailboxCorrectionTests.Packages();
}
