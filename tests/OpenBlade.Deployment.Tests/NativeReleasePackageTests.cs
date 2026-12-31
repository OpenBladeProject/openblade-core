using System.Runtime.Versioning;
using System.Security.Cryptography;
using System.Text.Encodings.Web;
using System.Text.Json;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// Whole release packages, opened under keys that only a test build can trust.
// native-package-release-v1.json holds the epochs of three of them, and
// tools/openblade-windows-host native_package/built_package_tests.rs reads them
// with the Rust reader. The images are inert; nothing is installed or started.
// After a deliberate change, set OPENBLADE_REGENERATE_NATIVE_RELEASE_PACKAGES to
// that file in tools/openblade-windows-host/tests/data and run this class. Every
// recording makes new throwaway keys and forgets their private halves.
[SupportedOSPlatform("windows")]
public sealed class NativeReleasePackageTests : IDisposable
{
    private const string VectorsFile = "native-package-release-v1.json";
    private static readonly string? Regenerate = Environment.GetEnvironmentVariable("OPENBLADE_REGENERATE_NATIVE_RELEASE_PACKAGES");
    private static readonly string Product = Guid.Parse(NativeReleaseTrust.Installation).ToString("N");

    // Name, signing key, version, what the build registers in the installer, and signing order.
    private static readonly (string Name, string Key, string Version, string Registered, char Nonce)[] Builds =
    [
        ("predecessor", "spare", "1.2.2", "1.2.2", 'b'),
        ("stable", "signing", "1.2.3", "1.2.3", 'c'),
        ("nightly", "signing", "1.2.4-nightly.5", "1.2.4.5", 'd'),
    ];

    private readonly NativeFixtureRoots fixtures = new();
    private readonly string root = Path.Combine(Path.GetTempPath(), "openblade-release-package-" + Guid.NewGuid().ToString("N"));
    private readonly TestReleaseKey signing = new(), spare = new(), other = new();

    public void Dispose()
    {
        signing.Dispose(); spare.Dispose(); other.Dispose();
        fixtures.Dispose();
        if (Directory.Exists(root)) { Directory.Delete(root, recursive: true); }
    }

    // A key made for one test. Real release signing never uses this class.
    internal sealed class TestReleaseKey : IDisposable
    {
        private readonly ECDsa key = ECDsa.Create(ECCurve.NamedCurves.nistP256);
        public void Dispose() => key.Dispose();
        internal string Spki => Convert.ToBase64String(key.ExportSubjectPublicKeyInfo());
        internal string Id => NativeCanonical.Digest(key.ExportSubjectPublicKeyInfo());
        internal byte[] Sign(byte[] manifest, NativeTrustDomain domain = NativeTrustDomain.Release) => key.SignHash(
            OpenBladeSignedReleaseVerifier.ComputeSigningDigest(manifest, domain), DSASignatureFormat.IeeeP1363FixedFieldConcatenation);
    }

    private static byte[] Manifest(string keyId, byte[] installer, string version, long sequence, char revision = 'a') =>
        Manifest(keyId, installer.Length, NativeCanonical.Digest(installer), version, sequence, revision);

    internal static byte[] Manifest(string keyId, long installerSize, string installerSha256, string version, long sequence, char revision = 'a') =>
        OpenBladeReleaseManifestCodec.SerializeCanonical(new OpenBladeReleaseManifest
        {
            SchemaVersion = OpenBladeReleaseManifestCodec.CurrentSchemaVersion,
            SignatureAlgorithm = OpenBladeReleaseManifestCodec.SignatureAlgorithm,
            SigningKeyCurve = OpenBladeReleaseManifestCodec.SigningKeyCurve,
            SigningKeyId = keyId,
            InstallationId = Guid.Parse(NativeReleaseTrust.Installation),
            Sequence = sequence,
            Channel = "Release",
            Product = OpenBladeReleaseManifestCodec.Product,
            Version = version,
            SourceRevision = new string(revision, 40),
            Architecture = OpenBladeReleaseManifestCodec.Architecture,
            MinimumWindowsBuild = OpenBladeReleaseManifestCodec.MinimumWindowsBuild,
            InstallerFileName = OpenBladeReleaseManifestCodec.InstallerFileName,
            BundleId = OpenBladeReleaseManifestCodec.BundleId,
            ProviderKey = OpenBladeReleaseManifestCodec.ProviderKey,
            UpgradeCode = OpenBladeReleaseManifestCodec.UpgradeCode,
            InstallerSize = installerSize,
            InstallerSha256 = installerSha256,
        }, NativeTrustDomain.Release);

