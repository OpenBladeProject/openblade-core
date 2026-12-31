using System.Diagnostics;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;
using OpenBlade.NativePackages;

namespace OpenBlade.Setup;

// Keeps the signed package that Setup installs the managed Service from, so that this Service can enroll with it. A native
// version takes over only from an enrolled Service. Nothing here is needed to install or run OpenBlade, so every failure
// is only logged: the Service then runs without an enrollment.
internal sealed class SetupReleasePackage(ReleaseNativePackageTrust trust, Func<WindowsNativeEpochFiles> openStore)
{
    internal const string CopyName = "incoming-installer.tmp";
    private const int CopyBufferBytes = 1 << 20;
    // What was selected before, while this Setup's own selection stands.
    private (string? Digest, bool Replaced) previous;

    // `bundlePath` is the file the user started. That file is in a folder the user can change, so only its private copy is
    // read. `openInstallation` gives the installed files, which must be the ones in the signed package.
    internal async Task KeepAsync(string? bundlePath, Func<WindowsNativeEpochFiles> openInstallation, CancellationToken token)
    {
        if (bundlePath is null) { return; }
        try
        {
            using var files = openStore();
            using var exclusion = Lock(files);
            // The Service that this Setup starts asks the same, and would not enroll.
            ManagedMailboxHistory.RequireDomain(files, trust.Domain);
            using var copy = await CopyAsync(bundlePath, files, token);
            if (InstallerTrailer.Read(copy, token) is not { } release)
            {
                Trace.TraceInformation("This installer has no release signature, so its package was not kept.");
                return;
            }
            using var package = await trust.OpenIncomingManagedAsync(release.Bundle, copy, release.Manifest, release.Signature, token);
            _ = package.AuthenticateInstalled(openInstallation());
            string? selected = SelectedOrNone(files);
            package.Preserve(files);
            // Set before the removal, which can fail: the new package is selected from here on.
            previous = (selected, Replaced: true);
            ManagedMailboxKeptPackages.RemoveUnneeded(files, selected);
        }
        catch (Exception failure) when (!token.IsCancellationRequested)
        {
            DiagnosticTrace.TraceException(nameof(SetupReleasePackage), nameof(KeepAsync), failure);
        }
    }

    // A damaged selection selects nothing, for the Service too. Without this, no later install could replace it.
    private static string? SelectedOrNone(WindowsNativeEpochFiles files)
    {
        try { return ManagedMailboxKeptPackages.Selected(files); }
        catch (InvalidDataException damaged)
        {
            DiagnosticTrace.TraceException(nameof(SetupReleasePackage), nameof(SelectedOrNone), damaged);
            return null;
        }
    }

    // For a Setup that failed. The Service that is put back enrolls with its own package again. Where nothing was selected
    // before, or the selection was damaged, it runs without an enrollment, as it did before.
    internal void Restore()
    {
        if (!previous.Replaced) { return; }
        try
        {
            using var files = openStore();
            using var exclusion = Lock(files);
            ManagedMailboxKeptPackages.Select(files, previous.Digest);
        }
        catch (Exception failure)
        {
            DiagnosticTrace.TraceException(nameof(SetupReleasePackage), nameof(Restore), failure);
        }
    }

    // A managed Service holds this lock while it runs.
    private static FileStream Lock(WindowsNativeEpochFiles files) => files.AcquireServiceCustody(Path.Combine(files.Root, "exclusion.lock"));

    private static async Task<FileStream> CopyAsync(string bundlePath, WindowsNativeEpochFiles files, CancellationToken token)
    {
        await using var source = new FileStream(bundlePath, FileMode.Open, FileAccess.Read, FileShare.Read | FileShare.Delete, bufferSize: 0);
        long left = source.Length;
        if (left > InstallerTrailer.MaximumFileBytes) { throw new InvalidDataException("The started file is larger than a release can be."); }
        var copy = files.CreateTransientFile(Path.Combine(files.Root, CopyName));
        try
        {
            byte[] buffer = new byte[CopyBufferBytes];
            while (left > 0)
            {
                int read = await source.ReadAsync(buffer.AsMemory(0, (int)Math.Min(buffer.Length, left)), token);
                if (read == 0) { throw new EndOfStreamException("The started file changed while it was copied."); }
                await copy.WriteAsync(buffer.AsMemory(0, read), token);
                left -= read;
            }
            await copy.FlushAsync(token);
            return copy;
        }
        catch
        {
            await copy.DisposeAsync();
            throw;
        }
    }
}
