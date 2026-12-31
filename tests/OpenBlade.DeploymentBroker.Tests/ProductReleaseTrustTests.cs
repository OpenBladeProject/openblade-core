using System.Reflection;
using System.Runtime.Versioning;
using System.Text;
using System.Text.Json;
using OpenBlade.Deployment;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.DeploymentBroker.Tests;

// This project references the product builds of Deployment, NativePackages and
// NativeCustody, without the test seams, so it shows what a shipped build can trust.
[SupportedOSPlatform("windows")]
public sealed class ProductReleaseTrustTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    private const BindingFlags All = BindingFlags.Static | BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;
    private static readonly NativeReleaseTrustVectors Vectors = NativeReleaseTrustVectors.Read();
    private static readonly Assembly[] Product =
        [typeof(NativeReleaseTrust).Assembly, typeof(ReleaseNativePackageTrust).Assembly, typeof(LocalDevNativePackageTrust).Assembly];

    [Fact]
    public void TheOnlyReleaseTrustIsTheBuiltInOneAndItHoldsNoKey()
    {
        Assert.Null(typeof(NativeReleaseTrust).GetMethod("ForTests", All));
        Assert.All(typeof(NativeReleaseTrust).GetConstructors(All), constructor => Assert.True(constructor.IsPrivate || constructor.IsStatic));
        // Nothing else in the three assemblies makes one, and only the Release authenticator keeps the one it is given.
        var sources = Product.SelectMany(assembly => assembly.GetTypes()).SelectMany(type => type.GetMembers(All))
            .Where(member => member switch
            {
                MethodInfo method => method.ReturnType == typeof(NativeReleaseTrust),
                FieldInfo field => field.FieldType == typeof(NativeReleaseTrust),
                _ => false,
            }).Select(member => member.DeclaringType!.Name + "." + member.Name);
        Assert.Equal(["NativeReleaseTrust.get_BuiltIn", "ReleaseNativePackageTrust.trust"], sources.Order(StringComparer.Ordinal));
        Assert.Equal(Vectors.BuiltInKeys, NativeReleaseTrust.BuiltIn.Keys.Select(key => key.Spki));
        Assert.Equal(Vectors.BuiltInRecordsOnlyKeys, NativeReleaseTrust.BuiltIn.Keys.Where(key => key.RecordsOnly).Select(key => key.Spki));
        Assert.Empty(NativeReleaseTrust.BuiltIn.Keys);
        Assert.Empty(NativeReleaseTrust.BuiltIn.IncomingKeys);
        Assert.Equal(NativeReleaseTrust.Installation, Vectors.Installation);
    }

    // A release's Service and Setup take their trust from here. Without a key they refuse as they always did.
    [Fact]
    public void WithoutAKeyTheProductUsesTheRefusingAuthenticator() =>
        Assert.Same(RefusingNativePackageAuthenticator.Instance, ReleaseNativePackageTrust.Product);

    // The authenticators a product build has. None opens a release's records.
    [Fact]
    public void NoProductAuthenticatorOpensAKeptRelease()
    {
        Assert.Equal(
            ["OpenBlade.Deployment.LocalDevNativePackageTrust", "OpenBlade.NativeCustody.RefusingNativePackageAuthenticator", "OpenBlade.NativePackages.ReleaseNativePackageTrust"],
            Product.SelectMany(assembly => assembly.GetTypes().Where(type => type.IsClass && type.IsAssignableTo(typeof(INativePackageAuthenticator)))
                .Select(type => assembly.GetName().Name + "." + type.Name)).Order(StringComparer.Ordinal));
        Assert.All(Vectors.Cases, item =>
        {
            byte[] projection = Encoding.UTF8.GetBytes(item.Projection), manifest = Encoding.UTF8.GetBytes(item.Manifest);
            Assert.Throws<NativePackageTrustRefusedException>(() =>
                RefusingNativePackageAuthenticator.Instance.AuthenticateKeptRelease(manifest, item.Signature, projection));
            var error = Record.Exception(() => { _ = LocalDevNativePackageTrust.Default.AuthenticateKeptRelease(manifest, item.Signature, projection); });
            if (item.Accepts == "LocalDev") { Assert.Null(error); }
            else { Assert.True(error is InvalidDataException or OpenBladeReleaseVerificationException, item.Name); }
            Assert.Throws<InvalidDataException>(() => Release.AuthenticateKeptRelease(manifest, item.Signature, projection));
        });
    }

    // The most that a product build can make of the Release domain.
    private static readonly ReleaseNativePackageTrust Release = new(NativeReleaseTrust.BuiltIn);

    // Whole packages that the test build opens, each good but for its key.
    [Fact]
    public async Task NoProductAuthenticatorOpensAReleasePackage()
    {
        using var data = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "native-package-release-v1.json")));
        string path = Path.Combine(Path.GetTempPath(), "openblade-product-release-" + Guid.NewGuid().ToString("N"));
        var packages = data.RootElement.GetProperty("packages").EnumerateObject().ToArray();
        Assert.Equal(["predecessor", "stable", "nightly"], packages.Select(package => package.Name));
        try
        {
            foreach (var package in packages)
            {
                byte[] Part(string name) => package.Value.GetProperty(name).GetBytesFromBase64();
                byte[] manifest = Part("release.json"), signature = Part("release.sig"), projection = Part("verification.bin");
                File.WriteAllBytes(path, Part("package.exe"));
                async Task Refused<T>(Func<FileStream, Task> open) where T : Exception
                {
                    using var held = File.OpenRead(path);
                    await Assert.ThrowsAsync<T>(() => open(held));
                }
                await Refused<OpenBladeReleaseVerificationException>(held => Release.OpenIncomingNativeAsync(held, held, manifest, signature, default));
                await Refused<OpenBladeReleaseVerificationException>(held => Release.OpenIncomingManagedAsync(held, held, manifest, signature, default));
                await Refused<InvalidDataException>(held => Release.OpenRetainedNativeAsync(held, manifest, signature, projection, default));
                await Refused<InvalidDataException>(held => LocalDevNativePackageTrust.Default.OpenRetainedNativeAsync(held, manifest, signature, projection, default));
                await Refused<NativePackageTrustRefusedException>(held =>
                    RefusingNativePackageAuthenticator.Instance.OpenRetainedNativeAsync(held, manifest, signature, projection, default));
                RefusesTheCachedPackage(File.ReadAllBytes(path), manifest, signature, projection);
            }
        }
        finally { File.Delete(path); }
    }

    // The same package as the managed handoff keeps it. Each refusal is that of the
    // empty key list, and none is a cache that could not be read.
    private static void RefusesTheCachedPackage(byte[] installer, byte[] manifest, byte[] signature, byte[] projection)
    {
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        string digest = NativeCanonical.Digest(installer), directory = Path.Combine(files.Root, "build-" + digest);
        files.CreateDirectoryOnce(directory);
        foreach (var (name, bytes) in new[]
        {
            ("package.exe", installer), ("release.json", manifest), ("release.sig", signature),
            ("verified.bin", NativeCanonical.Lines("OpenBlade.ManagedMailboxPackage.v1", Guid.Parse(NativeReleaseTrust.Installation).ToString("N"), digest,
                NativeCanonical.Digest(manifest), NativeCanonical.Digest(signature), NativeCanonical.Digest(projection))),
        })
        {
            using var content = new MemoryStream(bytes, writable: false);
            files.WriteEvidence(Path.Combine(directory, name), content);
        }
        foreach (var open in new Func<IAuthenticatedManagedPackage>[] { () => Release.OpenCachedManaged(files, digest), () => Release.OpenEnrolledManaged(files, digest) })
        { Assert.Equal(OpenBladeReleaseVerificationFailure.PolicyDisabled, Assert.Throws<OpenBladeReleaseVerificationException>(() => open().Dispose()).Failure); }
        Assert.Equal("Native release verification projection names no built-in release key.", Assert.Throws<InvalidDataException>(() =>
            Release.OpenCachedManagedHistorical(files, digest, projection).Dispose()).Message);
        Assert.Contains("belongs to the Release trust domain", Assert.Throws<InvalidDataException>(() =>
            LocalDevNativePackageTrust.Default.OpenCachedManagedHistorical(files, digest, projection).Dispose()).Message, StringComparison.Ordinal);
    }

    [Fact]
    public void TheProductRefusesEveryRelease() => Assert.All(Vectors.Cases, item =>
    {
        byte[] projection = Encoding.UTF8.GetBytes(item.Projection), manifest = Encoding.UTF8.GetBytes(item.Manifest);
        Assert.Throws<InvalidDataException>(() => NativeVerificationProjection.ParseRelease(projection, NativeReleaseTrust.BuiltIn));
        Assert.Throws<InvalidDataException>(() =>
            OpenBladeSignedReleaseVerifier.VerifyRetainedRelease(projection, manifest, item.Signature, NativeReleaseTrust.BuiltIn));
        Assert.Equal(OpenBladeReleaseVerificationFailure.PolicyDisabled, Assert.Throws<OpenBladeReleaseVerificationException>(() =>
            OpenBladeSignedReleaseVerifier.VerifyRelease(manifest, item.Signature, NativeReleaseTrust.BuiltIn)).Failure);
        Assert.Equal(OpenBladeReleaseVerificationFailure.PolicyDisabled, Assert.Throws<OpenBladeReleaseVerificationException>(() =>
            OpenBladeSignedReleaseVerifier.VerifyEnrolledRelease(manifest, item.Signature, NativeReleaseTrust.BuiltIn)).Failure);
        // The existing entry point is LocalDev only, whatever keys its policy holds.
        var policy = new OpenBladeReleaseTrustPolicy(true,
            [.. Vectors.Keys.Where(key => key.Key is not ("malformed" or "spaced")).Select(key => key.Value).Select(spki => new OpenBladeReleaseTrustKey(NativeCanonical.Digest(Convert.FromBase64String(spki)), spki))]);
        try { Assert.Equal("LocalDev", OpenBladeLocalDevRelease.Verify(manifest, item.Signature, policy).Manifest.Channel); }
        catch (OpenBladeReleaseVerificationException) { Assert.NotEqual("LocalDev", item.Accepts); }
    });
}