    // The key that signs, and its spare.
    private ReleaseNativePackageTrust Trust(bool spareForRecordsOnly = false) =>
        new(NativeReleaseTrust.ForTests((signing.Spki, false), (spare.Spki, spareForRecordsOnly)));

    // Holds the installer as a file of its own, as Setup does.
    private static (FileStream Package, WindowsNativeEpochFiles Lease) Hold(byte[] installer)
    {
        var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        string path = Path.Combine(source.Root, "package.exe");
        File.WriteAllBytes(path, installer);
        return (source.OpenFile(path), source);
    }

    private static async Task<WindowsNativePackage> OpenAsync(ReleaseNativePackageTrust trust, byte[] installer, byte[] manifest, byte[] signature)
    {
        var (package, lease) = Hold(installer);
        return await trust.OpenIncomingNativeAsync(package, lease, manifest, signature, default);
    }

    private static async Task<WindowsManagedMailboxPackage> OpenManagedAsync(ReleaseNativePackageTrust trust, byte[] installer, byte[] manifest, byte[] signature)
    {
        var (package, lease) = Hold(installer);
        return await trust.OpenIncomingManagedAsync(package, lease, manifest, signature, default);
    }

    private static string Commit(WindowsNativeEpochFiles files, WindowsNativePackage package)
    {
        using var epoch = WindowsNativeEpochTransaction.Begin(files, package, Guid.NewGuid());
        epoch.MarkStartupSubmitted();
        epoch.CommitAfterBoundReadiness(new string('e', 64));
        return epoch.GenerationDirectory;
    }

    private byte[] Installer(string registered, char nonce = 'b') =>
        NativeBuiltPackageTests.BuildVerifiedInstaller(Path.Combine(root, Guid.NewGuid().ToString("N")), registered, nonce);

    // Every byte but the signatures is made again, also after new keys.
    [Fact]
    public async Task AReleasePackageIsTakenIntoCustodyAsTheRustReaderReadsIt()
    {
        bool record = !string.IsNullOrEmpty(Regenerate);
        var recorded = record ? new(new() { ["signing"] = signing.Spki, ["spare"] = spare.Spki }, []) : Vectors.Read();
        var trust = new ReleaseNativePackageTrust(NativeReleaseTrust.ForTests(recorded.Keys["signing"], recorded.Keys["spare"]));
        foreach (var (name, key, version, registered, nonce) in Builds)
        {
            byte[] installer = Installer(registered, nonce);
            string spki = recorded.Keys[key], id = NativeCanonical.Digest(Convert.FromBase64String(spki));
            byte[] manifest = Manifest(id, installer, version, sequence: 1_800_000_000 + Array.FindIndex(Builds, build => build.Name == name));
            byte[] signature = record ? (key == "spare" ? spare : signing).Sign(manifest) : recorded.Packages[name]["release.sig"];
            if (!record)
            {
                Assert.Equal(recorded.Packages[name]["package.exe"], installer);
                Assert.Equal(recorded.Packages[name]["release.json"], manifest);
            }

            using var files = ManagedMailboxCorrectionTests.Bootstrap();
            using var package = await OpenAsync(trust, installer, manifest, signature);
            Assert.Equal((Product, "Release\n" + Product), (package.Installation, string.Join('\n', NativeCanonical.ParseLines(package.Record, "OpenBlade.NativePackage.v2", 13)[..2])));
            Assert.Equal(NativeReleaseTrust.Projection(id, spki), package.VerificationProjection);
            Assert.Same(trust, package.Authenticator);
            var published = NativeBuiltPackageTests.Publish(files, package);
            Assert.Equal(manifest, published["release.json"]);
            using (var selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(trust, files.RetainFixtureView(), default))
            { Assert.Equal(NativeEpochPhase.Committed, selection!.Record.Phase); }
            if (record) { recorded.Packages.Add(name, published); }
            else { NativeBuiltPackageTests.RequireRecorded(recorded.Packages[name], published); }
        }
        if (record) { recorded.Write(Regenerate!); }
    }

