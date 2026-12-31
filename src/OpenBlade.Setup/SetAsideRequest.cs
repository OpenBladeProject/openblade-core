using System.ComponentModel;
using System.Globalization;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;

namespace OpenBlade.Setup;

// The user's first yes, kept over the restart. File is the damaged record that
// the user was told of, and StartType what the Service had before Setup turned
// it off.
internal sealed record SetAsideRequest(string Id, string Boot, uint StartType, string File)
{
    private const string Header = "OpenBlade.SetupSetAsideRequest.v1";

    internal byte[] Encode() => NativeCanonical.Lines(Header, Id, Boot, StartType.ToString(CultureInfo.InvariantCulture), File);

    internal static SetAsideRequest Parse(byte[] bytes)
    {
        string[] fields = NativeCanonical.ParseLines(bytes, Header, 5);
        return NativeCanonical.IsHex(fields[0], 32) && uint.TryParse(fields[2], NumberStyles.None, CultureInfo.InvariantCulture, out uint start)
            ? new(fields[0], fields[1], start, fields[3]) : throw new InvalidDataException("The request to set records aside is damaged.");
    }
}

// The request's place in OpenBlade's own folder, which only administrators may
// change. It is written whole or not at all.
internal sealed class SetAsideRequestFile(string machineData, Func<string, WindowsNativeEpochFiles> openFolder)
{
    internal const string FileName = "set-aside-request.bin";
    private string Place => Path.Combine(machineData, FileName);

    internal bool Exists => WindowsNativeEpochFiles.Present(Place);

    // Null for a request that nobody can read. It says no yes.
    internal SetAsideRequest? Read()
    {
        try
        {
            using var folder = openFolder(machineData);
            using var file = folder.OpenFile(Place);
            return SetAsideRequest.Parse(WindowsNativeEpochFiles.ReadBounded(file));
        }
        catch (Exception failure) when (failure is IOException or InvalidDataException or UnauthorizedAccessException or Win32Exception)
        {
            DiagnosticTrace.TraceException(nameof(SetAsideRequestFile), nameof(Read), failure);
            return null;
        }
    }

    internal void Write(SetAsideRequest request)
    {
        using var folder = openFolder(machineData);
        folder.Publish(Place, request.Encode(), replace: true);
    }

    internal void Delete() => File.Delete(Place);
}
