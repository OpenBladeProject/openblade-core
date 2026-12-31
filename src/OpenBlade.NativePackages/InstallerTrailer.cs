using System.Buffers.Binary;
using System.Formats.Asn1;

namespace OpenBlade.NativePackages;

// The signed release manifest that an installer carries behind its bundle:
//   bundle | manifest | signature (64) | bundle length (8) | manifest length (4) | version (4) | magic (16)
// The numbers are little-endian. An Authenticode signature of the whole file can follow: zeros up to a multiple of
// eight, then its certificate table. The magic does not end in a zero, so those zeros cannot be taken for a part of it.
// Nothing here is trusted. The caller gives the three parts to OpenBladeSignedReleaseVerifier, as a package opening does.
internal sealed record InstallerTrailer(Stream Bundle, byte[] Manifest, byte[] Signature)
{
    internal const int FooterBytes = 32;
    internal const int FormatVersion = 1;
    private const int SignatureBytes = OpenBladeSignedReleaseVerifier.P1363SignatureBytes;
    private const int MagicOffset = 16;
    private const int CertificateAlignment = 8;
    internal const int MaximumFileBytes = WindowsNativeInventoryBurnExtractor.MaxBundle
        + OpenBladeReleaseManifestCodec.MaximumManifestBytes + SignatureBytes + FooterBytes;

    internal static ReadOnlySpan<byte> Magic => "OPENBLADE-REL\r\n\x1a"u8;

    // `installer` must be a private copy that nobody can write to while it is open. The file that a user starts is in a
    // folder the user can change: copy it into protected staging first, then open that copy once and keep it open.
    //
    // Returns null when the file is a whole installer with no trailer. Anything else that is not a valid trailer behind
    // a whole installer is damaged and throws InvalidDataException; a caller must never treat that as "no trailer".
    // Bundle gives the bytes that were signed, read from `installer`, and closes it. In the other two cases the caller
    // still owns `installer`.
    internal static InstallerTrailer? Read(Stream installer, CancellationToken cancellationToken)
    {
        try
        {
            return ReadCore(installer, cancellationToken);
        }
        catch (Exception exception) when (exception is EndOfStreamException or BadImageFormatException or AsnContentException)
        {
            throw new InvalidDataException("The file is not a whole OpenBlade installer.", exception);
        }
    }

    private static InstallerTrailer? ReadCore(Stream installer, CancellationToken cancellationToken)
    {
        long length = installer.Length;
        if (length > MaximumFileBytes)
        {
            throw Damaged("The installer is larger than a release can be.");
        }

        // Burn records where its own bytes end, so bytes behind them are noticed even when no footer is left.
        var bundle = WindowsNativeInventoryBurnExtractor.ReadParts(installer, length);
        var certificates = bundle.Pe.CertificateTableDirectory;
        bool signedOutside = certificates is not { RelativeVirtualAddress: 0, Size: 0 };
        int end = (int)length;
        if (signedOutside)
        {
            int table = certificates.RelativeVirtualAddress;
            if (table < bundle.End || (long)table + certificates.Size != length
                || !WindowsNativeInventoryBurnExtractor.IsCertificateTableSize(certificates.Size))
            {
                throw Damaged("The installer's certificate table is not at the end of the file.");
            }

            // The bundle can end in a zero, but a trailer cannot.
            end = table == WindowsNativeInventoryBurnExtractor.AlignCertificate(bundle.End)
                ? bundle.End
                : table - CertificateAlignment + WindowsNativeInventoryBurnExtractor.ReadAt(installer, table - CertificateAlignment,
                    CertificateAlignment, cancellationToken).AsSpan().TrimEnd((byte)0).Length;
            if (table != WindowsNativeInventoryBurnExtractor.AlignCertificate(end))
            {
                throw Damaged("The installer has data between its trailer and its certificate table.");
            }

            // This refuses anything but zeros between the two, and anything but one certificate record in the table.
            _ = WindowsNativeInventoryBurnExtractor.ReadCertificateTable(installer, end, table, certificates.Size, cancellationToken);
        }

        if (end == bundle.End)
        {
            return null;
        }

        if (end - bundle.End <= SignatureBytes + FooterBytes)
        {
            throw Damaged("The installer or its trailer is cut short.");
        }

        ReadOnlySpan<byte> footer = WindowsNativeInventoryBurnExtractor.ReadAt(installer, end - FooterBytes, FooterBytes, cancellationToken);
        if (!footer[MagicOffset..].SequenceEqual(Magic) || BinaryPrimitives.ReadInt32LittleEndian(footer[12..]) != FormatVersion)
        {
            throw Damaged("The data behind the installer does not end in a trailer.");
        }

        int manifestBytes = BinaryPrimitives.ReadInt32LittleEndian(footer[8..]);
        if (BinaryPrimitives.ReadInt64LittleEndian(footer) != bundle.End
            || manifestBytes is <= 0 or > OpenBladeReleaseManifestCodec.MaximumManifestBytes
            || bundle.End + manifestBytes + SignatureBytes + FooterBytes != end)
        {
            throw Damaged("The trailer does not fit this installer.");
        }

        return new(new BundleView(installer, bundle.End, signedOutside ? bundle.OptionalHeader : null),
            WindowsNativeInventoryBurnExtractor.ReadAt(installer, bundle.End, manifestBytes, cancellationToken),
            WindowsNativeInventoryBurnExtractor.ReadAt(installer, bundle.End + manifestBytes, SignatureBytes, cancellationToken));
    }

