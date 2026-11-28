namespace OpenBlade.NativeCustody;

// The public verification projection retained with native and managed history.
// Parsing checks its shape only; no enrollment or key trust is acquired. Its
// first field names the trust domain, and LocalDev is the only one defined.
internal static class NativeVerificationProjection
{
    internal static (Guid Installation, string Key, string Spki) Parse(byte[] bytes)
    {
        string[] f = NativeCanonical.ParseLines(bytes, "OpenBlade.NativeVerification.v1", 7);
        if (f[0] != "LocalDev" || !Guid.TryParseExact(f[1], "D", out var installation) || installation == Guid.Empty
            || f[2].Length == 0 || !NativeCanonical.IsHex(f[3], 64) || !NativeCanonical.IsHex(f[5], 64)
            || NativeCanonical.Digest(NativeCanonical.Base64(f[4], "OpenBlade.NativeVerification.v1")) != f[3])
        { throw new InvalidDataException("Native public verification projection differs."); }
        return (installation, f[3], f[4]);
    }
}
