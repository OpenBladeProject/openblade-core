using System.Collections.Immutable;
using System.Security.Cryptography;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment;

public sealed record OpenBladeReleaseTrustKey(string KeyId, string SubjectPublicKeyInfoBase64);

public sealed record OpenBladeReleaseTrustPolicy(
    bool Enabled,
    IReadOnlyList<OpenBladeReleaseTrustKey> TrustedKeys);

public sealed record OpenBladeVerifiedRelease(
    OpenBladeReleaseManifest Manifest,
    string SigningKeyId);

public enum OpenBladeReleaseVerificationFailure
{
    PolicyDisabled,
    PolicyInvalid,
    ManifestSizeInvalid,
    ManifestInvalid,
    ManifestNotCanonical,
    SignatureLengthInvalid,
    UnknownSigningKey,
    PublicKeyInvalid,
    SignatureInvalid,
    InstallerSizeMismatch,
    InstallerHashMismatch,
}

public sealed class OpenBladeReleaseVerificationException : Exception
{
    public OpenBladeReleaseVerificationException(
        OpenBladeReleaseVerificationFailure failure,
        string message,
        Exception? innerException = null)
        : base(message, innerException)
    {
        Failure = failure;
    }

    public OpenBladeReleaseVerificationFailure Failure { get; }
}

public static class OpenBladeSignedReleaseVerifier
{
    public const int P1363SignatureBytes = 64;
    public const int MaximumSubjectPublicKeyInfoBytes = 256;

    private const string NistP256Oid = "1.2.840.10045.3.1.7";

    // Hashed before the manifest, so a signature made for one domain never
    // verifies in the other, whichever key made it.
    private static ReadOnlySpan<byte> SigningDomain(NativeTrustDomain domain) => domain switch
    {
        NativeTrustDomain.LocalDev => "OpenBlade-Local-Dev-Deployment-Manifest-v1\0"u8,
        NativeTrustDomain.Release => "OpenBlade-Release-Deployment-Manifest-v1\0"u8,
        _ => throw new ArgumentOutOfRangeException(nameof(domain)),
    };

    public static byte[] ComputeSigningDigest(ReadOnlySpan<byte> canonicalManifestBytes) =>
        ComputeSigningDigest(canonicalManifestBytes, NativeTrustDomain.LocalDev);

    internal static byte[] ComputeSigningDigest(ReadOnlySpan<byte> canonicalManifestBytes, NativeTrustDomain domain)
    {
        using IncrementalHash hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        hash.AppendData(SigningDomain(domain));
        hash.AppendData(canonicalManifestBytes);
        return hash.GetHashAndReset();
    }

    public static string ComputeSigningKeyId(ReadOnlySpan<byte> subjectPublicKeyInfo)
    {
        return Convert.ToHexString(SHA256.HashData(subjectPublicKeyInfo)).ToLowerInvariant();
    }

    // LocalDev only: a Release package is refused whatever keys the policy holds.
    public static OpenBladeVerifiedRelease Verify(
        ReadOnlySpan<byte> manifestBytes,
        ReadOnlySpan<byte> signatureBytes,
        OpenBladeReleaseTrustPolicy trustPolicy) =>
        Verify(manifestBytes, signatureBytes, trustPolicy, NativeTrustDomain.LocalDev);

    // Release only, and new to this computer, so a key for records only does not
    // count. A product build has only NativeReleaseTrust.BuiltIn to pass, whose
    // key list is empty, so it refuses before it reads the manifest.
    internal static OpenBladeVerifiedRelease VerifyRelease(
        ReadOnlySpan<byte> manifestBytes,
        ReadOnlySpan<byte> signatureBytes,
        NativeReleaseTrust trust) =>
        VerifyRelease(manifestBytes, signatureBytes, trust.IncomingKeys);

    // A release that this computer already runs, with no record beside it that
    // names its key. A key for records only counts too.
    internal static OpenBladeVerifiedRelease VerifyEnrolledRelease(
        ReadOnlySpan<byte> manifestBytes,
        ReadOnlySpan<byte> signatureBytes,
        NativeReleaseTrust trust) =>
        VerifyRelease(manifestBytes, signatureBytes, trust.Keys);

