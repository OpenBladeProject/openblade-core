using System.Buffers.Binary;
using System.Security.Cryptography;
using OpenBlade.NativeCustody;
using OpenBlade.NativePackages;

namespace OpenBlade.NativeInventoryTool;

// Puts a signed release manifest behind a finished installer. It holds no key and does not check the signature: the
// step that signs a release does that. No product build contains this class.
internal static class InstallerTrailerWriter
{
    // An outer Authenticode signature comes after this. It covers the trailer; the other way round, the trailer would
    // break it.
    internal static NativeFile Write(string installer, string manifestFile, string signatureFile, string output)
    {
        byte[] manifest = ReadSmall(manifestFile, OpenBladeReleaseManifestCodec.MaximumManifestBytes);
        byte[] signature = ReadSmall(signatureFile, OpenBladeSignedReleaseVerifier.P1363SignatureBytes);
        if (signature.Length != OpenBladeSignedReleaseVerifier.P1363SignatureBytes)
        {
            throw new InvalidDataException($"{Path.GetFileName(signatureFile)} must have exactly {OpenBladeSignedReleaseVerifier.P1363SignatureBytes} bytes.");
        }

        var release = OpenBladeReleaseManifestCodec.ParseCanonical(manifest, NativeTrustDomain.Release);
        using FileStream bundle = new(installer, FileMode.Open, FileAccess.Read, FileShare.Read);
        RequireBareBundle(bundle);
        if (bundle.Length != release.InstallerSize || Digest(bundle) != release.InstallerSha256)
        {
            throw new InvalidDataException("The manifest describes another installer.");
        }

        byte[] footer = new byte[InstallerTrailer.FooterBytes];
        BinaryPrimitives.WriteInt64LittleEndian(footer, bundle.Length);
        BinaryPrimitives.WriteInt32LittleEndian(footer.AsSpan(8), manifest.Length);
        BinaryPrimitives.WriteInt32LittleEndian(footer.AsSpan(12), InstallerTrailer.FormatVersion);
        InstallerTrailer.Magic.CopyTo(footer.AsSpan(16));

        // Only a complete file that reads back gets the name of the output. A process that is stopped halfway leaves
        // the temporary name. Until the move nobody else can write to the file.
        string temporary = $"{output}.{Guid.NewGuid():N}.tmp";
        using FileStream result = new(temporary, FileMode.CreateNew, FileAccess.ReadWrite, FileShare.Delete);
        try
        {
            bundle.Position = 0;
            bundle.CopyTo(result);
            result.Write(manifest);
            result.Write(signature);
            result.Write(footer);
            result.Flush(flushToDisk: true);
            RequireReadBack(result, release.InstallerSha256, manifest, signature);
            NativeFile written = new(Path.GetFileName(output), result.Length, Digest(result));
            File.Move(temporary, output, overwrite: false);
            return written;
        }
        catch
        {
            result.Dispose();
            File.Delete(temporary);
            throw;
        }
    }

    // A second trailer or a signature of the whole file would be behind the bundle. The outer signature sets the
    // header's checksum later, and the reader can only undo that when it was zero, as WiX leaves it.
    private static void RequireBareBundle(FileStream bundle)
    {
        var parts = WindowsNativeInventoryBurnExtractor.ReadParts(bundle, bundle.Length);
        if (parts.End != bundle.Length || parts.Pe.CheckSum != 0
            || parts.Pe.CertificateTableDirectory is not { RelativeVirtualAddress: 0, Size: 0 })
        {
            throw new InvalidDataException("The installer must be a bundle with nothing behind it and no signature of the whole file.");
        }
    }

    private static void RequireReadBack(FileStream result, string sha256, byte[] manifest, byte[] signature)
    {
        InstallerTrailer? trailer = InstallerTrailer.Read(result, CancellationToken.None);
        if (trailer is null || Digest(trailer.Bundle) != sha256
            || !trailer.Manifest.AsSpan().SequenceEqual(manifest) || !trailer.Signature.AsSpan().SequenceEqual(signature))
        {
            throw new InvalidDataException("The written installer does not read back as it was written.");
        }
    }

    private static byte[] ReadSmall(string path, int maximum)
    {
        using FileStream file = new(path, FileMode.Open, FileAccess.Read, FileShare.Read);
        if (file.Length is <= 0 || file.Length > maximum)
        {
            throw new InvalidDataException($"{Path.GetFileName(path)} must have between 1 and {maximum} bytes.");
        }

        byte[] bytes = new byte[file.Length];
        file.ReadExactly(bytes);
        return bytes;
    }

    private static string Digest(Stream stream)
    {
        stream.Position = 0;
        return Convert.ToHexStringLower(SHA256.HashData(stream));
    }
}
