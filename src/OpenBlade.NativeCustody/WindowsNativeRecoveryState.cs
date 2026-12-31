using System.Collections.Frozen;
using System.Security.Cryptography;

namespace OpenBlade.NativeCustody;

internal enum NativeInstallationState { VerifiedBootstrap, Selected, InterruptedPublication, UnresolvedHistory }
internal enum NativeRecoveryReason
{
    UnknownBootstrapHistory, InterruptedPublication, LegacyLaunchEvidenceUnavailable,
    UnknownAttemptHistory, ActiveOrUnknownCustody, MissingAttemptDrain, FirmwareOwnerUnresolved, PreStartTransitionInterrupted,
    RetirementPublicationFailed, AttemptBudgetExhausted, AttemptHistoryOverLimit,
    OlderThanHistory, PackageHistoryUnreadable
}
internal sealed class NativeRecoveryException(NativeRecoveryReason reason, string message, Exception? inner = null) : IOException(message, inner)
{ internal NativeRecoveryReason Reason { get; } = reason; }
internal sealed record NativeInstallationInspection(NativeInstallationState State, byte[]? Selection);

[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal static class WindowsNativeRecoveryState
{
    private const int MaximumSupersededPreparations = 4096;

    // Every entry Begin creates in an epoch folder before its frontier write,
    // in the order it creates them. A folder that holds exactly a prefix of
    // this list stopped before its frontier write.
    private static string[] PreparationOrder(IEnumerable<string> images) =>
    [
        "app.reserved", "app", "verification.bin", "release.json", "release.sig", "package.bin", "roles.bin",
        .. images, "package.exe", "startup-owner.bin",
        "attempts.reserved", "attempts", @"attempts\custody.lock", "startup-policy.bin", "origin.bin", "Provisional.bin",
    ];

    private static readonly FrozenSet<string> AnyPreparation =
        PreparationOrder(NativePackageRecipe.KnownImages.Select(image => image.Entry)).ToFrozenSet(StringComparer.Ordinal);

    // Whether Begin creates this entry before its frontier write, for a package
    // of any version.
    internal static bool IsPreparationEntry(string name) => AnyPreparation.Contains(name);

    // Caller retains the root and exclusive epoch writer. Null current is not an
    // invitation to reset counters, reservations, mappings or unknown history.
    // With an incoming package that needs no mailbox handoff, a first install's
    // abandoned preparations of that identical package which stopped after
    // package.bin and before their frontier write do not fence Begin or
    // Setup's preflight (#1062). They are kept as they are and nothing reads
    // them as authority, but managed custody still refuses them as unretired
    // preparations (RequireSafe), as it does a folder an upgrade left behind.
    internal static NativeInstallationInspection Inspect(WindowsNativeEpochFiles files, IAuthenticatedNativePackage? incoming = null)
    {
        byte[]? selected = files.ReadCurrent();
        byte[]? frontier = WindowsNativeEpochTransaction.ReadFrontier(files);
        if (frontier is not null)
        {
            if (selected is not null && selected.AsSpan().SequenceEqual(frontier))
            { return new(NativeInstallationState.Selected, selected); }
            return new(NativeInstallationState.InterruptedPublication, frontier);
        }
        if (selected is not null) { return new(NativeInstallationState.UnresolvedHistory, selected); }
        using (var marker = files.OpenFile(Path.Combine(files.Root, "root.bin")))
        { WindowsNativeEpochFiles.RequireExact(marker, NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent")); }
        // The lock says nothing about history. Every caller created it first, but
        // for Setup's question before a managed install, which creates nothing.
        string[] names = Directory.EnumerateFileSystemEntries(files.Root).Select(Path.GetFileName).Where(name => name != "writer.lock").Order(StringComparer.Ordinal).ToArray()!;
        if (!names.SequenceEqual(new[] { "owner", "root.bin" })
            && !(incoming is { Service.RequiresMailboxHandoff: false } && OnlySupersededPreparations(files, names, incoming)))
        { return new(NativeInstallationState.UnresolvedHistory, null); }
        using var owner = NativeOwnerCustody.AcquireRetiredOwner(files);
        if (Directory.EnumerateFileSystemEntries(Path.Combine(files.Root, "owner")).Any(p => Path.GetFileName(p) != "writer.lock"))
        { return new(NativeInstallationState.UnresolvedHistory, null); }
        return new(NativeInstallationState.VerifiedBootstrap, null);
    }

    // The root holds the bootstrap entries plus, for each abandoned
    // preparation, its 32-hex epoch folder and that folder's reservation, and
    // every such folder is a preparation of exactly this package. Anything
    // else, including a reservation without its folder, stays history.
    private static bool OnlySupersededPreparations(WindowsNativeEpochFiles files, string[] names, IAuthenticatedNativePackage package)
    {
        string[] bootstrap = ["owner", "root.bin"];
        if (bootstrap.Any(name => !names.Contains(name, StringComparer.Ordinal))) { return false; }
        var extra = names.Where(name => !bootstrap.Contains(name, StringComparer.Ordinal)).ToArray();
        var epochs = extra.Where(name => !name.EndsWith(".reserved", StringComparison.Ordinal)).ToArray();
        if (epochs.Length > MaximumSupersededPreparations || extra.Length != 2 * epochs.Length) { return false; }
        string? packageDigest = null;
        foreach (string epoch in epochs)
        {
            if (!NativeCanonical.IsHex(epoch, 32) || !extra.Contains(epoch + ".reserved", StringComparer.Ordinal)
                || !SupersededPreparation(files, epoch, package, ref packageDigest))
            { return false; }
        }
        return true;
    }

    // Whether one epoch folder is an abandoned preparation of this identical
    // package that stopped before its frontier write: it holds a prefix of
    // PreparationOrder that includes package.bin, every file Begin derives
    // from the package is byte-identical, every record Begin derives from
    // the epoch names that epoch, ordinal 1 and no predecessor, and every
    // reservation is empty. Its frontier and current selection were never
    // written, so no reader can select it.
    // Handoff records (preparation.bin, managed-handoff.bin), submission,
    // attempt, drain, phase and retirement records are not in the list, so a
    // folder with any of them is history. A partial file differs. Read and
    // open failures propagate as themselves, so contention stays contention.
    private static bool SupersededPreparation(WindowsNativeEpochFiles files, string epoch, IAuthenticatedNativePackage package, ref string? packageDigest)
    {
        string directory = Path.Combine(files.Root, epoch);
        using var pin = files.RetainDirectory(directory);
        using (var reservation = files.OpenFile(directory + ".reserved")) { if (reservation.Length != 0) { return false; } }
        var roles = package.Roles();
        string[] order = PreparationOrder(roles.Select(role => role.Entry));
        var present = new List<string>();
        foreach (string entry in Directory.EnumerateFileSystemEntries(directory).Take(order.Length + 1))
        {
            string name = Path.GetFileName(entry);
            present.Add(name);
            if (name is "app" or "attempts")
            {
                if (!Directory.Exists(entry)) { return false; }
                present.AddRange(Directory.EnumerateFileSystemEntries(entry).Take(order.Length + 1).Select(child => name + @"\" + Path.GetFileName(child)));
            }
        }
        int count = present.Count;
        // Only a published package.bin names the package. A preparation that
        // stopped before it, including a reserved empty folder, stays history.
        if (count <= Array.IndexOf(order, "package.bin")) { return false; }
        if (count > order.Length || !present.Order(StringComparer.Ordinal).SequenceEqual(order.Take(count).Order(StringComparer.Ordinal)))
        { return false; }
        using var app = files.RetainDirectory(Path.Combine(directory, "app"));
        using var attempts = count > Array.IndexOf(order, "attempts") ? files.RetainDirectory(Path.Combine(directory, "attempts")) : null;
        byte[]? startupOwner = null, origin = null;
        foreach (string name in order.Take(count))
        {
            string path = Path.Combine(directory, name);
            if (name is "app" or "attempts") { continue; }
            if (name == @"attempts\custody.lock")
            {
                // Exclusive: nothing holds this preparation's custody.
                using var custody = files.AcquireServiceCustody(path);
                if (!Exact(custody, NativeCanonical.Lines("OpenBlade.NativeServiceCustody.v1", epoch))) { return false; }
                continue;
            }
            using var file = files.OpenFile(path);
            bool same = name switch
            {
                "app.reserved" or "attempts.reserved" => file.Length == 0,
                "verification.bin" => Exact(file, package.VerificationProjection),
                "release.json" => Exact(file, package.Manifest),
                "release.sig" => Exact(file, package.Signature),
                "package.bin" => Exact(file, package.Record),
                "roles.bin" => Exact(file, package.Inventory),
                "package.exe" => file.Length > 0 && Digest(file) == (packageDigest ??= PackageDigest(package)),
                "startup-owner.bin" => StartupOwner(file, epoch, out startupOwner),
                "startup-policy.bin" => StartupPolicy(file, epoch, package),
                "origin.bin" => Origin(file, epoch, package, startupOwner!, out origin),
                "Provisional.bin" => Exact(file, origin!),
                _ => roles.FirstOrDefault(role => role.Entry == name) is { } role && Image(file, role.Artifact),
            };
            if (!same) { return false; }
        }
        // The policy commits to the origin Begin publishes right after it.
        if (origin is not null)
        {
            using var policy = files.OpenFile(Path.Combine(directory, "startup-policy.bin"));
            if (NativeCanonical.ParseLines(WindowsNativeEpochFiles.ReadBounded(policy, 16384), "OpenBlade.NativeStartupPolicy.v1", 5)[1] != NativeCanonical.Digest(origin))
            { return false; }
        }
        return true;
    }

    private static bool Exact(FileStream file, byte[] expected)
    {
        try { WindowsNativeEpochFiles.RequireExact(file, expected); return true; }
        catch (InvalidDataException) { return false; }
    }

    private static bool Image(FileStream file, NativeArtifact artifact) =>
        file.Length == artifact.Size && Digest(file) == artifact.Sha256;

    internal static string Digest(FileStream file) => Convert.ToHexStringLower(SHA256.HashData(file));

    internal static string PackageDigest(IAuthenticatedNativePackage package)
    {
        using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
        using (var sink = new HashingStream(hash)) { package.CopyPackageTo(sink); }
        return Convert.ToHexStringLower(hash.GetHashAndReset());
    }

    private static bool StartupOwner(FileStream file, string epoch, out byte[]? bytes)
    {
        bytes = null;
        try
        {
            byte[] read = WindowsNativeEpochFiles.ReadBounded(file, 16384);
            if (NativeStartupOwner.Parse(read).Epoch != epoch) { return false; }
            bytes = read;
            return true;
        }
        catch (InvalidDataException) { return false; }
    }

    private static bool StartupPolicy(FileStream file, string epoch, IAuthenticatedNativePackage package)
    {
        try
        {
            string[] f = NativeCanonical.ParseLines(WindowsNativeEpochFiles.ReadBounded(file, 16384), "OpenBlade.NativeStartupPolicy.v1", 5);
            return f[0] == epoch && NativeCanonical.IsHex(f[1], 64) && f[2] == package.Service.Id && f[3] == package.Service.StartupPolicy;
        }
        catch (InvalidDataException) { return false; }
    }

    private static bool Origin(FileStream file, string epoch, IAuthenticatedNativePackage package, byte[] startupOwner, out byte[]? bytes)
    {
        bytes = null;
        try
        {
            byte[] read = WindowsNativeEpochFiles.ReadBounded(file, 16384);
            var record = NativeEpochRecord.Parse(read);
            var owner = NativeStartupOwner.Parse(startupOwner);
            if (record.Phase != NativeEpochPhase.Provisional || record.Epoch != epoch || record.Ordinal != 1
                || record.Predecessor != new string('0', 64) || record.Installation != package.Installation
                || record.Package != NativeCanonical.Digest(package.Record) || record.Request != owner.Request
                || record.ServiceId != package.Service.Id || record.AgentId != package.Agent.Id || record.GuardianId != package.Guardian?.Id
                || record.Owner != NativeCanonical.Digest(startupOwner))
            { return false; }
            bytes = read;
            return true;
        }
        catch (InvalidDataException) { return false; }
    }

    private sealed class HashingStream(IncrementalHash hash) : Stream
    {
        public override bool CanRead => false;
        public override bool CanSeek => false;
        public override bool CanWrite => true;
        public override long Length => throw new NotSupportedException();
        public override long Position { get => throw new NotSupportedException(); set => throw new NotSupportedException(); }
        public override void Flush() { }
        public override int Read(byte[] buffer, int offset, int count) => throw new NotSupportedException();
        public override long Seek(long offset, SeekOrigin origin) => throw new NotSupportedException();
        public override void SetLength(long value) => throw new NotSupportedException();
        public override void Write(byte[] buffer, int offset, int count) => hash.AppendData(buffer, offset, count);
        public override void Write(ReadOnlySpan<byte> buffer) => hash.AppendData(buffer);
    }
}
