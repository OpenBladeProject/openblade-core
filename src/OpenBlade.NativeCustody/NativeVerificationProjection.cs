namespace OpenBlade.NativeCustody;

// The public verification projection retained with native and managed history.
// Its first field names the trust domain. Each domain has its own reader, and
// neither accepts the other's projection.
internal static class NativeVerificationProjection
{
    internal const string Header = "OpenBlade.NativeVerification.v1";
    internal const string MixedDomains =
        "This native record belongs to the {0} trust domain, and {1} was expected. OpenBlade never mixes the two on one computer.";

    // LocalDev. This checks the shape only; no enrollment or key trust is acquired.
    internal static (Guid Installation, string Key, string Spki) Parse(byte[] bytes)
    {
        string[] f = NativeCanonical.ParseLines(bytes, Header, 7);
        RequireNotOf(NativeTrustDomain.Release, NativeTrustDomain.LocalDev, f[0]);
        if (f[0] != nameof(NativeTrustDomain.LocalDev) || !Guid.TryParseExact(f[1], "D", out var installation) || installation == Guid.Empty
            || installation.ToString("D") != f[1] || f[1] == NativeReleaseTrust.Installation
            || f[2].Length == 0 || !NativeCanonical.IsHex(f[3], 64) || !NativeCanonical.IsHex(f[5], 64)
            || NativeCanonical.Digest(NativeCanonical.Base64(f[4], Header)) != f[3])
        { throw new InvalidDataException("Native public verification projection differs."); }
        return (installation, f[3], f[4]);
    }

    // Either domain, for managed history: the domain and the installation that a
    // kept projection names. This checks the shape only. The domain that opens
    // the history then authenticates the package behind it.
    internal static (NativeTrustDomain Domain, Guid Installation) ReadKept(byte[] bytes)
    {
        string[] f = NativeCanonical.ParseLines(bytes, Header, 7);
        if (f[0] != nameof(NativeTrustDomain.Release)) { return (NativeTrustDomain.LocalDev, Parse(bytes).Installation); }
        if (NativeCanonical.Digest(NativeCanonical.Base64(f[4], Header)) != f[3] || !bytes.AsSpan().SequenceEqual(NativeReleaseTrust.Projection(f[3], f[4])))
        { throw new InvalidDataException("Native public verification projection differs."); }
        return (NativeTrustDomain.Release, Guid.Parse(NativeReleaseTrust.Installation));
    }

    // Whether a transfer's kept native projection and its managed one can both be
    // the original. LocalDev has one enrolled key, so they are the same bytes. The
    // built-in key list checks both of a release, and the key and its spare may
    // each have signed one of the two.
    internal static bool BelongTogether(byte[] native, byte[] managed) =>
        native.AsSpan().SequenceEqual(managed) || IsRelease(native) && IsRelease(managed);

    private static bool IsRelease(byte[] kept) => ReadKept(kept).Domain == NativeTrustDomain.Release;

    // Release. The projection must be exactly the one of a trusted key, so it
    // never brings a key of its own.
    internal static NativeReleaseKey ParseRelease(byte[] bytes, NativeReleaseTrust trust)
    {
        foreach (var key in trust.Keys)
        {
            if (bytes.AsSpan().SequenceEqual(NativeReleaseTrust.Projection(key.Id, key.Spki))) { return key; }
        }
        RequireNotOf(NativeTrustDomain.LocalDev, NativeTrustDomain.Release, NativeCanonical.ParseLines(bytes, Header, 7)[0]);
        throw new InvalidDataException("Native release verification projection names no built-in release key.");
    }

    private static void RequireNotOf(NativeTrustDomain other, NativeTrustDomain expected, string recorded)
    {
        if (recorded == other.ToString())
        { throw new InvalidDataException(string.Format(System.Globalization.CultureInfo.InvariantCulture, MixedDomains, other, expected)); }
    }
}