    private static InvalidDataException Damaged(string message) => new(message);

    // The bundle as it was before the outer signature, without a second copy of about 100 MB on the disk. That signature
    // sets two fields of the header, which WiX leaves zero. If they were not zero, the signed hash does not match.
    private sealed class BundleView(Stream installer, int length, int? signedHeader) : Stream
    {
        private const int CheckSum = 64, CheckSumBytes = 4;
        private const int SecurityDirectory = 144, SecurityDirectoryBytes = 8;
        private long position;

        public override bool CanRead => installer.CanRead;
        public override bool CanSeek => installer.CanSeek;
        public override bool CanWrite => false;
        public override long Length => length;
        public override long Position
        {
            get => position;
            set
            {
                ArgumentOutOfRangeException.ThrowIfNegative(value);
                position = value;
            }
        }

        public override long Seek(long offset, SeekOrigin origin)
        {
            long target = offset + origin switch
            {
                SeekOrigin.Begin => 0,
                SeekOrigin.Current => position,
                SeekOrigin.End => length,
                _ => throw new ArgumentOutOfRangeException(nameof(origin)),
            };
            return target < 0 ? throw new IOException("A position before the start of the installer is not possible.") : position = target;
        }

        public override int Read(byte[] buffer, int offset, int count) => Read(buffer.AsSpan(offset, count));

        public override int Read(Span<byte> buffer)
        {
            buffer = buffer[..Available(buffer.Length)];
            installer.Position = position;
            return Restored(buffer[..installer.Read(buffer)]);
        }

        public override Task<int> ReadAsync(byte[] buffer, int offset, int count, CancellationToken cancellationToken) =>
            ReadAsync(buffer.AsMemory(offset, count), cancellationToken).AsTask();

        public override async ValueTask<int> ReadAsync(Memory<byte> buffer, CancellationToken cancellationToken = default)
        {
            buffer = buffer[..Available(buffer.Length)];
            installer.Position = position;
            int read = await installer.ReadAsync(buffer, cancellationToken).ConfigureAwait(false);
            return Restored(buffer.Span[..read]);
        }

        public override void Flush() { }
        public override void SetLength(long value) => throw new NotSupportedException();
        public override void Write(byte[] buffer, int offset, int count) => throw new NotSupportedException();

        protected override void Dispose(bool disposing)
        {
            if (disposing) { installer.Dispose(); }
            base.Dispose(disposing);
        }

        private int Available(int count) => (int)Math.Clamp(length - position, 0, count);

        private int Restored(Span<byte> bytes)
        {
            if (signedHeader is { } header)
            {
                Clear(bytes, header + CheckSum, CheckSumBytes);
                Clear(bytes, header + SecurityDirectory, SecurityDirectoryBytes);
            }

            position += bytes.Length;
            return bytes.Length;
        }

        private void Clear(Span<byte> bytes, int field, int size)
        {
            long start = Math.Max(field - position, 0), stop = Math.Min(field + size - position, bytes.Length);
            if (start < stop) { bytes[(int)start..(int)stop].Clear(); }
        }
    }
}
