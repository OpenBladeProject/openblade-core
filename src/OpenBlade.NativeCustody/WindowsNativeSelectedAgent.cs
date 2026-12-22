using System.Buffers.Binary;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.Versioning;
using System.Security.Cryptography;

namespace OpenBlade.NativeCustody;

// The committed native epoch's Session Agent, as the signed-in user may read
// it: every file it opens is one the public root lets Users read, and it takes
// no lock and writes nothing. It trusts the installer's protected custody (the
// owner, DACL, non-reparse and exact-path checks of each open) and does not
// authenticate the signed package again; the native Agent does that when it
// starts. The Agent image and its folders stay pinned until disposal.
[SupportedOSPlatform("windows")]
internal sealed class WindowsNativeSelectedAgent : IDisposable
{
    // WindowsNativeRoleInventory's resource: this header, the 20-byte source
    // revision, four version words, then the two role digests.
    private static ReadOnlySpan<byte> RolesHeader => "OpenBlade.WindowsNativeRoles\0v1\0win-x64\0"u8;
    private const int RevisionBytes = 20, VersionBytes = 4 * sizeof(ushort), DigestBytes = 2 * SHA256.HashSizeInBytes;

    private readonly WindowsNativeEpochFiles files;
    private readonly List<IDisposable> held = [];
    private readonly byte[] selected;

    private WindowsNativeSelectedAgent(WindowsNativeEpochFiles files, byte[] selected, NativeEpochRecord record)
    {
        this.files = files;
        this.selected = selected;
        AppDirectory = Path.Combine(files.Root, record.Epoch, "app");
    }

    internal string AppDirectory { get; }
    internal string AgentPath => Path.Combine(AppDirectory, "OpenBlade.SessionAgent.exe");
    internal string ServicePath => Path.Combine(AppDirectory, "OpenBlade.Service.exe");
    // The package's product version and source revision, for example
    // 0.87.2+<40 hex digits>. The native images carry no version resource.
    internal string Version { get; private set; } = string.Empty;

    // Null means that the managed backend is active. readServiceCommand
    // returns the OpenBlade service's configured command line, or null when
    // the service does not exist; it is not read when nothing has the store's name.
    internal static WindowsNativeSelectedAgent? OpenProduct(Func<string?> readServiceCommand) =>
        OpenProduct(WindowsNativeEpochFiles.ProductRoot, readServiceCommand);

    internal static WindowsNativeSelectedAgent? OpenProduct(string productRoot, Func<string?> readServiceCommand)
    {
        switch (WindowsNativeEpochFiles.ObserveStore(productRoot))
        {
            case NativeStorePresence.Absent: return null;
            // Any user can create an entry with this name and hide it from
            // others, so neither may stop the managed Agent. Setup lets Users
            // read the store it creates, and only administrators can point the
            // service into it, so the service decides whether it is in use.
            case NativeStorePresence.Foreign or NativeStorePresence.Unreadable:
                RequireServiceOutside(productRoot, readServiceCommand());
                return null;
            case NativeStorePresence.Present: return Open(WindowsNativeEpochFiles.OpenProductForReading(productRoot), readServiceCommand);
            default: throw new UnreachableException();
        }
    }

    // Owns files: the returned value holds them, and every other outcome
    // disposes them. The selection and the service configuration must name the
    // same backend. Setup changes them at different moments, so a disagreement
    // is an unfinished change, and neither Agent may start on it.
    internal static WindowsNativeSelectedAgent? Open(WindowsNativeEpochFiles files, Func<string?> readServiceCommand)
    {
        WindowsNativeSelectedAgent? value = null;
        try
        {
            byte[]? selected = files.ReadCurrent();
            WindowsNativeEpochTransaction.RequireFrontier(files, selected);
            var record = selected is null ? null : NativeEpochRecord.Parse(selected);
            string? service = readServiceCommand();
            if (record is null || record.Phase is NativeEpochPhase.Retired or NativeEpochPhase.Unresolved)
            {
                // Setup restores the managed service when an install fails
                // before native startup, and retires the epoch first.
                RequireServiceOutside(files.Root, service);
                files.Dispose();
                return null;
            }
            if (record.Phase != NativeEpochPhase.Committed)
            { throw new IOException("A native installation is in progress or was interrupted."); }
            value = new WindowsNativeSelectedAgent(files, selected!, record);
            if (!string.Equals(service, $"\"{value.ServicePath}\"", StringComparison.OrdinalIgnoreCase))
            { throw new IOException("The OpenBlade service is not configured for the selected native installation."); }
            value.Verify(record);
            value.RequireCurrent();
            return value;
        }
        catch
        {
            if (value is null) { files.Dispose(); } else { value.Dispose(); }
            throw;
        }
    }

