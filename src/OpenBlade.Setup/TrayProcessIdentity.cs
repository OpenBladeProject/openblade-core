namespace OpenBlade.Setup;

public static class TrayProcessIdentity
{
    public static bool IsExactInstalledExecutable(string? candidatePath, string installedPath) =>
        !string.IsNullOrWhiteSpace(candidatePath)
        && Path.IsPathFullyQualified(candidatePath)
        && string.Equals(
            Path.GetFullPath(candidatePath),
            Path.GetFullPath(installedPath),
            StringComparison.OrdinalIgnoreCase);

    // A program of that name anywhere below the folder.
    internal static bool IsInFolder(string? candidatePath, string folder, string fileName) =>
        !string.IsNullOrWhiteSpace(candidatePath)
        && Path.IsPathFullyQualified(candidatePath)
        && Path.GetFullPath(candidatePath).StartsWith(Path.GetFullPath(folder) + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase)
        && Path.GetFileName(candidatePath).Equals(fileName, StringComparison.OrdinalIgnoreCase);
}
