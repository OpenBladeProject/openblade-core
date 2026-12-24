using System.Buffers.Binary;
using System.Runtime.Versioning;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using TestRelease = OpenBlade.Deployment.Tests.OpenBladeSignedReleaseVerifierTests.TestRelease;

namespace OpenBlade.Deployment.Tests;

// Trial only: a signed manifest behind a finished installer. It reads the bundle into memory, which a product reader must not.
// Layout: bundle, manifest, 64-byte signature, 32-byte footer (bundle length 8, manifest length 4, version 4, magic 16).
// The magic ends in a byte that is not zero, so the zeros that align a later certificate table can be told apart.
internal static class InstallerTrailer
{
    internal const int FooterSize = 32;
    private const int SignatureSize = OpenBladeSignedReleaseVerifier.P1363SignatureBytes;
    internal static ReadOnlySpan<byte> Magic => "OPENBLADE-REL\r\n\x1a"u8;

    internal static byte[] Append(byte[] bundle, byte[] manifest, byte[] signature)
    {
        byte[] footer = new byte[FooterSize];
        BinaryPrimitives.WriteInt64LittleEndian(footer, bundle.LongLength);
        BinaryPrimitives.WriteInt32LittleEndian(footer.AsSpan(8), manifest.Length);
        BinaryPrimitives.WriteInt32LittleEndian(footer.AsSpan(12), 1);
        Magic.CopyTo(footer.AsSpan(16));
        return [.. bundle, .. manifest, .. signature, .. footer];
    }

    // Reads a few headers, one manifest and one signature before the key decides; the bundle is hashed last.
    internal static async Task<byte[]> SplitAsync(Stream file, OpenBladeReleaseTrustPolicy policy)
    {
        int? header = OuterSignature(file, out long end);
        if (end <= FooterSize) { throw new InvalidDataException("missing"); }
        byte[] footer = Read(file, end - FooterSize, FooterSize);
        if (!footer.AsSpan(16).SequenceEqual(Magic)) { throw new InvalidDataException("missing"); }
        long bundle = BinaryPrimitives.ReadInt64LittleEndian(footer);
        int manifest = BinaryPrimitives.ReadInt32LittleEndian(footer.AsSpan(8));
        if (BinaryPrimitives.ReadInt32LittleEndian(footer.AsSpan(12)) != 1
            || manifest is <= 0 or > OpenBladeReleaseManifestCodec.MaximumManifestBytes
            || bundle is <= 0 or > OpenBladeReleaseManifestCodec.MaximumInstallerBytes
            || bundle + manifest + SignatureSize + FooterSize != end)
        {
            throw new InvalidDataException("shape");
        }

        var release = OpenBladeSignedReleaseVerifier.Verify(Read(file, bundle, manifest),
            Read(file, bundle + manifest, SignatureSize), policy);
        byte[] original = Read(file, 0, checked((int)bundle));
        if (header is { } optional)
        {
            // WiX leaves both fields zero when it reattaches the containers. The signed hash decides whether that was so.
            original.AsSpan(optional + 64, 4).Clear();
            original.AsSpan(optional + 144, 8).Clear();
        }

        using var stream = new MemoryStream(original, writable: false);
        await OpenBladeSignedReleaseVerifier.VerifyInstallerAsync(stream, release);
        return original;
    }

    // An Authenticode signature added after the trailer: it ends the file, and the trailer ends before its alignment zeros.
    private static int? OuterSignature(Stream file, out long end)
    {
        end = file.Length;
        if (end < 64) { return null; }
        long optional = (long)BinaryPrimitives.ReadInt32LittleEndian(Read(file, 60, 4)) + 24;
        if (optional < 88 || optional > end - 152) { return null; }
        byte[] fields = Read(file, optional, 152);
        long table = BinaryPrimitives.ReadUInt32LittleEndian(fields.AsSpan(144));
        if (BinaryPrimitives.ReadUInt16LittleEndian(fields) != 0x20B || table < optional + 152
            || table + BinaryPrimitives.ReadUInt32LittleEndian(fields.AsSpan(148)) != end)
        {
            return null;
        }

        end = table - 8 + Read(file, table - 8, 8).AsSpan().TrimEnd((byte)0).Length;
        return (int)optional;
    }

    private static byte[] Read(Stream file, long offset, int count)
    {
        byte[] bytes = new byte[count];
        file.Position = offset;
        file.ReadExactly(bytes);
        return bytes;
    }
}

