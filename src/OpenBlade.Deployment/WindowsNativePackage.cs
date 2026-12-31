using System.Collections.Immutable;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment;

// A signed manifest that its trust domain verified, and the projection that the
// package's records keep. The domain and the build follow from the manifest.
internal sealed record NativeVerifiedRelease(OpenBladeVerifiedRelease Verified, byte[] Projection)
{
    internal OpenBladeReleaseManifest Manifest => Verified.Manifest;
    internal WindowsNativeBuildIdentity Build => new(Manifest.SourceRevision, OpenBladeReleaseManifestCodec.ReadBuildVersion(Manifest));
    // What build/BuildIdentity.ps1 registers in the installer: X.Y.Z.N for a
    // nightly release, and the manifest's own text for every other build.
    internal string BundleVersion => Build.ProductVersion is { Revision: > 0 } nightly ? nightly.ToString(4) : Manifest.Version;
}

// What an open package keeps from changing. The last one is released first.
internal sealed class HeldPackageResources(params IDisposable[] first) : IDisposable
{
    private readonly List<IDisposable> held = [.. first];
    internal void Add(IDisposable value) => held.Add(value);
    public void Dispose() { for (int i = held.Count - 1; i >= 0; i--) { held[i].Dispose(); } held.Clear(); }
}

// Only the protected enrollment adapter may choose a LocalDev key. This type is
// internal; no public API accepts a caller public key as installed trust.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed class NativeLocalDevEnrollment : IDisposable
{
    private readonly WindowsNativeEpochFiles? storage;
    private readonly FileStream? held;
    internal Guid InstallationId { get; }
    internal OpenBladeReleaseTrustPolicy Policy { get; }
    internal byte[] Projection { get; private init; } = [];
    private NativeLocalDevEnrollment(Guid installation, OpenBladeReleaseTrustPolicy policy,
        WindowsNativeEpochFiles? storage, FileStream? held)
    { InstallationId = installation; Policy = policy; this.storage = storage; this.held = held; }

    internal static NativeLocalDevEnrollment Acquire()
    {
        string root = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData),
            "OpenBlade", "LocalDevDeploymentBroker");
        var storage = WindowsNativeEpochFiles.OpenProtected(root);
        FileStream? held = null;
        try
        {
            held = storage.OpenFile(Path.Combine(root, "enrollment.json"));
            return FromCanonical(WindowsNativeEpochFiles.ReadBounded(held, 2048), storage, held);
        }
        catch { held?.Dispose(); storage.Dispose(); throw; }
    }

    internal static NativeLocalDevEnrollment FromProtectedProjection(byte[] bytes)
    {
        var projection = NativeVerificationProjection.Parse(bytes);
        return new(projection.Installation, new(true, [new(projection.Key, projection.Spki)]), null, null) { Projection = (byte[])bytes.Clone() };
    }

    internal static NativeLocalDevEnrollment FromHeld(FileStream original)
    {
        original.Position = 0;
        return FromCanonical(WindowsNativeEpochFiles.ReadBounded(original, 2048), null, null);
    }
    // Strict: a malformed enrollment refuses as invalid data, like any other
    // custody record, so admission fences instead of failing unclassified.
    private static NativeLocalDevEnrollment FromCanonical(byte[] bytes, WindowsNativeEpochFiles? storage, FileStream? held)
    {
        try { return FromCanonicalCore(bytes, storage, held); }
        catch (Exception error) when (error is System.Text.Json.JsonException or InvalidOperationException or KeyNotFoundException or FormatException)
        { throw new InvalidDataException("Native LocalDev enrollment is malformed.", error); }
    }
    private static NativeLocalDevEnrollment FromCanonicalCore(byte[] bytes, WindowsNativeEpochFiles? storage, FileStream? held)
    {
        using var document = System.Text.Json.JsonDocument.Parse(bytes);
        string[] required = ["schemaVersion", "installationId", "enrolledAccountSid", "deploymentPolicyId", "brokerVersion",
                "developmentSigningKeyId", "developmentSigningSubjectPublicKeyInfoBase64", "enrolledAt"];
        var names = new HashSet<string>(StringComparer.Ordinal);
        foreach (var property in document.RootElement.EnumerateObject())
        {
            if (!names.Add(property.Name) || !required.Contains(property.Name, StringComparer.Ordinal)
                && property.Name != "cpuVoltageValidationEnabled")
            { throw new InvalidDataException("Native trust enrollment schema differs."); }
        }
        var enrollment = document.RootElement;
        if (required.Any(name => !names.Contains(name)) || enrollment.GetProperty("schemaVersion").GetInt32() != 1
            || !Guid.TryParseExact(enrollment.GetProperty("installationId").GetString(), "D", out var installation)
            || installation == Guid.Empty || installation == Guid.Parse(NativeReleaseTrust.Installation))
        { throw new InvalidDataException("Native LocalDev enrollment is unavailable."); }
        string key = enrollment.GetProperty("developmentSigningKeyId").GetString() ?? throw new InvalidDataException();
        string spki = enrollment.GetProperty("developmentSigningSubjectPublicKeyInfoBase64").GetString() ?? throw new InvalidDataException();
        return new(installation, new(true, [new(key, spki)]), storage, held)
        {
            Projection = NativeCanonical.Lines("OpenBlade.NativeVerification.v1", "LocalDev", installation.ToString("D"),
                enrollment.GetProperty("deploymentPolicyId").GetString() ?? throw new InvalidDataException(), key, spki, NativeCanonical.Digest(bytes))
        };
    }

