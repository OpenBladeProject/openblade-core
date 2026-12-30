using System.Text.Json;
using OpenBlade.NativePackages;

namespace OpenBlade.NativeInventoryTool;

// The build steps of a native package that need the production package reader.
// build/Publish-NativePackage.ps1 runs them; nothing here signs, installs or starts a file.
internal static class NativeInventoryToolApplication
{
    private const string Usage =
        "Usage: write <images> <bundle> <source revision> <version>; verify <installer> <bundle> <source revision> <version>";
    private static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);

    internal static int Run(string[] args, TextWriter output, TextWriter error)
    {
        try
        {
            if (args.Length != 5 || !Version.TryParse(args[4], out Version? version))
            {
                throw new ArgumentException(Usage);
            }

            var build = new WindowsNativeBuildIdentity(args[3], version);
            object result = args[0] switch
            {
                "write" => NativePayloadWriter.Write(args[1], args[2], build),
                "verify" => NativeBundleVerifier.Verify(args[1], args[2], build),
                _ => throw new ArgumentException(Usage),
            };
            output.WriteLine(JsonSerializer.Serialize(result, Json));
            return 0;
        }
        catch (Exception exception) when (exception is ArgumentException or IOException
            or InvalidDataException or UnauthorizedAccessException or BadImageFormatException or OverflowException)
        {
            error.WriteLine(exception.Message);
            return 1;
        }
    }
}
