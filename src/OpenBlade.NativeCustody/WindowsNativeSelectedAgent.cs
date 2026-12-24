using System.Buffers.Binary;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.Versioning;
using System.Security.Cryptography;

namespace OpenBlade.NativeCustody;

// One role image whose bytes match the selected package's record.
internal sealed record NativeVerifiedImage(string File, long Size, string Sha256);

// The committed native epoch's Session Agent, as the signed-in user may read
// it: every file it opens is one the public root lets Users read, and it takes
// no lock and writes nothing. It trusts the installer's protected custody (the
// owner, DACL, non-reparse and exact-path checks of each open) and does not
// authenticate the signed package again; the native Agent does that when it
// starts. The Agent image and its folders stay pinned until disposal.
// The deployment broker and FirmwareSmoke read the same selection and also ask
// for VerifyImages, because they answer for the Service as well.
[SupportedOSPlatform("windows")]
internal sealed class WindowsNativeSelectedAgent : IDisposable
{
    // WindowsNativeRoleInventory's resource: a header, the 20-byte source
    // revision, four version words, then one digest for each role image.
    private const int RevisionBytes = 20, VersionBytes = 4 * sizeof(ushort);
    // OpenBladeReleaseManifestCodec reserves 65535.x.y.z for these builds.
    private const int LocalDevMajor = ushort.MaxValue;

    private readonly WindowsNativeEpochFiles files;
    private readonly List<IDisposable> held = [];
    private readonly byte[] selected;
    private readonly NativeEpochRecord record;
    private string[] package = [];
    private NativeVerifiedImage? agentImage;

    private WindowsNativeSelectedAgent(WindowsNativeEpochFiles files, byte[] selected, NativeEpochRecord record)
    {
        this.files = files;
        this.selected = selected;
        this.record = record;
        AppDirectory = Path.Combine(files.Root, record.Epoch, "app");
    }

    internal string AppDirectory { get; }
    internal string AgentPath => Path.Combine(AppDirectory, "OpenBlade.SessionAgent.exe");
    internal string ServicePath => Path.Combine(AppDirectory, "OpenBlade.Service.exe");
    // The package's product version and source revision, for example
    // 0.87.2+<40 hex digits>. The native images carry no version resource.
    internal string Version { get; private set; } = string.Empty;
    // The digest of package.bin, which names the signed installer, both of its
    // release files and every role image. Two epochs of one package share it.
    internal string PackageSha256 => record.Package;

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
            case NativeStorePresence.Foreign or NativeStorePresence.DeletePending or NativeStorePresence.Unreadable:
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
            value.Verify();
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
        if (WindowsNativeEpochFiles.RunsFromStore(root, service))
        { throw new IOException("The OpenBlade service is configured for a native installation that is not selected."); }
    }

    // Refuses once Setup has published any other selection or started one.
    internal void RequireCurrent()
    {
        byte[]? current = files.ReadCurrent();
        if (!(current ?? []).AsSpan().SequenceEqual(selected)) { throw new IOException("The native selection changed."); }
        WindowsNativeEpochTransaction.RequireFrontier(files, current);
    }

    // Every role image of the package in its order. Each stays pinned like the
    // Agent's. The caller still ends its own check with RequireCurrent.
    internal IReadOnlyList<NativeVerifiedImage> VerifyImages() =>
        [.. record.Recipe.Images.Select(image => image.File == agentImage!.File ? agentImage : VerifyImage(image))];

    private void Verify()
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
        byte[] bytes = Read("package.bin");
        (var recipe, package) = NativePackageRecipe.ReadPackageRecord(bytes);
        byte[] roles = Read("roles.bin");
        if (NativeCanonical.Digest(bytes) != record.Package || recipe != record.Recipe || package[1] != record.Installation
            || NativeCanonical.Digest(roles) != package[7])
        { throw new InvalidDataException("Native package differs from its selection."); }
        Version = ReadVersion(roles, recipe);
        if (!Directory.EnumerateFileSystemEntries(AppDirectory).Select(Path.GetFileName).Order(StringComparer.Ordinal)
                .SequenceEqual(recipe.Images.Select(image => image.File).Order(StringComparer.Ordinal)))
        { throw new InvalidDataException("Native installation contents differ."); }
        agentImage = VerifyImage(recipe.Images.Single(image => image.Role == "agent"));
    }

    private NativeVerifiedImage VerifyImage(NativePackageImage image)
    {
        string[] artifact = NativeArtifact.RecordFields(NativeCanonical.Base64(package[image.RecordField], "OpenBlade.NativePackage"));
        (string? id, string name) = image.Role switch
        {
            "service" => (record.ServiceId, "Service"),
            "agent" => (record.AgentId, "Session Agent"),
            NativePackageRecipe.GuardianRole => (record.GuardianId, "Fan Stop guardian"),
            _ => throw new UnreachableException(),
        };
        if (artifact[0] != id || artifact[1] != image.Role) { throw new InvalidDataException("Native package differs from its selection."); }
        var file = files.OpenFile(Path.Combine(AppDirectory, image.File));
        held.Add(file);
        string digest = Convert.ToHexStringLower(SHA256.HashData(file));
        if (file.Length.ToString(CultureInfo.InvariantCulture) != artifact[7] || digest != artifact[8])
        { throw new InvalidDataException($"Native {name} image differs."); }
        return new(image.File, file.Length, digest);
    }

    private static string ReadVersion(ReadOnlySpan<byte> roles, NativePackageRecipe recipe)
    {
        ReadOnlySpan<byte> header = recipe.InventoryHeader.AsSpan();
        if (roles.Length != header.Length + RevisionBytes + VersionBytes + recipe.Images.Length * SHA256.HashSizeInBytes || !roles.StartsWith(header))
        { throw new InvalidDataException("Native role inventory differs."); }
        ReadOnlySpan<byte> source = roles.Slice(header.Length, RevisionBytes);
        ReadOnlySpan<byte> words = roles.Slice(header.Length + RevisionBytes, VersionBytes);
        var version = new Version(BinaryPrimitives.ReadUInt16LittleEndian(words), BinaryPrimitives.ReadUInt16LittleEndian(words[2..]),
            BinaryPrimitives.ReadUInt16LittleEndian(words[4..]), BinaryPrimitives.ReadUInt16LittleEndian(words[6..]));
        // The product version of the managed files of the same build. BuildIdentity.ps1
        // composes it for a Nightly, whose number is the fourth part here, with a short
        // revision. A Stable build takes the SDK's text, and like a local-development
        // version, which keeps its four parts, it has the whole revision.
        string revision = Convert.ToHexStringLower(source);
        if (version.Major == LocalDevMajor) { return $"{version}+{revision}"; }
        string product = version.ToString(3);
        return version.Revision == 0 ? $"{product}+{revision}" : $"{product}-nightly.{version.Revision}+{revision[..8]}";
    }

    public void Dispose()
    {
        for (int i = held.Count - 1; i >= 0; i--) { held[i].Dispose(); }
        held.Clear();
        files.Dispose();
    }
}
