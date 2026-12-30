using System.Text;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;
using static OpenBlade.Testing.NativeReleaseTrustVectors;

namespace OpenBlade.Deployment.Tests;

[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class NativeReleaseTrustTests
{
    private static readonly NativeReleaseTrustVectors Vectors = NativeReleaseTrustVectors.Read();

    // Both readers see every input, so nothing one domain accepts passes in the other.
    [Fact]
    public void BothDomainsGiveTheSharedVerdictOnEveryInput()
    {
        Assert.Equal(179, Vectors.Cases.Length);
        Assert.All(Vectors.Cases, item =>
        {
            string? release = Refusal(() => ReadRelease(item)), localDev = Refusal(() => ReadLocalDev(item));
            Assert.Equal(item.Accepts, release is null ? "Release" : localDev is null ? "LocalDev" : null);
            Assert.False(release is null && localDev is null);
            if (item.Accepts is null)
            { Assert.Equal(item.Reason, item.Projection.Contains("\nLocalDev\n", StringComparison.Ordinal) ? localDev : release); }
        });
    }

    // The keys and signatures differ in every run, and nothing else does.
    [Fact]
    public void TheSharedDataIsTheGeneratorsOutput()
    {
        string generated = NativeReleaseTrustVectorGenerator.Generate();
        if (Environment.GetEnvironmentVariable("OPENBLADE_REGENERATE_NATIVE_RELEASE_TRUST") is { Length: > 0 } path)
        { File.WriteAllText(path, generated); return; }
        var fresh = NativeReleaseTrustVectors.Parse(generated);
        Assert.Equal(Outline(Vectors), Outline(fresh));
        Assert.DoesNotContain(Vectors.Keys["signing"], fresh.Keys.Values);
    }

    // The data with each key, key ID and signature replaced by its name or length.
    private static string Outline(NativeReleaseTrustVectors vectors)
    {
        string text = System.Text.Json.JsonSerializer.Serialize(vectors with
        { Cases = [.. vectors.Cases.Select(item => item with { Signature = [(byte)item.Signature.Length] })] },
            new System.Text.Json.JsonSerializerOptions { Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping });
        foreach (var (name, spki) in vectors.Keys.Where(key => key.Key is not ("malformed" or "spaced")))
        {
            text = text.Replace(spki, name, StringComparison.Ordinal)
                .Replace(NativeCanonical.Digest(Convert.FromBase64String(spki)), name + "-id", StringComparison.Ordinal);
        }
        return text;
    }

    // Both readers take the largest sequence, and the order is the signed number.
    [Fact]
    public void TheSequenceIsASignedPositiveNumber()
    {
        Assert.Equal(long.MaxValue, ReadRelease(Vectors.Case("release, largest sequence")).Manifest.Sequence);
        Assert.Equal(long.MaxValue, ReadLocalDev(Vectors.Case("LocalDev, largest sequence")).Manifest.Sequence);
    }

    // It opens kept releases, and no package that is new to the computer.
    [Fact]
    public void AKeyForRecordsOnlySignsNothingNew()
    {
        foreach (var (name, reason) in new[]
        {
            ("release, its key for records only", "UnknownSigningKey"),
            ("release, spare key for records only", "UnknownSigningKey"),
            ("release, right key beside a spare for records only", null),
        })
        {
            Assert.Null(Refusal(() => ReadRelease(Vectors.Case(name))));
            Assert.Equal(reason, Refusal(() => VerifyNew(Vectors.Case(name))));
        }
        string signing = Vectors.Keys["signing"], spare = Vectors.Keys["spare"];
        var release = Vectors.Case("release, right key");
        OpenBladeVerifiedRelease New(params (string, bool)[] keys) =>
            OpenBladeSignedReleaseVerifier.VerifyRelease(Encoding.UTF8.GetBytes(release.Manifest), release.Signature, NativeReleaseTrust.ForTests(keys));
        Assert.Equal("PolicyDisabled", Refusal(() => New((signing, true))));
        // One key is either for signing or for records, never listed as both.
        Assert.Equal("Projection", Refusal(() => New((signing, false), (signing, true))));
        var trust = NativeReleaseTrust.ForTests((signing, false), (spare, true));
        Assert.Equal([signing, spare], trust.Keys.Select(key => key.Spki));
        Assert.Equal([signing], trust.IncomingKeys.Select(key => key.Spki));
    }

    // A package that has no record yet is checked against the keys alone.
    [Fact]
    public void ANewReleaseNeedsABuiltInKeyAndNoRecord()
    {
        foreach (string name in new[] { "release, right key", "release, nightly", "release, spare key" })
        { Assert.Equal("Release", VerifyNew(Vectors.Case(name)).Manifest.Channel); }
        foreach (var (name, reason) in new[]
        {
            ("release, no built-in release key", "PolicyDisabled"),
            ("release, its key built in twice", "Projection"),
            ("release, a malformed key built in beside it", "Projection"),
            ("release, key that is not built in", "UnknownSigningKey"),
            ("release signed for LocalDev by the release key", "SignatureInvalid"),
            ("LocalDev", "ManifestInvalid"),
            ("LocalDev, a key both domains know", "ManifestInvalid"),
        })
        { Assert.Equal(reason, Refusal(() => VerifyNew(Vectors.Case(name)))); }
    }

    [Fact]
    public void ARecordOfTheOtherDomainIsRefusedByName()
    {
        var release = Vectors.Case("release, right key");
        var localDev = Vectors.Case("LocalDev");
        Assert.Equal(
            "This native record belongs to the Release trust domain, and LocalDev was expected. OpenBlade never mixes the two on one computer.",
            Assert.Throws<InvalidDataException>(() => ReadLocalDev(release)).Message);
        Assert.Equal(
            "This native record belongs to the LocalDev trust domain, and Release was expected. OpenBlade never mixes the two on one computer.",
            Assert.Throws<InvalidDataException>(() => ReadRelease(localDev)).Message);
    }

    [Fact]
    public void BothDomainsReadTheSharedVersions() => Assert.All(Vectors.Versions, item =>
    {
        Version? words = item.Domain == "Release"
            ? OpenBladeReleaseManifestCodec.ReadReleaseVersion(item.Version)
            : OpenBladeReleaseManifestCodec.IsCanonicalLocalDevVersion(item.Version) ? Version.Parse(item.Version) : null;
        Assert.Equal(item.Words, words is null ? null : [words.Major, words.Minor, words.Build, words.Revision]);
    });

    [Fact]
    public async Task AReleaseInstallerIsTheSignedOne()
    {
        var release = ReadRelease(Vectors.Case("release, right key"));
        foreach (var item in Vectors.Installers)
        {
            using var installer = new MemoryStream(item.Bytes);
            var error = await Record.ExceptionAsync(() => OpenBladeSignedReleaseVerifier.VerifyInstallerAsync(installer, release));
            Assert.Equal(item.Failure, (error as OpenBladeReleaseVerificationException)?.Failure.ToString());
            Assert.Equal(item.Failure is null, error is null);
        }
    }

    [Fact]
    public void AReleaseSerializesOnlyAsARelease()
    {
        var item = Vectors.Case("release, right key");
        var manifest = ReadRelease(item).Manifest;
        Assert.Equal(item.Manifest, Encoding.UTF8.GetString(OpenBladeReleaseManifestCodec.SerializeCanonical(manifest, NativeTrustDomain.Release)));
        Assert.Throws<OpenBladeReleaseVerificationException>(() => OpenBladeReleaseManifestCodec.SerializeCanonical(manifest));
    }

    private static NativeReleaseTrust Trust(PackageCase item) =>
        NativeReleaseTrust.ForTests([.. item.ReleaseKeys.Select(name => (Vectors.Keys[name], item.RecordsOnly?.Contains(name) == true))]);

    private static OpenBladeVerifiedRelease VerifyNew(PackageCase item) =>
        OpenBladeSignedReleaseVerifier.VerifyRelease(Encoding.UTF8.GetBytes(item.Manifest), item.Signature, Trust(item));

    private static OpenBladeVerifiedRelease ReadRelease(PackageCase item) => OpenBladeSignedReleaseVerifier.VerifyRetainedRelease(
        Encoding.UTF8.GetBytes(item.Projection), Encoding.UTF8.GetBytes(item.Manifest), item.Signature, Trust(item));

    // The steps by which WindowsNativePackage reopens a retained LocalDev package.
    private static OpenBladeVerifiedRelease ReadLocalDev(PackageCase item)
    {
        using var enrollment = NativeLocalDevEnrollment.FromProtectedProjection(Encoding.UTF8.GetBytes(item.Projection));
        var release = OpenBladeSignedReleaseVerifier.Verify(Encoding.UTF8.GetBytes(item.Manifest), item.Signature, enrollment.Policy);
        return release.Manifest.InstallationId == enrollment.InstallationId ? release : throw new InstallationException();
    }

    private static string? Refusal(Func<OpenBladeVerifiedRelease> read)
    {
        try { _ = read(); return null; }
        catch (OpenBladeReleaseVerificationException error) { return error.Failure.ToString(); }
        catch (InstallationException) { return "Installation"; }
        catch (InvalidDataException) { return "Projection"; }
    }

    private sealed class InstallationException : Exception;
}
