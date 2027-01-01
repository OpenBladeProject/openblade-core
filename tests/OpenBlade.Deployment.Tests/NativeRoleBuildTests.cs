using System.Text.Json;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

// build/NativeRoleFeatures.json is the one list of what the release role images
// are built with. The Rust reader's tests check the same file.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class NativeRoleBuildTests
{
    [Fact]
    public void ThePackageReaderAdmitsEveryListedRole()
    {
        string source = new('a', 40);
        ListedRole[] roles = ReadList();
        Assert.Equal(["service", "agent"], roles.Select(role => role.Role));
        foreach (ListedRole role in roles)
        {
            byte[] image = WindowsNativeEpochTests.Image(role.Role, schema: 2, features: role.Features, capabilities: role.Capabilities);
            NativeArtifact artifact = NativeArtifact.Inspect([.. image], role.Role, source);
            Assert.Equal(role.Features, artifact.Features);
            Assert.Equal(role.Capabilities, artifact.Capabilities);
        }
    }

    // build/NativeRoles.ps1 supplies the images it built and reads the records
    // this writes beside them. A refused image fails here and leaves no record.
    [Fact]
    public void SuppliedReleaseImagesAreAdmittedAndRecorded()
    {
        string? images = Environment.GetEnvironmentVariable("OPENBLADE_NATIVE_ROLE_IMAGES");
        if (images is null) { return; }
        string source = Environment.GetEnvironmentVariable("OPENBLADE_NATIVE_SOURCE") ?? throw new InvalidDataException();
        foreach (ListedRole role in ReadList())
        {
            string path = Path.Combine(images, role.Binary);
            NativeArtifact artifact = NativeArtifact.Inspect([.. File.ReadAllBytes(path + ".exe")], role.Role, source);
            File.WriteAllBytes(path + ".record", artifact.Encode());
        }
    }

    private static ListedRole[] ReadList()
    {
        using JsonDocument list = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "NativeRoleFeatures.json")));
        static string Joined(JsonElement role, string name) => string.Join(',', role.GetProperty(name).EnumerateArray().Select(value => value.GetString()));
        return [.. list.RootElement.GetProperty("roles").EnumerateArray().Select(role => new ListedRole(
            role.GetProperty("role").GetString()!, role.GetProperty("binary").GetString()!, Joined(role, "features"), Joined(role, "capabilities")))];
    }

    private sealed record ListedRole(string Role, string Binary, string Features, string Capabilities);
}
