using OpenBlade.Display;

namespace OpenBlade.Display.Tests;

public sealed class EdidDetailedTimingParserTests
{
    [Fact]
    public void Parse_ReadsDisplayIdType7DetailedTiming()
    {
        byte[] edid = CreateEdidWithType7Timing();

        IReadOnlyList<EdidDetailedTiming> timings = EdidDetailedTimingParser.Parse(edid);

        Assert.Equal(new EdidDetailedTiming(2560, 1600, 240, 1_140_481_000, 2640, 1800), Assert.Single(timings));
    }

    [Fact]
    public void Parse_IgnoresExtensionWithInvalidChecksum()
    {
        byte[] edid = CreateEdidWithType7Timing();
        edid[140] ^= 0x01;

        Assert.Empty(EdidDetailedTimingParser.Parse(edid));
    }

    [Fact]
    public void Parse_ExcludesInterlacedType7Timing()
    {
        byte[] edid = CreateEdidWithType7Timing();
        Span<byte> extension = edid.AsSpan(128, 128);
        extension[11] |= 0x10;
        SetChecksum(extension);

        Assert.Empty(EdidDetailedTimingParser.Parse(edid));
    }

    [Fact]
    public void Parse_ReadsBaseBlockDetailedTimingDescriptors()
    {
        byte[] edid = CreateBaseEdid();
        WriteDetailedTiming(BaseDescriptor(edid, 0), 34654, 1920, 160, 1080, 77);
        WriteDetailedTiming(BaseDescriptor(edid, 1), 13865, 1920, 160, 1080, 31);
        WriteDisplayDescriptor(BaseDescriptor(edid, 2), 0xFE);
        WriteDisplayDescriptor(BaseDescriptor(edid, 3), 0xFC);
        SetChecksum(edid.AsSpan(0, 128));

        IReadOnlyList<EdidDetailedTiming> timings = EdidDetailedTimingParser.Parse(edid);

        Assert.Equal(
            [
                new EdidDetailedTiming(1920, 1080, 60, 138_650_000, 2080, 1111),
                new EdidDetailedTiming(1920, 1080, 144, 346_540_000, 2080, 1157),
            ],
            timings);
    }

    [Fact]
    public void Parse_IgnoresDisplayDescriptors()
    {
        byte[] edid = CreateBaseEdid();
        WriteDisplayDescriptor(BaseDescriptor(edid, 0), 0xFD);
        WriteDisplayDescriptor(BaseDescriptor(edid, 1), 0xFF);
        WriteDisplayDescriptor(BaseDescriptor(edid, 2), 0xFE);
        WriteDisplayDescriptor(BaseDescriptor(edid, 3), 0xFC);
        SetChecksum(edid.AsSpan(0, 128));

        Assert.Empty(EdidDetailedTimingParser.Parse(edid));
    }

    [Fact]
    public void Parse_ExcludesInterlacedDetailedTimingDescriptor()
    {
        byte[] edid = CreateBaseEdid();
        WriteDetailedTiming(BaseDescriptor(edid, 0), 34654, 1920, 160, 1080, 77);
        BaseDescriptor(edid, 0)[17] |= 0x80;
        SetChecksum(edid.AsSpan(0, 128));

        Assert.Empty(EdidDetailedTimingParser.Parse(edid));
    }

    [Fact]
    public void Parse_ReadsCtaExtensionDetailedTimingDescriptors()
    {
        byte[] edid = CreateEdidWithCtaTiming();

        IReadOnlyList<EdidDetailedTiming> timings = EdidDetailedTimingParser.Parse(edid);

        Assert.Equal(
            [
                new EdidDetailedTiming(1920, 1080, 60, 138_650_000, 2080, 1111),
                new EdidDetailedTiming(1920, 1080, 120, 288_790_000, 2080, 1157),
            ],
            timings);
    }

    [Fact]
    public void Parse_IgnoresCtaExtensionWithInvalidChecksum()
    {
        byte[] edid = CreateEdidWithCtaTiming();
        edid[128 + 20] ^= 0x01;

        Assert.Equal(60, Assert.Single(EdidDetailedTimingParser.Parse(edid)).Hertz);
    }

    [Fact]
    public void DetailedTimingPanel_OffersEveryDriverRateTheEdidLists()
    {
        byte[] edid = CreateBaseEdid();
        WriteDetailedTiming(BaseDescriptor(edid, 0), 34654, 1920, 160, 1080, 77);
        WriteDetailedTiming(BaseDescriptor(edid, 1), 13865, 1920, 160, 1080, 31);
        SetChecksum(edid.AsSpan(0, 128));
        IEnumerable<int> advertised = EdidDetailedTimingParser.Parse(edid)
            .Where(timing => timing.Width == 1920 && timing.Height == 1080)
            .Select(timing => timing.Hertz);

        int[] rates = RefreshRateVisibilityFilter.SelectFixedRates([48, 60, 120, 144, 165], advertised, 144, 144);

        Assert.Equal([60, 144], rates);
    }

