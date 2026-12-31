using System.Buffers.Binary;
using System.Collections.Immutable;
using System.Reflection.PortableExecutable;
using System.Security.Cryptography;

namespace OpenBlade.NativePackages;

// The order is the digest order of the inventory.
internal enum WindowsNativeRole
{
    Service,
    SessionAgent,
    FanStopGuardian,
}

// The value is the version in the inventory's header. Each version lists the first roles of
// WindowsNativeRole, no more and no fewer.
internal enum WindowsNativeInventoryVersion
{
    ServiceAndAgent = 1,
    WithFanStopGuardian = 2,
}

internal enum WindowsNativeInventoryAuthority
{
    ScratchFixture,
    ProductPayload,
}

internal sealed record WindowsNativeBuildIdentity(string SourceRevision, Version ProductVersion);

internal sealed record WindowsNativePayloadIdentity(string PackageSha256, WindowsNativeBuildIdentity Build);

// Only the trusted payload reader may construct this claim. It must read the fixed resource
// from the same authenticated package snapshot, after deciding its purpose independently.
internal sealed record AuthenticatedWindowsNativeInventory(
    WindowsNativeInventoryAuthority Authority,
    WindowsNativePayloadIdentity Identity,
    ImmutableArray<byte> Resource);

internal sealed record WindowsNativeInventoryEntry(
    string FilePath,
    string OwnerPackageId,
    string? AttachedContainerId,
    ImmutableArray<byte> Resource);

// A snapshot binds bytes to a selected release. Product admission is a separate decision.
internal sealed record WindowsNativeInventorySnapshot(
    WindowsNativePayloadIdentity Identity,
    ImmutableArray<byte> Resource);

internal sealed class WindowsNativeRoleInventory
{
    internal const string ResourceName = "OpenBlade.WindowsNativeRoleInventory.bin";
    internal const int MaximumRoleImageBytes = 64 * 1024 * 1024;
    private const int RevisionBytes = 20;
    private const int BuildBytes = RevisionBytes + (4 * sizeof(ushort));
    private const int DigestBytes = SHA256.HashSizeInBytes;

    private readonly ImmutableArray<string> sha256ByRole;

    private WindowsNativeRoleInventory(ImmutableArray<string> sha256ByRole) => this.sha256ByRole = sha256ByRole;

    internal static int ResourceSize(WindowsNativeInventoryVersion version) =>
        Header(version).Length + BuildBytes + (RoleCount(version) * DigestBytes);

    private static ReadOnlySpan<byte> Header(WindowsNativeInventoryVersion version) => version switch
    {
        WindowsNativeInventoryVersion.ServiceAndAgent => "OpenBlade.WindowsNativeRoles\0v1\0win-x64\0"u8,
        WindowsNativeInventoryVersion.WithFanStopGuardian => "OpenBlade.WindowsNativeRoles\0v2\0win-x64\0"u8,
        _ => throw new ArgumentOutOfRangeException(nameof(version)),
    };

    private static int RoleCount(WindowsNativeInventoryVersion version) => version switch
    {
        WindowsNativeInventoryVersion.ServiceAndAgent => 2,
        WindowsNativeInventoryVersion.WithFanStopGuardian => 3,
        _ => throw new ArgumentOutOfRangeException(nameof(version)),
    };

    internal static string FileName(WindowsNativeRole role) => role switch
    {
        WindowsNativeRole.Service => "openblade-windows-service-candidate.exe",
        WindowsNativeRole.SessionAgent => "openblade-windows-agent-candidate.exe",
        WindowsNativeRole.FanStopGuardian => "openblade-fan-stop-guardian.exe",
        _ => throw new ArgumentOutOfRangeException(nameof(role)),
    };

    internal static string InstalledFileName(WindowsNativeRole role) => role switch
    {
        WindowsNativeRole.Service => "OpenBlade.Service.exe",
        WindowsNativeRole.SessionAgent => "OpenBlade.SessionAgent.exe",
        WindowsNativeRole.FanStopGuardian => "OpenBlade.FanStop.Guardian.exe",
        _ => throw new ArgumentOutOfRangeException(nameof(role)),
    };

    // Build output alone is not a trust decision. Take every role from one controlled x64 build.
    // A caller that authors or reads the guardian's version must name it. The package readers take
    // the version from NativePackageRecipe, which decides whether a package may carry the guardian.
    internal static ImmutableArray<byte> CreateResource(
        WindowsNativeBuildIdentity build, Func<string, ImmutableArray<byte>> readBuildOutput,
        WindowsNativeInventoryVersion version = WindowsNativeInventoryVersion.ServiceAndAgent)
    {
        var resource = ImmutableArray.CreateBuilder<byte>(ResourceSize(version));
        resource.AddRange(Header(version));
        resource.AddRange(EncodeBuild(build));
        var distinct = new HashSet<string>(StringComparer.Ordinal);
        for (int role = 0; role < RoleCount(version); role++)
        {
            byte[] digest = HashNativeImage(readBuildOutput(FileName((WindowsNativeRole)role)));
            if (!distinct.Add(Convert.ToHexStringLower(digest)))
            {
                throw new InvalidDataException("The native role outputs must be distinct.");
            }

            resource.AddRange(digest);
        }

        return resource.MoveToImmutable();
    }

