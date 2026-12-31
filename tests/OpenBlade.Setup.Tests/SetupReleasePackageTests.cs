#if OPENBLADE_NATIVE_PACKAGE_TESTS
using System.Diagnostics;
using System.Text.RegularExpressions;
using OpenBlade.Deployment.Tests;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;
using TestReleaseKey = OpenBlade.Deployment.Tests.NativeReleasePackageTests.TestReleaseKey;

namespace OpenBlade.Setup.Tests;

// What a release does with the signed package that it was started from. The key and the packages are made for one test,
// and no file of them is started.
public sealed class SetupReleasePackageTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    private readonly TestReleaseKey key = new(), unknown = new();
    private readonly string downloads = Directory.CreateTempSubdirectory("openblade-started-").FullName;
    private readonly string bundle = Guid.NewGuid().ToString("D");
    private readonly List<string> log = [];
    private readonly Listener listener;

    public SetupReleasePackageTests() => Trace.Listeners.Add(listener = new(log));

    public void Dispose()
    {
        Trace.Listeners.Remove(listener);
        listener.Dispose();
        key.Dispose(); unknown.Dispose();
        fixtures.Dispose();
        Directory.Delete(downloads, recursive: true);
    }

    private sealed class Listener(List<string> log) : TraceListener
    {
        public override void Write(string? message) => WriteLine(message);
        public override void WriteLine(string? message) { lock (log) { log.Add(message ?? string.Empty); } }
    }

    private ReleaseNativePackageTrust Trust(bool recordsOnly = false) => new(NativeReleaseTrust.ForTests((key.Spki, recordsOnly)));
    private TestManagedRelease Release(int number, TestReleaseKey? signedWith = null) => new(signedWith ?? key, $"1.2.{number}", number);

    private string Started(byte[] installer, string name = "OpenBlade setup.exe")
    {
        string path = Path.Combine(downloads, name);
        File.WriteAllBytes(path, installer);
        return path;
    }

    private RehearsedComputer Computer(INativePackageAuthenticator? trust = null) => new() { ManagedTrust = trust ?? Trust() };

    private Task<int> InstallAsync(RehearsedComputer computer, TestManagedRelease release, byte[]? installer = null)
    {
        computer.ServiceFiles = release.ServiceFiles;
        computer.StartedFile = Started(installer ?? release.Installer);
        return computer.InstallBundleAsync("managed " + release.Digest[..4], bundle);
    }

    private static string? Selected(RehearsedComputer computer) => ManagedMailboxKeptPackages.Selected(computer.Handoff);
    private static string[] Kept(RehearsedComputer computer) =>
        [.. Directory.GetDirectories(computer.Handoff.Root, "build-*").Select(folder => Path.GetFileName(folder)["build-".Length..]).Order(StringComparer.Ordinal)];
    private static string[] InOrder(params TestManagedRelease[] releases) => [.. releases.Select(release => release.Digest).Order(StringComparer.Ordinal)];

    private static bool Enrolls(RehearsedComputer computer)
    {
        using var admission = computer.StartManaged();
        return admission.Run is not null;
    }

    // ---- Without a release key, which is every product today.

    public static TheoryData<string> StartedFiles() => new("no path", "no trailer", "signed", "damaged trailer", "missing file", "no path at all", "a folder", "in use");

    [Theory]
    [MemberData(nameof(StartedFiles))]
    public async Task WithoutAReleaseKeyNoStartedFileChangesAnything(string file)
    {
        var trust = ReleaseNativePackageTrust.For(NativeReleaseTrust.ForTests(Array.Empty<string>()));
        Assert.Same(ReleaseNativePackageTrust.Product, trust);
        Assert.Same(RefusingNativePackageAuthenticator.Instance, trust);
        var (expected, _) = await LifeAsync(trust, null);
        var (path, held) = StartedFile(file);
        using (held)
        {
            var (actual, opens) = await LifeAsync(trust, path);
            Assert.Equal(expected, actual);
            Assert.Equal(0, opens);
        }
        Assert.DoesNotContain(log, line => line.Contains(nameof(SetupReleasePackage), StringComparison.Ordinal));
    }

    private (string? Path, IDisposable? Held) StartedFile(string file)
    {
        var release = Release(1);
        byte[] damaged = release.Installer;
        damaged[^1] ^= 1;
        switch (file)
        {
            case "no path": return (null, null);
            case "no trailer": return (Started(release.Bundle), null);
            case "signed": return (Started(release.Installer), null);
            case "damaged trailer": return (Started(damaged), null);
            case "missing file": return (Path.Combine(downloads, "gone.exe"), null);
            case "no path at all": return ("<|>\0", null);
            case "a folder": return (downloads, null);
            default:
                string path = Started(release.Installer);
                return (path, new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.None));
        }
    }

    // A first install, an update, a repair, an update that is put back, and an uninstall. Every step, exit code and file.
    private async Task<(string[] Life, int Opens)> LifeAsync(INativePackageAuthenticator trust, string? started)
    {
        using var computer = Computer(trust);
        computer.StartedFile = started;
        List<string> life = [];
        computer.Windows.Reaching = life.Add;
        async Task RecordAsync(Func<Task<int>> run)
        {
            life.Add("exit " + (await Record.ExceptionAsync(async () => life.Add("code " + await run())))?.GetType().Name);
            life.AddRange(computer.State().OrderBy(file => file.Key, StringComparer.Ordinal)
                .Select(file => file.Key + " " + file.Value.Replace(computer.Root, string.Empty, StringComparison.OrdinalIgnoreCase)));
            life.AddRange(Directory.EnumerateFileSystemEntries(computer.Handoff.Root).Select(path => Path.GetFileName(path)!).Order(StringComparer.Ordinal));
            life.Add("process " + computer.Windows.RunningProcessId);
        }
        await RecordAsync(() => computer.InstallBundleAsync("managed 1", bundle));
        await RecordAsync(() => computer.InstallBundleAsync("managed 2", bundle));
        await RecordAsync(() => computer.InstallBundleAsync("managed 2", bundle));
        computer.Windows.FailingStep = "health";
        await RecordAsync(() => computer.InstallBundleAsync("managed 3", bundle));
        await RecordAsync(() => computer.UninstallBundleAsync(bundle));
        return ([.. life.Select(line => Regex.Replace(line, "[0-9a-f]{32}", "id"))], computer.PackageStoreOpens);
    }

    // ---- With a key.

    [Fact]
    public async Task AReleaseKeepsItsPackageAndItsServiceEnrolls()
    {
        using var computer = Computer();
        var (first, second, third) = (Release(1), Release(2), Release(3));

        Assert.Equal(0, await InstallAsync(computer, first));
        Assert.Equal(first.Digest, Selected(computer));
        Assert.True(Enrolls(computer));
        computer.RequireOwner(LaptopOwner.Managed);

        // The previous version's package stays until the next update, because this one can still be put back.
        Assert.Equal(0, await InstallAsync(computer, second));
        Assert.Equal((second.Digest, true), (Selected(computer), Enrolls(computer)));
        Assert.Equal(InOrder(first, second), Kept(computer));

        Assert.Equal(0, await InstallAsync(computer, third));
        Assert.Equal((third.Digest, true), (Selected(computer), Enrolls(computer)));
        Assert.Equal(InOrder(second, third), Kept(computer));

        // The same installer again, and then a downgrade to a package that was removed.
        Assert.Equal(0, await InstallAsync(computer, third));
        Assert.Equal((third.Digest, true), (Selected(computer), Enrolls(computer)));
        Assert.Equal(0, await InstallAsync(computer, first));
        Assert.Equal((first.Digest, true), (Selected(computer), Enrolls(computer)));
        Assert.False(File.Exists(Path.Combine(computer.Handoff.Root, SetupReleasePackage.CopyName)));
        Assert.DoesNotContain(log, line => line.Contains(nameof(SetupReleasePackage), StringComparison.Ordinal));
    }

    // Burn's cached copy ends with the engine. It has no payloads and no trailer.
    [Fact]
    public async Task RepairAndUninstallRunFromBurnsCachedCopyAndLeaveTheKeptPackage()
    {
        using var computer = Computer();
        var release = Release(1);
        Assert.Equal(0, await InstallAsync(computer, release));
        byte[] cached = release.Bundle[..(release.Bundle.Length / 2)];

        Assert.Equal(0, await InstallAsync(computer, release, cached));
        Assert.Equal((release.Digest, true), (Selected(computer), Enrolls(computer)));

        int opens = computer.PackageStoreOpens;
        Assert.Equal(0, await computer.UninstallBundleAsync(bundle));
        Assert.Equal(opens, computer.PackageStoreOpens);
        Assert.Equal([release.Digest], Kept(computer));
        computer.RequireSavedDataUntouched();
    }

    // The computer ran a LocalDev build once. The Service of a release would not enroll beside that history, so Setup keeps
    // no package for it. The next LocalDev build finds everything as it was.
    [Fact]
    public async Task ARecordedRunOfTheOtherTrustDomainKeepsEverythingAsItIs()
    {
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        using var computer = Computer();
        packages.Managed.Preserve(computer.Handoff);
        var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
        WindowsManagedMailboxRun.StartForTests(computer.Handoff.RetainFixtureView(), run, binding: new(NativeCanonical.Digest(run.Encode()), packages.Managed.Installation,
            packages.Managed.PackageDigest, packages.Managed.EnrollmentDigest), projection: packages.Managed.VerificationProjection).Dispose();
        string[] before = [.. Directory.EnumerateFileSystemEntries(computer.Handoff.Root, "*", SearchOption.AllDirectories).Order(StringComparer.Ordinal)];

        foreach (var release in new[] { Release(1), Release(2), Release(2) })
        {
            log.Clear();
            Assert.Equal(0, await InstallAsync(computer, release));
            Assert.False(Enrolls(computer));
            Assert.False(Enrolls(computer));
            computer.RequireOwner(LaptopOwner.Managed);
            Assert.Contains("history of the LocalDev trust domain, and this version is of the Release trust domain",
                Assert.Single(log, line => line.Contains(nameof(SetupReleasePackage), StringComparison.Ordinal)), StringComparison.Ordinal);
            Assert.Equal(packages.Managed.PackageDigest, Selected(computer));
            Assert.Equal(before, Directory.EnumerateFileSystemEntries(computer.Handoff.Root, "*", SearchOption.AllDirectories).Order(StringComparer.Ordinal));
        }
    }

    // A damaged selection selects nothing: the Service does not enroll, and the next install writes a new one. When that
    // install fails, the selection is removed, and the Service that comes back runs as it did before.
    [Theory]
    [InlineData("", false)]
    [InlineData("?", false)]
    [InlineData("OpenBlade.ManagedMailboxBuildSelection.v1\nnothing\n", false)]
    [InlineData("?", true)]
    public async Task ADamagedSelectionIsReplacedByTheNextInstall(string damaged, bool fails)
    {
        using var computer = Computer();
        var (first, second) = (Release(1), Release(2));
        Assert.Equal(0, await InstallAsync(computer, first));
        File.WriteAllText(Path.Combine(computer.Handoff.Root, "build-current.bin"), damaged);
        Assert.False(Enrolls(computer));

        if (fails)
        {
            computer.Windows.FailingStep = "health";
            Assert.NotNull(await Record.ExceptionAsync(() => InstallAsync(computer, second)));
            Assert.Equal((null, false), (Selected(computer), Enrolls(computer)));
            computer.RequireOwner(LaptopOwner.Managed);
            Assert.Equal(InOrder(first, second), Kept(computer));
        }

        Assert.Equal(0, await InstallAsync(computer, second));
        Assert.Equal((second.Digest, true), (Selected(computer), Enrolls(computer)));
        computer.RequireOwner(LaptopOwner.Managed);
    }

    // The previous package is needed although its Service never enrolled, for example because another program held the store
    // when it started. A removal that fails does not lose the way back either.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ThePreviousPackageComesBackWithoutARunOfItsOwn(bool removalFails)
    {
        using var computer = Computer();
        var (first, second, third) = (Release(1), Release(2), Release(3));
        Assert.Equal(0, await InstallAsync(computer, first));
        computer.ManagedStartsUnasked = true;
        Assert.Equal(0, await InstallAsync(computer, second));
        computer.ManagedStartsUnasked = false;
        if (removalFails) { File.WriteAllBytes(Path.Combine(computer.Handoff.Root, "current.bin"), "?"u8.ToArray()); }

        computer.Windows.FailingStep = "health";
        Assert.NotNull(await Record.ExceptionAsync(() => InstallAsync(computer, third)));

        Assert.Equal(InOrder(first, second, third), Kept(computer));
        Assert.Equal(second.Digest, Selected(computer));
        Assert.True(Enrolls(computer));
        Assert.Equal(removalFails, log.Any(line => line.Contains(nameof(SetupReleasePackage), StringComparison.Ordinal)));
    }

    public static TheoryData<string> Failures() => new("no trailer", "damaged trailer", "changed manifest", "changed bundle", "unknown key", "key for records only",
        "another version", "missing file", "no path at all", "a folder", "in use", "too large", "the lock is held", "no store");

    [Theory]
    [MemberData(nameof(Failures))]
    public async Task NoFailureToKeepThePackageStopsAnInstallOrTheService(string failure)
    {
        using var computer = Computer(Trust(recordsOnly: failure == "key for records only"));
        var (installed, next) = (Release(1), Release(2, failure == "unknown key" ? unknown : null));
        if (failure != "key for records only") { Assert.Equal(0, await InstallAsync(computer, installed)); }
        string? selected = Selected(computer);
        byte[] file = failure == "no trailer" ? next.Bundle : failure == "another version" ? Release(3).Installer : next.Installer;
        if (failure == "damaged trailer") { file[^1] ^= 1; }
        if (failure == "changed manifest") { file[next.Bundle.Length + 200] ^= 1; }
        if (failure == "changed bundle") { file[next.Bundle.Length - 1] ^= 1; }
        computer.ServiceFiles = next.ServiceFiles;
        computer.StartedFile = Started(file);
        IDisposable? held = null, otherProgram = null;
        switch (failure)
        {
            case "missing file" or "no path at all" or "a folder" or "in use": (computer.StartedFile, held) = StartedFile(failure); break;
            case "too large":
                using (var large = new FileStream(computer.StartedFile, FileMode.Open)) { large.SetLength(InstallerTrailer.MaximumFileBytes + 1L); }
                break;
            // Another program takes it as soon as the previous Service has stopped.
            case "the lock is held":
                computer.OpeningPackageStore = () => otherProgram = computer.Handoff.AcquireServiceCustody(Path.Combine(computer.Handoff.Root, "exclusion.lock"));
                break;
            case "no store": computer.OpeningPackageStore = () => throw new UnauthorizedAccessException("private"); break;
        }

        // The scripted Service starts here without the lock that this test holds for another program.
        if (failure == "the lock is held") { computer.ManagedStartsUnasked = true; }
        using (held) { Assert.Equal(0, await computer.InstallBundleAsync("managed 2", bundle)); }
        otherProgram?.Dispose();

        Assert.Equal(selected, Selected(computer));
        Assert.False(Enrolls(computer));
        Assert.NotNull(computer.Windows.RunningImage);
        computer.RequireOwner(LaptopOwner.Managed);
        Assert.False(File.Exists(Path.Combine(computer.Handoff.Root, SetupReleasePackage.CopyName)));
        string line = Assert.Single(log, line => line.Contains(failure == "no trailer" ? "no release signature" : nameof(SetupReleasePackage), StringComparison.Ordinal));
        string? reason = failure switch
        {
            "unknown key" => "signing key is not trusted",
            "key for records only" => "trust is disabled",
            "changed manifest" => null,
            "changed bundle" => "does not match the signed manifest",
            "another version" => "differs from the original signed upgrade",
            "too large" => "The started file is larger than a release can be",
            _ => null,
        };
        if (reason is not null) { Assert.Contains(reason, line, StringComparison.Ordinal); }
    }

    // The Service of the version that is put back enrolls with its own package again.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AFailedInstallSelectsThePreviousPackageAgain(bool storeFails)
    {
        using var computer = Computer();
        var (first, second) = (Release(1), Release(2));
        computer.Windows.FailingStep = "health";
        Assert.NotNull(await Record.ExceptionAsync(() => InstallAsync(computer, first)));
        Assert.Null(Selected(computer));

        Assert.Equal(0, await InstallAsync(computer, first));
        computer.Windows.FailingStep = "health";
        int opens = 0;
        if (storeFails) { computer.OpeningPackageStore = () => { if (++opens == 2) { throw new UnauthorizedAccessException("private"); } }; }
        Assert.NotNull(await Record.ExceptionAsync(() => InstallAsync(computer, second)));

        computer.RequireOwner(LaptopOwner.Managed);
        Assert.Equal((storeFails ? second.Digest : first.Digest, !storeFails), (Selected(computer), Enrolls(computer)));
        Assert.Equal(InOrder(first, second), Kept(computer));
    }

    // The folder of the started file belongs to the user. Whatever happens to that file after the copy has no effect, and
    // the copy cannot be opened by anything else while it is used.
    [Fact]
    public async Task OnlyThePrivateCopyIsRead()
    {
        using var files = ManagedMailboxCorrectionTests.Handoff();
        var release = Release(1);
        string started = Started(release.Installer), copy = Path.Combine(files.Root, SetupReleasePackage.CopyName);
        // What a power loss left behind.
        File.WriteAllBytes(copy, new byte[release.Installer.Length * 2]);
        bool looked = false;
        await new SetupReleasePackage(Trust(), files.RetainFixtureView).KeepAsync(started, () =>
        {
            looked = true;
            File.WriteAllBytes(started, Release(2).Installer);
            Assert.Throws<IOException>(() => File.Open(copy, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete));
            Assert.Throws<IOException>(() => File.WriteAllBytes(copy, [1]));
            return release.Installed();
        }, default);

        Assert.True(looked);
        Assert.False(File.Exists(copy));
        Assert.Equal(release.Digest, ManagedMailboxKeptPackages.Selected(files));
        Assert.Equal(release.Bundle, File.ReadAllBytes(Path.Combine(ManagedMailboxKeptPackages.DirectoryOf(files, release.Digest), "package.exe")));
    }

    [Fact]
    public async Task ACanceledSetupIsNotLoggedAsAFailureOfThePackage()
    {
        using var files = ManagedMailboxCorrectionTests.Handoff();
        string started = Started(Release(1).Installer);
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() =>
            new SetupReleasePackage(Trust(), files.RetainFixtureView).KeepAsync(started, () => throw new NotSupportedException(), new CancellationToken(canceled: true)));
        Assert.Null(ManagedMailboxKeptPackages.Selected(files));
    }
}
#endif
