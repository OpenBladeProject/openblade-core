using OpenBlade.NativeCustody;
using OpenBlade.NativePackages;

namespace OpenBlade.Deployment;

// Opens packages of the LocalDev trust domain with the shared package readers.
// Each opening takes ownership of its package, lease and enrollment.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal static class LocalDevNativePackages
{
    // The broker opens packages under the protected default enrollment.
    internal static Task<WindowsNativePackage> OpenNativeAsync(FileStream heldPackage, IDisposable enrollmentLease,
        byte[] manifest, byte[] signature, NativeLocalDevEnrollment enrollment, CancellationToken cancellationToken) =>
        OpenNativeAsync(heldPackage, enrollmentLease, manifest, signature, enrollment, LocalDevNativePackageTrust.Default, cancellationToken);

    internal static Task<WindowsNativePackage> OpenNativeAsync(FileStream heldPackage, IDisposable enrollmentLease,
        byte[] manifest, byte[] signature, NativeLocalDevEnrollment enrollment, LocalDevNativePackageTrust trust,
        CancellationToken cancellationToken) =>
        WindowsNativePackage.OpenAsync(heldPackage, new HeldPackageResources(enrollment, enrollmentLease), manifest, signature,
            () => Verify(manifest, signature, enrollment), trust, cancellationToken);

    internal static Task<WindowsManagedMailboxPackage> OpenManagedAsync(FileStream package, IDisposable leases,
        byte[] manifest, byte[] signature, NativeLocalDevEnrollment enrollment, CancellationToken token) =>
        WindowsManagedMailboxPackage.OpenAsync(package, new HeldPackageResources(enrollment, leases), manifest, signature,
            () => Verify(manifest, signature, enrollment), token);

    internal static WindowsManagedMailboxPackage OpenCachedManagedHistorical(WindowsNativeEpochFiles files, string digest, byte[] projection) =>
        OpenCachedManaged(files, digest, () => NativeLocalDevEnrollment.FromProtectedProjection(projection));

    internal static WindowsManagedMailboxPackage OpenCachedManaged(WindowsNativeEpochFiles files, string digest, Func<NativeLocalDevEnrollment>? acquire = null)
    {
        var enrollment = acquire is null ? AcquireDefaultEnrollment(files) : acquire();
        return WindowsManagedMailboxPackage.OpenCached(files, digest, new HeldPackageResources(enrollment),
            (manifest, signature) => Verify(manifest, signature, enrollment));
    }

    // A retained private owner positively identifies fixtures. Check it before
    // selecting the product resolver; explicit private and historical readers remain valid.
    internal static NativeLocalDevEnrollment AcquireDefaultEnrollment(WindowsNativeEpochFiles files,
        Func<NativeLocalDevEnrollment>? productResolver = null)
    {
        if (files.IsPrivateFixture) { throw new InvalidOperationException("Private mailbox fixtures require explicit enrollment."); }
        return (productResolver ?? NativeLocalDevEnrollment.Acquire)();
    }

    // The signed manifest alone, for the enrolled installation.
    internal static NativeVerifiedRelease Verify(byte[] manifest, byte[] signature, NativeLocalDevEnrollment enrollment)
    {
        var release = OpenBladeLocalDevRelease.Verify(manifest, signature, enrollment.Policy);
        if (release.Manifest.InstallationId != enrollment.InstallationId
            || release.Manifest.SchemaVersion != OpenBladeReleaseManifestCodec.CurrentSchemaVersion)
        { throw new InvalidDataException("Native package is not bound to the enrolled standard LocalDev installation."); }
        return new(release, enrollment.Projection);
    }
}