    [Fact]
    public void DetailedTimingPanel_SuppliesThePanelTimingForTargetMode()
    {
        // Windows can reject a refresh change that omits the target timing
        // (error 87 on the RZ09-0581), so a descriptor's exact timing is used
        // the same way as a DisplayID one.
        byte[] edid = CreateBaseEdid();
        WriteDetailedTiming(BaseDescriptor(edid, 0), 34654, 1920, 160, 1080, 77);
        WriteDetailedTiming(BaseDescriptor(edid, 1), 13865, 1920, 160, 1080, 31);
        SetChecksum(edid.AsSpan(0, 128));
        DisplayConfigTargetMode active = new()
        {
            TargetVideoSignalInfo = new()
            {
                ActiveSize = new() { Width = 1920, Height = 1080 },
                VSyncFreq = DisplayConfigRational.FromHertz(60),
            },
        };

        Dictionary<int, DisplayConfigTargetMode> modes = WindowsDisplaySettingsController.SelectDynamicTargetModes(
            active, null, EdidDetailedTimingParser.Parse(edid), [60, 144]);

        DisplayConfigVideoSignalInfo signal = Assert.Single(modes).Value.TargetVideoSignalInfo;
        Assert.Equal(346_540_000UL, signal.PixelRate);
        Assert.Equal(2080u, signal.TotalSize.Width);
        Assert.Equal(1157u, signal.TotalSize.Height);
        Assert.Equal(144, RefreshRateClassifier.Normalize(signal.VSyncFreq.Hertz));
    }

    private static byte[] CreateBaseEdid(int extensionCount = 0)
    {
        byte[] edid = new byte[128 * (extensionCount + 1)];
        byte[] header = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
        header.CopyTo(edid, 0);
        edid[126] = checked((byte)extensionCount);
        return edid;
    }

    private static byte[] CreateEdidWithCtaTiming()
    {
        byte[] edid = CreateBaseEdid(extensionCount: 1);
        WriteDetailedTiming(BaseDescriptor(edid, 0), 13865, 1920, 160, 1080, 31);
        SetChecksum(edid.AsSpan(0, 128));

        Span<byte> extension = edid.AsSpan(128, 128);
        extension[0] = 0x02;
        extension[1] = 0x03;
        extension[2] = 8;
        extension[4] = 0x83;
        extension[5] = 0x01;
        extension[6] = 0x00;
        extension[7] = 0x00;
        WriteDetailedTiming(extension.Slice(8, 18), 28879, 1920, 160, 1080, 77);
        SetChecksum(extension);
        return edid;
    }

    private static Span<byte> BaseDescriptor(byte[] edid, int index) => edid.AsSpan(54 + (index * 18), 18);

    private static void WriteDetailedTiming(
        Span<byte> descriptor,
        int pixelClock10Khz,
        int width,
        int horizontalBlank,
        int height,
        int verticalBlank)
    {
        WriteUInt16(descriptor, pixelClock10Khz);
        descriptor[2] = (byte)(width & 0xFF);
        descriptor[3] = (byte)(horizontalBlank & 0xFF);
        descriptor[4] = (byte)(((width >> 8) << 4) | (horizontalBlank >> 8));
        descriptor[5] = (byte)(height & 0xFF);
        descriptor[6] = (byte)(verticalBlank & 0xFF);
        descriptor[7] = (byte)(((height >> 8) << 4) | (verticalBlank >> 8));
        descriptor[8] = 48;
        descriptor[9] = 32;
        descriptor[10] = 0x35;
        descriptor[17] = 0x1A;
    }

    private static void WriteDisplayDescriptor(Span<byte> descriptor, byte tag)
    {
        descriptor.Clear();
        descriptor[3] = tag;
        "BLADE PANEL\n "u8.CopyTo(descriptor[5..]);
    }

    private static byte[] CreateEdidWithType7Timing()
    {
        byte[] edid = new byte[256];
        byte[] header = [0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00];
        header.CopyTo(edid, 0);
        edid[126] = 1;
        SetChecksum(edid.AsSpan(0, 128));

        Span<byte> extension = edid.AsSpan(128, 128);
        extension[0] = 0x70;
        extension[1] = 0x20;
        extension[2] = 23;
        extension[5] = 0x22;
        extension[6] = 0;
        extension[7] = 20;
        Span<byte> timing = extension.Slice(8, 20);
        timing[0] = 0x00;
        timing[1] = 0x67;
        timing[2] = 0x11;
        timing[3] = 0x85;
        WriteUInt16(timing[4..], 2559);
        WriteUInt16(timing[6..], 79);
        WriteUInt16(timing[8..], 7);
        WriteUInt16(timing[10..], 31);
        WriteUInt16(timing[12..], 1599);
        WriteUInt16(timing[14..], 199);
        WriteUInt16(timing[16..], 164);
        WriteUInt16(timing[18..], 7);
        SetChecksum(extension);
        return edid;
    }

    private static void WriteUInt16(Span<byte> destination, int value)
    {
        destination[0] = checked((byte)(value & 0xFF));
        destination[1] = checked((byte)(value >> 8));
    }

    private static void SetChecksum(Span<byte> block)
    {
        block[127] = 0;
        int sum = 0;
        foreach (byte value in block[..127])
        {
            sum += value;
        }

        block[127] = (byte)((-sum) & 0xFF);
    }
}