    // A release whose records were retained. Only the key its record names counts,
    // also when that key is for records only.
    internal static OpenBladeVerifiedRelease VerifyRetainedRelease(
        byte[] projection,
        ReadOnlySpan<byte> manifestBytes,
        ReadOnlySpan<byte> signatureBytes,
        NativeReleaseTrust trust)
    {
        return VerifyRelease(manifestBytes, signatureBytes, [NativeVerificationProjection.ParseRelease(projection, trust)]);
    }

    private static OpenBladeVerifiedRelease VerifyRelease(
        ReadOnlySpan<byte> manifestBytes,
        ReadOnlySpan<byte> signatureBytes,
        ImmutableArray<NativeReleaseKey> keys) =>
        Verify(
            manifestBytes,
            signatureBytes,
            new OpenBladeReleaseTrustPolicy(
                keys.Length != 0,
                [.. keys.Select(key => new OpenBladeReleaseTrustKey(key.Id, key.Spki))]),
            NativeTrustDomain.Release);

    private static OpenBladeVerifiedRelease Verify(
        ReadOnlySpan<byte> manifestBytes,
        ReadOnlySpan<byte> signatureBytes,
        OpenBladeReleaseTrustPolicy trustPolicy,
        NativeTrustDomain domain)
    {
        ArgumentNullException.ThrowIfNull(trustPolicy);

        if (!trustPolicy.Enabled)
        {
            throw Failure(
                OpenBladeReleaseVerificationFailure.PolicyDisabled,
                $"{domain} package trust is disabled.");
        }

        IReadOnlyDictionary<string, ECDsa> trustedKeys = LoadTrustedKeys(trustPolicy);
        try
        {
            OpenBladeReleaseManifest manifest = OpenBladeReleaseManifestCodec.ParseCanonical(manifestBytes, domain);

            if (signatureBytes.Length != P1363SignatureBytes)
            {
                throw Failure(
                    OpenBladeReleaseVerificationFailure.SignatureLengthInvalid,
                    $"The package signature must contain exactly {P1363SignatureBytes} bytes.");
            }

            if (!trustedKeys.TryGetValue(manifest.SigningKeyId, out ECDsa? key))
            {
                throw Failure(
                    OpenBladeReleaseVerificationFailure.UnknownSigningKey,
                    $"The package signing key is not trusted for the {domain} domain.");
            }

            byte[] signingDigest = ComputeSigningDigest(manifestBytes, domain);
            if (!key.VerifyHash(
                    signingDigest,
                    signatureBytes,
                    DSASignatureFormat.IeeeP1363FixedFieldConcatenation))
            {
                throw Failure(
                    OpenBladeReleaseVerificationFailure.SignatureInvalid,
                    "The detached package signature is invalid.");
            }

            return new OpenBladeVerifiedRelease(manifest, manifest.SigningKeyId);
        }
        finally
        {
            foreach (ECDsa key in trustedKeys.Values)
            {
                key.Dispose();
            }
        }
    }

    public static async Task VerifyInstallerAsync(
        Stream installerStream,
        OpenBladeVerifiedRelease verifiedRelease,
        CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(installerStream);
        ArgumentNullException.ThrowIfNull(verifiedRelease);

        if (!installerStream.CanRead)
        {
            throw new ArgumentException("The installer stream must be readable.", nameof(installerStream));
        }

        long expectedSize = verifiedRelease.Manifest.InstallerSize;
        byte[] buffer = new byte[81920];
        long actualSize = 0;
        using IncrementalHash hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        while (true)
        {
            int bytesRead = await installerStream.ReadAsync(buffer, cancellationToken).ConfigureAwait(false);
            if (bytesRead == 0)
            {
                break;
            }

            actualSize = checked(actualSize + bytesRead);
            if (actualSize > expectedSize)
            {
                throw Failure(
                    OpenBladeReleaseVerificationFailure.InstallerSizeMismatch,
                    "The installer contains more bytes than the signed manifest permits.");
            }

            hash.AppendData(buffer, 0, bytesRead);
        }

        if (actualSize != expectedSize)
        {
            throw Failure(
                OpenBladeReleaseVerificationFailure.InstallerSizeMismatch,
                "The installer size does not match the signed manifest.");
        }

        byte[] actualHash = hash.GetHashAndReset();
        byte[] expectedHash = Convert.FromHexString(verifiedRelease.Manifest.InstallerSha256);
        if (!CryptographicOperations.FixedTimeEquals(actualHash, expectedHash))
        {
            throw Failure(
                OpenBladeReleaseVerificationFailure.InstallerHashMismatch,
                "The installer SHA-256 does not match the signed manifest.");
        }
    }

