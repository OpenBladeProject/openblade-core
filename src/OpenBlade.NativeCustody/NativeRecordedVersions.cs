using System.Runtime.Versioning;
using System.Text.Json;

namespace OpenBlade.NativeCustody;

// The version words of every native package whose signed manifest is still
// readable in the store. NativePackageOrder refuses a store that it cannot read
// whole; this is for whoever has to know the versions of a damaged one.
[SupportedOSPlatform("windows")]
internal static class NativeRecordedVersions
{
    internal static IReadOnlyList<string> Read(WindowsNativeEpochFiles files)
    {
        var versions = new List<string>();
        foreach (string epoch in Directory.EnumerateDirectories(files.Root))
        {
            string manifest = Path.Combine(epoch, "release.json");
            if (!NativeCanonical.IsHex(Path.GetFileName(epoch), 32) || !WindowsNativeEpochFiles.Present(manifest)) { continue; }
            using var stream = files.OpenFile(manifest);
            if (stream.Length is < 1 or > NativeCanonical.MaximumRecordBytes) { continue; }
            if (VersionOf(WindowsNativeEpochFiles.ReadBounded(stream)) is { } version) { versions.Add(version); }
        }
        return versions;
    }

    private static string? VersionOf(byte[] manifest)
    {
        try
        {
            using var parsed = JsonDocument.Parse(manifest);
            return parsed.RootElement.ValueKind == JsonValueKind.Object && parsed.RootElement.TryGetProperty("version", out var version)
                && version.ValueKind == JsonValueKind.String ? version.GetString() : null;
        }
        catch (JsonException) { return null; }
    }
}