#if OPENBLADE_NATIVE_PACKAGE_TESTS
    // Algorithm-only/private-filesystem test seam. It does not exist in product builds.
    internal static NativeLocalDevEnrollment ForAlgorithmTests(Guid installation, OpenBladeReleaseTrustPolicy policy)
        => new(installation, policy, null, null)
        {
            Projection = NativeCanonical.Lines("OpenBlade.NativeVerification.v1", "LocalDev", installation.ToString("D"),
                "offline-policy", policy.TrustedKeys.Single().KeyId, policy.TrustedKeys.Single().SubjectPublicKeyInfoBase64, new string('a', 64))
        };
#endif
    public void Dispose() { held?.Dispose(); storage?.Dispose(); }
}

[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed class WindowsNativePackage : IAuthenticatedNativePackage
{
    private readonly FileStream snapshot;
    private readonly IDisposable leases;
    private readonly byte[] projection;
    private readonly byte[] manifest;
    public byte[] Manifest => (byte[])manifest.Clone();
    private readonly byte[] signature;
    public byte[] Signature => (byte[])signature.Clone();
    private readonly byte[] record;
    public byte[] Record => (byte[])record.Clone();
    private readonly byte[] inventory;
    public byte[] Inventory => (byte[])inventory.Clone();
    public byte[] VerificationProjection => (byte[])projection.Clone();
    internal OpenBladeVerifiedRelease Release { get; }
    // The trust domain that opened and authenticated this package.
    public INativePackageAuthenticator Authenticator { get; }
    public string Installation => Release.Manifest.InstallationId.ToString("N");
    public string SourceRevision => Release.Manifest.SourceRevision;
    public long Sequence => Release.Manifest.Sequence;
    public ImmutableArray<byte> ServiceImage { get; }
    public ImmutableArray<byte> AgentImage { get; }
    public ImmutableArray<byte> GuardianImage { get; } = [];
    public NativeArtifact Service { get; }
    public NativeArtifact Agent { get; }
    public NativeArtifact? Guardian { get; }

    private WindowsNativePackage(FileStream snapshot, IDisposable leases, byte[] manifest, byte[] signature,
        NativeVerifiedRelease release, WindowsNativeInventoryBurnExtractor.RoleExtraction extracted, INativePackageAuthenticator trust)
    {
        Authenticator = trust;
        this.snapshot = snapshot;
        this.leases = leases;
        projection = (byte[])release.Projection.Clone();
        this.manifest = (byte[])manifest.Clone();
        this.signature = (byte[])signature.Clone();
        Release = release.Verified;
        ServiceImage = extracted.Service.Image;
        AgentImage = extracted.SessionAgent.Image;
        var build = release.Build;
        var recipe = NativePackageRecipe.For(extracted.Guardian is not null);
        var roleInventory = WindowsNativeRoleInventory.DecodeForBuild(build, extracted.Resource.AsSpan(),
            (WindowsNativeInventoryVersion)recipe.InventoryVersion);
        Service = NativeArtifact.Inspect(ServiceImage, "service", build.SourceRevision);
        Agent = NativeArtifact.Inspect(AgentImage, "agent", build.SourceRevision);
        if (Service.Id == Agent.Id || Service.Sha256 != roleInventory.GetExpectedSha256(WindowsNativeRole.Service)
            || Agent.Sha256 != roleInventory.GetExpectedSha256(WindowsNativeRole.SessionAgent))
        { throw new InvalidDataException("Native role/identity inventory substitution."); }
        if (extracted.Guardian is { } guardian)
        {
            GuardianImage = guardian.Image;
            Guardian = NativeArtifact.Inspect(GuardianImage, NativePackageRecipe.GuardianRole, build.SourceRevision);
            if (Guardian.Sha256 != roleInventory.GetExpectedSha256(WindowsNativeRole.FanStopGuardian))
            { throw new InvalidDataException("Native role/identity inventory substitution."); }
            NativePackageRecipe.RequireOneBuild(Service.Id, Agent.Id, Guardian.Id);
        }
        inventory = extracted.Resource.ToArray();
        record = NativeCanonical.Lines(recipe.PackageHeader, [.. (string[])[release.Manifest.Channel, release.Manifest.InstallationId.ToString("N"),
            release.Manifest.InstallerSha256, release.Manifest.InstallerSize.ToString(System.Globalization.CultureInfo.InvariantCulture),
            NativeCanonical.Digest(manifest), NativeCanonical.Digest(signature), release.Verified.SigningKeyId,
            NativeCanonical.Digest(extracted.Resource.AsSpan()), Convert.ToBase64String(Service.Encode()), Convert.ToBase64String(Agent.Encode()),
            recipe.Name, NativeCanonical.Digest(projection)],
            .. Guardian is null ? (string[])[] : [Convert.ToBase64String(Guardian.Encode())]]);
    }

    // The broker opens packages under the protected default enrollment.
    internal static Task<WindowsNativePackage> OpenLocalDevAsync(FileStream heldPackage, IDisposable enrollmentLease,
        byte[] manifest, byte[] signature, NativeLocalDevEnrollment enrollment, CancellationToken cancellationToken) =>
        OpenLocalDevAsync(heldPackage, enrollmentLease, manifest, signature, enrollment, LocalDevNativePackageTrust.Default, cancellationToken);

    // The signed manifest alone, for the enrolled installation.
    internal static NativeVerifiedRelease VerifyLocalDev(byte[] manifest, byte[] signature, NativeLocalDevEnrollment enrollment)
    {
        var release = OpenBladeSignedReleaseVerifier.Verify(manifest, signature, enrollment.Policy);
        if (release.Manifest.InstallationId != enrollment.InstallationId
            || release.Manifest.SchemaVersion != OpenBladeReleaseManifestCodec.CurrentSchemaVersion)
        { throw new InvalidDataException("Native package is not bound to the enrolled standard LocalDev installation."); }
        return new(release, enrollment.Projection);
    }

    internal static Task<WindowsNativePackage> OpenLocalDevAsync(FileStream heldPackage, IDisposable enrollmentLease,
        byte[] manifest, byte[] signature, NativeLocalDevEnrollment enrollment, LocalDevNativePackageTrust trust,
        CancellationToken cancellationToken) =>
        OpenAsync(heldPackage, new HeldPackageResources(enrollment, enrollmentLease), manifest, signature,
            () => VerifyLocalDev(manifest, signature, enrollment), trust, cancellationToken);

    // Takes ownership of the package and the leases. `verify` is the trust
    // domain's own check of the signed manifest, before any other byte is read.
    internal static async Task<WindowsNativePackage> OpenAsync(FileStream heldPackage, IDisposable leases, byte[] manifest, byte[] signature,
        Func<NativeVerifiedRelease> verify, INativePackageAuthenticator trust, CancellationToken cancellationToken)
    {
        try
        {
            var release = verify();
            heldPackage.Position = 0;
            await OpenBladeSignedReleaseVerifier.VerifyInstallerAsync(heldPackage, release.Verified, cancellationToken).ConfigureAwait(false);
            heldPackage.Position = 0;
            var extracted = WindowsNativeInventoryBurnExtractor.ExtractRoles(heldPackage,
                WindowsNativeBurnProfile.AuthoredOpenBlade, release.BundleVersion, cancellationToken);
            return new(heldPackage, leases, manifest, signature, release, extracted, trust);
        }
        catch { heldPackage.Dispose(); leases.Dispose(); throw; }
    }

    public void CopyPackageTo(Stream destination)
    {
        snapshot.Position = 0;
        snapshot.CopyTo(destination);
    }

    public void Dispose() { snapshot.Dispose(); leases.Dispose(); }
}
