using System.Text.Json;

namespace OpenBlade.Testing;

// native-release-trust-v1.json, which the Rust reader replays too. Its keys are
// throwaway ones that no build trusts.
internal sealed record NativeReleaseTrustVectors(
    string[] BuiltInKeys,
    string[] BuiltInRecordsOnlyKeys,
    string Installation,
    Dictionary<string, string> Keys,
    NativeReleaseTrustVectors.VersionCase[] Versions,
    NativeReleaseTrustVectors.InstallerCase[] Installers,
    NativeReleaseTrustVectors.PackageCase[] Cases)
{
    // Words is null for a version the domain refuses.
    internal sealed record VersionCase(string Domain, string Version, int[]? Words);
    internal sealed record InstallerCase(string Name, string? Failure, byte[] Bytes);
    // Accepts names the domain that accepts the package, or is null. Reason is
    // the managed refusal, and NativeReason the group the Rust reader names.
    // RecordsOnly names the release keys that open kept records and nothing new.
    internal sealed record PackageCase(
        string Name, string? Accepts, string? Reason, string? NativeReason, string[] ReleaseKeys, string[]? RecordsOnly, string Projection, string Manifest, byte[] Signature);

    internal static NativeReleaseTrustVectors Read() =>
        Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "native-release-trust-v1.json")));

    internal static NativeReleaseTrustVectors Parse(string json) =>
        JsonSerializer.Deserialize<NativeReleaseTrustVectors>(json, JsonSerializerOptions.Web)!;

    internal PackageCase Case(string name) => Cases.Single(item => item.Name == name);
}
