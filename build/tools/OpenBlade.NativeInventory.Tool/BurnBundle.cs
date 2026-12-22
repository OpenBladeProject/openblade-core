using System.Buffers.Binary;
using System.Globalization;
using System.Reflection.PortableExecutable;
using System.Xml.Linq;
using OpenBlade.Deployment;

namespace OpenBlade.NativeInventoryTool;

internal sealed record DeclaredFile(int Length, string Sha512);

// Finds the parts of an installer that the tool measures or compares.
// The production extractor validates the whole layout.
internal readonly record struct BurnBundle(long UxOffset, long UxLength, long AttachedOffset, long AttachedLength)
{
    private static readonly XNamespace Burn = "http://wixtoolset.org/schemas/v4/2008/Burn";

    internal static BurnBundle Locate(Stream installer)
    {
        installer.Position = 0;
        using var pe = new PEReader(installer, PEStreamOptions.LeaveOpen);
        SectionHeader section = pe.PEHeaders.SectionHeaders.FirstOrDefault(section => section.Name == ".wixburn");
        Span<byte> burn = stackalloc byte[56];
        if (section.SizeOfRawData < burn.Length)
        {
            throw new InvalidDataException("The installer is not a Burn bundle.");
        }

        installer.Position = section.PointerToRawData;
        installer.ReadExactly(burn);
        uint stub = U32(burn, 24), certificate = U32(burn, 32), certificateSize = U32(burn, 36), ux = U32(burn, 48);
        // In a signed bundle, the engine's own certificate table sits between the two cabinets.
        long attached = certificateSize == 0 ? (long)stub + ux : (long)certificate + certificateSize;
        return new(stub, ux, attached, U32(burn, 52));
    }

    // The size and hash that Burn checks for each file of the packages, by its path in the installer.
    internal Dictionary<string, DeclaredFile> ReadDeclaredFiles(Stream installer)
    {
        var ux = BurnFixtureCabinet.Open(installer, checked((int)UxOffset), checked((int)UxLength), ux: true,
            int.MaxValue, int.MaxValue, CancellationToken.None, authored: true);
        using var manifest = new MemoryStream(ux.Extract("0", CancellationToken.None), writable: false);
        return XDocument.Load(manifest).Root!.Elements(Burn + "Payload").ToDictionary(
            payload => (string)payload.Attribute("FilePath")!,
            payload => new DeclaredFile(
                int.Parse((string)payload.Attribute("FileSize")!, NumberStyles.None, CultureInfo.InvariantCulture),
                ((string)payload.Attribute("Hash")!).ToLowerInvariant()),
            StringComparer.Ordinal);
    }

    private static uint U32(ReadOnlySpan<byte> bytes, int offset) => BinaryPrimitives.ReadUInt32LittleEndian(bytes[offset..]);
}
