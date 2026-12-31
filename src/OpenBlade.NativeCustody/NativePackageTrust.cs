using System.Collections.Immutable;
using System.Diagnostics;
using System.Diagnostics.CodeAnalysis;
using System.Runtime.Versioning;

namespace OpenBlade.NativeCustody;

// Native custody authenticates packages only through an injected trust domain.
// This assembly names both domains and holds the Release domain's built-in key
// list, which is empty. The Release authenticator lives in OpenBlade.NativePackages
// and the LocalDev one in OpenBlade.Deployment. A release build uses the
// refusing one as long as that list is empty.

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
    // The signed manifest's place in the one order of releases (NativePackageOrder).
    long Sequence { get; }
    byte[] Manifest { get; }
    byte[] Signature { get; }
    byte[] Record { get; }
    byte[] Inventory { get; }
    byte[] VerificationProjection { get; }
    ImmutableArray<byte> ServiceImage { get; }
    ImmutableArray<byte> AgentImage { get; }
    // Empty exactly when Guardian is null, which is every package production admits.
    ImmutableArray<byte> GuardianImage { get; }
    NativeArtifact Service { get; }
    NativeArtifact Agent { get; }
    NativeArtifact? Guardian { get; }
    void CopyPackageTo(Stream destination);
}

internal sealed record NativePackageRole(string Entry, NativeArtifact Artifact, ImmutableArray<byte> Image);

[SupportedOSPlatform("windows")]
internal static class AuthenticatedNativePackageRoles
{
    // The package's role images in the order its version lists them.
    internal static ImmutableArray<NativePackageRole> Roles(this IAuthenticatedNativePackage package) =>
        [.. NativePackageRecipe.For(package.Guardian is not null).Images.Select(image => image.Role switch
        {
            "service" => new NativePackageRole(image.Entry, package.Service, package.ServiceImage),
            "agent" => new NativePackageRole(image.Entry, package.Agent, package.AgentImage),
            NativePackageRecipe.GuardianRole => new NativePackageRole(image.Entry, package.Guardian!, package.GuardianImage),
            _ => throw new UnreachableException(),
        })];
}

// What the signed manifest of a kept native package says about the package.
internal sealed record NativeSignedRelease(string Installation, long Sequence, byte[] Manifest);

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
    // The one domain whose packages and records this authenticates.
    NativeTrustDomain Domain { get; }
    // Takes ownership of package: it is disposed on failure, and on success the
    // returned package holds it.
    Task<IAuthenticatedNativePackage> OpenRetainedNativeAsync(FileStream package, byte[] manifest, byte[] signature,
        byte[] projection, CancellationToken token);
    // Whether this domain could have made kept records that name this installation
    // and key. A key it does not know is another version's, never damage.
    bool KnowsKey(Guid installation, string key);
    // The signed manifest of a kept native package, authenticated without the package.
    NativeSignedRelease AuthenticateKeptRelease(byte[] manifest, byte[] signature, byte[] projection);
    // The cached managed upgrade that this computer enrolls now, under the
    // domain's current enrollment.
    IAuthenticatedManagedPackage OpenCachedManaged(WindowsNativeEpochFiles files, string digest);
    // A cached managed upgrade that a run on this computer already enrolled. The
    // caller compares it with that run's record.
    IAuthenticatedManagedPackage OpenEnrolledManaged(WindowsNativeEpochFiles files, string digest);
    // A cached managed upgrade under the projection retained with its history.
    IAuthenticatedManagedPackage OpenCachedManagedHistorical(WindowsNativeEpochFiles files, string digest, byte[] projection);
    // True for this domain's own signature or manifest verification failures,
    // which optional managed enrollment reports and skips.
    bool IsAuthenticationFailure(Exception error);
}

// The authenticator a build without a trust domain uses. It authenticates
// nothing, so retained native or managed-mailbox history stays fenced. This
// exception is outside every unavailable-storage filter on purpose: a refusal
// says nothing about whether history exists and never admits a fallback.
internal sealed class NativePackageTrustRefusedException(string message) : Exception(message);

[SupportedOSPlatform("windows")]
internal sealed class RefusingNativePackageAuthenticator : INativePackageAuthenticator
{
    internal const string Message = "This build has no native package trust domain; retained native or managed-mailbox history cannot be authenticated, so native custody remains fenced.";
    internal static RefusingNativePackageAuthenticator Instance { get; } = new();
    private RefusingNativePackageAuthenticator() { }

    public NativeTrustDomain Domain => throw new NativePackageTrustRefusedException(Message);

    public Task<IAuthenticatedNativePackage> OpenRetainedNativeAsync(FileStream package, byte[] manifest, byte[] signature,
        byte[] projection, CancellationToken token)
    {
        package.Dispose();
        throw new NativePackageTrustRefusedException(Message);
    }
    public bool KnowsKey(Guid installation, string key) => false;
    public NativeSignedRelease AuthenticateKeptRelease(byte[] manifest, byte[] signature, byte[] projection) =>
        throw new NativePackageTrustRefusedException(Message);
    public IAuthenticatedManagedPackage OpenCachedManaged(WindowsNativeEpochFiles files, string digest) =>
        throw new NativePackageTrustRefusedException(Message);
    public IAuthenticatedManagedPackage OpenEnrolledManaged(WindowsNativeEpochFiles files, string digest) =>
        throw new NativePackageTrustRefusedException(Message);
    public IAuthenticatedManagedPackage OpenCachedManagedHistorical(WindowsNativeEpochFiles files, string digest, byte[] projection) =>
        throw new NativePackageTrustRefusedException(Message);
    public bool IsAuthenticationFailure(Exception error) => false;
}