[SupportedOSPlatform("windows")]
public sealed class InstallerTrailerTrial
{
    // A real WiX 7.0.0 bundle when the variable names one, else the synthetic authored bundle.
    private static byte[] Bundle() => Environment.GetEnvironmentVariable("OPENBLADE_TRAILER_BUNDLE") is { Length: > 0 } path
        ? File.ReadAllBytes(path) : Synthetic();

    private static byte[] Synthetic() => WindowsNativeInventoryBurnExtractorTests.ManagedOnlyBundle(Managed);

    private static readonly Dictionary<string, byte[]> Managed = new()
    {
        ["OpenBlade.Service.dll"] = [2],
        ["OpenBlade.Service.deps.json"] = [3],
        ["OpenBlade.Service.runtimeconfig.json"] = [4],
    };

    private static byte[] With(TestRelease release) =>
        InstallerTrailer.Append(release.InstallerBytes, release.ManifestBytes, release.SignatureBytes);

    private static OpenBladeReleaseTrustPolicy Policy(string publicKey) => new(true,
        [new(OpenBladeSignedReleaseVerifier.ComputeSigningKeyId(Convert.FromBase64String(publicKey)), publicKey)]);

    private static async Task<byte[]> Split(byte[] file, TestRelease release)
    {
        using var stream = new MemoryStream(file, writable: false);
        return await InstallerTrailer.SplitAsync(stream, release.Policy);
    }

    private static async Task<string> Outcome(byte[] file, TestRelease release)
    {
        try
        {
            await Split(file, release);
            return "ok";
        }
        catch (InvalidDataException e) { return e.Message; }
        catch (OpenBladeReleaseVerificationException e) { return e.Failure.ToString(); }
    }

    [Fact]
    public async Task TheSplitGivesTheOriginalBundleBack()
    {
        byte[] bundle = Bundle();
        using var release = TestRelease.CreateWithInstallerBytes(bundle);
        byte[] split = await Split(With(release), release);
        Assert.Equal(bundle, split);
        Assert.Equal(release.InstallerSha256, Convert.ToHexStringLower(SHA256.HashData(split)));
    }

    [Fact]
    public async Task EveryDamagedTrailerIsRefused()
    {
        byte[] bundle = Bundle();
        using var release = TestRelease.CreateWithInstallerBytes(bundle);
        using var other = TestRelease.CreateWithInstallerBytes(bundle);
        using var sibling = release.SignSiblingInstaller([.. bundle, 0]);
        byte[] good = With(release);
        int trailer = good.Length - bundle.Length;
        byte[] Changed(int offset) { byte[] copy = [.. good]; copy[offset] ^= 1; return copy; }

        Assert.Equal("ok", await Outcome(good, release));
        Assert.Equal("missing", await Outcome(bundle, release));
        Assert.Equal("missing", await Outcome([], release));
        for (int cut = 1; cut <= trailer; cut++) { Assert.Equal("missing", await Outcome(good[..^cut], release)); }
        Assert.Equal("missing", await Outcome([.. good, 0], release));
        Assert.Equal("shape", await Outcome([.. bundle[..^1], .. good[^trailer..]], release));
        for (int at = bundle.Length; at < good.Length; at++) { Assert.NotEqual("ok", await Outcome(Changed(at), release)); }
        foreach (int at in new[] { 100, bundle.Length / 2, bundle.Length - 1 })
        {
            Assert.Equal("InstallerHashMismatch", await Outcome(Changed(at), release));
        }

        // Twice: the last copy does not fit the length, or it names the inner file, which the manifest does not.
        Assert.Equal("shape", await Outcome([.. good, .. good[^trailer..]], release));
        Assert.Equal("InstallerSizeMismatch", await Outcome(
            InstallerTrailer.Append(good, release.ManifestBytes, release.SignatureBytes), release));
        Assert.Equal("shape", await Outcome(InstallerTrailer.Append(bundle, new byte[4097], release.SignatureBytes), release));
        Assert.Equal("shape", await Outcome(InstallerTrailer.Append(bundle, release.ManifestBytes, new byte[65]), release));
        Assert.Equal("UnknownSigningKey", await Outcome(With(other), release));
        Assert.Equal("InstallerSizeMismatch", await Outcome(
            InstallerTrailer.Append(bundle, sibling.ManifestBytes, sibling.SignatureBytes), release));
    }

