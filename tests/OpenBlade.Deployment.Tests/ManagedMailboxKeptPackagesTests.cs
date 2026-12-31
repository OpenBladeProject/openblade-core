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
    private ManagedMailboxStartup.Admission Start(TestManagedRelease installed)
    {
        var storage = new ManagedMailboxStorage(() => false, () => throw new NotSupportedException(), files.RetainFixtureView);
        return NativeCustodyAdmission.Admit(() => ManagedMailboxStartup.Open(() => ManagedMailboxNativeCustody.AcquireForTests(Trust, epochs.RetainFixtureView()),
            native => WindowsManagedMailboxRun.AcquireLegacyExclusion(native, storage),
            native => WindowsManagedMailboxRun.Start(files.RetainFixtureView(), native, incoming: null,
                package => ((WindowsManagedMailboxPackage)package).AuthenticateInstalled(installed.Installed())),
            native => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(native, storage)), Trust, _ => { });
    }

    public static TheoryData<string> Leftovers() => new("folder reserved", "folder made", "package half written", "manifest unpublished", "no signature", "no marker",
        "package damaged", "package missing", "manifest damaged", "signature damaged");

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
