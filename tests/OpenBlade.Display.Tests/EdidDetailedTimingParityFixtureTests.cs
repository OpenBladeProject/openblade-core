using System.Globalization;
using System.Text;
using OpenBlade.Display;

namespace OpenBlade.Display.Tests;

/// <summary>
/// Records the managed detailed-timing parser over synthetic EDIDs. Rust replays
/// the same file. No case comes from a device and none carries an identity.
/// To record after a deliberate change, set OPENBLADE_RECORD_EDID_TIMINGS to the
/// full path of tests/Fixtures/Parity/display-edid-timings.psv and run this test.
/// </summary>
public sealed class EdidDetailedTimingParityFixtureTests
{
    private const string FixtureFileName = "display-edid-timings.psv";
    private const int BlockLength = 128;
    private const int GeneratedCaseCount = 96;

    [Fact]
    public void SharedFixture_IsTheManagedParserOutput()
    {
        string recorded = Render();
        if (Environment.GetEnvironmentVariable("OPENBLADE_RECORD_EDID_TIMINGS") is { Length: > 0 } target)
        {
            File.WriteAllText(target, recorded);
            return;
        }

        string fixture = File.ReadAllText(Path.Combine(AppContext.BaseDirectory, FixtureFileName));
        Assert.Equal(recorded, fixture.ReplaceLineEndings("\n"));
    }

    private static string Render()
    {
        StringBuilder text = new();
        text.Append("# Managed EdidDetailedTimingParser over synthetic EDIDs; see EdidDetailedTimingParityFixtureTests.\n");
        text.Append("# name|edidHex or -|timings(width,height,hz,pixelRate,totalWidth,totalHeight;...), overflow, or -\n");
        foreach ((string name, byte[] edid) in Cases())
        {
            string expected;
            try
            {
                expected = string.Join(';', EdidDetailedTimingParser.Parse(edid).Select(timing => string.Create(
                    CultureInfo.InvariantCulture,
                    $"{timing.Width},{timing.Height},{timing.Hertz},{timing.PixelRate},{timing.TotalWidth},{timing.TotalHeight}")));
            }
            catch (OverflowException)
            {
                expected = "overflow";
            }

            text.Append(name).Append('|')
                .Append(edid.Length == 0 ? "-" : Convert.ToHexString(edid)).Append('|')
                .Append(expected.Length == 0 ? "-" : expected).Append('\n');
        }

        return text.ToString();
    }

