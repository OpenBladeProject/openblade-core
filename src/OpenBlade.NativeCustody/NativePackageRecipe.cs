using System.Collections.Immutable;

namespace OpenBlade.NativeCustody;

// One role image of a package: its file in an epoch's app folder, its artifact role, and the
// package record field that holds its artifact record.
internal sealed record NativePackageImage(string File, string Role, int RecordField)
{
    // Its name below the epoch folder.
    internal string Entry => @"app\" + File;
}

// What one package version carries. The header of package.bin selects it, and every reader and
// writer takes the image list, the recipe name, the epoch record's version and the inventory layout
// from here, so a package never gains or loses a role on the way. The native readers state the same
// table in native_package/recipe.rs, and native-package-v3.json holds both to it.
internal sealed class NativePackageRecipe
{
    // Whether a package may carry the Fan Stop guardian. The stage that admits Fan Stop opens this
    // together with GUARDIAN_ADMITTED in native_package/recipe.rs. Until then every reader and
    // writer refuses such a package as a whole, before it uses any of its images.
    private const bool GuardianAdmitted = false;

    internal const string GuardianRole = "guardian";
    private const string PackageV3 = "OpenBlade.NativePackage.v3", EpochV2 = "OpenBlade.NativeEpoch.v2";
    private const int NameField = 10;

    private static readonly NativePackageImage ServiceImage = new("OpenBlade.Service.exe", "service", 8);
    private static readonly NativePackageImage AgentImage = new("OpenBlade.SessionAgent.exe", "agent", 9);
    // After every field of the two-role record, so those keep their positions.
    private static readonly NativePackageImage GuardianImage = new("OpenBlade.FanStop.Guardian.exe", GuardianRole, 12);

    private static NativePackageRecipe ServiceAndAgent { get; } = new()
    {
        Name = "two-executables-static-crt-system-imports-v2",
        PackageHeader = "OpenBlade.NativePackage.v2",
        PackageLines = 13,
        EpochHeader = "OpenBlade.NativeEpoch.v1",
        EpochLines = 12,
        InventoryVersion = 1,
        Images = [ServiceImage, AgentImage],
    };

    private static NativePackageRecipe WithGuardian { get; } = new()
    {
        Name = "three-executables-static-crt-system-imports-v3",
        PackageHeader = PackageV3,
        PackageLines = 14,
        EpochHeader = EpochV2,
        EpochLines = 13,
        InventoryVersion = 2,
        Images = [ServiceImage, AgentImage, GuardianImage],
    };

    // The images of every version, also of one this build does not admit: for a
    // reader that only tells an epoch's own files from foreign ones.
    internal static ImmutableArray<NativePackageImage> KnownImages { get; } = [.. ServiceAndAgent.Images.Union(WithGuardian.Images)];

    internal required string Name { get; init; }
    internal required string PackageHeader { get; init; }
    internal required int PackageLines { get; init; }
    internal required string EpochHeader { get; init; }
    internal required int EpochLines { get; init; }
    // The version in the header of roles.bin, which lists one digest for each image, in order.
    internal required int InventoryVersion { get; init; }
    internal ImmutableArray<byte> InventoryHeader => [.. System.Text.Encoding.ASCII.GetBytes($"OpenBlade.WindowsNativeRoles\0v{InventoryVersion}\0win-x64\0")];
    internal required ImmutableArray<NativePackageImage> Images { get; init; }
    internal bool HasGuardian => ReferenceEquals(this, WithGuardian);

#if OPENBLADE_NATIVE_PACKAGE_TESTS
    // Never present in product builds. It lasts for the calling test only, so other tests in the
    // same assembly still read the closed constant.
    private static readonly AsyncLocal<bool> AdmittedForTest = new();
    internal static void AdmitGuardianForTest(bool admitted = true) => AdmittedForTest.Value = admitted;
    internal static bool AdmitsGuardian => GuardianAdmitted || AdmittedForTest.Value;
#else
    internal static bool AdmitsGuardian => GuardianAdmitted;
#endif

    internal static NativePackageRecipe For(bool withGuardian)
    {
        if (!withGuardian) { return ServiceAndAgent; }
        if (!AdmitsGuardian) { throw new InvalidDataException("A native package with the Fan Stop guardian is not admitted."); }
        return WithGuardian;
    }

    internal static NativePackageRecipe OfEpochRecord(byte[] record) => For(HasHeader(record, EpochV2));

    // Whether the first line of an epoch or package record says that it has a guardian.
    internal static bool NamesGuardian(string header) => header is EpochV2 or PackageV3;
    internal static string NameIn(string packageHeader) => packageHeader == PackageV3 ? WithGuardian.Name : ServiceAndAgent.Name;

    // Whether this build reads the epoch records of this version at all.
    internal static bool AdmitsEpochRecord(byte[] record) => AdmitsGuardian || !HasHeader(record, EpochV2);

    internal static (NativePackageRecipe Recipe, string[] Fields) ReadPackageRecord(byte[] record)
    {
        var recipe = For(HasHeader(record, PackageV3));
        string[] fields = NativeCanonical.ParseLines(record, recipe.PackageHeader, recipe.PackageLines);
        if (recipe.HasGuardian && fields[NameField] != recipe.Name) { throw new InvalidDataException("Native package recipe differs from its version."); }
        return (recipe, fields);
    }

    // The two-role records keep the checks their readers already make. A guardian joins only the
    // Service and Session Agent of its own build.
    internal static void RequireOneBuild(string service, string agent, string? guardian)
    {
        if (guardian is null) { return; }
        ReadOnlySpan<char> nonce = guardian.AsSpan(0, guardian.Length - GuardianRole.Length);
        if (!service.AsSpan().StartsWith(nonce, StringComparison.Ordinal) || !agent.AsSpan().StartsWith(nonce, StringComparison.Ordinal))
        { throw new InvalidDataException("The native role images come from different builds."); }
    }

    private static bool HasHeader(byte[] record, string header) =>
        record.Length > header.Length && record[header.Length] == (byte)'\n'
        && System.Text.Ascii.Equals(record.AsSpan(0, header.Length), header);
}
