using System.Runtime.Versioning;
using OpenBlade.NativeCustody;
using OpenBlade.NativePackages;

namespace OpenBlade.Deployment;

// The LocalDev trust domain for native custody. Packages and retained history
// authenticate against the protected LocalDev enrollment and its signing key.
[SupportedOSPlatform("windows")]
internal sealed class LocalDevNativePackageTrust : INativePackageAuthenticator
{
    private readonly Func<NativeLocalDevEnrollment>? acquireEnrollment;

    internal static LocalDevNativePackageTrust Default { get; } = new();

    // A null acquisition uses the protected default enrollment.
    internal LocalDevNativePackageTrust(Func<NativeLocalDevEnrollment>? acquireEnrollment = null)
    { this.acquireEnrollment = acquireEnrollment; }

    public NativeTrustDomain Domain => NativeTrustDomain.LocalDev;

    public async Task<IAuthenticatedNativePackage> OpenRetainedNativeAsync(FileStream package, byte[] manifest,
        byte[] signature, byte[] projection, CancellationToken token)
    {
        NativeLocalDevEnrollment enrollment;
        try { enrollment = NativeLocalDevEnrollment.FromProtectedProjection(projection); }
        catch { package.Dispose(); throw; }
        return await LocalDevNativePackages.OpenNativeAsync(package, new HeldPackageResources(), manifest, signature, enrollment, this, token)
            .ConfigureAwait(false);
    }

    // LocalDev records carry their key, and every key but a release's is one of its own.
    public bool KnowsKey(Guid installation, string key) => installation != Guid.Parse(NativeReleaseTrust.Installation);

    public NativeSignedRelease AuthenticateKeptRelease(byte[] manifest, byte[] signature, byte[] projection)
    {
        using var enrollment = NativeLocalDevEnrollment.FromProtectedProjection(projection);
        var release = LocalDevNativePackages.Verify(manifest, signature, enrollment).Manifest;
        return new(release.InstallationId.ToString("N"), release.Sequence, manifest);
    }

    public IAuthenticatedManagedPackage OpenCachedManaged(WindowsNativeEpochFiles files, string digest) =>
        LocalDevNativePackages.OpenCachedManaged(files, digest, acquireEnrollment);

    // One enrollment serves both: it names the only key this computer trusts.
    public IAuthenticatedManagedPackage OpenEnrolledManaged(WindowsNativeEpochFiles files, string digest) => OpenCachedManaged(files, digest);

    public IAuthenticatedManagedPackage OpenCachedManagedHistorical(WindowsNativeEpochFiles files, string digest, byte[] projection) =>
        LocalDevNativePackages.OpenCachedManagedHistorical(files, digest, projection);

    public bool IsAuthenticationFailure(Exception error) => error is OpenBladeReleaseVerificationException;
}