    private static IEnumerable<(string Name, byte[] Edid)> Cases()
    {
        // 138.65 MHz at 2080x1111 is 60 Hz; 346.54 MHz at 2080x1157 is 144 Hz.
        Descriptor slow = new(13865, 1920, 160, 1080, 31);
        Descriptor fast = new(34654, 1920, 160, 1080, 77);
        Descriptor middle = new(28879, 1920, 160, 1080, 77);
        // Same size and rounded rate as slow with other terms.
        Descriptor slowVariant = new(13866, 1920, 160, 1080, 31);

        yield return ("empty", []);
        yield return ("short_base_block", Base(0, slow)[..127]);
        yield return ("base_block_only", Base(0, slow, fast));
        yield return ("base_sorted_by_rate", Base(0, fast, slow));
        yield return ("base_same_rate_keeps_listed_order", Base(0, fast, slowVariant, slow));
        yield return ("base_same_rate_keeps_listed_order_reversed", Base(0, fast, slow, slowVariant));
        yield return ("base_duplicates_collapse", Base(0, slow, fast, slow, fast));
        yield return ("base_fourth_descriptor", Base(0, default, default, default, fast));
        yield return ("base_twelve_bit_fields", Base(0, new Descriptor(65535, 4095, 2000, 4000, 300)));
        yield return ("base_interlaced_skipped", Base(0, slow with { Flags = 0x9A }, fast));
        yield return ("base_zero_width_skipped", Base(0, slow with { Width = 0 }, fast));
        yield return ("base_zero_height_skipped", Base(0, slow with { Height = 0 }, fast));
        yield return ("base_zero_blank", Base(0, new Descriptor(6000, 1000, 0, 1000, 0)));
        yield return ("base_rate_rounds_up_to_20", Base(0, new Descriptor(1950, 1000, 0, 1000, 0)));
        yield return ("base_rate_below_20", Base(0, new Descriptor(1949, 1000, 0, 1000, 0)));
        yield return ("base_rate_1000", Base(0, new Descriptor(10004, 1000, 0, 100, 0)));
        yield return ("base_rate_above_1000", Base(0, new Descriptor(10005, 1000, 0, 100, 0)));

        byte[] headerless = Base(0, slow);
        headerless.AsSpan(0, 8).Clear();
        yield return ("base_header_is_not_checked", Seal(headerless));
        byte[] badBase = WithExtensions(Base(1, slow), Cta(4, fast));
        badBase[127] ^= 1;
        yield return ("bad_base_checksum_ignores_everything", badBase);
        yield return ("trailing_partial_block", [.. WithExtensions(Base(2, slow), Cta(4, fast)), .. new byte[127]]);
        yield return ("extension_count_zero", WithExtensions(Base(0, slow), Cta(4, fast)));
        yield return ("extension_count_limits", WithExtensions(Base(1, slow), Cta(4, middle), Cta(4, fast)));
        yield return ("extension_count_beyond_data", WithExtensions(Base(255, slow), Cta(4, fast)));

        yield return ("cta_after_header", WithExtensions(Base(1, slow), Cta(4, fast)));
        yield return ("cta_after_data_blocks", WithExtensions(Base(1, slow), Cta(8, middle, fast)));
        yield return ("cta_repeats_base", WithExtensions(Base(1, slow), Cta(4, slow, fast)));
        yield return ("cta_no_descriptors", WithExtensions(Base(1, slow), Cta(0, fast)));
        yield return ("cta_offset_inside_header", WithExtensions(Base(1, slow), CtaRaw(3, fast)));
        yield return ("cta_last_descriptor_fits", WithExtensions(Base(1, slow), Cta(109, fast)));
        yield return ("cta_descriptor_would_cover_checksum", WithExtensions(Base(1, slow), CtaRaw(110, fast)));
        yield return ("cta_offset_at_checksum", WithExtensions(Base(1, slow), Offset(Cta(4, fast), 127)));
        yield return ("cta_offset_past_block", WithExtensions(Base(1, slow), Offset(Cta(4, fast), 255)));
        yield return ("cta_zero_clock_ends_list", WithExtensions(Base(1, slow), Cta(4, middle, default, fast)));
        yield return ("cta_one_zero_clock_byte_continues", WithExtensions(
            Base(1, slow), Cta(4, fast with { Clock = 0x8700 }, fast with { Clock = 0x0087 }, middle)));
        yield return ("cta_interlaced_continues", WithExtensions(Base(1, slow), Cta(4, middle with { Flags = 0x80 }, fast)));
        yield return ("cta_zero_width_continues", WithExtensions(Base(1, slow), Cta(4, middle with { Width = 0 }, fast)));
        byte[] badCta = WithExtensions(Base(2, slow), Cta(4, middle), Cta(4, fast));
        badCta[BlockLength + 127] ^= 1;
        yield return ("bad_extension_checksum_skips_only_it", badCta);
        byte[] unknown = Cta(4, fast);
        unknown[0] = 0x10;
        yield return ("unknown_extension_tag", WithExtensions(Base(2, slow), Seal(unknown), Cta(4, middle)));

        Type7 panel = new(1_140_481, 2560, 80, 1600, 200);
        Type7 panelSlow = new(285_120, 2560, 80, 1600, 200);
        // Six timings end on the checksum byte, past the DisplayID payload bound.
        yield return ("displayid_block_over_checksum_ends_list", WithExtensions(
            Base(1, slow), DisplayId((0x22, [panel, panelSlow, panel, panelSlow, panel, panelSlow]))));
        yield return ("displayid_two_timings", WithExtensions(Base(1, slow), DisplayId((0x22, [panel, panelSlow]))));
        yield return ("displayid_other_block_first", WithExtensions(
            Base(1), DisplayId((0x21, [panelSlow]), (0x22, [panel]))));
        byte[] emptyBlock = DisplayId((0x21, []), (0x22, [panel]));
        yield return ("displayid_empty_block_ends_list", WithExtensions(Base(1, slow), emptyBlock));
        byte[] overlong = DisplayId((0x22, [panelSlow]), (0x22, [panel]));
        overlong[5 + 23 + 2] = 100;
        yield return ("displayid_overlong_block_ends_list", WithExtensions(Base(1), Seal(overlong)));
        byte[] clipped = DisplayId((0x22, [panel]));
        clipped[2] = 22;
        yield return ("displayid_section_shorter_than_block", WithExtensions(Base(1, slow), Seal(clipped)));
        byte[] clamped = DisplayId((0x22, [panel]));
        clamped[2] = 255;
        yield return ("displayid_section_length_clamped", WithExtensions(Base(1), Seal(clamped)));
        byte[] partial = DisplayId((0x22, [panel, panelSlow]));
        partial[7] = 39;
        yield return ("displayid_partial_timing_ignored", WithExtensions(Base(1), Seal(partial)));
        yield return ("displayid_interlaced", WithExtensions(
            Base(1), DisplayId((0x22, [panel with { Flags = 0x95 }, panelSlow]))));
        yield return ("all_formats_merge", WithExtensions(
            Base(2, fast), Cta(4, slow, middle), DisplayId((0x22, [panel, panelSlow]))));
        Type7 tooFast = new(16_777_216, 1, 1, 1, 1);
        yield return ("overflow_fails_the_whole_read", WithExtensions(
            Base(1, slow, fast), DisplayId((0x22, [panel, tooFast]))));

        Sequence random = new(0x0B1ADE);
        for (int index = 0; index < GeneratedCaseCount; index++)
        {
            yield return ($"generated_{index:D2}", Generate(random));
        }
    }