    // A service that still names the store has no usable Agent.
    private static void RequireServiceOutside(string root, string? service)
    {
        if (service?.Contains(root + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase) == true)
        { throw new IOException("The OpenBlade service is configured for a native installation that is not selected."); }
    }

    // Refuses once Setup has published any other selection or started one.
    internal void RequireCurrent()
    {
        byte[]? current = files.ReadCurrent();
        if (!(current ?? []).AsSpan().SequenceEqual(selected)) { throw new IOException("The native selection changed."); }
        WindowsNativeEpochTransaction.RequireFrontier(files, current);
    }

    private void Verify(NativeEpochRecord record)
    {
        string directory = Path.Combine(files.Root, record.Epoch);
        held.Add(files.RetainDirectory(directory));
        held.Add(files.RetainDirectory(AppDirectory));
        byte[] Read(string name)
        {
            using var file = files.OpenFile(Path.Combine(directory, name));
            return WindowsNativeEpochFiles.ReadBounded(file);
        }
        if (!Read("Committed.bin").AsSpan().SequenceEqual(selected)) { throw new InvalidDataException("Native phase differs."); }
        if (ManagedMailboxRecovery.ReadOptional(files, Path.Combine(directory, "Retired.bin")) is not null)
        { throw new IOException("The selected native installation is being retired."); }
        var origin = NativeEpochRecord.Parse(Read("origin.bin"));
        if (origin.Phase != NativeEpochPhase.Provisional || origin with { Phase = record.Phase, Readiness = record.Readiness } != record)
        { throw new InvalidDataException("Native origin differs from its selection."); }
        byte[] package = Read("package.bin");
        string[] fields = NativeCanonical.ParseLines(package, "OpenBlade.NativePackage.v2", 13);
        string[] agent = NativeArtifact.RecordFields(NativeCanonical.Base64(fields[9], "OpenBlade.NativePackage"));
        byte[] roles = Read("roles.bin");
        if (NativeCanonical.Digest(package) != record.Package || fields[1] != record.Installation
            || agent[0] != record.AgentId || agent[1] != "agent" || NativeCanonical.Digest(roles) != fields[7])
        { throw new InvalidDataException("Native package differs from its selection."); }
        Version = ReadVersion(roles);
        // The package recipe is exactly these two images.
        if (!Directory.EnumerateFileSystemEntries(AppDirectory).Select(Path.GetFileName).Order(StringComparer.Ordinal)
                .SequenceEqual(new[] { "OpenBlade.Service.exe", "OpenBlade.SessionAgent.exe" }))
        { throw new InvalidDataException("Native installation contents differ."); }
        var image = files.OpenFile(AgentPath);
        held.Add(image);
        if (image.Length.ToString(CultureInfo.InvariantCulture) != agent[7] || Convert.ToHexStringLower(SHA256.HashData(image)) != agent[8])
        { throw new InvalidDataException("Native Session Agent image differs."); }
    }

    private static string ReadVersion(ReadOnlySpan<byte> roles)
    {
        if (roles.Length != RolesHeader.Length + RevisionBytes + VersionBytes + DigestBytes || !roles.StartsWith(RolesHeader))
        { throw new InvalidDataException("Native role inventory differs."); }
        ReadOnlySpan<byte> source = roles.Slice(RolesHeader.Length, RevisionBytes);
        ReadOnlySpan<byte> words = roles.Slice(RolesHeader.Length + RevisionBytes, VersionBytes);
        var version = new Version(BinaryPrimitives.ReadUInt16LittleEndian(words), BinaryPrimitives.ReadUInt16LittleEndian(words[2..]),
            BinaryPrimitives.ReadUInt16LittleEndian(words[4..]), BinaryPrimitives.ReadUInt16LittleEndian(words[6..]));
        return $"{version.ToString(version.Revision == 0 ? 3 : 4)}+{Convert.ToHexStringLower(source)}";
    }

    public void Dispose()
    {
        for (int i = held.Count - 1; i >= 0; i--) { held[i].Dispose(); }
        held.Clear();
        files.Dispose();
    }
}
