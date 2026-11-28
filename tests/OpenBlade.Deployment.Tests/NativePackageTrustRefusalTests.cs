using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

// A build without a trust domain must fence history that needs authentication.
// A refusal never reads as "no history" and never admits an ordinary fallback.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed partial class ManagedMailboxCorrectionTests
{
    [Fact]
    public async Task RefusingAuthenticatorDisposesThePackageAndStaysOutsideUnavailableFilters()
    {
        var trust = RefusingNativePackageAuthenticator.Instance;
        string path = Path.Combine(Path.GetTempPath(), "openblade-refusal-" + Guid.NewGuid().ToString("N"));
        File.WriteAllBytes(path, [1, 2, 3]);
        try
        {
            var package = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read);
            var error = await Assert.ThrowsAsync<NativePackageTrustRefusedException>(
                () => trust.OpenRetainedNativeAsync(package, [], [], [], CancellationToken.None));
            Assert.False(package.CanRead);
            Assert.Equal(RefusingNativePackageAuthenticator.Message, error.Message);
            // Every optional-enrollment and unavailable-storage filter matches
            // IOException, InvalidDataException or InvalidOperationException.
            Assert.Equal(typeof(Exception), typeof(NativePackageTrustRefusedException).BaseType);
            Assert.False(trust.IsAuthenticationFailure(error));
            Assert.False(trust.IsAuthenticationFailure(new IOException("unavailable")));
            Assert.Throws<NativePackageTrustRefusedException>(() => trust.OpenCachedManaged(null!, new string('a', 64)));
            Assert.Throws<NativePackageTrustRefusedException>(
                () => trust.OpenCachedManagedHistorical(null!, new string('a', 64), []));
        }
        finally { File.Delete(path); }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task RefusingTrustFencesMailboxRecoveryAndStartupWithoutPublishing(bool terminal)
    {
        using var files = Handoff(); using var epochs = Bootstrap(); using var original = await Packages();
        using var transfer = SignedTransfer(files, original, Run(), '6');
        var selected = ManagedMailboxRecovery.Selected(files)!;
        if (terminal) { ResolvePrivateHistory(files, epochs); }
        // Without retained history, recovery must authenticate the cached
        // managed upgrade, which only a trust domain can do.
        File.Delete(ManagedMailboxHistory.RunPath(files, Run().Run));
        File.Delete(ManagedMailboxHistory.TransferPath(files, selected));
        var before = Snapshot(files.Root); var nativeBefore = Snapshot(epochs.Root);
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(RefusingNativePackageAuthenticator.Instance, epochs.RetainFixtureView()))
        using (var exclusion = files.AcquireServiceCustody(Path.Combine(files.Root, "exclusion.lock")))
        { Assert.Throws<NativePackageTrustRefusedException>(() => ManagedMailboxRecovery.Resolve(files, native)); }
        // The release Service admission: no enrolled run, so the unenrolled
        // exclusion resolves the same history and the refusal fences startup.
        bool enrolled = false;
        Assert.Throws<NativePackageTrustRefusedException>(() => ManagedMailboxStartup.Open(
            () => ManagedMailboxNativeCustody.AcquireForTests(RefusingNativePackageAuthenticator.Instance, epochs.RetainFixtureView()),
            _ => null, _ => { enrolled = true; return null; },
            native => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(files.RetainFixtureView(), native)).Dispose());
        Assert.True(enrolled);
        Assert.Equal(terminal, File.Exists(ManagedMailboxRecovery.PathFor(files, selected, "terminal")));
        Assert.False(File.Exists(ManagedMailboxHistory.TransferPath(files, selected)));
        Assert.Equal(before.Keys.Order(), Snapshot(files.Root).Keys.Order());
        Preserved(files.Root, before); Preserved(epochs.Root, nativeBefore);
    }

    [Fact]
    public async Task RefusingTrustFencesARetainedNativeSelection()
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var package = await WindowsNativeEpochTests.Package(files);
        using (var tx = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid()))
        { tx.CommitAfterBoundReadiness(new string('e', 64)); }
        byte[] current = files.ReadCurrent()!;
        var before = Snapshot(files.Root, unlockedOnly: true);
        await Assert.ThrowsAsync<NativePackageTrustRefusedException>(
            () => WindowsNativeInstalledSelection.OpenAsync(RefusingNativePackageAuthenticator.Instance, files, CancellationToken.None));
        await Assert.ThrowsAsync<NativePackageTrustRefusedException>(
            () => WindowsNativeInstalledSelection.OpenForSetupAsync(RefusingNativePackageAuthenticator.Instance, files, CancellationToken.None));
        Assert.Equal(current, files.ReadCurrent());
        Preserved(files.Root, before);
        // The same retained selection still opens under its own trust domain.
        using var selection = await WindowsNativeInstalledSelection.OpenAsync(LocalDevNativePackageTrust.Default, files, CancellationToken.None);
        Assert.Equal(NativeEpochRecord.Parse(current), selection.Record);
    }
}
