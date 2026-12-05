namespace OpenBlade.Display;

internal static class EdidDetailedTimingParser
{
    private const int EdidBlockLength = 128;
    private const int BaseBlockDescriptorOffset = 54;
    private const int BaseBlockDescriptorCount = 4;
    private const int DetailedTimingDescriptorLength = 18;
    private const byte DetailedTimingInterlaced = 0x80;
    private const byte CtaExtensionTag = 0x02;
    private const int CtaFirstDescriptorOffset = 4;
    private const int ExtensionChecksumOffset = 127;
    private const byte DisplayIdExtensionTag = 0x70;
    private const byte Type7DetailedTimingBlockTag = 0x22;
    private const int Type7TimingLength = 20;
    private const byte InterlacedTiming = 0x10;

    internal static IReadOnlyList<EdidDetailedTiming> Parse(ReadOnlySpan<byte> edid)
    {
        if (edid.Length < EdidBlockLength || !HasValidChecksum(edid[..EdidBlockLength]))
        {
            return [];
        }

        List<EdidDetailedTiming> timings = [];
        for (int index = 0; index < BaseBlockDescriptorCount; index++)
        {
            ParseDetailedTimingDescriptor(
                edid.Slice(BaseBlockDescriptorOffset + (index * DetailedTimingDescriptorLength), DetailedTimingDescriptorLength),
                timings);
        }

        int extensionCount = Math.Min(edid[126], (edid.Length / EdidBlockLength) - 1);
        for (int extensionIndex = 0; extensionIndex < extensionCount; extensionIndex++)
        {
            ReadOnlySpan<byte> extension = edid.Slice(
                (extensionIndex + 1) * EdidBlockLength,
                EdidBlockLength);
            if (!HasValidChecksum(extension))
            {
                continue;
            }

            if (extension[0] == CtaExtensionTag)
            {
                ParseCtaExtension(extension, timings);
            }
            else if (extension[0] == DisplayIdExtensionTag)
            {
                ParseDisplayIdExtension(extension, timings);
            }
        }

        return timings
            .Distinct()
            .OrderBy(timing => timing.Hertz)
            .ToArray();
    }

    private static void ParseCtaExtension(
        ReadOnlySpan<byte> extension,
        ICollection<EdidDetailedTiming> timings)
    {
        // Byte 2 is the offset of the first detailed timing descriptor. Zero
        // means the block carries neither data blocks nor descriptors.
        int offset = extension[2];
        if (offset < CtaFirstDescriptorOffset)
        {
            return;
        }

        for (; offset + DetailedTimingDescriptorLength <= ExtensionChecksumOffset; offset += DetailedTimingDescriptorLength)
        {
            ReadOnlySpan<byte> descriptor = extension.Slice(offset, DetailedTimingDescriptorLength);
            if (descriptor[0] == 0 && descriptor[1] == 0)
            {
                // A zero pixel clock ends the descriptor list; the rest is padding.
                break;
            }

            ParseDetailedTimingDescriptor(descriptor, timings);
        }
    }

    private static void ParseDetailedTimingDescriptor(
        ReadOnlySpan<byte> descriptor,
        ICollection<EdidDetailedTiming> timings)
    {
        // A zero pixel clock marks a display descriptor (name, range limits,
        // serial), not a timing.
        uint pixelClock = (uint)ReadUInt16(descriptor);
        if (pixelClock == 0 || (descriptor[17] & DetailedTimingInterlaced) != 0)
        {
            return;
        }

        int width = descriptor[2] | ((descriptor[4] & 0xF0) << 4);
        int horizontalBlank = descriptor[3] | ((descriptor[4] & 0x0F) << 8);
        int height = descriptor[5] | ((descriptor[7] & 0xF0) << 4);
        int verticalBlank = descriptor[6] | ((descriptor[7] & 0x0F) << 8);
        if (width == 0 || height == 0)
        {
            return;
        }

        AddTiming(
            width,
            height,
            pixelClock * 10_000UL,
            (uint)(width + horizontalBlank),
            (uint)(height + verticalBlank),
            timings);
    }

    private static void ParseDisplayIdExtension(
        ReadOnlySpan<byte> extension,
        ICollection<EdidDetailedTiming> timings)
    {
        int payloadEnd = Math.Min(5 + extension[2], ExtensionChecksumOffset);
        for (int offset = 5; offset + 3 <= payloadEnd;)
        {
            byte tag = extension[offset];
            int payloadLength = extension[offset + 2];
            int dataOffset = offset + 3;
            if (payloadLength == 0 || dataOffset + payloadLength > payloadEnd)
            {
                break;
            }

            if (tag == Type7DetailedTimingBlockTag)
            {
                ParseType7Timings(extension.Slice(dataOffset, payloadLength), timings);
            }

            offset = dataOffset + payloadLength;
        }
    }

    private static void ParseType7Timings(
        ReadOnlySpan<byte> data,
        ICollection<EdidDetailedTiming> timings)
    {
        for (int offset = 0; offset + Type7TimingLength <= data.Length; offset += Type7TimingLength)
        {
            ReadOnlySpan<byte> timing = data.Slice(offset, Type7TimingLength);
            if ((timing[3] & InterlacedTiming) != 0)
            {
                continue;
            }

            ulong pixelRate = (ReadUInt24(timing) + 1) * 1000UL;
            int width = ReadUInt16(timing[4..]) + 1;
            uint totalWidth = (uint)(width + ReadUInt16(timing[6..]) + 1);
            int height = ReadUInt16(timing[12..]) + 1;
            uint totalHeight = (uint)(height + ReadUInt16(timing[14..]) + 1);
            AddTiming(width, height, pixelRate, totalWidth, totalHeight, timings);
        }
    }

    private static void AddTiming(
        int width,
        int height,
        ulong pixelRate,
        uint totalWidth,
        uint totalHeight,
        ICollection<EdidDetailedTiming> timings)
    {
        ulong totalPixels = (ulong)totalWidth * totalHeight;
        int hertz = checked((int)Math.Round(
            (double)pixelRate / totalPixels,
            MidpointRounding.AwayFromZero));
        if (hertz is >= 20 and <= 1000)
        {
            timings.Add(new EdidDetailedTiming(width, height, hertz, pixelRate, totalWidth, totalHeight));
        }
    }

    private static uint ReadUInt24(ReadOnlySpan<byte> value) =>
        (uint)(value[0] | (value[1] << 8) | (value[2] << 16));

    private static int ReadUInt16(ReadOnlySpan<byte> value) => value[0] | (value[1] << 8);

    private static bool HasValidChecksum(ReadOnlySpan<byte> block)
    {
        int sum = 0;
        foreach (byte value in block)
        {
            sum += value;
        }

        return (sum & 0xFF) == 0;
    }
}

internal readonly record struct EdidDetailedTiming(
    int Width, int Height, int Hertz, ulong PixelRate, uint TotalWidth, uint TotalHeight);
