using System.Reflection.Metadata;
using System.Reflection.Metadata.Ecma335;
using System.Reflection.PortableExecutable;
using OpenBlade.NativeCustody;

namespace OpenBlade.DeploymentBroker.Tests;

// Every release installs OpenBlade.NativePackages. These tests read the built
// assembly itself, so a type in the wrong project, a new reference or a reader of
// the LocalDev key shows here wherever its source file is.
public sealed class NativePackagesBoundaryTests : IDisposable
{
    private readonly PEReader image = new([.. File.ReadAllBytes(typeof(OpenBladeSignedReleaseVerifier).Assembly.Location)]);
    private readonly MetadataReader metadata;

    public NativePackagesBoundaryTests() => metadata = image.GetMetadataReader();
    public void Dispose() => image.Dispose();

    [Fact]
    public void ItBuildsOnNativeCustodyAndTheFrameworkOnly()
    {
        string[] references = [.. metadata.AssemblyReferences.Select(handle => Name(metadata.GetAssemblyReference(handle).Name)).Order(StringComparer.Ordinal)];
        Assert.Equal(["OpenBlade.NativeCustody"], references.Where(name => !name.StartsWith("System.", StringComparison.Ordinal)));
        Assert.DoesNotContain("System.IO.Pipes", references);
    }

    // Adding a type is a decision about what a release installs.
    [Fact]
    public void ItHoldsTheReadersAndNothingElse()
    {
        Assert.Equal(
        [
            "AuthenticatedWindowsNativeInventory", "BurnFixtureCabinet", "HeldPackageResources", "InstallerTrailer", "NativeVerifiedRelease",
            "OpenBladeReleaseManifest", "OpenBladeReleaseManifestCodec", "OpenBladeReleaseTrustKey", "OpenBladeReleaseTrustPolicy",
            "OpenBladeReleaseVerificationException", "OpenBladeReleaseVerificationFailure", "OpenBladeSignedReleaseVerifier",
            "OpenBladeVerifiedRelease", "ReleaseNativePackageTrust", "WindowsManagedMailboxPackage", "WindowsNativeBuildIdentity",
            "WindowsNativeBurnProfile", "WindowsNativeInventoryAuthority", "WindowsNativeInventoryBurnExtractor", "WindowsNativeInventoryEntry", "WindowsNativeInventorySnapshot",
            "WindowsNativeInventoryVersion", "WindowsNativePackage", "WindowsNativePayloadIdentity", "WindowsNativePayloadPaths",
            "WindowsNativeRole", "WindowsNativeRoleInventory",
        ], Declared.Select(type => Name(type.Name)).Order(StringComparer.Ordinal));
        Assert.All(Declared, type => Assert.Equal("OpenBlade.NativePackages", Name(type.Namespace)));
    }

    // A key can only come from the caller's built-in Release list. Of the two
    // domains' records it reads the Release one, and it knows no folder of the
    // computer in which an enrollment could be.
    [Fact]
    public void ItReachesNoKeyOfItsOwn()
    {
        Assert.Equal([nameof(NativeVerificationProjection.ParseRelease)], Used(nameof(NativeVerificationProjection)));
        Assert.Equal(["Projection", "get_BuiltIn", "get_IncomingKeys", "get_Keys"], Used(nameof(NativeReleaseTrust)));
        Assert.Equal(["Create", "VerifyHash"], Used("ECDsa"));
        Assert.DoesNotContain(Used("Environment"), name => name is "GetFolderPath" or "GetEnvironmentVariable" or "ExpandEnvironmentVariables");

        // Wherever else a key text came from, it would have to become one of these. Only VerifyRelease makes them,
        // from the entries of the built-in list, and no reader makes such an entry or a verified release by hand.
        string[] verifyRelease = ["OpenBladeSignedReleaseVerifier.VerifyRelease"];
        Assert.Equal(verifyRelease, UsersOf(nameof(OpenBladeReleaseTrustKey), ".ctor"));
        Assert.Equal(verifyRelease, UsersOf(nameof(OpenBladeReleaseTrustPolicy), ".ctor"));
        Assert.Equal(verifyRelease, UsersOf(nameof(OpenBladeSignedReleaseVerifier), nameof(OpenBladeSignedReleaseVerifier.Verify)));
        Assert.Equal(["OpenBladeSignedReleaseVerifier.Verify"], UsersOf(nameof(OpenBladeVerifiedRelease), ".ctor"));
        Assert.DoesNotContain(".ctor", Used(nameof(NativeReleaseKey)));
    }

