using System.Runtime.Versioning;
using System.Security.Cryptography;

namespace OpenBlade.NativeCustody;

// The order of native packages is the `sequence` their manifests sign: the UTC
// time of signing in seconds, one order for Stable and Nightly. LocalDev numbers
// its packages itself. Version words take no part.
//
// No native package starts here below the highest sequence that ran here, because
// the journals can be newer than such a package reads. An equal sequence is a
// repair and must be the same package. What ran is read from the kept epochs,
// each checked against its own signed manifest. An epoch that may have run and
// cannot be checked refuses every native package.
//
// Managed versions are not ordered here: they go back as far as they can read.
[SupportedOSPlatform("windows")]
internal static class NativePackageOrder
{
    private const int MaximumEpochs = 4096, MaximumSelections = 16384;

    // The caller holds the store's writer. This only reads.
    internal static void RequireNotOlder(WindowsNativeEpochFiles files, INativePackageAuthenticator trust, IAuthenticatedNativePackage incoming) =>
        RequireNotOlder(files, trust, new NativeSignedRelease(incoming.Installation, incoming.Sequence, incoming.Manifest));

    internal static void RequireNotOlder(WindowsNativeEpochFiles files, INativePackageAuthenticator trust, NativeSignedRelease incoming)
    {
        var selected = SelectedPackages(files);
        foreach (string epoch in Epochs(files).Union(selected.Keys, StringComparer.Ordinal))
        {
            if (Read(epoch, () => MayHaveRun(files, epoch, selected.ContainsKey(epoch))
                ? Kept(files, trust, epoch, selected.GetValueOrDefault(epoch)) : null, trust) is not { } ran) { continue; }
            if (ran.Installation != incoming.Installation)
            { throw new InvalidDataException("A native package of another installation ran on this computer."); }
            if (incoming.Sequence < ran.Sequence)
            { throw new NativeRecoveryException(NativeRecoveryReason.OlderThanHistory, "A newer OpenBlade version already ran on this computer. Install the newest version."); }
            if (incoming.Sequence == ran.Sequence && !incoming.Manifest.AsSpan().SequenceEqual(ran.Manifest))
            { throw new NativeRecoveryException(NativeRecoveryReason.OlderThanHistory, "Another OpenBlade package with the same release number already ran on this computer. Install the newest version."); }
        }
    }

    private static List<string> Epochs(WindowsNativeEpochFiles files)
    {
        var epochs = Directory.EnumerateDirectories(files.Root).Select(path => Path.GetFileName(path)!)
            .Where(name => name != "owner").Take(MaximumEpochs + 1).ToList();
        return epochs.Count <= MaximumEpochs && epochs.TrueForAll(name => NativeCanonical.IsHex(name, 32)) ? epochs
            : throw new NativeRecoveryException(NativeRecoveryReason.PackageHistoryUnreadable, "The native store holds an unknown folder or too many versions.");
    }

    // The package each selected epoch was published with. Only a selected epoch
    // can have been started, and the record outlives a lost epoch folder.
    private static Dictionary<string, string> SelectedPackages(WindowsNativeEpochFiles files) => Read(files.Root, () =>
    {
        var packages = new Dictionary<string, string>(StringComparer.Ordinal);
        int count = 0;
        foreach (string path in Directory.EnumerateFiles(files.Root, "selection-*.bin"))
        {
            var record = NativeEpochRecord.Parse(ManagedMailboxRecovery.Read(files, path));
            if (++count > MaximumSelections || !packages.TryAdd(record.Epoch, record.Package) && packages[record.Epoch] != record.Package)
            { throw new InvalidDataException("Native selections name different packages, or there are too many."); }
        }
        return packages;
    });

    // Setup records a submission before it asks Windows to start the epoch, and
    // the native launcher records its launch before it runs. An epoch that was
    // selected has its attempts folder; one that lost it may have run.
    private static bool MayHaveRun(WindowsNativeEpochFiles files, string epoch, bool selected)
    {
        string directory = Path.Combine(files.Root, epoch), attempts = Path.Combine(directory, "attempts");
        return WindowsNativeEpochFiles.Present(Path.Combine(directory, "submission.bin")) || WindowsNativeEpochFiles.Present(Path.Combine(directory, "Committed.bin"))
            || (WindowsNativeEpochFiles.Present(attempts)
                ? Directory.EnumerateFileSystemEntries(attempts).Any(entry => Path.GetFileName(entry) != "custody.lock")
                : selected);
    }

    private static NativeSignedRelease Kept(WindowsNativeEpochFiles files, INativePackageAuthenticator trust, string epoch, string? selected)
    {
        byte[] Record(string name) => ManagedMailboxRecovery.Read(files, Path.Combine(files.Root, epoch, name));
        var origin = NativeEpochRecord.Parse(Record("origin.bin"));
        byte[] package = Record("package.bin"), manifest = Record("release.json"), signature = Record("release.sig"), projection = Record("verification.bin");
        var (_, fields) = NativePackageRecipe.ReadPackageRecord(package);
        if (origin.Epoch != epoch || origin.Package != (selected ?? origin.Package) || origin.Package != NativeCanonical.Digest(package)
            || fields[4] != NativeCanonical.Digest(manifest) || fields[5] != NativeCanonical.Digest(signature) || fields[11] != NativeCanonical.Digest(projection))
        { throw new InvalidDataException("Native package records differ."); }
        var release = trust.AuthenticateKeptRelease(manifest, signature, projection);
        return release.Installation == origin.Installation ? release
            : throw new InvalidDataException("Native package and epoch name different installations.");
    }

    // What cannot be read is unknown, never absent. A build without a trust domain keeps its own refusal.
    private static T Read<T>(string name, Func<T> read, INativePackageAuthenticator? trust = null)
    {
        try { return read(); }
        catch (Exception error) when (error is IOException or InvalidDataException or UnauthorizedAccessException or CryptographicException
            || trust?.IsAuthenticationFailure(error) == true)
        { throw new NativeRecoveryException(NativeRecoveryReason.PackageHistoryUnreadable, "OpenBlade cannot tell which version last ran on this computer: " + name, error); }
    }
}
