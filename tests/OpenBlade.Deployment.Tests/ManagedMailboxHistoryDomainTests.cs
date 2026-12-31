using System.Text;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

// The managed history of either trust domain is read by its shape, and one
// history never holds both. The domain that opens it judges the key later.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class ManagedMailboxHistoryDomainTests
{
    private static readonly string Product = Guid.Parse(NativeReleaseTrust.Installation).ToString("N"), Computer = new('5', 32);
    private static readonly byte[] Key = "a public key"u8.ToArray();
    private static readonly byte[] Release = NativeReleaseTrust.Projection(NativeCanonical.Digest(Key), Convert.ToBase64String(Key));
    private static readonly byte[] LocalDev = NativeCanonical.Lines(NativeVerificationProjection.Header, "LocalDev",
        Guid.Parse(Computer).ToString("D"), "private-fixture", NativeCanonical.Digest(Key), Convert.ToBase64String(Key), new string('8', 64));

    private static (byte[] Run, byte[] Binding, byte[] History) Records(char id, byte[] projection, string installation)
    {
        byte[] run = new ManagedMailboxRun(new string(id, 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32)).Encode();
        byte[] binding = new ManagedMailboxBuildBinding(NativeCanonical.Digest(run), installation, new string('7', 64), NativeCanonical.Digest(projection)).Encode();
        return (run, binding, ManagedMailboxRecovery.RunHistory(run, binding, projection));
    }

    private static void Validate(params (char Id, byte[] Projection, string Installation)[] runs)
    {
        const string root = @"C:\history";
        var files = new Dictionary<string, byte[]>(StringComparer.Ordinal);
        foreach (var (id, projection, installation) in runs)
        {
            string name = new string(id, 32) + ".bin";
            var records = Records(id, projection, installation);
            files[Path.Combine(root, "run-" + name)] = records.Run;
            files[Path.Combine(root, "run-binding-" + name)] = records.Binding;
            files[Path.Combine(root, "mailbox-history-run-" + name)] = records.History;
        }
        ManagedMailboxHistory.ValidateEntries(root, [.. files.Keys.Where(path => path.Contains("mailbox-history", StringComparison.Ordinal))],
            new Dictionary<string, ManagedMailboxSelection>(), files.GetValueOrDefault);
    }

    [Fact]
    public void EitherDomainsHistoryIsReadAndNeverBoth()
    {
        Validate(('1', LocalDev, Computer), ('2', LocalDev, Computer));
        Validate(('1', Release, Product), ('2', Release, Product));
        foreach (var runs in new[] { new[] { ('1', LocalDev, Computer), ('2', Release, Product) }, [('1', Release, Product), ('2', LocalDev, Computer)] })
        { Assert.Contains("never mixes the two", Assert.Throws<IOException>(() => Validate(runs)).Message, StringComparison.Ordinal); }
    }

    // The one comparison of a switch that lets two keys stand: both must be releases.
    // No whole switch can hold a mixed pair, because the installation differs too.
    [Fact]
    public void OnlyTwoReleasesMayNameDifferentKeysInOneSwitch()
    {
        byte[] otherKey = "another public key"u8.ToArray();
        byte[] spare = NativeReleaseTrust.Projection(NativeCanonical.Digest(otherKey), Convert.ToBase64String(otherKey));
        byte[] otherLocalDev = NativeCanonical.Lines(NativeVerificationProjection.Header, "LocalDev",
            Guid.Parse(Computer).ToString("D"), "private-fixture", NativeCanonical.Digest(otherKey), Convert.ToBase64String(otherKey), new string('8', 64));
        foreach (var (native, managed) in new[] { (Release, Release), (Release, spare), (spare, Release), (LocalDev, LocalDev) })
        { Assert.True(NativeVerificationProjection.BelongTogether(native, managed)); }
        foreach (var (native, managed) in new[] { (Release, LocalDev), (LocalDev, Release), (LocalDev, otherLocalDev), (otherLocalDev, LocalDev) })
        { Assert.False(NativeVerificationProjection.BelongTogether(native, managed)); }
    }

    [Fact]
    public void AReleaseHistoryIsExactlyTheRecordOfOneKeyAndTheProduct()
    {
        Assert.Equal((NativeTrustDomain.Release, Guid.Parse(Product)), NativeVerificationProjection.ReadKept(Release));
        Assert.Equal((NativeTrustDomain.LocalDev, Guid.Parse(Computer)), NativeVerificationProjection.ReadKept(LocalDev));
        Assert.Throws<IOException>(() => Validate(('1', Release, Computer)));
        Assert.Throws<IOException>(() => Validate(('1', LocalDev, Product)));
        string text = Encoding.ASCII.GetString(Release);
        foreach (var (from, to) in new[]
        {
            ("built-in-release-keys", "offline-policy"), (NativeReleaseTrust.Installation, Guid.Parse(Computer).ToString("D")),
            (new string('0', 64), new string('8', 64)), (NativeCanonical.Digest(Key), new string('3', 64)), ("\nRelease\n", "\nStable\n"),
        })
        {
            byte[] changed = Encoding.ASCII.GetBytes(text.Replace(from, to, StringComparison.Ordinal));
            Assert.NotEqual(Release, changed);
            Assert.Throws<InvalidDataException>(() => Validate(('1', changed, Product)));
        }
    }

    // Reading the shape trusts nothing: the product still refuses the package behind it.
    [Fact]
    public void TheProductOpensNoReleaseHistory()
    {
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        Assert.Contains("belongs to the Release trust domain, and LocalDev was expected", Assert.Throws<InvalidDataException>(() =>
            LocalDevNativePackageTrust.Default.OpenCachedManagedHistorical(files, new string('7', 64), Release)).Message, StringComparison.Ordinal);
        Assert.Throws<NativePackageTrustRefusedException>(() =>
            RefusingNativePackageAuthenticator.Instance.OpenCachedManagedHistorical(files, new string('7', 64), Release));
    }
}
