using System.Buffers.Binary;
using System.Globalization;
using OpenBlade.NativePackages;

namespace OpenBlade.NativeInventoryTool;

internal sealed record BundleLimit(string Name, long Actual, long Maximum);

// How close a bundle is to each size that the production extractor refuses.
internal static class BundleLimits
{
    internal const string Cabinet = "cabinet bytes";
    internal const string Members = "files in the cabinet";
    internal const string Expanded = "expanded bytes";
    internal const string Member = "bytes of the largest file";
    internal const string Role = "bytes of the largest role image";

    internal static IReadOnlyList<BundleLimit> Measure(Stream installer, BurnBundle layout, string stagedBundle)
    {
        Span<byte> count = stackalloc byte[sizeof(ushort)];
        // CFHEADER.cFiles
        installer.Position = layout.AttachedOffset + 28;
        installer.ReadExactly(count);
        int members = BinaryPrimitives.ReadUInt16LittleEndian(count);
        var limits = new List<BundleLimit>
        {
            new(Cabinet, layout.AttachedLength, WindowsNativeInventoryBurnExtractor.MaxAttachedCabinet),
            new(Members, members, BurnFixtureCabinet.MaxMembers),
        };
        if (limits.TrueForAll(IsMet))
        {
            // Without its size limits, the reader still checks the whole file table.
            var cabinet = BurnFixtureCabinet.Open(installer, checked((int)layout.AttachedOffset), (int)layout.AttachedLength, ux: false,
                int.MaxValue, int.MaxValue, CancellationToken.None, authored: true);
            var sizes = Enumerable.Range(0, cabinet.Count)
                .Select(index => (long)cabinet.SizeOf("a" + index.ToString(CultureInfo.InvariantCulture))).ToArray();
            limits.Add(new(Expanded, sizes.Sum(), WindowsNativeInventoryBurnExtractor.MaxAttachedExpanded));
            limits.Add(new(Member, sizes.Max(), WindowsNativeInventoryBurnExtractor.MaxAttachedMember));
        }

        string native = Path.Combine(stagedBundle, Path.GetDirectoryName(WindowsNativePayloadPaths.Separate.Inventory)!);
        limits.Add(new(Role, new DirectoryInfo(native).EnumerateFiles().Max(file => file.Length),
            WindowsNativeRoleInventory.MaximumRoleImageBytes));
        return limits;
    }

    internal static void Require(IEnumerable<BundleLimit> limits)
    {
        string exceeded = string.Join("; ", limits.Where(limit => !IsMet(limit))
            .Select(limit => $"{limit.Name}: {limit.Actual}, at most {limit.Maximum}"));
        if (exceeded.Length != 0)
        {
            throw new InvalidDataException($"The package readers would refuse this bundle: {exceeded}.");
        }
    }

    private static bool IsMet(BundleLimit limit) => limit.Actual <= limit.Maximum;
}