    // The caller supplies the selected release from existing signed-release verification.
    // The vetted adapter must reconcile declarations with physical members across containers.
    // It must account for aliases, reject ambiguous ownership or layout, and bound extraction
    // to ResourceSize. Each returned entry represents a uniquely resolved declaration and member.
    internal static Task<WindowsNativeInventorySnapshot> ReadVerifiedPackageAsync(
        string installerPath,
        OpenBladeVerifiedRelease release,
        WindowsNativePayloadIdentity selected,
        Func<Stream, CancellationToken, ImmutableArray<WindowsNativeInventoryEntry>> extract,
        CancellationToken cancellationToken = default) =>
        WithVerifiedSnapshotAsync(installerPath, release, selected, (snapshot, token) =>
        {
            var entries = extract(snapshot, token);
            token.ThrowIfCancellationRequested();
            return ReadInventory(selected, entries);
        }, cancellationToken);

    internal static async Task<T> WithVerifiedSnapshotAsync<T>(
        string installerPath, OpenBladeVerifiedRelease release, WindowsNativePayloadIdentity selected,
        Func<Stream, CancellationToken, T> read, CancellationToken cancellationToken)
    {
        if (!OperatingSystem.IsWindows())
        {
            throw new PlatformNotSupportedException("The installer snapshot requires Windows file sharing.");
        }

        OpenBladeReleaseManifest manifest = release.Manifest;
        var identity = new WindowsNativePayloadIdentity(
            manifest.InstallerSha256, new(manifest.SourceRevision, Version.Parse(manifest.Version)));
        if (manifest.SchemaVersion != OpenBladeReleaseManifestCodec.CurrentSchemaVersion
            || identity != selected
            || !Path.IsPathFullyQualified(installerPath)
            || !string.Equals(Path.GetFileName(installerPath), OpenBladeReleaseManifestCodec.InstallerFileName,
                StringComparison.Ordinal))
        {
            throw new InvalidDataException("The installer is not the selected standard LocalDev release.");
        }

        // On Windows this handle excludes writers and deletion through verification and extraction.
        // The adapter receives the same handle rewound to the beginning.
        await using FileStream snapshot = new(
            installerPath, FileMode.Open, FileAccess.Read, FileShare.Read, 81920, FileOptions.Asynchronous);
        await OpenBladeSignedReleaseVerifier.VerifyInstallerAsync(snapshot, release, cancellationToken)
            .ConfigureAwait(false);
        snapshot.Position = 0;
        T result = read(snapshot, cancellationToken);
        cancellationToken.ThrowIfCancellationRequested();
        return result;
    }

    private static WindowsNativeInventorySnapshot ReadInventory(
        WindowsNativePayloadIdentity identity, ImmutableArray<WindowsNativeInventoryEntry> entries)
    {
        if (entries.IsDefaultOrEmpty || entries.Length != 1
            || !WindowsNativePayloadPaths.IsInventory(entries[0].FilePath)
            || !string.Equals(entries[0].OwnerPackageId, "OpenBladeSetup", StringComparison.Ordinal)
            || !string.Equals(entries[0].AttachedContainerId, "WixAttachedContainer", StringComparison.Ordinal))
        {
            throw new InvalidDataException("The installer must contain one exact attached Setup inventory.");
        }

        ReadOnlySpan<byte> resource = entries[0].Resource.AsSpan();
        if (resource.Length != ResourceSize(WindowsNativeInventoryVersion.ServiceAndAgent))
        {
            throw new InvalidDataException("The attached Setup inventory has an invalid size.");
        }

        ImmutableArray<byte> bytes = [.. resource];
        _ = DecodeForBuild(identity.Build, bytes.AsSpan());
        return new(identity, bytes);
    }

    // No raw-inventory or expected-role-hash overload. The selector alone grants no trust.
    internal static WindowsNativeRoleInventory Bind(
        WindowsNativePayloadIdentity expected, Func<string, AuthenticatedWindowsNativeInventory?> authenticate)
    {
        if (!IsLowerHex(expected.PackageSha256, 2 * DigestBytes))
        {
            throw new InvalidDataException("The expected outer package SHA-256 is invalid.");
        }

        byte[] build = EncodeBuild(expected.Build);
        AuthenticatedWindowsNativeInventory? authenticated = authenticate(ResourceName);
        if (authenticated is null
            || authenticated.Authority != WindowsNativeInventoryAuthority.ProductPayload
            || authenticated.Identity != expected)
        {
            throw new InvalidDataException("The native inventory has no trust for the selected product payload.");
        }

        return Decode(build, authenticated.Resource.AsSpan(), WindowsNativeInventoryVersion.ServiceAndAgent);
    }