    // The shared manifest codec still knows the LocalDev version form, which is no
    // key and no policy. "Enrolled" is the release that the computer already runs.
    [Fact]
    public void ItNamesNoBrokerEnrollmentOrLocalDevPolicy()
    {
        string[] words = ["LocalDev", "Broker", "Enroll"];
        Assert.Equal(["Enrolled", "EnrollmentDigest", "IsCanonicalLocalDevVersion", "OpenEnrolledManaged", "VerifyEnrolledRelease", "get_EnrollmentDigest"],
            Types.SelectMany(Members).Where(name => words.Any(word => name.Contains(word, StringComparison.OrdinalIgnoreCase)))
                .Distinct().Order(StringComparer.Ordinal));
        Assert.DoesNotContain(Text, text => text.Contains("Broker", StringComparison.OrdinalIgnoreCase) || text.Contains("enroll", StringComparison.OrdinalIgnoreCase));
    }

    private IEnumerable<TypeDefinition> Types => metadata.TypeDefinitions.Select(metadata.GetTypeDefinition);

    // The types of its own source, without what the compiler and generators add.
    private IEnumerable<TypeDefinition> Declared => Types.Where(type => Name(type.Namespace).StartsWith("OpenBlade", StringComparison.Ordinal));

    private IEnumerable<string> Members(TypeDefinition type) =>
    [
        Name(type.Name), .. type.GetMethods().Select(handle => Name(metadata.GetMethodDefinition(handle).Name)),
        .. type.GetFields().Select(handle => Name(metadata.GetFieldDefinition(handle).Name)),
        .. type.GetProperties().Select(handle => Name(metadata.GetPropertyDefinition(handle).Name)),
    ];

    // The methods whose code names a member of a type of this assembly. A lambda or an asynchronous method
    // counts as the method that it is written in. A record's own copy method does not count.
    private IEnumerable<string> UsersOf(string type, string member)
    {
        byte[][] tokens = [.. Types.Where(owner => Name(owner.Name) == type).SelectMany(owner => owner.GetMethods())
            .Where(handle => Name(metadata.GetMethodDefinition(handle).Name) == member)
            .Select(handle => BitConverter.GetBytes(MetadataTokens.GetToken(handle)))];
        Assert.NotEmpty(tokens);
        return Types.SelectMany(user => user.GetMethods()).Select(metadata.GetMethodDefinition)
            .Where(method => method.RelativeVirtualAddress != 0 && Name(method.Name) != "<Clone>$"
                && image.GetMethodBody(method.RelativeVirtualAddress).GetILBytes() is { } code
                && tokens.Any(token => code.AsSpan().IndexOf(token) >= 0))
            .Select(Written).Distinct().Order(StringComparer.Ordinal);
    }

    private string Written(MethodDefinition method)
    {
        TypeDefinition type = metadata.GetTypeDefinition(method.GetDeclaringType());
        string name = Name(method.Name);
        while (!type.GetDeclaringType().IsNil)
        {
            if (!name.StartsWith('<') && Name(type.Name).StartsWith('<')) { name = Name(type.Name); }
            type = metadata.GetTypeDefinition(type.GetDeclaringType());
        }

        return $"{Name(type.Name)}.{(name.StartsWith('<') ? name[1..name.IndexOf('>')] : name)}";
    }

    // The members of a type of another assembly that its code uses.
    private IEnumerable<string> Used(string type) => metadata.MemberReferences.Select(metadata.GetMemberReference)
        .Where(member => member.Parent.Kind == HandleKind.TypeReference && Name(metadata.GetTypeReference((TypeReferenceHandle)member.Parent).Name) == type)
        .Select(member => Name(member.Name)).Distinct().Order(StringComparer.Ordinal);

    private IEnumerable<string> Text
    {
        get
        {
            for (var handle = MetadataTokens.UserStringHandle(1); !handle.IsNil; handle = metadata.GetNextHandle(handle))
            { yield return metadata.GetUserString(handle); }
        }
    }

    private string Name(StringHandle handle) => metadata.GetString(handle);
}
