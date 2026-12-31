using System.Security.Cryptography;
using System.Text;

namespace OpenBlade.NativeCustody;

internal static class NativeCanonical
{
    internal const int MaximumRecordBytes = 16384;

    internal static bool IsHex(string value, int length) => value.Length == length
        && value.All(c => c is >= '0' and <= '9' or >= 'a' and <= 'f');

    internal static byte[] Lines(string header, params string[] fields)
    {
        if (fields.Where((f, index) => f.Length > FieldMaximum(header, index) || f.Any(c => c < 0x20 || c > 0x7e)).Any()
            || header.Length + fields.Sum(f => f.Length + 1) + 1 > MaximumRecordBytes)
        { throw new InvalidDataException("Canonical native records require bounded ASCII fields."); }
        return Encoding.ASCII.GetBytes(header + "\n" + string.Join('\n', fields) + "\n");
    }

    // Fields are 2048 characters unless a record needs more, and then only the
    // fields that do.
    internal static int FieldMaximum(string header, int index) => (header, index) switch
    {
        ("OpenBlade.NativeStartupOwner.v2" or "OpenBlade.NativeServiceLaunch.v1" or "OpenBlade.NativeReadiness.v2" or "OpenBlade.ManagedNativeResolution.v2", _) => 10924,
        // Features and Capabilities, the identity lines without a tighter check
        // in Inspect, share the identity bound. Imports is not identity content.
        // build.rs emits only v2 identities, so v1 records keep 2048.
        ("OpenBlade.NativeArtifactRecord.v2", 4 or 10) => NativeArtifact.MaximumIdentityBytes,
        // The Service and Agent artifact records, as base64.
        ("OpenBlade.NativePackage.v2", 8 or 9) => NativeArtifact.MaximumRecordBase64,
        // Those two and the Fan Stop guardian's.
        ("OpenBlade.NativePackage.v3", 8 or 9 or 12) => NativeArtifact.MaximumRecordBase64,
        _ => 2048,
    };

    internal static string[] ParseLines(byte[] bytes, string header, int lines)
    {
        if (bytes.Length is < 1 or > MaximumRecordBytes || bytes.Any(c => c != 10 && (c < 0x20 || c > 0x7e)))
        { throw new InvalidDataException("Invalid canonical native record."); }
        string[] values = Encoding.ASCII.GetString(bytes).Split('\n');
        if (values.Length != lines + 1 || values[0] != header || values[^1] != "")
        { throw new InvalidDataException("Native record schema or field count differs."); }
        return values[1..^1];
    }

    // A malformed base64 field is invalid record data, like any other field
    // that differs, so admission fences it instead of failing unclassified.
    internal static byte[] Base64(string field, string record)
    {
        try { return Convert.FromBase64String(field); }
        catch (FormatException error) { throw new InvalidDataException(record + " carries a malformed base64 field.", error); }
    }

    internal static string Digest(ReadOnlySpan<byte> bytes) => Convert.ToHexStringLower(SHA256.HashData(bytes));
}