    /// <summary>
    /// A plausible EDID with random structure fields and damage, to compare the
    /// parsers beyond the named cases.
    /// </summary>
    private static byte[] Generate(Sequence random)
    {
        Descriptor Any() => random.Next(5) == 0
            ? default
            : new Descriptor(
                random.Next(2) == 0 ? 13865 : random.Next(65536),
                random.Next(8) == 0 ? 0 : 1920,
                random.Next(2) == 0 ? 160 : random.Next(4096),
                1080,
                random.Next(2) == 0 ? 31 : random.Next(400))
            {
                Flags = (byte)(random.Next(6) == 0 ? 0x80 : 0x1A),
            };

        byte[] Extension()
        {
            if (random.Next(2) == 0)
            {
                byte[] cta = Cta(4 + (18 * random.Next(2)), Any(), Any(), Any(), Any());
                return random.Next(3) == 0 ? Offset(cta, (byte)random.Next(256)) : cta;
            }

            Type7 timing = new(random.Next(20_000, 1_500_000), 2560, random.Next(1, 200), 1600, random.Next(1, 400));
            byte[] block = DisplayId((0x22, [timing, timing with { Clock = random.Next(20_000, 1_500_000) }]));
            if (random.Next(3) == 0)
            {
                block[2 + (5 * random.Next(2))] = (byte)random.Next(256);
            }

            return Seal(block);
        }

        int extensions = random.Next(3);
        byte[] edid = WithExtensions(
            Base((byte)(random.Next(4) == 0 ? random.Next(3) : extensions), Any(), Any(), Any(), Any()),
            [.. Enumerable.Range(0, extensions).Select(_ => Extension())]);
        for (int damage = random.Next(4); damage > 0; damage--)
        {
            int block = random.Next(edid.Length / BlockLength) * BlockLength;
            edid[block + random.Next(127)] = (byte)random.Next(256);
            if (random.Next(5) != 0)
            {
                Seal(edid.AsSpan(block, BlockLength));
            }
        }

        return edid;
    }

    private static byte[] Base(int extensionCount, params Descriptor[] descriptors)
    {
        byte[] block = new byte[BlockLength];
        new byte[] { 0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00 }.CopyTo(block, 0);
        for (int index = 0; index < descriptors.Length; index++)
        {
            descriptors[index].Write(block.AsSpan(54 + (18 * index), 18));
        }

        block[126] = (byte)extensionCount;
        return Seal(block);
    }

