using System.Collections.Immutable;

namespace OpenBlade.NativeCustody;

// The two trust domains a native package can belong to. The list is closed, and
// nothing signed or recorded for one is accepted for the other.
internal enum NativeTrustDomain { LocalDev, Release }

// One built-in release key: its P-256 SPKI as base64, and that key's digest. A key
// for records only opens kept history and the installed package, and no package or
// enrollment that is new to the computer.
internal sealed record NativeReleaseKey(string Id, string Spki, bool RecordsOnly);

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
    // may only grow: records signed by a removed key can never be read again. A
    // key that must sign nothing more is marked for records only instead.
    internal static NativeReleaseTrust BuiltIn => new([]);

    // A key that is malformed or listed twice makes the whole list untrusted,
    // as in the Rust reader. LocalDev never reads the list.
    private NativeReleaseTrust(ImmutableArray<(string Spki, bool RecordsOnly)> keys)
    {
        Keys = [.. keys.Select(key => new NativeReleaseKey(NativeCanonical.Digest(Decode(key.Spki)), key.Spki, key.RecordsOnly))];
        if (Keys.DistinctBy(key => key.Id).Count() != Keys.Length)
        { throw new InvalidDataException("A built-in release key is listed twice."); }
    }

    private static byte[] Decode(string spki)
    {
        byte[] key = NativeCanonical.Base64(spki, nameof(NativeReleaseTrust));
        return Convert.ToBase64String(key) == spki ? key
            : throw new InvalidDataException("A built-in release key is not canonical base64.");
    }

    // Every key. Each opens a release whose records the computer already holds.
    internal ImmutableArray<NativeReleaseKey> Keys { get; }

    // The keys that a package new to the computer may be signed with.
    internal ImmutableArray<NativeReleaseKey> IncomingKeys => [.. Keys.Where(key => !key.RecordsOnly)];

#if OPENBLADE_NATIVE_PACKAGE_TESTS
    // Throwaway test keys. It does not exist in product builds.
    internal static NativeReleaseTrust ForTests(params string[] keys) => new([.. keys.Select(spki => (spki, false))]);
    internal static NativeReleaseTrust ForTests(params (string Spki, bool RecordsOnly)[] keys) => new([.. keys]);
#endif

    // The one verification projection of a built-in key. No enrollment took
    // part, so the enrollment digest is zero.
    internal static byte[] Projection(string id, string spki) => NativeCanonical.Lines(NativeVerificationProjection.Header,
        nameof(NativeTrustDomain.Release), Installation, Policy, id, spki, new string('0', 64));
}
