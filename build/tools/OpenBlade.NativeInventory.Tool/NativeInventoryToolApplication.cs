using System.Text.Json;
using OpenBlade.NativePackages;

namespace OpenBlade.NativeInventoryTool;

// The build steps of a native package that need the production package reader. build/Publish-NativePackage.ps1
// runs the first two; the third is for signing a release. Nothing here signs, installs or starts a file.
internal static class NativeInventoryToolApplication
{
    private const string Usage =
        "Usage: write <images> <bundle> <source revision> <version>; verify <installer> <bundle> <source revision> <version>; "
        + "trailer <installer> <manifest> <signature> <output>";
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);

    internal static int Run(string[] args, TextWriter output, TextWriter error)
    {
        try
        {
            object result = args switch
            {
                ["write", var images, var bundle, var source, var version] => NativePayloadWriter.Write(images, bundle, Build(source, version)),
                ["verify", var installer, var bundle, var source, var version] => NativeBundleVerifier.Verify(installer, bundle, Build(source, version)),
                ["trailer", var installer, var manifest, var signature, var target] => InstallerTrailerWriter.Write(installer, manifest, signature, target),
                _ => throw new ArgumentException(Usage),
            };
            output.WriteLine(JsonSerializer.Serialize(result, Json));
            return 0;
        }
        catch (Exception exception) when (exception is ArgumentException or IOException
            or InvalidDataException or UnauthorizedAccessException or BadImageFormatException or OverflowException
            or OpenBladeReleaseVerificationException)
        {
            error.WriteLine(exception.Message);
            return 1;
        }
    }

    private static WindowsNativeBuildIdentity Build(string source, string version) =>
        new(source, Version.TryParse(version, out Version? parsed) ? parsed : throw new ArgumentException(Usage));
}