    private sealed record Vectors(Dictionary<string, string> Keys, Dictionary<string, Dictionary<string, byte[]>> Packages)
    {
        private const string Note = "The files of the epochs that the managed custody published from three synthetic release packages. "
            + "Inert PE32+ images, public throwaway test keys that no build trusts. Recorded by NativeReleasePackageTests.";
        private static readonly JsonSerializerOptions Json = new(JsonSerializerOptions.Web)
        { WriteIndented = true, NewLine = "\n", Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };
        internal static Vectors Read() =>
            JsonSerializer.Deserialize<Vectors>(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, VectorsFile)), Json)!;
        internal void Write(string path) => File.WriteAllText(path, JsonSerializer.Serialize(new { Note, Keys, Packages }, Json) + "\n");
    }

    // The key, its spare and both channels share one history on a computer.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task APredecessorSignedByTheSpareIsFollowedByEitherChannel(bool spareForRecordsOnly)
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        var packages = new Dictionary<string, WindowsNativePackage>();
        try
        {
            // The spare may still sign when the first of these is installed.
            var trust = Trust();
            foreach (var (name, key, version, registered, nonce) in Builds)
            {
                byte[] installer = Installer(registered, nonce);
                var signer = key == "spare" ? spare : signing;
                byte[] manifest = Manifest(signer.Id, installer, version, WindowsNativeEpochTests.NextSequence());
                var package = packages[name] = await OpenAsync(trust, installer, manifest, signer.Sign(manifest));
                using (var selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(trust, files.RetainFixtureView(), default, package))
                {
                    var last = packages.Values.SkipLast(1).LastOrDefault();
                    Assert.Equal(last is null ? null : NativeCanonical.Digest(last.Record), selection?.Record.Package);
                    Assert.Equal(last?.VerificationProjection, selection?.ManagedVerificationProjection);
                }
                Commit(files, package);
                trust = Trust(spareForRecordsOnly);
            }
            // An older package stays refused, and one key cannot read the other's record.
            Assert.Equal(NativeRecoveryReason.OlderThanHistory, (await Assert.ThrowsAsync<NativeRecoveryException>(() =>
                WindowsNativeInstalledSelection.OpenForSetupAsync(trust, files.RetainFixtureView(), default, packages["stable"]))).Reason);
            var withoutSpare = new ReleaseNativePackageTrust(NativeReleaseTrust.ForTests(signing.Spki));
            Assert.Equal(NativeRecoveryReason.PackageHistoryUnreadable, (await Assert.ThrowsAsync<NativeRecoveryException>(() =>
                WindowsNativeInstalledSelection.OpenForSetupAsync(withoutSpare, files.RetainFixtureView(), default, packages["nightly"]))).Reason);
        }
        finally { foreach (var package in packages.Values) { package.Dispose(); } }
    }

    private sealed class Lease : IDisposable
    {
        internal bool Released { get; private set; }
        public void Dispose() => Released = true;
    }

    // Both readers refuse, each for the reason given, and let go of the file.
    private static async Task RefusedAsync(string reason, byte[] installer, Func<FileStream, IDisposable, Task> open)
    {
        var (package, source) = Hold(installer);
        using (source)
        {
            var lease = new Lease();
            var error = await Record.ExceptionAsync(() => open(package, lease));
            Assert.Equal(reason, error is OpenBladeReleaseVerificationException refused ? refused.Failure.ToString()
                : Assert.IsType<InvalidDataException>(error).Message);
            Assert.True(lease.Released);
            Assert.False(package.CanRead);
        }
    }

    [Fact]
    public async Task AnIncomingReleaseNeedsTheRightKeyDomainVersionAndDigest()
    {
        const string registration = "The Burn registration does not match the expected bundle identity and version.";
        const string build = "The authenticated native inventory does not match the selected Windows x64 build.";
        byte[] stable = Installer("1.2.3"), nightly = Installer("1.2.3.4");
        byte[] good = Manifest(signing.Id, stable, "1.2.3", 5), signature = signing.Sign(good);
        var trust = Trust(spareForRecordsOnly: true);
        async Task Refused(string reason, byte[] installer, byte[] manifest, byte[] signed, ReleaseNativePackageTrust? domain = null, bool managed = true)
        {
            await RefusedAsync(reason, installer, async (package, lease) => (await (domain ?? trust).OpenIncomingNativeAsync(package, lease, manifest, signed, default)).Dispose());
            if (managed)
            { await RefusedAsync(reason, installer, async (package, lease) => (await (domain ?? trust).OpenIncomingManagedAsync(package, lease, manifest, signed, default)).Dispose()); }
        }
        // The one that everything below differs from.
        using (await OpenAsync(trust, stable, good, signature)) { }
        using (await OpenManagedAsync(trust, stable, good, signature)) { }

        // Key: not in the list, for records only, or not the one the manifest names.
        byte[] unlisted = Manifest(other.Id, stable, "1.2.3", 5), records = Manifest(spare.Id, stable, "1.2.3", 5);
        await Refused("UnknownSigningKey", stable, unlisted, other.Sign(unlisted));
        await Refused("UnknownSigningKey", stable, records, spare.Sign(records));
        await Refused("SignatureInvalid", stable, good, other.Sign(good));
        await Refused("PolicyDisabled", stable, good, signature, new(NativeReleaseTrust.BuiltIn));

        // Domain: signed for LocalDev, or a LocalDev package.
        await Refused("SignatureInvalid", stable, good, signing.Sign(good, NativeTrustDomain.LocalDev));
        using (var localDev = OpenBladeSignedReleaseVerifierTests.TestRelease.CreateWithInstallerBytes(stable))
        {
            var known = new ReleaseNativePackageTrust(NativeReleaseTrust.ForTests(localDev.Policy.TrustedKeys.Single().SubjectPublicKeyInfoBase64));
            await Refused("ManifestInvalid", stable, localDev.ManifestBytes, localDev.SignatureBytes, known);
            var enrollment = NativeLocalDevEnrollment.ForAlgorithmTests(new Guid("11111111-1111-1111-1111-111111111111"), new(true, [new(signing.Id, signing.Spki)]));
            await RefusedAsync("ManifestInvalid", stable, (package, lease) => LocalDevNativePackages.OpenNativeAsync(package, lease, good, signature, enrollment, default));
            await RefusedAsync("ManifestInvalid", stable, (package, lease) => LocalDevNativePackages.OpenManagedAsync(package, lease, good, signature, enrollment, default));
        }

        // Digest: another byte, or another length.
        byte[] changed = [.. stable];
        changed[^1] ^= 1;
        await Refused("InstallerHashMismatch", changed, good, signature);
        await Refused("InstallerSizeMismatch", [.. stable, 0], good, signature);

        // Version: the installer registers X.Y.Z, or X.Y.Z.N for a nightly, and nothing else.
        byte[] roles = [.. WindowsNativeRoleInventory.CreateResource(new(new string('a', 40), new(1, 2, 3)), file => [.. Image(file)])];
        foreach (var (version, installer, reason) in new[]
        {
            ("1.2.4", stable, registration), ("1.2.3-nightly.4", stable, registration), ("1.2.3", nightly, registration),
            ("1.2.3-nightly.5", nightly, registration), ("1.2.4-nightly.4", nightly, registration),
            ("1.2.3-nightly.4", Bundle(roles, "1.2.3-nightly.4"), registration), ("1.2.3", Bundle(roles, "1.2.3.0"), registration),
        })
        {
            byte[] manifest = Manifest(signing.Id, installer, version, 5);
            await Refused(reason, installer, manifest, signing.Sign(manifest));
        }

        // The role list names the version and source that the manifest signs.
        byte[] mixed = Bundle(roles, "1.2.3.4"), nightlyManifest = Manifest(signing.Id, mixed, "1.2.3-nightly.4", 5);
        await Refused(build, mixed, nightlyManifest, signing.Sign(nightlyManifest), managed: false);
        byte[] otherSource = Manifest(signing.Id, stable, "1.2.3", 5, revision: 'b');
        await Refused(build, stable, otherSource, signing.Sign(otherSource), managed: false);
    }

    private static byte[] Image(string file) => WindowsNativeEpochTests.Image(
        file == WindowsNativeRoleInventory.FileName(WindowsNativeRole.Service) ? "service" : "agent", schema: 2,
        marker: (byte)(file == WindowsNativeRoleInventory.FileName(WindowsNativeRole.Service) ? 1 : 2));
    private static byte[] Bundle(byte[] roles, string registered) => WindowsNativeInventoryBurnExtractorTests.SeparateBundle(roles,
        Image(WindowsNativeRoleInventory.FileName(WindowsNativeRole.Service)), Image(WindowsNativeRoleInventory.FileName(WindowsNativeRole.SessionAgent)),
        new Dictionary<string, byte[]> { ["OpenBlade.Service.dll"] = "library"u8.ToArray() }, WindowsNativeInventoryBurnExtractorTests.Registered(registered));

    // A kept record names one key. That key opens the package, also for records only, and no other does.
    [Fact]
    public async Task ARetainedReleaseIsOpenedWithTheKeyOfItsRecordAlone()
    {
        byte[] installer = Installer("1.2.3"), manifest = Manifest(spare.Id, installer, "1.2.3", 5), signature = spare.Sign(manifest);
        byte[] kept = NativeReleaseTrust.Projection(spare.Id, spare.Spki);
        var trust = Trust(spareForRecordsOnly: true);
        var (package, source) = Hold(installer);
        using (source)
        using (var opened = await trust.OpenRetainedNativeAsync(package, manifest, signature, kept, default))
        {
            Assert.Equal(kept, opened.VerificationProjection);
            Assert.Same(trust, opened.Authenticator);
        }
        Assert.Equal((Product, 5L), (trust.AuthenticateKeptRelease(manifest, signature, kept).Installation, trust.AuthenticateKeptRelease(manifest, signature, kept).Sequence));

        const string unknown = "Native release verification projection names no built-in release key.";
        foreach (var (domain, projection, reason) in new (INativePackageAuthenticator, byte[], string)[]
        {
            (trust, NativeReleaseTrust.Projection(signing.Id, signing.Spki), "UnknownSigningKey"),
            (trust, NativeReleaseTrust.Projection(other.Id, other.Spki), unknown),
            (new ReleaseNativePackageTrust(NativeReleaseTrust.ForTests(signing.Spki)), kept, unknown),
            (new ReleaseNativePackageTrust(NativeReleaseTrust.BuiltIn), kept, unknown),
            (LocalDevNativePackageTrust.Default, kept, string.Format(System.Globalization.CultureInfo.InvariantCulture, NativeVerificationProjection.MixedDomains, "Release", "LocalDev")),
        })
        {
            await RefusedAsync(reason, installer, async (held, lease) =>
            {
                using (lease) { (await domain.OpenRetainedNativeAsync(held, manifest, signature, projection, default)).Dispose(); }
            });
            var error = Record.Exception(() => { _ = domain.AuthenticateKeptRelease(manifest, signature, projection); });
            Assert.Equal(reason, (error as OpenBladeReleaseVerificationException)?.Failure.ToString() ?? error!.Message);
        }
    }

    // A cached managed package brings its key only as a signature, so the list decides which one it is.
    [Theory]
    [InlineData("1.2.3", "1.2.3")]
    [InlineData("1.2.3-nightly.4", "1.2.3.4")]
    public async Task ACachedManagedReleaseTakesItsKeyFromItsOwnSignature(string version, string registered)
    {
        using var files = ManagedMailboxCorrectionTests.Handoff();
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        byte[] installer = Installer(registered), manifest = Manifest(spare.Id, installer, version, 5), signature = spare.Sign(manifest);
        byte[] projection = NativeReleaseTrust.Projection(spare.Id, spare.Spki);
        string digest = NativeCanonical.Digest(installer), cache = Path.Combine(files.Root, "build-" + digest);
        using (var incoming = await OpenManagedAsync(Trust(), installer, manifest, signature)) { incoming.Preserve(files); }
        Assert.Equal(NativeCanonical.Lines("OpenBlade.ManagedMailboxPackage.v1", Product, digest, NativeCanonical.Digest(manifest),
            NativeCanonical.Digest(signature), NativeCanonical.Digest(projection)), File.ReadAllBytes(Path.Combine(cache, "verified.bin")));

        void Opens(IAuthenticatedManagedPackage opened)
        {
            using (opened)
            { Assert.Equal((digest, Product, NativeCanonical.Digest(projection)), (opened.PackageDigest, opened.Installation, opened.EnrollmentDigest)); }
        }
        // The Service enrolls its own build with a key that may sign new packages.
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(Trust(), epochs.RetainFixtureView()))
        { Opens(WindowsManagedMailboxRun.OpenSelectedBuild(files, native)!); }
        Opens(Trust().OpenEnrolledManaged(files, digest));
        Opens(Trust().OpenCachedManagedHistorical(files, digest, projection));

        // For records only, it enrolls nothing and still opens what already ran.
        var records = Trust(spareForRecordsOnly: true);
        Opens(records.OpenEnrolledManaged(files, digest));
        Opens(records.OpenCachedManagedHistorical(files, digest, projection));
        void Refused(INativePackageAuthenticator trust, OpenBladeReleaseVerificationFailure reason, Func<INativePackageAuthenticator, IAuthenticatedManagedPackage> open)
        {
            var error = Assert.Throws<OpenBladeReleaseVerificationException>(() => open(trust).Dispose());
            Assert.Equal(reason, error.Failure);
            Assert.True(trust.IsAuthenticationFailure(error));
        }
        Refused(records, OpenBladeReleaseVerificationFailure.UnknownSigningKey, trust => trust.OpenCachedManaged(files, digest));

        var withoutSpare = new ReleaseNativePackageTrust(NativeReleaseTrust.ForTests(signing.Spki));
        Refused(withoutSpare, OpenBladeReleaseVerificationFailure.UnknownSigningKey, trust => trust.OpenCachedManaged(files, digest));
        Refused(withoutSpare, OpenBladeReleaseVerificationFailure.UnknownSigningKey, trust => trust.OpenEnrolledManaged(files, digest));
        Refused(Trust(), OpenBladeReleaseVerificationFailure.UnknownSigningKey, trust =>
            trust.OpenCachedManagedHistorical(files, digest, NativeReleaseTrust.Projection(signing.Id, signing.Spki)));
        var product = new ReleaseNativePackageTrust(NativeReleaseTrust.BuiltIn);
        Refused(product, OpenBladeReleaseVerificationFailure.PolicyDisabled, trust => trust.OpenCachedManaged(files, digest));
        Refused(product, OpenBladeReleaseVerificationFailure.PolicyDisabled, trust => trust.OpenEnrolledManaged(files, digest));
        Assert.Throws<InvalidDataException>(() => product.OpenCachedManagedHistorical(files, digest, projection));
        Refused(new LocalDevNativePackageTrust(() => NativeLocalDevEnrollment.ForAlgorithmTests(new Guid("11111111-1111-1111-1111-111111111111"),
            new(true, [new(spare.Id, spare.Spki)]))), OpenBladeReleaseVerificationFailure.ManifestInvalid, trust => trust.OpenCachedManaged(files, digest));

        // The marker binds the cache to that key, and the folder name to its package.
        Assert.Throws<InvalidDataException>(() => Trust().OpenCachedManaged(files, "..\\" + digest));
        byte[] marker = File.ReadAllBytes(Path.Combine(cache, "verified.bin"));
        marker[^2] ^= 1;
        File.WriteAllBytes(Path.Combine(cache, "verified.bin"), marker);
        Assert.ThrowsAny<Exception>(() => Trust().OpenCachedManaged(files, digest).Dispose());
    }

    // The managed version was signed by the spare and the native one by the key.
    // An interrupted switch is resolved by whoever knows both; the native record
    // of the new version never stands in for the key of the old one.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ASwitchFromAManagedReleaseOfTheSpareIsResolvedWithBothKeys(bool spareForRecordsOnly)
    {
        using var files = ManagedMailboxCorrectionTests.Handoff();
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        byte[] first = Installer("1.2.2"), firstManifest = Manifest(spare.Id, first, "1.2.2", 5);
        byte[] roles = [.. WindowsNativeRoleInventory.CreateResource(new(new string('a', 40), new(1, 2, 3)), file => [.. Handoff(file)])];
        byte[] next = WindowsNativeInventoryBurnExtractorTests.SeparateBundle(roles, Handoff(WindowsNativeRoleInventory.FileName(WindowsNativeRole.Service)),
            Handoff(WindowsNativeRoleInventory.FileName(WindowsNativeRole.SessionAgent)), new Dictionary<string, byte[]> { ["OpenBlade.Service.dll"] = "library"u8.ToArray() },
            WindowsNativeInventoryBurnExtractorTests.Registered("1.2.3"));
        byte[] nextManifest = Manifest(signing.Id, next, "1.2.3", 6);
        using var packages = new ManagedMailboxCorrectionTests.SignedPair(await OpenAsync(Trust(), next, nextManifest, signing.Sign(nextManifest)),
            await OpenManagedAsync(Trust(), first, firstManifest, spare.Sign(firstManifest)));
        var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
        using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(files, packages, run, '6');
        var selected = ManagedMailboxRecovery.Selected(files)!;
        epochs.PublishedForTests = path => { if (Path.GetFileName(path) == "preparation.bin") { throw new IOException("private cut"); } };
        Assert.Equal("private cut", Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(epochs, packages.Native, Guid.ParseExact(new string('6', 32), "N"),
            managedTransfer: transfer, storage: new(() => false, () => throw new NotSupportedException(), files.RetainFixtureView))).Message);
        epochs.PublishedForTests = null;

        void Resolve(ReleaseNativePackageTrust trust)
        {
            using var native = ManagedMailboxNativeCustody.AcquireForTests(trust, epochs.RetainFixtureView());
            using var exclusion = files.AcquireServiceCustody(Path.Combine(files.Root, "exclusion.lock"));
            ManagedMailboxRecovery.Resolve(files, native);
        }
        foreach (string onlyKey in new[] { signing.Spki, spare.Spki })
        { Assert.ThrowsAny<Exception>(() => Resolve(new(NativeReleaseTrust.ForTests(onlyKey)))); }
        string terminal = ManagedMailboxRecovery.PathFor(files, selected, "terminal");
        Assert.False(File.Exists(terminal));
        Resolve(Trust(spareForRecordsOnly));
        Assert.True(File.Exists(terminal));
        // Setup reads the resolved switch the same way.
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(Trust(spareForRecordsOnly), epochs.RetainFixtureView()))
        { ManagedMailboxRecovery.AuthenticateRetainedTerminals(files, native); }
    }

    // The same without the record that names the key: the cached package's own
    // signature does, and the run's binding must name the same key.
    [Fact]
    public async Task ARunWithoutItsHistoryIsResolvedWithAKeyForRecordsOnly()
    {
        using var files = ManagedMailboxCorrectionTests.Handoff();
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap();
        byte[] installer = Installer("1.2.2"), manifest = Manifest(spare.Id, installer, "1.2.2", 5), signature = spare.Sign(manifest);
        using var packages = new ManagedMailboxCorrectionTests.SignedPair(await OpenAsync(Trust(), installer, manifest, signature),
            await OpenManagedAsync(Trust(), installer, manifest, signature));
        var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
        using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(files, packages, run, '6');
        var selected = ManagedMailboxRecovery.Selected(files)!;
        string history = ManagedMailboxHistory.RunPath(files, run.Run);
        byte[] kept = File.ReadAllBytes(history);
        File.Delete(history);
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(Trust(spareForRecordsOnly: true), epochs.RetainFixtureView()))
        using (var exclusion = files.AcquireServiceCustody(Path.Combine(files.Root, "exclusion.lock")))
        { ManagedMailboxRecovery.Resolve(files, native); }
        Assert.True(File.Exists(ManagedMailboxRecovery.PathFor(files, selected, "terminal")));
        Assert.Equal(kept, File.ReadAllBytes(history));
    }

    private static byte[] Handoff(string file) => file == WindowsNativeRoleInventory.FileName(WindowsNativeRole.Service)
        ? WindowsNativeEpochTests.Image("service", 'c', schema: 2, mailbox: true)
        : WindowsNativeEpochTests.Image("agent", 'c', marker: 2, schema: 2, mailbox: true);

    // What a LocalDev package records has not moved. native-package-built-v1.json holds the native records.
    [Fact]
    public async Task ALocalDevManagedPackageKeepsItsRecords()
    {
        using var files = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages();
        packages.Managed.Preserve(files);
        string cache = Path.Combine(files.Root, "build-" + packages.Managed.PackageDigest);
        byte[] manifest = File.ReadAllBytes(Path.Combine(cache, "release.json"));
        byte[] projection = packages.Managed.VerificationProjection;
        Assert.StartsWith("OpenBlade.NativeVerification.v1\nLocalDev\n11111111-1111-1111-1111-111111111111\noffline-policy\n", System.Text.Encoding.ASCII.GetString(projection), StringComparison.Ordinal);
        Assert.Equal(NativeCanonical.Lines("OpenBlade.ManagedMailboxPackage.v1", new string('1', 32), NativeCanonical.Digest(File.ReadAllBytes(Path.Combine(cache, "package.exe"))),
            NativeCanonical.Digest(manifest), NativeCanonical.Digest(File.ReadAllBytes(Path.Combine(cache, "release.sig"))), NativeCanonical.Digest(projection)),
            File.ReadAllBytes(Path.Combine(cache, "verified.bin")));
    }
}
