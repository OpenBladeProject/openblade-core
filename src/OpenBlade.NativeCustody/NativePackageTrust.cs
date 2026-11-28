using System.Collections.Immutable;
using System.Diagnostics.CodeAnalysis;
using System.Runtime.Versioning;

namespace OpenBlade.NativeCustody;

// Native custody authenticates packages only through an injected trust domain.
// This assembly has no trust root of its own: the LocalDev domain lives in
// OpenBlade.Deployment, and a release build uses the refusing authenticator.

// A native package whose signed release a trust domain authenticated.
[SupportedOSPlatform("windows")]
internal interface IAuthenticatedNativePackage : IDisposable
{
    // The domain that authenticated this package. It also authenticates the
    // retained history that this package's installation joins.
    INativePackageAuthenticator Authenticator { get; }
    // Release installation identity, as 32 lowercase hex digits.
    string Installation { get; }
    string SourceRevision { get; }
    byte[] Manifest { get; }
    byte[] Signature { get; }
    byte[] Record { get; }
    byte[] Inventory { get; }
    byte[] VerificationProjection { get; }
    ImmutableArray<byte> ServiceImage { get; }
    ImmutableArray<byte> AgentImage { get; }
    NativeArtifact Service { get; }
    NativeArtifact Agent { get; }
    void CopyPackageTo(Stream destination);
}

internal sealed record ManagedServiceBuildIdentity(string Executable, string Closure, string Module);

// The original signed managed upgrade a trust domain authenticated.
[SupportedOSPlatform("windows")]
internal interface IAuthenticatedManagedPackage : IDisposable
{
    string PackageDigest { get; }
    string Installation { get; }
    string EnrollmentDigest { get; }
    byte[] VerificationProjection { get; }
    ManagedServiceBuildIdentity AuthenticateInstalled(string directory);
    [RequiresAssemblyFiles("Compares the running Service's loaded assemblies with their installed files.")]
    ManagedServiceBuildIdentity AuthenticateLoadedService(string directory);
    void ReleaseInstalledPins();
    void Preserve(WindowsNativeEpochFiles files);
}

[SupportedOSPlatform("windows")]
internal interface INativePackageAuthenticator
{
    // Takes ownership of package: it is disposed on failure, and on success the
    // returned package holds it.
    Task<IAuthenticatedNativePackage> OpenRetainedNativeAsync(FileStream package, byte[] manifest, byte[] signature,
        byte[] projection, CancellationToken token);
    // A cached managed upgrade under the domain's current enrollment.
    IAuthenticatedManagedPackage OpenCachedManaged(WindowsNativeEpochFiles files, string digest);
    // A cached managed upgrade under the projection retained with its history.
    IAuthenticatedManagedPackage OpenCachedManagedHistorical(WindowsNativeEpochFiles files, string digest, byte[] projection);
    // True for this domain's own signature or manifest verification failures,
    // which optional managed enrollment reports and skips.
    bool IsAuthenticationFailure(Exception error);
}
