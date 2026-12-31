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
            // The optional-enrollment, unavailable-storage and owner-custody
            // filters match IOException, InvalidDataException,
            // UnauthorizedAccessException, InvalidOperationException,
            // KeyNotFoundException, CryptographicException, JsonException,
            // FormatException, OverflowException, Win32Exception or the trust's
            // own authentication failure. A direct Exception subclass is none.
            Assert.Equal(typeof(Exception), typeof(NativePackageTrustRefusedException).BaseType);
            Assert.False(trust.IsAuthenticationFailure(error));
            Assert.False(trust.IsAuthenticationFailure(new IOException("unavailable")));
            Assert.Throws<NativePackageTrustRefusedException>(() => trust.OpenCachedManaged(null!, new string('a', 64)));
            Assert.Throws<NativePackageTrustRefusedException>(() => trust.OpenEnrolledManaged(null!, new string('a', 64)));
            Assert.Throws<NativePackageTrustRefusedException>(
                () => trust.OpenCachedManagedHistorical(null!, new string('a', 64), []));
        }
        finally { File.Delete(path); }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task RefusingTrustFencesMailboxRecoveryAndStartupWithoutFurtherPublication(bool terminal)
    {
        using var files = Handoff(); using var epochs = Bootstrap(); using var original = await Packages();
        using var transfer = SignedTransfer(files, original, Run(), '6');
        var selected = ManagedMailboxRecovery.Selected(files)!;
        if (terminal) { ResolvePrivateHistory(files, epochs); }
        // Without retained history, recovery must authenticate the cached
        // managed upgrade, which only a trust domain can do.
        File.Delete(ManagedMailboxHistory.RunPath(files, Run().Run));
        File.Delete(ManagedMailboxHistory.TransferPath(files, selected));
        // Selected, above, already published the transfer projections, as every
        // recovery does before authentication. The snapshot follows them, so
        // this proves the refusal publishes nothing further.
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
        Preserved(files.Root, before, unlockedOnly: true);
        // The same retained selection still opens under its own trust domain.
        using var selection = await WindowsNativeInstalledSelection.OpenAsync(LocalDevNativePackageTrust.Default, files, CancellationToken.None);
        Assert.Equal(NativeEpochRecord.Parse(current), selection.Record);
    }

    // Optional enrollment tolerates unavailable storage, never a refusal: an
    // enrollment that reaches the authenticator fences startup and never falls
    // back to the unenrolled exclusion.
    [Fact]
    public async Task RefusedEnrollmentIsNeverOptionalAndNeverFallsBackToUnenrolled()
    {
        using var files = Handoff(); using var epochs = Bootstrap(); using var packages = await Packages();
        packages.Managed.Preserve(files);
        var before = Snapshot(files.Root, unlockedOnly: true);
        bool unenrolled = false;
        Assert.Throws<NativePackageTrustRefusedException>(() => ManagedMailboxStartup.Open(
            () => ManagedMailboxNativeCustody.AcquireForTests(RefusingNativePackageAuthenticator.Instance, epochs.RetainFixtureView()),
            _ => null,
            native => { using var selected = WindowsManagedMailboxRun.OpenSelectedBuild(files, native); return null; },
            _ => { unenrolled = true; return null; }).Dispose());
        Assert.False(unenrolled);
        Preserved(files.Root, before, unlockedOnly: true);
    }

    // The run's build selection authenticates only through the custody's trust
    // domain: absent, it reaches no authenticator; present, it refuses.
    [Fact]
    public async Task RefusingTrustFencesTheRunBuildSelection()
    {
        using var files = Handoff(); using var epochs = Bootstrap(); using var packages = await Packages();
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(RefusingNativePackageAuthenticator.Instance, epochs.RetainFixtureView()))
        { Assert.Null(WindowsManagedMailboxRun.OpenSelectedBuild(files, native)); }
        packages.Managed.Preserve(files);
        var before = Snapshot(files.Root, unlockedOnly: true);
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(RefusingNativePackageAuthenticator.Instance, epochs.RetainFixtureView()))
        { Assert.Throws<NativePackageTrustRefusedException>(() => WindowsManagedMailboxRun.OpenSelectedBuild(files, native)); }
        Preserved(files.Root, before, unlockedOnly: true);
        // The same selection authenticates under the enrollment that signed it.
        var trust = new LocalDevNativePackageTrust(() => NativeLocalDevEnrollment.FromProtectedProjection(packages.Native.VerificationProjection));
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(trust, epochs.RetainFixtureView()))
        using (var selected = WindowsManagedMailboxRun.OpenSelectedBuild(files, native))
        { Assert.Equal(packages.Managed.PackageDigest, selected!.PackageDigest); }
    }

    // A retired generation is retained history: native custody authenticates
    // its package, so a build without trust refuses it and changes nothing.
    [Fact]
    public async Task RefusingTrustFencesARetiredGenerationInNativeCustody()
    {
        using var files = Handoff(); using var epochs = Bootstrap(); using var packages = await Packages();
        using var transfer = SignedTransfer(files, packages, Run(), '6');
        using (var tx = WindowsNativeEpochTransaction.Begin(epochs.RetainFixtureView(), packages.Native, Guid.ParseExact(new string('6', 32), "N"), managedTransfer: transfer, storage: Storage(files)))
        {
            tx.MarkStartupSubmitted();
            NativeRecoveryTests.AddAttempt(epochs, tx.Record, 17, 1, false);
            string launch = Path.Combine(epochs.Root, tx.Record.Epoch, "attempts", "launch-17-1.bin");
            epochs.Publish(Path.Combine(epochs.Root, tx.Record.Epoch, "attempts", "drain-17-1.bin"),
                NativeCanonical.Lines("OpenBlade.NativeTransportDrain.v1", tx.Record.Epoch, NativeCanonical.Digest(File.ReadAllBytes(launch)), "17", "1"));
            tx.CommitAfterBoundReadiness(new string('e', 64));
        }
        using (var selection = await WindowsNativeInstalledSelection.OpenAsync(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView(), default))
        { selection.RetireRecoverableSelection(17, 1); }
        Assert.Equal(NativeEpochPhase.Retired, NativeEpochRecord.Parse(epochs.ReadCurrent()!).Phase);
        var before = Snapshot(epochs.Root, unlockedOnly: true);
        Assert.Throws<NativePackageTrustRefusedException>(
            () => ManagedMailboxNativeCustody.AcquireForTests(RefusingNativePackageAuthenticator.Instance, epochs.RetainFixtureView()));
        Assert.Equal(before.Keys.Order(), Snapshot(epochs.Root, unlockedOnly: true).Keys.Order());
        Preserved(epochs.Root, before, unlockedOnly: true);
        // The same retained generation is admitted under its own trust domain.
        using var trusted = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, epochs.RetainFixtureView());
    }
}
