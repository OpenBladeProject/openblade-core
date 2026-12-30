using System.Reflection;
using System.Text;
using OpenBlade.Deployment;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.DeploymentBroker.Tests;

// This project references the product builds of Deployment and NativeCustody,
// without the test seams, so it shows what a shipped build can trust.
public sealed class ProductReleaseTrustTests
{
    private const BindingFlags All = BindingFlags.Static | BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly;
    private static readonly NativeReleaseTrustVectors Vectors = NativeReleaseTrustVectors.Read();

    [Fact]
    public void TheOnlyReleaseTrustIsTheBuiltInOneAndItHoldsNoKey()
    {
        Assert.Null(typeof(NativeReleaseTrust).GetMethod("ForTests", All));
        Assert.All(typeof(NativeReleaseTrust).GetConstructors(All), constructor => Assert.True(constructor.IsPrivate || constructor.IsStatic));
        // Nothing else in either assembly makes or stores one.
        var sources = new[] { typeof(NativeReleaseTrust).Assembly, typeof(OpenBladeSignedReleaseVerifier).Assembly }
            .SelectMany(assembly => assembly.GetTypes()).SelectMany(type => type.GetMembers(All))
            .Where(member => member switch
            {
                MethodInfo method => method.ReturnType == typeof(NativeReleaseTrust),
                FieldInfo field => field.FieldType == typeof(NativeReleaseTrust),
                _ => false,
            }).Select(member => member.DeclaringType!.Name + "." + member.Name);
        Assert.Equal(["NativeReleaseTrust.get_BuiltIn"], sources);
        Assert.Equal(Vectors.BuiltInKeys, NativeReleaseTrust.BuiltIn.Keys.Select(key => key.Spki));
        Assert.Equal(Vectors.BuiltInRecordsOnlyKeys, NativeReleaseTrust.BuiltIn.Keys.Where(key => key.RecordsOnly).Select(key => key.Spki));
        Assert.Empty(NativeReleaseTrust.BuiltIn.Keys);
        Assert.Empty(NativeReleaseTrust.BuiltIn.IncomingKeys);
        Assert.Equal(NativeReleaseTrust.Installation, Vectors.Installation);
    }

    // The two authenticators a product build has. Neither opens a release's records.
    [Fact]
    public void NoProductAuthenticatorOpensAKeptRelease()
    {
        Assert.Equal(["LocalDevNativePackageTrust", "RefusingNativePackageAuthenticator"],
            new[] { typeof(NativeReleaseTrust).Assembly, typeof(OpenBladeSignedReleaseVerifier).Assembly }.SelectMany(assembly => assembly.GetTypes())
                .Where(type => type.IsClass && type.IsAssignableTo(typeof(INativePackageAuthenticator))).Select(type => type.Name).Order(StringComparer.Ordinal));
        Assert.All(Vectors.Cases, item =>
        {
            byte[] projection = Encoding.UTF8.GetBytes(item.Projection), manifest = Encoding.UTF8.GetBytes(item.Manifest);
            Assert.Throws<NativePackageTrustRefusedException>(() =>
                RefusingNativePackageAuthenticator.Instance.AuthenticateKeptRelease(manifest, item.Signature, projection));
            var error = Record.Exception(() => { _ = LocalDevNativePackageTrust.Default.AuthenticateKeptRelease(manifest, item.Signature, projection); });
            if (item.Accepts == "LocalDev") { Assert.Null(error); }
            else { Assert.True(error is InvalidDataException or OpenBladeReleaseVerificationException, item.Name); }
        });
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
        // The existing entry point is LocalDev only, whatever keys its policy holds.
        var policy = new OpenBladeReleaseTrustPolicy(true,
            [.. Vectors.Keys.Where(key => key.Key is not ("malformed" or "spaced")).Select(key => key.Value).Select(spki => new OpenBladeReleaseTrustKey(NativeCanonical.Digest(Convert.FromBase64String(spki)), spki))]);
        try { Assert.Equal("LocalDev", OpenBladeSignedReleaseVerifier.Verify(manifest, item.Signature, policy).Manifest.Channel); }
        catch (OpenBladeReleaseVerificationException) { Assert.NotEqual("LocalDev", item.Accepts); }
    });
}