    [Fact]
    public async Task ABundleWhoseOwnBytesLookLikeATrailerStillWorks()
    {
        using var inner = TestRelease.CreateWithInstallerBytes(Bundle());
        byte[] lookalike = With(inner);
        using var release = inner.SignSiblingInstaller(lookalike);
        Assert.Equal(lookalike, await Split(With(release), release));

        // Bytes that only resemble a trailer never pass for one.
        Assert.NotEqual("ok", await Outcome(InstallerTrailer.Append(Bundle(), new byte[200], new byte[64]), release));
    }

    // The order that works: the trailer first, then the outer signature. It changes the checksum and the security
    // directory, aligns the file with zeros and appends its table.
    [Fact]
    public async Task AnOuterSignatureAfterTheTrailerIsUndone()
    {
        byte[] bundle = Synthetic();
        using var release = TestRelease.CreateWithInstallerBytes(bundle);
        byte[] signed = Sign(With(release));
        Assert.Equal(bundle, await Split(signed, release));

        byte[] changed = [.. signed];
        changed[bundle.Length / 2] ^= 1;
        Assert.Equal("InstallerHashMismatch", await Outcome(changed, release));
        Assert.Equal("missing", await Outcome([.. signed, 0], release));
        Assert.Equal("missing", await Outcome(Sign(bundle), release));

        static byte[] Sign(byte[] file)
        {
            byte[] table = new byte[16];
            Array.Fill(table, (byte)7);
            byte[] signed = [.. file, .. new byte[-file.Length & 7], .. table];
            int optional = BinaryPrimitives.ReadInt32LittleEndian(signed.AsSpan(60)) + 24;
            BinaryPrimitives.WriteUInt32LittleEndian(signed.AsSpan(optional + 64), 0x12345678);
            BinaryPrimitives.WriteInt32LittleEndian(signed.AsSpan(optional + 144), signed.Length - table.Length);
            BinaryPrimitives.WriteInt32LittleEndian(signed.AsSpan(optional + 148), table.Length);
            return signed;
        }
    }

    [Fact]
    public void TheStaticReaderRefusesTheTrailerAndTakesTheSplitBundle()
    {
        byte[] bundle = Synthetic();
        using var release = TestRelease.CreateWithInstallerBytes(bundle);
        Assert.Contains("do not exactly cover",
            Assert.Throws<InvalidDataException>(() => Read(With(release))).Message, StringComparison.Ordinal);
        Assert.Equal(Read(bundle), Read(With(release)[..bundle.Length]));

        static int Read(byte[] file)
        {
            using var stream = new MemoryStream(file, writable: false);
            return WindowsNativeInventoryBurnExtractor.ReadManagedDeclarations(stream, "65535.1.2.3", default).Length;
        }
    }

    // For the wix and signtool steps on real bundles in a private folder: a throwaway certificate, which no store
    // receives, and *.src.exe with a trailer. A second run reads back each *.signed.exe with its recorded release.
    [Fact]
    public async Task FilesForTheSigningSteps()
    {
        if (Environment.GetEnvironmentVariable("OPENBLADE_TRAILER_OUT") is not { Length: > 0 } folder) { return; }
        string pfx = Path.Combine(folder, "throwaway.pfx");
        if (!File.Exists(pfx))
        {
            using var key = RSA.Create(2048);
            var request = new CertificateRequest("CN=Throwaway trailer trial", key, HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1);
            request.CertificateExtensions.Add(new X509EnhancedKeyUsageExtension([new("1.3.6.1.5.5.7.3.3")], false));
            using var certificate = request.CreateSelfSigned(DateTimeOffset.UtcNow.AddHours(-1), DateTimeOffset.UtcNow.AddHours(6));
            File.WriteAllBytes(pfx, certificate.Export(X509ContentType.Pfx));
        }

        foreach (string source in Directory.GetFiles(folder, "*.src.exe"))
        {
            string trailer = source.Replace(".src.exe", ".trailer.exe", StringComparison.Ordinal), policy = source + ".key";
            if (!File.Exists(trailer))
            {
                using var release = TestRelease.CreateWithInstallerBytes(File.ReadAllBytes(source));
                File.WriteAllBytes(trailer, With(release));
                File.WriteAllText(policy, release.Policy.TrustedKeys[0].SubjectPublicKeyInfoBase64);
            }

            string signed = source.Replace(".src.exe", ".signed.exe", StringComparison.Ordinal);
            if (File.Exists(signed))
            {
                using var stream = File.OpenRead(signed);
                Assert.Equal(File.ReadAllBytes(source), await InstallerTrailer.SplitAsync(stream, Policy(File.ReadAllText(policy))));
            }
        }
    }
}
