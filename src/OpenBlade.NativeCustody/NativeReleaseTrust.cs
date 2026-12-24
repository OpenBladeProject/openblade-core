using System.Collections.Immutable;

namespace OpenBlade.NativeCustody;

// The two trust domains a native package can belong to. The list is closed, and
// nothing signed or recorded for one is accepted for the other.
internal enum NativeTrustDomain { LocalDev, Release }

// The Release domain's trust: public keys built into the program, and one
// installation ID that every release shares. The Rust reader states the same
// values in native_package/trust_domain.rs, and native-release-trust-v1.json
// holds both to them.
//
// A product build can only use BuiltIn, whose list is empty, so it refuses every
// Release package. No file on the computer can add a key.
internal sealed class NativeReleaseTrust
{
    // No LocalDev enrollment, package or record may carry this ID.
    internal const string Installation = "b37bac8d-9b31-4d07-9fcb-728581340628";
    private const string Policy = "built-in-release-keys";

    // The signing key and a spare, each as base64 of its P-256 SPKI. The list
    // may only grow: records signed by a removed key can never be read again.
    internal static NativeReleaseTrust BuiltIn { get; } = new([]);

    private NativeReleaseTrust(ImmutableArray<string> keys) =>
        Keys = [.. keys.Select(spki => (NativeCanonical.Digest(NativeCanonical.Base64(spki, nameof(NativeReleaseTrust))), spki))];

    internal ImmutableArray<(string Id, string Spki)> Keys { get; }

#if OPENBLADE_NATIVE_PACKAGE_TESTS
    // Throwaway test keys. It does not exist in product builds.
    internal static NativeReleaseTrust ForTests(params string[] keys) => new([.. keys]);
#endif

    // The one verification projection of a built-in key. No enrollment took
    // part, so the enrollment digest is zero.
    internal static byte[] Projection((string Id, string Spki) key) => NativeCanonical.Lines(NativeVerificationProjection.Header,
        nameof(NativeTrustDomain.Release), Installation, Policy, key.Id, key.Spki, new string('0', 64));
}
