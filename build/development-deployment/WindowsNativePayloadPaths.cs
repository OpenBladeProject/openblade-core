using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment;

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

    private WindowsNativePayloadPaths(string folder, bool installedNames)
    {
        prefix = folder + '\\';
        this.installedNames = installedNames;
    }

    internal static WindowsNativePayloadPaths Separate { get; } = new(SeparateFolder, installedNames: false);
    internal static WindowsNativePayloadPaths SharedAuthored { get; } = new("payload", installedNames: true);
    internal static WindowsNativePayloadPaths SharedFixture { get; } = new("payload", installedNames: false);

    internal string Inventory => prefix + WindowsNativeRoleInventory.ResourceName;

    internal string Role(WindowsNativeRole role) => prefix + (installedNames
        ? WindowsNativeRoleInventory.InstalledFileName(role)
        : WindowsNativeRoleInventory.FileName(role));

    // One path in the separate folder commits the whole bundle to that layout. A reader
    // then refuses a partial or mixed bundle and never falls back to a shared layout.
    internal static WindowsNativePayloadPaths Select(IEnumerable<string> declaredPaths, bool authored) =>
        declaredPaths.Any(IsInSeparateFolder) ? Separate : authored ? SharedAuthored : SharedFixture;

    internal static bool IsInSeparateFolder(string path) =>
        path.Equals(SeparateFolder, StringComparison.OrdinalIgnoreCase)
        || path.StartsWith(Separate.prefix, StringComparison.OrdinalIgnoreCase);

    // Finds a role's file wherever it is declared, so a stray copy is refused by its path.
    // The managed executables own the installed names once the native roles have their own folder.
    internal bool Names(WindowsNativeRole role, string leaf) =>
        leaf.Equals(WindowsNativeRoleInventory.FileName(role), StringComparison.OrdinalIgnoreCase)
        || (this != Separate
            && leaf.Equals(WindowsNativeRoleInventory.InstalledFileName(role), StringComparison.OrdinalIgnoreCase));
}
