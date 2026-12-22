using System.Security.Cryptography;
using OpenBlade.Deployment;

namespace OpenBlade.NativeInventoryTool;

internal sealed record VerifiedBundle(
    long Size, string Sha256, IReadOnlyList<NativeFile> Roles, int Files, IReadOnlyList<BundleLimit> Limits);

// Reads a finished bundle back with the production extractor and compares it with the staged files.
internal static class NativeBundleVerifier
{
    internal static VerifiedBundle Verify(string installer, string bundle, WindowsNativeBuildIdentity build)
    {
        string version = build.ProductVersion.ToString();
        using FileStream snapshot = new(installer, FileMode.Open, FileAccess.Read, FileShare.Read);
        string sha256 = Convert.ToHexStringLower(SHA256.HashData(snapshot));

        // Measured first, because the extractor refuses a large bundle without naming the limit.
        BurnBundle layout = BurnBundle.Locate(snapshot);
        var limits = BundleLimits.Measure(snapshot, layout, bundle);
        BundleLimits.Require(limits);

        // Both product readers must accept the bundle: the native package's and the managed handoff's.
        var extracted = WindowsNativeInventoryBurnExtractor.ExtractRoles(
            snapshot, WindowsNativeBurnProfile.AuthoredOpenBlade, version, CancellationToken.None);
        _ = WindowsNativeInventoryBurnExtractor.ReadManagedDeclarations(snapshot, version, CancellationToken.None);
        var inventory = WindowsNativeRoleInventory.DecodeForBuild(build, extracted.Resource.AsSpan());
        NativeFile[] roles =
        [
            Role(inventory, WindowsNativeRole.Service, extracted.Service),
            Role(inventory, WindowsNativeRole.SessionAgent, extracted.SessionAgent),
        ];
        int files = RequireStagedFiles(bundle, layout.ReadDeclaredFiles(snapshot));
        return new(snapshot.Length, sha256, roles, files, limits);
    }

    private static NativeFile Role(WindowsNativeRoleInventory inventory, WindowsNativeRole role,
        WindowsNativeInventoryBurnExtractor.RoleMember image)
    {
        if (image.Sha256 != inventory.GetExpectedSha256(role))
        {
            throw new InvalidDataException($"{image.PayloadPath} differs from the inventory in the bundle.");
        }

        return new(image.PayloadPath, image.Length, image.Sha256);
    }

    // Burn installs a file only when it has the declared size and hash.
    private static int RequireStagedFiles(string bundle, Dictionary<string, DeclaredFile> declared)
    {
        int files = 0;
        foreach (string path in Directory.EnumerateFiles(bundle, "*", SearchOption.AllDirectories))
        {
            string relative = Path.GetRelativePath(bundle, path);
            using FileStream staged = File.OpenRead(path);
            if (!declared.Remove(relative, out DeclaredFile? file) || staged.Length != file.Length
                || Convert.ToHexStringLower(SHA512.HashData(staged)) != file.Sha512)
            {
                throw new InvalidDataException($"The bundle does not hold the staged {relative}.");
            }

            files++;
        }

        // The extractor has checked these two declarations. The .NET runtime stays a download.
        string? added = declared.Keys.FirstOrDefault(path => path != "VC_redist.x64.exe"
            && !path.StartsWith("windowsdesktop-runtime-", StringComparison.Ordinal));
        return added is null ? files : throw new InvalidDataException($"{added} is in the bundle but was not staged.");
    }
}
