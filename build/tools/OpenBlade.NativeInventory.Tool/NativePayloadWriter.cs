using System.Collections.Immutable;
using System.Security.Cryptography;
using OpenBlade.NativePackages;

namespace OpenBlade.NativeInventoryTool;

internal sealed record NativeFile(string Path, long Size, string Sha256);

// Puts the final role images and their inventory in the bundle's native folder.
internal static class NativePayloadWriter
{
    internal static IReadOnlyList<NativeFile> Write(string images, string bundle, WindowsNativeBuildIdentity build)
    {
        string inventory = WindowsNativePayloadPaths.Separate.Inventory;
        string folder = Path.GetDirectoryName(inventory)!;
        var files = new SortedDictionary<string, ImmutableArray<byte>>(StringComparer.Ordinal);

        // The inventory asks for the image of each role that the package readers admit.
        files.Add(inventory, WindowsNativeRoleInventory.CreateResource(build, name =>
        {
            ImmutableArray<byte> image = [.. File.ReadAllBytes(Path.Combine(images, name))];
            files.Add(Path.Combine(folder, name), image);
            return image;
        }));
        string? unlisted = Directory.EnumerateFileSystemEntries(images).Select(path => Path.GetFileName(path))
            .FirstOrDefault(name => !files.ContainsKey(Path.Combine(folder, name)));
        if (unlisted is not null)
        {
            throw new InvalidDataException($"The package readers do not admit a role for {unlisted}.");
        }

        string destination = Path.Combine(bundle, folder);
        if (Path.Exists(destination))
        {
            throw new InvalidDataException($"The managed payload already has {folder}.");
        }

        Directory.CreateDirectory(destination);
        foreach (var (path, bytes) in files)
        {
            using FileStream file = new(Path.Combine(bundle, path), FileMode.CreateNew, FileAccess.Write);
            file.Write(bytes.AsSpan());
        }

        return [.. files.Select(file => new NativeFile(file.Key, file.Value.Length,
            Convert.ToHexStringLower(SHA256.HashData(file.Value.AsSpan()))))];
    }
}
