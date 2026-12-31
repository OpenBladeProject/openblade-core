using System.Formats.Asn1;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Security.Principal;
using System.Text;
using System.Xml.Linq;
using OpenBlade.Platform;

namespace OpenBlade.GpuPark.Tests;

public sealed class GpuParkPartsTests
{
    [Fact]
    public void Certificate_CanOnlySignCodeAndComesWithoutItsKey()
    {
        (byte[] catalog, X509Certificate2 certificate) =
            GpuParkCatalogSigner.Sign(CreateUnsignedCatalog(), DateTimeOffset.UtcNow);
        using (certificate)
        {
            Assert.False(certificate.HasPrivateKey);
            Assert.False(certificate.Extensions.OfType<X509BasicConstraintsExtension>().Single().CertificateAuthority);
            Assert.Equal(X509KeyUsageFlags.DigitalSignature,
                certificate.Extensions.OfType<X509KeyUsageExtension>().Single().KeyUsages);
            Assert.Equal("1.3.6.1.5.5.7.3.3", Assert.Single(certificate.Extensions
                .OfType<X509EnhancedKeyUsageExtension>().Single().EnhancedKeyUsages.Cast<Oid>()).Value);
            Assert.True(certificate.NotAfter < DateTime.Now.AddDays(91));
            Assert.True(catalog.AsSpan().IndexOf(certificate.RawData) > 0);
        }
    }

    [Fact]
    public void Signature_CoversTheUnchangedCatalogContent()
    {
        byte[] unsigned = CreateUnsignedCatalog();
        (byte[] signed, X509Certificate2 certificate) = GpuParkCatalogSigner.Sign(unsigned, DateTimeOffset.UtcNow);
        using (certificate)
        {
            AsnReader body = OpenBody(signed);
            Assert.Equal(1, body.ReadInteger());
            _ = body.ReadSetOf();
            AsnReader original = OpenBody(unsigned);
            _ = original.ReadInteger();
            _ = original.ReadSetOf();
            Assert.Equal(original.PeekEncodedValue().ToArray(), body.ReadEncodedValue().ToArray());

            _ = body.ReadEncodedValue(); // certificates
            AsnReader signer = body.ReadSetOf().ReadSequence();
            _ = signer.ReadInteger();
            _ = signer.ReadEncodedValue();
            _ = signer.ReadEncodedValue();
            byte[] attributes = signer.ReadEncodedValue().ToArray();
            _ = signer.ReadEncodedValue();
            byte[] signature = signer.ReadOctetString();
            attributes[0] = 0x31;
            using RSA key = certificate.GetRSAPublicKey()!;
            Assert.True(key.VerifyData(attributes, signature, HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1));
            Assert.True(attributes.AsSpan().IndexOf(SHA256.HashData([0x0C, 7, .. Encoding.ASCII.GetBytes("catalog")])) > 0);
        }
    }

    [Fact]
    public void Signer_RejectsSomethingElse()
    {
        Assert.ThrowsAny<Exception>(() => GpuParkCatalogSigner.Sign([1, 2, 3], DateTimeOffset.UtcNow));
    }

    private static AsnReader OpenBody(byte[] message)
    {
        AsnReader outer = new AsnReader(message, AsnEncodingRules.BER).ReadSequence();
        _ = outer.ReadObjectIdentifier();
        return outer.ReadSequence(new Asn1Tag(TagClass.ContextSpecific, 0, true)).ReadSequence();
    }

    // The shape of what Inf2Cat writes: a signed message without a signature.
    private static byte[] CreateUnsignedCatalog()
    {
        var context = new Asn1Tag(TagClass.ContextSpecific, 0, true);
        var writer = new AsnWriter(AsnEncodingRules.DER);
        using (writer.PushSequence())
        {
            writer.WriteObjectIdentifier("1.2.840.113549.1.7.2");
            using (writer.PushSequence(context))
            using (writer.PushSequence())
            {
                writer.WriteInteger(1);
                using (writer.PushSetOf()) { }
                using (writer.PushSequence())
                {
                    writer.WriteObjectIdentifier("1.3.6.1.4.1.311.10.1");
                    using (writer.PushSequence(context))
                    using (writer.PushSequence()) { writer.WriteEncodedValue([0x0C, 7, .. Encoding.ASCII.GetBytes("catalog")]); }
                }
                using (writer.PushSetOf()) { }
            }
        }
        return writer.Encode();
    }

