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
    [InlineData(nameof(GpuParkRestoreTrigger.Changing), new[] { "TimeTrigger", "BootTrigger", "LogonTrigger" })]
    [InlineData(nameof(GpuParkRestoreTrigger.Unfinished), new[] { "BootTrigger", "LogonTrigger" })]
    [InlineData(nameof(GpuParkRestoreTrigger.Restart), new[] { "BootTrigger" })]
    public void RestoreTask_RunsAsTheSystemAtStartup(string trigger, string[] triggers)
    {
        XElement task = XDocument.Parse(GpuParkRestoreTask.BuildXml(
            @"C:\Program Files\OpenBlade\OpenBlade.GpuPark.exe", "--restore-from-task", Enum.Parse<GpuParkRestoreTrigger>(trigger),
            new DateTimeOffset(2027, 1, 1, 12, 0, 0, TimeSpan.Zero))).Root!;
        XNamespace ns = task.Name.Namespace;

        Assert.Equal(triggers, task.Element(ns + "Triggers")!.Elements().Select(element => element.Name.LocalName));
        Assert.Equal("S-1-5-18", task.Descendants(ns + "UserId").Single().Value);
        Assert.Equal("false", task.Descendants(ns + "DisallowStartIfOnBatteries").Single().Value);
        if (triggers.Contains("TimeTrigger")) { Assert.StartsWith("2027-01-01T12:10:00", task.Descendants(ns + "StartBoundary").Single().Value); }
    }

    [Fact]
    public void Records_RejectAFolderThatUsersCanWriteTo()
    {
        var security = new DirectorySecurity();
        security.SetSecurityDescriptorSddlForm("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
        Assert.False(WindowsGpuParkPlatform.LetsOthersWrite(security));
        // What Explorer adds for a person who opens the folder.
        security.SetSecurityDescriptorSddlForm("O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;0x1200a9;;;BU)(A;OICIIO;GRGX;;;BU)");
        Assert.False(WindowsGpuParkPlatform.LetsOthersWrite(security));
        foreach (string rights in (string[])["FA", "FW", "GW", "GA", "SD", "WD", "WO", "DC", "0x2", "0x4"])
        {
            security.SetSecurityDescriptorSddlForm($"O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICIIO;{rights};;;BU)");
            Assert.True(WindowsGpuParkPlatform.LetsOthersWrite(security), rights);
        }
    }

    [Fact]
    public void Records_InAFolderOfAPersonAreNotTrusted()
    {
        // The temporary folder belongs to whoever runs the tests and lets that person write.
        string folder = Directory.CreateTempSubdirectory("openblade-gpu-park-").FullName;
        try { Assert.False(WindowsGpuParkPlatform.AreRecordsProtected(folder)); }
        finally { Directory.Delete(folder); }
        Assert.False(WindowsGpuParkPlatform.AreRecordsProtected(folder));
    }

    [Fact]
    public void Records_AreClearedByNameOnly()
    {
        string folder = Directory.CreateTempSubdirectory("openblade-gpu-park-").FullName;
        try
        {
            foreach (string name in GpuParkStore.FileNames) { File.WriteAllText(Path.Combine(folder, name), "{}"); }
            Directory.CreateDirectory(Path.Combine(folder, "other"));
            File.WriteAllText(Path.Combine(folder, "other", "journal.json"), "{}");
            WindowsGpuParkPlatform.ClearRecords(folder);
            Assert.Equal([Path.Combine(folder, "other", "journal.json")],
                Directory.GetFiles(folder, "*", SearchOption.AllDirectories));

            // A record that stays could be trusted later, so that is an error.
            string trial = Path.Combine(folder, "trial.json");
            File.WriteAllText(trial, "{}");
            File.SetAttributes(trial, FileAttributes.ReadOnly);
            Assert.Throws<UnauthorizedAccessException>(() => WindowsGpuParkPlatform.ClearRecords(folder));
            File.SetAttributes(trial, FileAttributes.Normal);
        }
        finally { Directory.Delete(folder, recursive: true); }
    }

    [Fact]
    public void Records_CannotBeReplacedWhileTheyArePinned()
    {
        string root = Directory.CreateTempSubdirectory("openblade-gpu-park-").FullName;
        try
        {
            string folder = Directory.CreateDirectory(Path.Combine(root, "GpuPark")).FullName;
            using (WindowsGpuParkPlatform.Pin(folder))
            {
                Assert.ThrowsAny<IOException>(() => Directory.Move(folder, folder + "2"));
                Assert.ThrowsAny<IOException>(() => Directory.Delete(folder));
                // The folder still works as usual.
                File.WriteAllText(Path.Combine(folder, "journal.json"), "{}");
                WindowsGpuParkPlatform.ClearRecords(folder);
            }
            Directory.Move(folder, folder + "2");
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [Theory]
    [InlineData(0, 300, true)] // on until just before the waker ends
    [InlineData(0, 100, false)] // on earlier, and asleep again
    [InlineData(2000, 2100, false)] // never on in time
    public void WaitUntilAwake_NeedsAGpuThatIsOnNow(int onFrom, int onUntil, bool expected)
    {
        TimeSpan now = TimeSpan.Zero;
        bool awake = WindowsGpuParkPlatform.WaitUntilAwake(
            () => now.TotalMilliseconds >= onFrom && now.TotalMilliseconds < onUntil ? 0 : 3,
            () => now.TotalMilliseconds >= 700, () => now, duration => now += duration);

        Assert.Equal(expected, awake);
    }

    [Fact]
    public void WaitUntilAwake_GivesUpOnAWakerThatNeverEnds()
    {
        TimeSpan now = TimeSpan.Zero;
        Assert.False(WindowsGpuParkPlatform.WaitUntilAwake(() => 0, () => false, () => now, duration => now += duration));
        Assert.Equal(15, now.TotalSeconds, 0.1);
    }

    [Theory]
    [InlineData(true, true, false)] // GPU Valet or BladeEco really works: wait for it, also to bring the GPU back
    [InlineData(true, false, false)]
    [InlineData(false, false, false)]
    [InlineData(false, true, true)] // any program can make such a lock, and must not keep the GPU off
    public void OtherGpuTools_AreNotInterrupted(bool trusted, bool bringingBack, bool expected)
    {
        string name = @"Local\OpenBladeTest-" + Guid.NewGuid().ToString("N");
        using var release = new ManualResetEventSlim();
        using var taken = new ManualResetEventSlim();
        var owner = new Thread(() =>
        {
            using var mutex = new Mutex(false, name);
            mutex.WaitOne();
            taken.Set();
            release.Wait();
            mutex.ReleaseMutex();
        });
        owner.Start();
        taken.Wait();
        try
        {
            using OtherGpuTools? tools = OtherGpuTools.TryTake([name], TimeSpan.FromMilliseconds(300), bringingBack,
                TimeSpan.FromMilliseconds(600), _ => trusted);
            Assert.Equal(expected, tools is not null);
        }
        finally
        {
            release.Set();
            owner.Join();
        }
    }

    [Fact]
    public void OtherGpuTools_ShareOneWait()
    {
        string[] names = [.. Enumerable.Range(0, 2).Select(_ => @"Local\OpenBladeTest-" + Guid.NewGuid().ToString("N"))];
        // Events with these names: a mutex cannot be opened there at all.
        using var first = new EventWaitHandle(false, EventResetMode.ManualReset, names[0]);
        using var second = new EventWaitHandle(false, EventResetMode.ManualReset, names[1]);
        var clock = System.Diagnostics.Stopwatch.StartNew();

        using OtherGpuTools? tools = OtherGpuTools.TryTake(names, TimeSpan.Zero, bringingBack: true,
            TimeSpan.FromSeconds(3), _ => true);

        Assert.NotNull(tools);
        Assert.InRange(clock.Elapsed.TotalSeconds, 2.9, 5);
        Assert.Null(OtherGpuTools.TryTake(names, TimeSpan.Zero, bringingBack: false, TimeSpan.Zero, _ => true));
    }

    [Fact]
    public void OtherGpuTools_TakeTheLockOfAToolThatCrashed()
    {
        string name = @"Local\OpenBladeTest-" + Guid.NewGuid().ToString("N");
        using var mutex = new Mutex(false, name);
        var crashed = new Thread(() => mutex.WaitOne());
        crashed.Start();
        crashed.Join();

        using OtherGpuTools? tools = OtherGpuTools.TryTake([name], TimeSpan.Zero, bringingBack: false, TimeSpan.Zero, _ => true);
        Assert.NotNull(tools);
    }

    [Theory]
    [InlineData("S-1-5-18", true)]
    [InlineData("S-1-5-32-544", true)]
    [InlineData("S-1-5-32-545", false)]
    [InlineData("S-1-5-21-1-2-3-1001", false)]
    public void OtherGpuTools_TrustOnlyAdministrators(string owner, bool expected)
    {
        var security = new System.Security.AccessControl.MutexSecurity();
        security.SetOwner(new System.Security.Principal.SecurityIdentifier(owner));
        Assert.Equal(expected, OtherGpuTools.IsOwnedByAdministrators(security));
    }

    [Fact]
    public void Lock_KeepsASecondHelperOutUntilTheFirstEnds()
    {
        string folder = Directory.CreateTempSubdirectory("openblade-park-lock-").FullName;
        try
        {
            // As the real one, but for this account, which has no administrator rights here.
            var security = new System.Security.AccessControl.DirectorySecurity();
            using var user = System.Security.Principal.WindowsIdentity.GetCurrent();
            security.AddAccessRule(new(user.User!, System.Security.AccessControl.FileSystemRights.FullControl,
                System.Security.AccessControl.InheritanceFlags.ObjectInherit,
                System.Security.AccessControl.PropagationFlags.None, System.Security.AccessControl.AccessControlType.Allow));
            using (FileStream? first = GpuParkLock.TryTake(folder, TimeSpan.Zero, security))
            {
                Assert.NotNull(first);
                Assert.Null(GpuParkLock.TryTake(folder, TimeSpan.FromMilliseconds(200), security));
            }
            Assert.Empty(Directory.GetFiles(folder, "*", SearchOption.AllDirectories));
            using FileStream? next = GpuParkLock.TryTake(folder, TimeSpan.Zero, security);
            Assert.NotNull(next);
        }
        finally { Directory.Delete(folder, recursive: true); }
    }

    [Theory]
    [InlineData(@"C:\store\openbladegpupark.inf_amd64_1\OpenBladeGpuPark.inf", true)]
    [InlineData(@"C:\store\nv_dispi.inf_amd64_1\nv_dispi.inf", false)]
    [InlineData("", false)]
    public void IsParkedInf_AsksTheDriverStoreWhileTheFileIsInUse(string stored, bool expected)
    {
        string path = Path.GetTempFileName();
        try
        {
            File.WriteAllText(path, "[Version]\r\nCatalogFile = OpenBladeGpuPark.cat\r\n");
            Assert.True(WindowsGpuParkPlatform.IsParkedInf(path, _ => throw new InvalidOperationException("not needed")));
            using var held = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.None);
            Assert.Equal(expected, WindowsGpuParkPlatform.IsParkedInf(path, _ => stored));
        }
        finally { File.Delete(path); }
    }

    [Fact]
    public void OtherGpuTools_AreKeptOutWhileTheLockIsHeld()
    {
        string name = @"Local\OpenBladeTest-" + Guid.NewGuid().ToString("N");
        bool free = true;
        void Look()
        {
            using var mutex = new Mutex(false, name);
            free = mutex.WaitOne(0);
            if (free) { mutex.ReleaseMutex(); }
        }
        // A mutex belongs to a thread, so look from another one.
        void LookFromOutside() { var other = new Thread(Look); other.Start(); other.Join(); }

        using (new Mutex(false, name)) // made by the other app, with rights that let this test look
        {
            using (OtherGpuTools.TryTake([name], TimeSpan.Zero, bringingBack: false, TimeSpan.Zero, _ => true))
            {
                LookFromOutside();
                Assert.False(free);
            }
            LookFromOutside();
            Assert.True(free);
        }
    }

    [Fact]
    public void Measurement_StopsWhenTheLaptopSlept()
    {
        var measurement = new GpuParkMeasurement(requireGpuAsleep: false);
        measurement.Add(new(TimeSpan.FromSeconds(0), 50_000, true, true, true));
        measurement.Add(new(TimeSpan.FromSeconds(1), 50_000, true, true, true));
        Assert.Throws<GpuParkMeasurementException>(() =>
            measurement.Add(new(TimeSpan.FromMinutes(30), 49_000, true, true, true)));
    }

    [Theory]
    [InlineData("Razer", "Blade 16 - RZ09-0581", true)]
    [InlineData("Razer", "Blade 16 - RZ09-0528", false)]
    [InlineData("Other", "Blade 16 - RZ09-0581", false)]
    [InlineData(null, null, false)]
    public void OnlyTheReviewedModelIsSupported(string? manufacturer, string? product, bool expected) =>
        Assert.Equal(expected, GpuParkModels.IsSupported(manufacturer, product));
}
