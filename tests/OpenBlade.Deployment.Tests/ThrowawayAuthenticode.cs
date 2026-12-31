using System.Buffers.Binary;
using System.Formats.Asn1;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;

namespace OpenBlade.Deployment.Tests;

// Signs PE bytes the way signtool does, with a certificate that exists only in this object: no file, no certificate
// store and no trust. .NET signs CMS messages only with another package, so the few structures are written here.
internal sealed class ThrowawayAuthenticode : IDisposable
{
    private const string Sha256 = "2.16.840.1.101.3.4.2.1", Rsa = "1.2.840.113549.1.1.1", SignedData = "1.2.840.113549.1.7.2";
    private const string ContentType = "1.2.840.113549.1.9.3", MessageDigest = "1.2.840.113549.1.9.4";
    private const string IndirectData = "1.3.6.1.4.1.311.2.1.4", PeImageData = "1.3.6.1.4.1.311.2.1.15";
    internal const int CheckSum = 64, SecurityDirectory = 144;
    private const int BurnSection = 512;

    private readonly RSA key = RSA.Create(2048);
    private readonly X509Certificate2 certificate;

    internal ThrowawayAuthenticode()
    {
        var request = new CertificateRequest("CN=Throwaway installer test", key, HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1);
        request.CertificateExtensions.Add(new X509EnhancedKeyUsageExtension([new("1.3.6.1.5.5.7.3.3")], critical: false));
        certificate = request.CreateSelfSigned(DateTimeOffset.UtcNow.AddHours(-1), DateTimeOffset.UtcNow.AddHours(1));
    }

    public void Dispose() { certificate.Dispose(); key.Dispose(); }

    internal static int OptionalHeader(byte[] file) => BinaryPrimitives.ReadInt32LittleEndian(file.AsSpan(60)) + 24;

    // Zeros up to a multiple of eight, the table at the end, and the two header fields that name it and change with it.
    internal byte[] Sign(byte[] file)
    {
        byte[] padded = [.. file, .. new byte[-file.Length & 7]];
        int header = OptionalHeader(padded);
        using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        hash.AppendData(padded.AsSpan(0, header + CheckSum));
        hash.AppendData(padded.AsSpan((header + CheckSum + 4)..(header + SecurityDirectory)));
        hash.AppendData(padded.AsSpan(header + SecurityDirectory + 8));
        byte[] message = Message(hash.GetHashAndReset());

        byte[] table = new byte[(8 + message.Length + 7) & ~7];
        BinaryPrimitives.WriteInt32LittleEndian(table, table.Length);
        BinaryPrimitives.WriteUInt16LittleEndian(table.AsSpan(4), 0x0200);
        BinaryPrimitives.WriteUInt16LittleEndian(table.AsSpan(6), 0x0002);
        message.CopyTo(table, 8);

        // Windows does not compare the checksum of a program, so any value that is not zero stands for it.
        BinaryPrimitives.WriteUInt32LittleEndian(padded.AsSpan(header + CheckSum), 0x12345678);
        BinaryPrimitives.WriteInt32LittleEndian(padded.AsSpan(header + SecurityDirectory), padded.Length);
        BinaryPrimitives.WriteInt32LittleEndian(padded.AsSpan(header + SecurityDirectory + 4), table.Length);
        return [.. padded, .. table];
    }

    // `wix burn detach`, a signature of the engine, and `wix burn reattach`: the two fields move to Burn's own section.
    internal byte[] SignEngine(byte[] bundle)
    {
        int engineEnd = WindowsNativeInventoryBurnExtractor.ReadParts(new MemoryStream(bundle), bundle.Length).UxEnd;
        byte[] engine = Sign(bundle[..engineEnd]);
        int header = OptionalHeader(engine);
        engine.AsSpan(header + CheckSum, 4).CopyTo(engine.AsSpan(BurnSection + 28));
        engine.AsSpan(header + SecurityDirectory, 8).CopyTo(engine.AsSpan(BurnSection + 32));
        engine.AsSpan(header + CheckSum, 4).Clear();
        engine.AsSpan(header + SecurityDirectory, 8).Clear();
        return [.. engine, .. bundle.AsSpan(engineEnd)];
    }

    private byte[] Message(byte[] digest)
    {
        var data = new AsnWriter(AsnEncodingRules.DER);
        using (data.PushSequence())
        {
            using (data.PushSequence())
            {
                data.WriteObjectIdentifier(PeImageData);
                data.WriteEncodedValue(Convert.FromHexString("3009030100A004A2028000"));
            }

            using (data.PushSequence())
            {
                Algorithm(data, Sha256);
                data.WriteOctetString(digest);
            }
        }

        byte[] content = data.Encode();
        AsnDecoder.ReadSequence(content, AsnEncodingRules.DER, out int offset, out int length, out _);
        byte[] contentDigest = SHA256.HashData(content.AsSpan(offset, length));

        void Attributes(AsnWriter writer, Asn1Tag? tag)
        {
            using (writer.PushSetOf(tag))
            {
                using (writer.PushSequence())
                {
                    writer.WriteObjectIdentifier(ContentType);
                    using (writer.PushSetOf()) { writer.WriteObjectIdentifier(IndirectData); }
                }

                using (writer.PushSequence())
                {
                    writer.WriteObjectIdentifier(MessageDigest);
                    using (writer.PushSetOf()) { writer.WriteOctetString(contentDigest); }
                }
            }
        }

        var attributes = new AsnWriter(AsnEncodingRules.DER);
        Attributes(attributes, null);
        byte[] signature = key.SignData(attributes.Encode(), HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1);

        Asn1Tag context = new(TagClass.ContextSpecific, 0, isConstructed: true);
        var message = new AsnWriter(AsnEncodingRules.DER);
        using (message.PushSequence())
        {
            message.WriteObjectIdentifier(SignedData);
            using (message.PushSequence(context))
            using (message.PushSequence())
            {
                message.WriteInteger(1);
                using (message.PushSetOf()) { Algorithm(message, Sha256); }
                using (message.PushSequence())
                {
                    message.WriteObjectIdentifier(IndirectData);
                    using (message.PushSequence(context)) { message.WriteEncodedValue(content); }
                }

                using (message.PushSetOf(context)) { message.WriteEncodedValue(certificate.RawData); }
                using (message.PushSetOf())
                using (message.PushSequence())
                {
                    message.WriteInteger(1);
                    using (message.PushSequence())
                    {
                        message.WriteEncodedValue(certificate.IssuerName.RawData);
                        message.WriteInteger(certificate.SerialNumberBytes.Span);
                    }

                    Algorithm(message, Sha256);
                    Attributes(message, context);
                    Algorithm(message, Rsa);
                    message.WriteOctetString(signature);
                }
            }
        }

        return message.Encode();
    }

    private static void Algorithm(AsnWriter writer, string oid)
    {
        using (writer.PushSequence())
        {
            writer.WriteObjectIdentifier(oid);
            writer.WriteNull();
        }
    }
}
