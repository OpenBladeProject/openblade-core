using System.Collections.Immutable;
using System.Runtime.Versioning;

namespace OpenBlade.NativeCustody;

// What one Begin call reserved. Its caller keeps it, because a Begin that fails
// returns no transaction, and only this process can finish what it started.
internal sealed class NativeEpochReservation
{
    // Null until Begin is about to reserve its folder.
    internal string? Epoch { get; private set; }
    internal byte[]? Previous { get; private set; }
    // Set when retiring the epoch passed every check that nothing started from
    // it, also when a record could then not be written.
    internal bool ProvedNeverStarted { get; set; }
    internal void Bind(string epoch, byte[]? previous)
    {
        if (Epoch is not null) { throw new InvalidOperationException("A native reservation names one epoch only."); }
        Epoch = epoch; Previous = previous;
    }
}

// Writes the entries Begin puts in an epoch folder before its frontier write.
// A resumed preparation keeps each entry the failed Begin left, after checking
// that it holds exactly the bytes this same package and request produce, and
// writes only the missing ones. A torn or different entry refuses.
[SupportedOSPlatform("windows")]
internal sealed class WindowsNativeEpochPreparation(WindowsNativeEpochFiles files, IAuthenticatedNativePackage package,
    string directory, bool resume) : IDisposable
{
    // Evidence handles held from creation until RetainEvidence (#1062).
    private Dictionary<string, FileStream> written = new(StringComparer.Ordinal);
    private WindowsNativeEpochFiles.DirectoryLease? app;

    internal (NativeEpochRecord Record, byte[] Selection) Write(string epoch, byte[]? previous, Guid request, byte[] startupOwner,
        WindowsManagedMailboxTransfer.BeginLease? handoff, Action<NativeEpochBoundary>? testCrashBoundary)
    {
        string appDirectory = Path.Combine(directory, "app");
        Folder(appDirectory);
        // Pinned now, not after the frontier: a holder that refuses this pin
        // fails Begin while its preparation can still be superseded or fenced.
        app = files.RetainDirectory(appDirectory);
        Evidence("verification.bin", package.VerificationProjection);
        Evidence("release.json", package.Manifest);
        Evidence("release.sig", package.Signature);
        Publish("package.bin", package.Record);
        Keep("package.bin");
        Evidence("roles.bin", package.Inventory);
        foreach (var role in package.Roles()) { Image(role.Entry, role.Artifact, role.Image); }
        Hold("package.exe", package.CopyPackageTo, kept => WindowsNativeRecoveryState.Digest(kept) == WindowsNativeRecoveryState.PackageDigest(package));
        testCrashBoundary?.Invoke(NativeEpochBoundary.PackageWritten);
        Publish("startup-owner.bin", startupOwner);
        Keep("startup-owner.bin");
        var predecessor = previous is null ? null : NativeEpochRecord.Parse(previous);
        var record = new NativeEpochRecord(NativeEpochPhase.Provisional, epoch,
            previous is null ? new string('0', 64) : NativeCanonical.Digest(previous),
            checked((predecessor?.Ordinal ?? 0) + 1), package.Installation,
            NativeCanonical.Digest(package.Record), request.ToString("N"), package.Service.Id, package.Agent.Id,
            new string('0', 64), NativeCanonical.Digest(startupOwner), package.Guardian?.Id);
        byte[] selection = record.Encode();
        // Whoever can list a folder can open each entry of it for its
        // attributes, and an oplock taken that way holds up the Service that
        // publishes a record there or takes the custody. So this folder is
        // private. Every reader also accepts the listable one that earlier
        // builds made, and nothing changes it.
        Folder(Path.Combine(directory, "attempts"), isPrivate: true);
        Publish(@"attempts\custody.lock", NativeCanonical.Lines("OpenBlade.NativeServiceCustody.v1", epoch), privateCustody: true);
        Publish("startup-policy.bin", NativeCanonical.Lines("OpenBlade.NativeStartupPolicy.v1",
            epoch, NativeCanonical.Digest(selection), package.Service.Id, package.Service.StartupPolicy));
        // One atomic envelope contains BOTH origin and exact transfer. Each
        // interruption after positive preparation can recover the same bytes;
        // neither an origin-only nor a mapping-only crash gap is authority.
        handoff?.PublishPreparation(files, record);
        Publish("origin.bin", selection);
        Keep("origin.bin");
        handoff?.BindEpoch(files, record);
        testCrashBoundary?.Invoke(NativeEpochBoundary.OriginWritten);
        Publish("Provisional.bin", selection);
        testCrashBoundary?.Invoke(NativeEpochBoundary.PhaseWritten);
        return (record, selection);
    }

    // The transaction that selects this epoch owns the held evidence from here.
    internal (Dictionary<string, FileStream> Written, WindowsNativeEpochFiles.DirectoryLease App) TakeHeld()
    {
        var held = (written, app ?? throw new InvalidOperationException("Native app directory was not retained."));
        written = new(StringComparer.Ordinal); app = null;
        return held;
    }

    private bool Kept(string name) => resume && WindowsNativeEpochFiles.Present(Path.Combine(directory, name));
    private void Folder(string path, bool isPrivate = false) { if (resume) { files.CompleteDirectoryOnce(path, isPrivate); } else { files.CreateDirectoryOnce(path, isPrivate); } }
    private void Evidence(string name, byte[] bytes) => Hold(name, output => output.Write(bytes),
        kept => { WindowsNativeEpochFiles.RequireExact(kept, bytes); return true; });
    private void Image(string name, NativeArtifact artifact, ImmutableArray<byte> image) => Hold(name, output => output.Write(image.AsSpan()),
        kept => kept.Length == artifact.Size && WindowsNativeRecoveryState.Digest(kept) == artifact.Sha256);
    private void Hold(string name, Action<Stream> write, Func<FileStream, bool> matches)
    {
        string path = Path.Combine(directory, name);
        if (!Kept(name)) { written.Add(name, files.WriteHeldEvidence(path, write)); return; }
        var kept = files.OpenFile(path);
        written.Add(name, kept);
        if (!matches(kept)) { throw new InvalidDataException("An interrupted native preparation holds different bytes: " + name); }
    }
    private void Publish(string name, byte[] bytes, bool privateCustody = false)
    {
        string path = Path.Combine(directory, name);
        if (!Kept(name)) { files.Publish(path, bytes, privateCustody: privateCustody); return; }
        using var kept = files.OpenFile(path);
        WindowsNativeEpochFiles.RequireExact(kept, bytes);
    }
    // A published record RetainEvidence keeps is opened right after its
    // publication, before the frontier write, never again by name (#1062).
    private void Keep(string name) => written.Add(name, files.OpenFile(Path.Combine(directory, name)));

    public void Dispose()
    {
        foreach (var stream in written.Values) { stream.Dispose(); }
        written.Clear();
        app?.Dispose(); app = null;
    }
}