    [Theory]
    // The GPU slept before: parking may not use more.
    [InlineData(8, 1, true, 1.0, 8.5, 1.0, true, "Works")]
    [InlineData(8, 1, true, 1.0, 20, 1.0, true, "NoSaving")]
    [InlineData(8, 4, true, 1.0, 8, 1.0, true, "Unclear")]
    // Something kept it awake: parking must use clearly less.
    [InlineData(20, 1, false, 0.0, 8, 1.0, true, "Works")]
    [InlineData(20, 1, false, 0.0, 19, 1.0, true, "NoSaving")]
    [InlineData(20, 5, false, 0.0, 13, 1.0, true, "Unclear")]
    // The slot tells whether the power was really off.
    [InlineData(20, 1, false, 0.0, 8, 0.0, false, "NoSaving")]
    [InlineData(20, 1, false, 0.0, 8, 0.5, true, "Unclear")]
    public void Verdict_NeedsAClearDifference(double normalWatts, double noise, bool slept, double normalSlot,
        double parkedWatts, double parkedSlot, bool slotSlept, string expected) =>
        Assert.Equal(expected, GpuParkMeasurement.Judge(
            new GpuParkReading(normalWatts, noise, slept, slept, normalSlot),
            new GpuParkReading(parkedWatts, 1, true, slotSlept, parkedSlot)).ToString());

    [Fact]
    public void Measurement_AveragesTheEnergyBetweenReportsAndStartsOverWhenTheGpuWakes()
    {
        var measurement = new GpuParkMeasurement(requireGpuAsleep: true);
        GpuParkReading? reading = null;
        int second = 0;
        for (; reading is null; second++)
        {
            // The battery reports every five seconds, 7.2 W all along.
            double energy = 50_000 - (second / 5 * 5 * 2.0);
            reading = measurement.Add(new(TimeSpan.FromSeconds(second), energy, true, second != 30, true));
        }
        Assert.InRange(second, 100, 120);
        Assert.Equal(7.2, reading.Watts, 3);
        Assert.Equal(0, reading.Noise, 3);
        Assert.Equal(1, reading.SlotShare);
    }

    [Fact]
    public void Measurement_GivesUpOnTheChargerOrAGpuThatKeepsWaking()
    {
        Assert.Throws<GpuParkMeasurementException>(() => new GpuParkMeasurement(false).Add(new(default, 1, false, true, true)));
        var measurement = new GpuParkMeasurement(requireGpuAsleep: true);
        Assert.Throws<GpuParkMeasurementException>(() =>
        {
            for (int second = 0; second < 300; second++)
            {
                measurement.Add(new(TimeSpan.FromSeconds(second), 50_000 - second, true, false, true));
            }
        });
    }

    [Theory]
    [InlineData(true, new[] { "TimeTrigger", "BootTrigger", "LogonTrigger" })]
    [InlineData(false, new[] { "BootTrigger" })]
    public void RestoreTask_RunsAsTheSystemAtStartup(bool whileChanging, string[] triggers)
    {
        XElement task = XDocument.Parse(GpuParkRestoreTask.BuildXml(
            @"C:\Program Files\OpenBlade\OpenBlade.GpuPark.exe", "--restore-from-task", whileChanging,
            new DateTimeOffset(2027, 1, 1, 12, 0, 0, TimeSpan.Zero))).Root!;
        XNamespace ns = task.Name.Namespace;

        Assert.Equal(triggers, task.Element(ns + "Triggers")!.Elements().Select(element => element.Name.LocalName));
        Assert.Equal("S-1-5-18", task.Descendants(ns + "UserId").Single().Value);
        Assert.Equal("false", task.Descendants(ns + "DisallowStartIfOnBatteries").Single().Value);
        if (whileChanging) { Assert.StartsWith("2027-01-01T12:10:00", task.Descendants(ns + "StartBoundary").Single().Value); }
    }

    [Fact]
    public void Records_RejectAFolderThatUsersCanWriteTo()
    {
        var security = new DirectorySecurity();
        security.SetSecurityDescriptorSddlForm("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
        WindowsGpuParkPlatform.RequireAdministratorsOnly(security);
        security.SetSecurityDescriptorSddlForm("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;;0x1200a9;;;BU)");
        Assert.Throws<UnauthorizedAccessException>(() => WindowsGpuParkPlatform.RequireAdministratorsOnly(security));
        security.SetSecurityDescriptorSddlForm("O:BUD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
        Assert.Throws<UnauthorizedAccessException>(() => WindowsGpuParkPlatform.RequireAdministratorsOnly(security));
    }

    [Theory]
    [InlineData("Razer", "Blade 16 - RZ09-0581", true)]
    [InlineData("Razer", "Blade 16 - RZ09-0528", false)]
    [InlineData("Other", "Blade 16 - RZ09-0581", false)]
    [InlineData(null, null, false)]
    public void OnlyTheReviewedModelIsSupported(string? manufacturer, string? product, bool expected) =>
        Assert.Equal(expected, GpuParkModels.IsSupported(manufacturer, product));
}
