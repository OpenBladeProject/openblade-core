using System.Collections.Immutable;
using System.Runtime.Versioning;
using OpenBlade.NativeCustody;

namespace OpenBlade.NativePackages;

// The Release trust domain for native custody. A package's key comes from the
// built-in list and never from the computer: the signed manifest of a package
// that is new here names a key that may sign one, and a kept record names the
// key it was made with. A release's Service and Setup use it as soon as the
// product's list has a key. The list is empty, so today they do not.
[SupportedOSPlatform("windows")]
internal sealed class ReleaseNativePackageTrust(NativeReleaseTrust releaseTrust) : INativePackageAuthenticator
{
    private readonly NativeReleaseTrust trust = releaseTrust;

    public NativeTrustDomain Domain => NativeTrustDomain.Release;

    // The trust of every build that is not LocalDev, in its Service and in its Setup.
    internal static INativePackageAuthenticator Product => For(NativeReleaseTrust.BuiltIn);

    // Without a key a build has no trust domain, and it refuses as such a build always did.
    internal static INativePackageAuthenticator For(NativeReleaseTrust trust) =>
        trust.Keys.IsEmpty ? RefusingNativePackageAuthenticator.Instance : new ReleaseNativePackageTrust(trust);

    // A native package that is new to this computer. Takes ownership of the
    // package and the lease.
    internal Task<WindowsNativePackage> OpenIncomingNativeAsync(Stream package, IDisposable lease, byte[] manifest, byte[] signature,
        CancellationToken token) =>
        WindowsNativePackage.OpenAsync(package, lease, manifest, signature, () => Incoming(manifest, signature), this, token);

    // The managed part of a package that is new to this computer, before its cache exists.
    internal Task<WindowsManagedMailboxPackage> OpenIncomingManagedAsync(Stream package, IDisposable lease, byte[] manifest, byte[] signature,
        CancellationToken token) =>
        WindowsManagedMailboxPackage.OpenAsync(package, lease, manifest, signature, () => Incoming(manifest, signature), token);

    public async Task<IAuthenticatedNativePackage> OpenRetainedNativeAsync(FileStream package, byte[] manifest,
        byte[] signature, byte[] projection, CancellationToken token) =>
        await WindowsNativePackage.OpenAsync(package, new HeldPackageResources(), manifest, signature,
            () => Kept(manifest, signature, projection), this, token).ConfigureAwait(false);

    public bool KnowsKey(Guid installation, string key) =>
        installation == Guid.Parse(NativeReleaseTrust.Installation) && trust.Keys.Any(known => known.Id == key);

    public NativeSignedRelease AuthenticateKeptRelease(byte[] manifest, byte[] signature, byte[] projection)
    {
        var release = Kept(manifest, signature, projection).Manifest;
        return new(release.InstallationId.ToString("N"), release.Sequence, manifest);
    }

    public IAuthenticatedManagedPackage OpenCachedManaged(WindowsNativeEpochFiles files, string digest) =>
        WindowsManagedMailboxPackage.OpenCached(files, digest, new HeldPackageResources(), Incoming);

    public IAuthenticatedManagedPackage OpenEnrolledManaged(WindowsNativeEpochFiles files, string digest) =>
        WindowsManagedMailboxPackage.OpenCached(files, digest, new HeldPackageResources(), Enrolled);

    public IAuthenticatedManagedPackage OpenCachedManagedHistorical(WindowsNativeEpochFiles files, string digest, byte[] projection) =>
        WindowsManagedMailboxPackage.OpenCached(files, digest, new HeldPackageResources(),
            (manifest, signature) => Kept(manifest, signature, projection));

    public bool IsAuthenticationFailure(Exception error) => error is OpenBladeReleaseVerificationException;

    private NativeVerifiedRelease Incoming(byte[] manifest, byte[] signature) =>
        Named(OpenBladeSignedReleaseVerifier.VerifyRelease(manifest, signature, trust), trust.IncomingKeys);

    private NativeVerifiedRelease Enrolled(byte[] manifest, byte[] signature) =>
        Named(OpenBladeSignedReleaseVerifier.VerifyEnrolledRelease(manifest, signature, trust), trust.Keys);

    private NativeVerifiedRelease Kept(byte[] manifest, byte[] signature, byte[] projection) =>
        new(OpenBladeSignedReleaseVerifier.VerifyRetainedRelease(projection, manifest, signature, trust), projection);

    // The projection is that of the key whose signature was verified.
    private static NativeVerifiedRelease Named(OpenBladeVerifiedRelease release, ImmutableArray<NativeReleaseKey> keys)
    {
        var key = keys.Single(key => key.Id == release.SigningKeyId);
        return new(release, NativeReleaseTrust.Projection(key.Id, key.Spki));
    }
}