    // The caller states the version it admits. The resource never selects its own reader, so an
    // inventory with more or fewer roles is refused and its extra role cannot go unnoticed.
    internal static WindowsNativeRoleInventory DecodeForBuild(WindowsNativeBuildIdentity build, ReadOnlySpan<byte> resource,
        WindowsNativeInventoryVersion version = WindowsNativeInventoryVersion.ServiceAndAgent) => Decode(EncodeBuild(build), resource, version);

    private static WindowsNativeRoleInventory Decode(ReadOnlySpan<byte> build, ReadOnlySpan<byte> resource,
        WindowsNativeInventoryVersion version)
    {
        ReadOnlySpan<byte> header = Header(version);
        if (resource.Length != ResourceSize(version)
            || !resource.StartsWith(header)
            || !resource.Slice(header.Length, BuildBytes).SequenceEqual(build))
        {
            throw new InvalidDataException("The authenticated native inventory does not match the selected Windows x64 build.");
        }

        var digests = ImmutableArray.CreateBuilder<string>(RoleCount(version));
        for (var rest = resource[(header.Length + BuildBytes)..]; !rest.IsEmpty; rest = rest[DigestBytes..])
        {
            string digest = Convert.ToHexStringLower(rest[..DigestBytes]);
            if (digests.Contains(digest))
            {
                throw new InvalidDataException("The authenticated native inventory does not identify distinct roles.");
            }

            digests.Add(digest);
        }

        return new(digests.MoveToImmutable());
    }

    internal string GetExpectedSha256(WindowsNativeRole role) =>
        (uint)role < (uint)sha256ByRole.Length
            ? sha256ByRole[(int)role]
            : throw new ArgumentOutOfRangeException(nameof(role), role, "The inventory does not list this role.");

    internal void VerifyCandidate(WindowsNativeRole role, ImmutableArray<byte> image)
    {
        byte[] expected = Convert.FromHexString(GetExpectedSha256(role));
        if (!CryptographicOperations.FixedTimeEquals(expected, HashNativeImage(image)))
        {
            throw new InvalidDataException("The native image differs from the authenticated hash for its role.");
        }
    }

    private static byte[] EncodeBuild(WindowsNativeBuildIdentity build)
    {
        Version version = build.ProductVersion;
        // A Stable X.Y.Z has no fourth part and is listed with 0. LocalDev owns the two
        // highest major versions and always names all four parts.
        int fourth = version.Revision < 0 && version.Major < 65534 ? 0 : version.Revision;
        if (!IsLowerHex(build.SourceRevision, 2 * RevisionBytes)
            || (uint)version.Major > ushort.MaxValue || (uint)version.Minor > ushort.MaxValue
            || (uint)version.Build > ushort.MaxValue || (uint)fourth > ushort.MaxValue)
        {
            throw new InvalidDataException("A full Git revision and a product version of three parts, or four for LocalDev, are required.");
        }

        byte[] encoded = new byte[BuildBytes];
        Convert.FromHexString(build.SourceRevision).CopyTo(encoded, 0);
        BinaryPrimitives.WriteUInt16LittleEndian(encoded.AsSpan(RevisionBytes), (ushort)version.Major);
        BinaryPrimitives.WriteUInt16LittleEndian(encoded.AsSpan(RevisionBytes + 2), (ushort)version.Minor);
        BinaryPrimitives.WriteUInt16LittleEndian(encoded.AsSpan(RevisionBytes + 4), (ushort)version.Build);
        BinaryPrimitives.WriteUInt16LittleEndian(encoded.AsSpan(RevisionBytes + 6), (ushort)fourth);
        return encoded;
    }

    private static bool IsLowerHex(string text, int length) =>
        text.Length == length && text.All(c => c is >= '0' and <= '9' or >= 'a' and <= 'f');

    private static byte[] HashNativeImage(ImmutableArray<byte> image)
    {
        if (image.IsDefaultOrEmpty)
        {
            throw new InvalidDataException("A native role image is missing.");
        }

        using PEReader pe = new(image);
        PEHeaders headers = pe.PEHeaders;
        const Characteristics executable = Characteristics.ExecutableImage | Characteristics.Dll;
        if (headers.CoffHeader.Machine != Machine.Amd64
            || (headers.CoffHeader.Characteristics & executable) != Characteristics.ExecutableImage
            || headers.PEHeader?.Magic != PEMagic.PE32Plus
            || headers.PEHeader.CorHeaderTableDirectory.Size != 0)
        {
            throw new InvalidDataException("A native role must be a Windows x64 executable image.");
        }

        return SHA256.HashData(image.AsSpan());
    }
}