    private static IReadOnlyDictionary<string, ECDsa> LoadTrustedKeys(OpenBladeReleaseTrustPolicy trustPolicy)
    {
        if (trustPolicy.TrustedKeys is null || trustPolicy.TrustedKeys.Count == 0)
        {
            throw Failure(
                OpenBladeReleaseVerificationFailure.PolicyInvalid,
                "An enabled package trust policy must pin at least one public key.");
        }

        Dictionary<string, ECDsa> trustedKeys = new(StringComparer.Ordinal);
        try
        {
            foreach (OpenBladeReleaseTrustKey trustedKey in trustPolicy.TrustedKeys)
            {
                if (trustedKey is null
                    || string.IsNullOrWhiteSpace(trustedKey.KeyId)
                    || string.IsNullOrWhiteSpace(trustedKey.SubjectPublicKeyInfoBase64)
                    || trustedKeys.ContainsKey(trustedKey.KeyId))
                {
                    throw Failure(
                        OpenBladeReleaseVerificationFailure.PolicyInvalid,
                        "The package trust policy contains an invalid or duplicate key identifier.");
                }

                trustedKeys.Add(trustedKey.KeyId, LoadTrustedKey(trustedKey));
            }

            return trustedKeys;
        }
        catch
        {
            foreach (ECDsa key in trustedKeys.Values)
            {
                key.Dispose();
            }

            throw;
        }
    }

    private static ECDsa LoadTrustedKey(OpenBladeReleaseTrustKey trustedKey)
    {
        byte[] subjectPublicKeyInfo;
        try
        {
            subjectPublicKeyInfo = Convert.FromBase64String(trustedKey.SubjectPublicKeyInfoBase64);
        }
        catch (FormatException exception)
        {
            throw Failure(
                OpenBladeReleaseVerificationFailure.PublicKeyInvalid,
                "A pinned public key is not valid base64.",
                exception);
        }

        if (subjectPublicKeyInfo.Length == 0
            || subjectPublicKeyInfo.Length > MaximumSubjectPublicKeyInfoBytes
            || !string.Equals(
                Convert.ToBase64String(subjectPublicKeyInfo),
                trustedKey.SubjectPublicKeyInfoBase64,
                StringComparison.Ordinal))
        {
            throw Failure(
                OpenBladeReleaseVerificationFailure.PublicKeyInvalid,
                "A pinned public key is not canonical bounded SPKI DER base64.");
        }


        if (!string.Equals(
                trustedKey.KeyId,
                ComputeSigningKeyId(subjectPublicKeyInfo),
                StringComparison.Ordinal))
        {
            throw Failure(
                OpenBladeReleaseVerificationFailure.PolicyInvalid,
                "A pinned key identifier must equal the lowercase SHA-256 of its SPKI DER bytes.");
        }

        ECDsa key = ECDsa.Create();
        try
        {
            key.ImportSubjectPublicKeyInfo(subjectPublicKeyInfo, out int bytesRead);
            ECParameters parameters = key.ExportParameters(includePrivateParameters: false);
            if (bytesRead != subjectPublicKeyInfo.Length
                || key.KeySize != 256
                || !string.Equals(parameters.Curve.Oid.Value, NistP256Oid, StringComparison.Ordinal)
                || parameters.Q.X?.Length != 32
                || parameters.Q.Y?.Length != 32)
            {
                throw Failure(
                    OpenBladeReleaseVerificationFailure.PublicKeyInvalid,
                    "A pinned public key must be an ECDSA NIST P-256 SPKI public key.");
            }

            return key;
        }
        catch (OpenBladeReleaseVerificationException)
        {
            key.Dispose();
            throw;
        }
        catch (CryptographicException exception)
        {
            key.Dispose();
            throw Failure(
                OpenBladeReleaseVerificationFailure.PublicKeyInvalid,
                "A pinned public key is not a valid ECDSA NIST P-256 SPKI public key.",
                exception);
        }
    }

    private static OpenBladeReleaseVerificationException Failure(
        OpenBladeReleaseVerificationFailure failure,
        string message,
        Exception? innerException = null)
    {
        return new OpenBladeReleaseVerificationException(failure, message, innerException);
    }
}
