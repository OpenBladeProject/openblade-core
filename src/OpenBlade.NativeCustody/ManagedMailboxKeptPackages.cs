using System.Runtime.Versioning;

namespace OpenBlade.NativeCustody;

// The signed managed packages that the handoff store keeps, one folder each, and
// the selection that names the one the installed Service enrolls with. The
// caller holds the store's exclusion.lock, so no managed Service is running.
[SupportedOSPlatform("windows")]
internal static class ManagedMailboxKeptPackages
{
    // The file of a package's folder that says that the others are whole.
    internal const string Marker = "verified.bin";
    private const string FolderPrefix = "build-";
    private const string SelectionHeader = "OpenBlade.ManagedMailboxBuildSelection.v1";

    internal static string DirectoryOf(WindowsNativeEpochFiles files, string digest) => Path.Combine(files.Root, FolderPrefix + digest);
    private static string SelectionOf(WindowsNativeEpochFiles files) => Path.Combine(files.Root, "build-current.bin");

    // A damaged selection is InvalidDataException, and it names nothing. A Service then does not enroll, and Setup writes a
    // new one.
    internal static string? Selected(WindowsNativeEpochFiles files)
    {
        if (ManagedMailboxRecovery.ReadOptional(files, SelectionOf(files)) is not { } selection) { return null; }
        string digest = NativeCanonical.ParseLines(selection, SelectionHeader, 2)[0];
        return NativeCanonical.IsHex(digest, 64) ? digest : throw new InvalidDataException("The selection of a kept managed package differs.");
    }

    // Without a digest nothing is selected, and the Service does not enroll.
    internal static void Select(WindowsNativeEpochFiles files, string? digest)
    {
        string selection = SelectionOf(files);
        if (digest is not null) { files.Publish(selection, NativeCanonical.Lines(SelectionHeader, digest), replace: true); }
        else if (WindowsNativeEpochFiles.Present(selection)) { files.RemoveFile(selection); }
    }

    // Each package is about 100 MB, and every update keeps one. Removes those
    // that nothing here names: not the selection, not `previous`, not the last
    // run and not a transfer, whose package every later start authenticates
    // again. A record that cannot be read throws before anything is removed. A
    // folder's empty reservation stays, as it does for every folder here.
    internal static void RemoveUnneeded(WindowsNativeEpochFiles files, string? previous)
    {
        var needed = new HashSet<string?>(StringComparer.Ordinal) { Selected(files), previous };
        if (files.ReadCurrent() is { } run) { needed.Add(PackageOf(files, run)); }
        foreach (string transfer in Directory.EnumerateFiles(files.Root, "transfer-*.bin"))
        { needed.Add(PackageOf(files, ManagedMailboxSelection.Parse(ManagedMailboxRecovery.Read(files, transfer)).Run)); }
        foreach (string folder in Directory.GetDirectories(files.Root, FolderPrefix + "*"))
        {
            string digest = Path.GetFileName(folder)[FolderPrefix.Length..];
            if (!NativeCanonical.IsHex(digest, 64) || needed.Contains(digest)) { continue; }
            files.EmptyDirectory(folder, Marker);
            Directory.Delete(folder);
        }
    }

    private static string PackageOf(WindowsNativeEpochFiles files, byte[] run) => ManagedMailboxBuildBinding.Parse(ManagedMailboxRecovery.Read(files,
        Path.Combine(files.Root, "run-binding-" + ManagedMailboxRun.Parse(run).Run + ".bin"))).Package;
}
