using System.Buffers.Binary;
using System.Globalization;
using System.Reflection.PortableExecutable;
using OpenBlade.Deployment;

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

    internal static IReadOnlyList<BundleLimit> Measure(Stream bundle, string stagedBundle)
    {
        var (offset, length) = ReadAttachedRange(bundle);
        Span<byte> count = stackalloc byte[sizeof(ushort)];
        // CFHEADER.cFiles
        ReadAt(bundle, offset + 28, count);
        int members = BinaryPrimitives.ReadUInt16LittleEndian(count);
        var limits = new List<BundleLimit>
        {
            new(Cabinet, length, WindowsNativeInventoryBurnExtractor.MaxAttachedCabinet),
            new(Members, members, BurnFixtureCabinet.MaxMembers),
        };
        if (limits.TrueForAll(IsMet))
        {
            // Without its size limits, the reader still checks the whole file table.
            var cabinet = BurnFixtureCabinet.Open(bundle, checked((int)offset), (int)length, ux: false,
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

    // Only finds the cabinet. The extractor validates the whole layout afterwards.
    private static (long Offset, long Length) ReadAttachedRange(Stream bundle)
    {
        bundle.Position = 0;
        using var pe = new PEReader(bundle, PEStreamOptions.LeaveOpen);
        SectionHeader section = pe.PEHeaders.SectionHeaders.FirstOrDefault(section => section.Name == ".wixburn");
        Span<byte> burn = stackalloc byte[56];
        if (section.SizeOfRawData < burn.Length)
        {
            throw new InvalidDataException("The installer is not a Burn bundle.");
        }

        ReadAt(bundle, section.PointerToRawData, burn);
        uint stub = U32(burn, 24), certificate = U32(burn, 32), certificateSize = U32(burn, 36), ux = U32(burn, 48);
        // In a signed bundle, the engine's own certificate table sits between the two cabinets.
        long offset = certificateSize == 0 ? (long)stub + ux : (long)certificate + certificateSize;
        return (offset, U32(burn, 52));
    }

    private static void ReadAt(Stream bundle, long offset, Span<byte> destination)
    {
        bundle.Position = offset;
        bundle.ReadExactly(destination);
    }

    private static uint U32(ReadOnlySpan<byte> bytes, int offset) => BinaryPrimitives.ReadUInt32LittleEndian(bytes[offset..]);
}
