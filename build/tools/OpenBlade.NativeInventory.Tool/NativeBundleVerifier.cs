using System.Security.Cryptography;
using OpenBlade.Deployment;

namespace OpenBlade.NativeInventoryTool;

internal sealed record VerifiedBundle(
    long Size, string Sha256, IReadOnlyList<NativeFile> Roles, int ManagedFiles, IReadOnlyList<BundleLimit> Limits);

// Reads a finished bundle back with the production extractor and compares it with the staged files.
internal static class NativeBundleVerifier
{
    // The Visual C++ runtime is the only attached file outside the staged bundle folder.
    // The .NET runtime stays a download.
    private const int AttachedPrerequisites = 1;

    internal static VerifiedBundle Verify(string installer, string bundle, WindowsNativeBuildIdentity build)
    {
        string version = build.ProductVersion.ToString();
        using FileStream snapshot = new(installer, FileMode.Open, FileAccess.Read, FileShare.Read);
        string sha256 = Convert.ToHexStringLower(SHA256.HashData(snapshot));

        // Measured first, because the extractor refuses a large bundle without naming the limit.
        var limits = BundleLimits.Measure(snapshot, bundle);
        BundleLimits.Require(limits);

        var extracted = WindowsNativeInventoryBurnExtractor.ExtractRoles(
            snapshot, WindowsNativeBurnProfile.AuthoredOpenBlade, version, CancellationToken.None);
        var inventory = WindowsNativeRoleInventory.DecodeForBuild(build, extracted.Resource.AsSpan());
        NativeFile[] roles =
        [
            Role(inventory, WindowsNativeRole.Service, extracted.Service),
            Role(inventory, WindowsNativeRole.SessionAgent, extracted.SessionAgent),
        ];
        RequireStagedNativeFiles(bundle, extracted.Resource.AsSpan(), roles);

        var managed = WindowsNativeInventoryBurnExtractor.ReadManagedDeclarations(snapshot, version, CancellationToken.None);
        RequireStagedManagedFiles(bundle, managed);
        long members = limits.Single(limit => limit.Name == BundleLimits.Members).Actual;
        int staged = Directory.EnumerateFiles(bundle, "*", SearchOption.AllDirectories).Count();
        if (members != staged + AttachedPrerequisites)
        {
            throw new InvalidDataException($"The bundle holds {members} files; {staged} were staged.");
        }

        return new(snapshot.Length, sha256, roles, managed.Length, limits);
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

    private static void RequireStagedNativeFiles(string bundle, ReadOnlySpan<byte> inventory, NativeFile[] roles)
    {
        string inventoryPath = WindowsNativePayloadPaths.Separate.Inventory;
        var expected = roles.ToDictionary(role => role.Path, role => role.Sha256, StringComparer.Ordinal);
        expected.Add(inventoryPath, Convert.ToHexStringLower(SHA256.HashData(inventory)));
        string folder = Path.Combine(bundle, Path.GetDirectoryName(inventoryPath)!);
        foreach (string path in Directory.EnumerateFileSystemEntries(folder))
        {
            string relative = Path.GetRelativePath(bundle, path);
            if (!expected.Remove(relative, out string? sha256) || !Sha256(path).Equals(sha256, StringComparison.Ordinal))
            {
                throw new InvalidDataException($"The bundle does not hold the staged {relative}.");
            }
        }

        if (expected.Count != 0)
        {
            throw new InvalidDataException($"{expected.Keys.First()} is in the bundle but was not staged.");
        }
    }

    private static void RequireStagedManagedFiles(string bundle,
        IEnumerable<WindowsNativeInventoryBurnExtractor.ManagedDeclaration> managed)
    {
        foreach (var file in managed)
        {
            // The extractor leaves out the payload folder, which holds every managed file but Setup.
            string path = Path.Combine(bundle, file.Path == "OpenBlade.Setup.exe" ? file.Path : Path.Combine("payload", file.Path));
            using FileStream? staged = File.Exists(path) ? File.OpenRead(path) : null;
            if (staged is null || staged.Length != file.Length
                || Convert.ToHexStringLower(SHA512.HashData(staged)) != file.Sha512)
            {
                throw new InvalidDataException($"{file.Path} in the bundle differs from the staged file.");
            }
        }
    }

    private static string Sha256(string path)
    {
        using FileStream file = File.OpenRead(path);
        return Convert.ToHexStringLower(SHA256.HashData(file));
    }
}