    private static byte[] Cta(int offset, params Descriptor[] descriptors)
    {
        byte[] block = new byte[BlockLength];
        block[0] = 0x02;
        block[1] = 0x03;
        block[2] = (byte)offset;
        int position = Math.Max(offset, 4);
        foreach (Descriptor descriptor in descriptors)
        {
            if (position + 18 > 127)
            {
                break;
            }

            descriptor.Write(block.AsSpan(position, 18));
            position += 18;
        }

        return Seal(block);
    }

    // A descriptor at an offset Cta would not use: inside the header, or running
    // into the checksum byte, which then seals the block.
    private static byte[] CtaRaw(int offset, Descriptor descriptor)
    {
        byte[] block = new byte[BlockLength];
        block[0] = 0x02;
        block[2] = (byte)offset;
        Span<byte> bytes = stackalloc byte[18];
        descriptor.Write(bytes);
        bytes[..Math.Min(18, 127 - offset)].CopyTo(block.AsSpan(offset));
        return Seal(block);
    }

    private static byte[] Offset(byte[] cta, byte offset)
    {
        cta[2] = offset;
        return Seal(cta);
    }

    private static byte[] DisplayId(params (byte Tag, Type7[] Timings)[] blocks)
    {
        byte[] extension = new byte[BlockLength];
        extension[0] = 0x70;
        extension[1] = 0x20;
        int position = 5;
        foreach ((byte tag, Type7[] timings) in blocks)
        {
            extension[position] = tag;
            extension[position + 2] = (byte)(20 * timings.Length);
            position += 3;
            foreach (Type7 timing in timings)
            {
                timing.Write(extension.AsSpan(position, 20));
                position += 20;
            }
        }

        extension[2] = (byte)(position - 5);
        return Seal(extension);
    }

    private static byte[] WithExtensions(byte[] baseBlock, params byte[][] extensions) =>
        [.. baseBlock, .. extensions.SelectMany(extension => extension)];

    private static byte[] Seal(byte[] block)
    {
        Seal(block.AsSpan(0, BlockLength));
        return block;
    }

    private static void Seal(Span<byte> block)
    {
        int sum = 0;
        foreach (byte value in block[..127])
        {
            sum += value;
        }

        block[127] = (byte)(-sum & 0xFF);
    }

    private readonly record struct Descriptor(int Clock, int Width, int HorizontalBlank, int Height, int VerticalBlank)
    {
        public byte Flags { get; init; } = 0x1A;

        // default(Descriptor) writes eighteen zero bytes.
        public void Write(Span<byte> target)
        {
            target.Clear();
            target[0] = (byte)Clock;
            target[1] = (byte)(Clock >> 8);
            target[2] = (byte)Width;
            target[3] = (byte)HorizontalBlank;
            target[4] = (byte)(((Width >> 8) << 4) | (HorizontalBlank >> 8));
            target[5] = (byte)Height;
            target[6] = (byte)VerticalBlank;
            target[7] = (byte)(((Height >> 8) << 4) | (VerticalBlank >> 8));
            target[17] = Flags;
        }
    }

    // Clock is in kHz; blanks and sizes are the decoded values.
    private readonly record struct Type7(int Clock, int Width, int HorizontalBlank, int Height, int VerticalBlank)
    {
        public byte Flags { get; init; } = 0x85;

        public void Write(Span<byte> target)
        {
            int clock = Clock - 1;
            target[0] = (byte)clock;
            target[1] = (byte)(clock >> 8);
            target[2] = (byte)(clock >> 16);
            target[3] = Flags;
            foreach ((int offset, int value) in new[] { (4, Width), (6, HorizontalBlank), (12, Height), (14, VerticalBlank) })
            {
                target[offset] = (byte)(value - 1);
                target[offset + 1] = (byte)((value - 1) >> 8);
            }
        }
    }

    // Fixed here so the recorded cases never depend on the runtime's generator.
    private sealed class Sequence(uint seed)
    {
        private uint state = seed;

        public int Next(int exclusiveMaximum)
        {
            state = unchecked((state * 1_664_525) + 1_013_904_223);
            return (int)((state >> 8) % (uint)exclusiveMaximum);
        }

        public int Next(int inclusiveMinimum, int exclusiveMaximum) =>
            inclusiveMinimum + Next(exclusiveMaximum - inclusiveMinimum);
    }
}
