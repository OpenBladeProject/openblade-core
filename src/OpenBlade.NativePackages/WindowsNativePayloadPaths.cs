using OpenBlade.NativeCustody;

namespace OpenBlade.NativePackages;

// Where one bundle keeps its native inventory and role images.
//
// Separate is the layout to author. Its folder holds the native files and nothing else, so a complete
// managed payload can sit beside it. The shared layouts are read only for bundles made before it:
// their native roles take the paths of the managed Service and Session Agent executables.
internal sealed class WindowsNativePayloadPaths
{
    private const string SeparateFolder = @"payload\" + NativePayloadFolder.Name;
    private readonly string prefix;
    private readonly bool installedNames;

    // Whether the installed names belong to the native roles, even where the layout does not use them.
    // In the separate layout they belong to the managed executables.
    private readonly bool reservesInstalledNames;

    private WindowsNativePayloadPaths(string folder, bool installedNames, bool reservesInstalledNames)
    {
        prefix = folder + '\\';
        this.installedNames = installedNames;
        this.reservesInstalledNames = reservesInstalledNames;
    }

    internal static WindowsNativePayloadPaths Separate { get; } =
        new(SeparateFolder, installedNames: false, reservesInstalledNames: false);
    internal static WindowsNativePayloadPaths SharedAuthored { get; } =
        new("payload", installedNames: true, reservesInstalledNames: true);
    internal static WindowsNativePayloadPaths SharedFixture { get; } =
        new("payload", installedNames: false, reservesInstalledNames: true);

    internal string Inventory => prefix + WindowsNativeRoleInventory.ResourceName;

    internal string Role(WindowsNativeRole role) => prefix + (installedNames
        ? WindowsNativeRoleInventory.InstalledFileName(role)
        : WindowsNativeRoleInventory.FileName(role));

    // One path in the separate folder commits the whole bundle to that layout. A reader
    // then refuses a partial or mixed bundle and never falls back to a shared layout.
    internal static WindowsNativePayloadPaths Select(IEnumerable<string> declaredPaths, bool authored) =>
        declaredPaths.Any(IsInSeparateFolder) ? Separate : authored ? SharedAuthored : SharedFixture;

    // Both shared layouts have one inventory path.
    internal static bool IsInventory(string path) =>
        path == Separate.Inventory || path == SharedAuthored.Inventory;

    internal static bool IsInSeparateFolder(string path) =>
        path.Equals(SeparateFolder, StringComparison.OrdinalIgnoreCase)
        || path.StartsWith(Separate.prefix, StringComparison.OrdinalIgnoreCase);

    // Finds a role's file wherever it is declared, so a stray copy is refused by its path.
    internal bool Names(WindowsNativeRole role, string leaf) =>
        leaf.Equals(WindowsNativeRoleInventory.FileName(role), StringComparison.OrdinalIgnoreCase)
        || (reservesInstalledNames
            && leaf.Equals(WindowsNativeRoleInventory.InstalledFileName(role), StringComparison.OrdinalIgnoreCase));
}
