using System.Text;
using static OpenBlade.Deployment.Tests.WindowsNativeInventoryBurnExtractorTests;

namespace OpenBlade.Deployment.Tests;

// A complete managed payload has equal files, such as two runtime configurations, and WiX
// stores those once. These cabinets have the folders and shared ranges that WiX writes.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class BurnPayloadCabinetTests
{
    private const int Limit = 1024 * 1024;
    private static readonly byte[] Large = [.. Enumerable.Range(0, 40000).Select(value => (byte)(value % 251))];

    [Fact]
    public void ReadsFilesThatShareOneStoredCopy()
    {
        (string Name, byte[] Bytes)[] members =
        [
            ("a0", Large), ("a1", "config"u8.ToArray()), ("a2", "between"u8.ToArray()),
            ("a3", "config"u8.ToArray()), ("a4", "last"u8.ToArray()), ("a5", "config"u8.ToArray()),
        ];
        byte[] bytes = WixPayloadCabinet(members);
        Assert.Equal(3, bytes[26]);
        var cabinet = Open(bytes);

        Assert.Equal(members.Length, cabinet.Count);
        foreach (var (name, expected) in members)
        {
            Assert.Equal(expected.Length, cabinet.SizeOf(name));
            Assert.Equal(expected, cabinet.Extract(name, CancellationToken.None));
        }
    }

    [Fact]
    public void SharedCopiesCountTowardTheExpandedLimit()
    {
        byte[] bytes = WixPayloadCabinet(("a0", Large), ("a1", "x"u8.ToArray()), ("a2", Large), ("a3", Large));
        _ = Open(bytes, maximum: (3 * Large.Length) + 1);
        Assert.Contains("expanded size is invalid", Refuse(bytes, maximum: 3 * Large.Length), StringComparison.Ordinal);
    }

    [Theory]
    // Entries are folder, offset, size. The folders hold "firstsame" and "second".
    [InlineData("0 0 5, 0 5 4, 1 0 6", null)]
    [InlineData("0 0 5, 0 5 4, 1 0 6, 0 5 4", null)]
    [InlineData("0 0 5, 0 5 4, 0 0 5, 1 0 6", null)]
    [InlineData("0 0 5, 0 5 4, 1 0 6, 0 5 3", "overlap")]
    [InlineData("0 0 5, 0 5 4, 1 0 6, 0 4 4", "overlap")]
    [InlineData("0 0 5, 0 5 4, 1 0 6, 1 5 4", "overlap")]
    [InlineData("0 0 5, 0 4 4, 1 0 6", "overlap")]
    [InlineData("0 0 5, 0 6 3, 1 0 6", "overlap")]
    [InlineData("0 0 5, 0 5 4, 1 1 5", "overlap")]
    [InlineData("0 0 5, 0 5 4, 2 0 6", "overlap")]
    [InlineData("0 0 5, 0 5 4, 1 0 6, 0 6 1", "overlap")]
    [InlineData("1 0 6, 0 0 5, 0 5 4", "overlap")]
    [InlineData("0 0 5, 0 5 4", "does not end at the folder data")]
    [InlineData("0 0 5, 1 0 6", "do not cover")]
    [InlineData("0 0 5, 0 5 4, 1 0 5", "do not cover")]
    public void EachStoredByteBelongsToAMemberAndOnlyWholeMembersAreShared(string layout, string? refusal)
    {
        CabinetEntry[] entries = [.. layout.Split(", ").Select((entry, index) =>
        {
            int[] values = [.. entry.Split(' ').Select(int.Parse)];
            return new CabinetEntry("a" + index, values[0], values[1], values[2]);
        })];
        byte[] bytes = Cabinet(entries, ["firstsame"u8.ToArray(), "second"u8.ToArray()]);
        if (refusal is null)
        {
            Assert.Equal(entries.Length, Open(bytes).Count);
            // Only an authored bundle comes from WiX with a whole payload.
            Assert.Contains("header", Refuse(bytes, authored: false), StringComparison.Ordinal);
        }
        else
        {
            Assert.Contains(refusal, Refuse(bytes), StringComparison.Ordinal);
        }
    }

    [Fact]
    public void EveryFolderCountsTowardTheExpandedLimit()
    {
        byte[] bytes = Cabinet([new("a0", 0, 0, Large.Length), new("a1", 1, 0, Large.Length)], [Large, Large]);
        _ = Open(bytes, maximum: 2 * Large.Length);
        Assert.Contains("expanded size is invalid", Refuse(bytes, maximum: (2 * Large.Length) - 1), StringComparison.Ordinal);
    }

    [Theory]
    [InlineData(0)]
    [InlineData(1)]
    public void EveryMemberHasOnlyTheArchiveAttribute(int member)
    {
        byte[] bytes = Cabinet([new("a0", 0, 0, 5), new("a1", 0, 0, 5)], ["first"u8.ToArray()]);
        // CFFILE.attribs, in entries of 19 bytes after the headers of the cabinet and its folder.
        bytes[44 + (19 * member) + 14] = 0x21;
        Assert.Contains("unsupported metadata", Refuse(bytes), StringComparison.Ordinal);
    }

    [Fact]
    public void AFixtureCabinetCannotShareACopy()
    {
        byte[] bytes = Cabinet([new("a0", 0, 0, 5), new("a1", 0, 0, 5)], ["first"u8.ToArray()]);
        Assert.Equal(2, Open(bytes).Count);
        Assert.Contains("overlap", Refuse(bytes, authored: false), StringComparison.Ordinal);
    }

    [Fact]
    public void MoreFoldersThanMembersAreRefused()
    {
        byte[] bytes = Cabinet([new("a0", 0, 0, 5)], ["first"u8.ToArray(), "second"u8.ToArray()]);
        Assert.Contains("header", Refuse(bytes), StringComparison.Ordinal);
    }

    [Fact]
    public void AUserInterfaceCabinetKeepsItsOwnRule()
    {
        // The bootstrapper's cabinet may repeat only the file directly before.
        byte[] manifest = Encoding.UTF8.GetBytes("manifest");
        CabinetEntry[] adjacent = [new("0", 0, 0, 8), new("u0", 0, 8, 1), new("u1", 0, 8, 1)];
        CabinetEntry[] apart = [new("0", 0, 0, 8), new("u0", 0, 8, 1), new("u1", 0, 9, 1), new("u2", 0, 8, 1)];
        Assert.Equal(3, Open(Cabinet(adjacent, [[.. manifest, 1]]), ux: true).Count);
        Assert.Contains("overlap", Refuse(Cabinet(apart, [[.. manifest, 1, 2]]), ux: true), StringComparison.Ordinal);

        // It has at most two folders, and a repeated file is in the folder of its first copy.
        CabinetEntry[] otherFolder = [new("0", 0, 0, 8), new("u0", 1, 0, 1), new("u1", 1, 1, 1), new("u2", 0, 1, 1)];
        Assert.Contains("overlap", Refuse(Cabinet(otherFolder, [manifest, [1, 2]]), ux: true), StringComparison.Ordinal);
        CabinetEntry[] nextFolder = [new("0", 0, 0, 8), new("u0", 0, 8, 1), new("u1", 1, 8, 1)];
        Assert.Contains("overlap", Refuse(Cabinet(nextFolder, [[.. manifest, 1], [2]]), ux: true), StringComparison.Ordinal);
        CabinetEntry[] threeFolders = [new("0", 0, 0, 8), new("u0", 1, 0, 1), new("u1", 2, 0, 1)];
        Assert.Equal(2, Open(Cabinet(threeFolders[..2], [manifest, [1]]), ux: true).Count);
        Assert.Contains("header", Refuse(Cabinet(threeFolders, [manifest, [1], [2]]), ux: true), StringComparison.Ordinal);
    }

    // The tables of a compressed cabinet with one folder. Its blocks hold no data that expands.
    internal static byte[] LzxTable(params int[] sizes)
    {
        const int block = 32768, header = 36, folder = 8, file = 16;
        long expanded = sizes.Sum(size => (long)size);
        int blocks = (int)((expanded + block - 1) / block);
        int data = header + folder + sizes.Select((_, index) => file + $"a{index}".Length + 1).Sum();
        byte[] cabinet = new byte[data + (9 * blocks)];
        "MSCF"u8.CopyTo(cabinet);
        U32(cabinet, 8, (uint)cabinet.Length);
        U32(cabinet, 16, header + folder);
        cabinet[24] = 3;
        cabinet[25] = 1;
        U16(cabinet, 26, 1);
        U16(cabinet, 28, (ushort)sizes.Length);
        U32(cabinet, header, (uint)data);
        U16(cabinet, header + 4, (ushort)blocks);
        U16(cabinet, header + 6, 0x1203);
        int cursor = header + folder;
        uint offset = 0;
        for (int index = 0; index < sizes.Length; index++)
        {
            U32(cabinet, cursor, (uint)sizes[index]);
            U32(cabinet, cursor + 4, offset);
            U16(cabinet, cursor + 14, 0x20);
            cursor += file + Encoding.ASCII.GetBytes($"a{index}", cabinet.AsSpan(cursor + file)) + 1;
            offset += (uint)sizes[index];
        }

        for (int index = 0; index < blocks; index++, cursor += 9)
        {
            U16(cabinet, cursor + 4, 1);
            U16(cabinet, cursor + 6, (ushort)Math.Min(block, expanded - ((long)index * block)));
        }

        return cabinet;
    }

    private static BurnFixtureCabinet Open(byte[] cabinet, int maximum = Limit, bool authored = true, bool ux = false) =>
        BurnFixtureCabinet.Open(new MemoryStream(cabinet), 0, cabinet.Length, ux, maximum, maximum, CancellationToken.None, authored);

    private static string Refuse(byte[] cabinet, int maximum = Limit, bool authored = true, bool ux = false) =>
        Assert.Throws<InvalidDataException>(() => Open(cabinet, maximum, authored, ux)).Message;
}
