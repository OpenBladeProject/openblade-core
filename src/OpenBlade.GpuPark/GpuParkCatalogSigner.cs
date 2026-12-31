using System.Formats.Asn1;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;

namespace OpenBlade.GpuPark;

/// <summary>
/// Signs one driver catalog with a key that exists only in this process's memory. Windows installs only
/// signed driver packages. Nobody can sign anything else with this certificate, on this PC or another,
/// because the key is gone as soon as <see cref="Sign"/> returns.
/// </summary>
internal static class GpuParkCatalogSigner
{
    internal const string SubjectName = "CN=OpenBlade parked GPU driver (this PC only)";

    private const string SignedData = "1.2.840.113549.1.7.2";
    private const string CertificateTrustList = "1.3.6.1.4.1.311.10.1";
    private const string Sha256 = "2.16.840.1.101.3.4.2.1";
    private static readonly Asn1Tag ContextZero = new(TagClass.ContextSpecific, 0, isConstructed: true);

    /// <summary>The signed catalog, and the certificate without its key.</summary>
    internal static (byte[] Catalog, X509Certificate2 Certificate) Sign(byte[] unsignedCatalog, DateTimeOffset now)
    {
        using RSA key = RSA.Create(3072);
        var request = new CertificateRequest(SubjectName, key, HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1);
        // It cannot issue other certificates, and it is good for signing code only.
        request.CertificateExtensions.Add(new X509BasicConstraintsExtension(false, false, 0, critical: true));
        request.CertificateExtensions.Add(new X509KeyUsageExtension(X509KeyUsageFlags.DigitalSignature, critical: true));
        request.CertificateExtensions.Add(new X509EnhancedKeyUsageExtension(
            new OidCollection { new Oid("1.3.6.1.5.5.7.3.3") }, critical: true));
        using X509Certificate2 withKey = request.CreateSelfSigned(now.AddDays(-1), now.AddDays(90));
        byte[] signed = AddSignature(unsignedCatalog, withKey, key);
        return (signed, X509CertificateLoader.LoadCertificate(withKey.RawData));
    }

    // SignedCms encodes the catalog's content differently from what Windows verifies, so the PKCS #7 message
    // is written here. The layout follows the catalogs that SignTool produces.
    private static byte[] AddSignature(byte[] catalog, X509Certificate2 certificate, RSA key)
    {
        AsnReader message = new AsnReader(catalog, AsnEncodingRules.BER).ReadSequence();
        if (message.ReadObjectIdentifier() != SignedData) { throw new InvalidDataException("Not a signed message."); }
        AsnReader body = message.ReadSequence(ContextZero).ReadSequence();
        _ = body.ReadInteger();
        _ = body.ReadSetOf();
        ReadOnlyMemory<byte> encapsulated = body.PeekEncodedValue();
        AsnReader content = body.ReadSequence();
        if (content.ReadObjectIdentifier() != CertificateTrustList) { throw new InvalidDataException("Not a catalog."); }
        // PKCS #7 hashes the value without its tag and length.
        byte[] digest = SHA256.HashData(content.ReadSequence(ContextZero).PeekContentBytes().Span);

        var attributes = new AsnWriter(AsnEncodingRules.DER);
        using (attributes.PushSetOf())
        {
            WriteAttribute(attributes, "1.2.840.113549.1.9.3", w => w.WriteObjectIdentifier(CertificateTrustList));
            WriteAttribute(attributes, "1.2.840.113549.1.9.4", w => w.WriteOctetString(digest));
            WriteAttribute(attributes, "1.3.6.1.4.1.311.2.1.12", w => { using (w.PushSequence()) { } });
        }
        // The signature covers the attributes as a SET. In the message they carry a context tag instead.
        byte[] signedAttributes = attributes.Encode();
        byte[] signature = key.SignData(signedAttributes, HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1);
        signedAttributes[0] = 0xA0;

        var writer = new AsnWriter(AsnEncodingRules.DER);
        using (writer.PushSequence())
        {
            writer.WriteObjectIdentifier(SignedData);
            using (writer.PushSequence(ContextZero))
            using (writer.PushSequence())
            {
                writer.WriteInteger(1);
                using (writer.PushSetOf()) { WriteAlgorithm(writer, Sha256); }
                writer.WriteEncodedValue(encapsulated.Span);
                using (writer.PushSetOf(ContextZero)) { writer.WriteEncodedValue(certificate.RawData); }
                using (writer.PushSetOf())
                using (writer.PushSequence())
                {
                    writer.WriteInteger(1);
                    using (writer.PushSequence())
                    {
                        writer.WriteEncodedValue(certificate.IssuerName.RawData);
                        writer.WriteInteger(certificate.SerialNumberBytes.Span);
                    }
                    WriteAlgorithm(writer, Sha256);
                    writer.WriteEncodedValue(signedAttributes);
                    WriteAlgorithm(writer, "1.2.840.113549.1.1.1");
                    writer.WriteOctetString(signature);
                }
            }
        }
        return writer.Encode();
    }

    private static void WriteAlgorithm(AsnWriter writer, string identifier)
    {
        using (writer.PushSequence())
        {
            writer.WriteObjectIdentifier(identifier);
            writer.WriteNull();
        }
    }

    private static void WriteAttribute(AsnWriter writer, string identifier, Action<AsnWriter> writeValue)
    {
        using (writer.PushSequence())
        {
            writer.WriteObjectIdentifier(identifier);
            using (writer.PushSetOf()) { writeValue(writer); }
        }
    }
}
