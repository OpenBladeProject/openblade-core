using OpenBlade.NativeCustody;
using OpenBlade.NativePackages;

namespace OpenBlade.Deployment;

// Signed local-development manifests: the shared codec and verifier, fixed to
// the LocalDev trust domain. The keys come from the caller, which reads them
// from the development policy or the enrollment.
public static class OpenBladeLocalDevRelease
{
    public const string Channel = nameof(NativeTrustDomain.LocalDev);

    public static byte[] SerializeCanonical(OpenBladeReleaseManifest manifest) =>
        OpenBladeReleaseManifestCodec.SerializeCanonical(manifest, NativeTrustDomain.LocalDev);

    public static byte[] ComputeSigningDigest(ReadOnlySpan<byte> canonicalManifestBytes) =>
        OpenBladeSignedReleaseVerifier.ComputeSigningDigest(canonicalManifestBytes, NativeTrustDomain.LocalDev);

    // A Release package is refused whatever keys the policy holds.
    public static OpenBladeVerifiedRelease Verify(
        ReadOnlySpan<byte> manifestBytes,
        ReadOnlySpan<byte> signatureBytes,
        OpenBladeReleaseTrustPolicy trustPolicy) =>
        OpenBladeSignedReleaseVerifier.Verify(manifestBytes, signatureBytes, trustPolicy, NativeTrustDomain.LocalDev);
}
