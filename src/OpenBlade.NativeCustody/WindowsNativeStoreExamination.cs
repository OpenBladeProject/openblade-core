using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.Versioning;
using System.Security.Cryptography;
using System.Text.Json;

namespace OpenBlade.NativeCustody;

// Looks at every record of a native store that its reader refused, and says what
// was seen in each. It changes nothing, admits nothing and decides nothing:
// NativeStoreAnswer.Judge does. The reader stops at the first thing it does not
// accept. This goes on, because a sign of another version in the last file
// outweighs damage in the first.
//
// It takes the store's own locks for that time, as far as they exist, and lists
// a folder only under its lock, so it never takes a record that is being written
// for a broken one.
[SupportedOSPlatform("windows")]
internal sealed class WindowsNativeStoreExamination : IDisposable
{
    private sealed record Record(string File, byte[] Bytes, NativeSight? Sight, string[] Fields)
    {
        internal bool Whole => Sight is null;
        internal string Digest { get; } = NativeCanonical.Digest(Bytes);
    }

    private const string Attempts = "attempts", Proofs = "retirement-proofs", Owner = "owner", History = @"owner\thermal-history", Journal = @"owner\thermal-mutation.journal";
    private static readonly string NoDigest = new('0', 64);
    private readonly WindowsNativeEpochFiles files;
    private readonly INativePackageAuthenticator trust;
    private readonly List<NativeStoreSight> sights = [];
    private readonly List<IDisposable> held = [];
    // Every entry found so far, by its path in the store.
    private readonly HashSet<string> there = new(StringComparer.Ordinal);
    private readonly SortedDictionary<string, Record?> selections = new(StringComparer.Ordinal);
    // The owner's last record, and the processes whose exit is recorded.
    private string[]? lastOwner;
    private readonly HashSet<string> exits = new(StringComparer.Ordinal);
    private bool unselectedRun;
    // Set while it looks at what a crash can leave half written: a version that Setup
    // never finished preparing, and files of the thermal history that no whole link names.
    private bool unfinished;

    private WindowsNativeStoreExamination(WindowsNativeEpochFiles files, INativePackageAuthenticator trust) { this.files = files; this.trust = trust; }

    // The installed store.
    internal static NativeStoreAnswer Examine(INativePackageAuthenticator trust, NativeStoreDeniedOwner? deniedOwner = null)
    {
        string root = WindowsNativeEpochFiles.ProductRoot, fanStop = FanStopReservation;
        NativeStoreAnswer Unopened(NativeStoreSight? sight) => NativeStoreAnswer.Judge(sight is null ? [] : [sight], sight is null ? NativeRunState.None : NativeRunState.Unknown, FanStop(fanStop));
        try
        {
            WindowsNativeEpochFiles.RequireLegacyStoreAbsent();
            switch (WindowsNativeEpochFiles.ObserveStore(root, deniedOwner))
            {
                case NativeStorePresence.Absent or NativeStorePresence.Foreign: return Unopened(null);
                case NativeStorePresence.DeletePending: return Unopened(new(root, NativeSight.Held));
            }
            using var files = WindowsNativeEpochFiles.OpenProductForReading(root);
            return Examine(files, trust, fanStop);
        }
        catch (Exception error) when (IsUnread(error)) { return Unopened(Unread(root, error)); }
    }

    internal static NativeStoreAnswer Examine(WindowsNativeEpochFiles files, INativePackageAuthenticator trust, string fanStopReservation)
    {
        using var examination = Hold(files, trust, fanStopReservation);
        return examination.Answer;
    }

    // The same look for whoever acts on it: until this is disposed, the locks
    // stay taken and every folder stays pinned, so the answer stays true.
    internal static WindowsNativeStoreExamination Hold(WindowsNativeEpochFiles files, INativePackageAuthenticator trust, string fanStopReservation)
    {
        var examination = new WindowsNativeStoreExamination(files, trust);
        try
        {
            examination.Root();
            examination.Answer = NativeStoreAnswer.Judge(examination.sights, examination.Run(), FanStop(fanStopReservation));
            return examination;
        }
        catch { examination.Dispose(); throw; }
    }

    internal NativeStoreAnswer Answer { get; private set; } = null!;
    internal static string FanStopReservation => Path.Combine(WindowsNativeEpochFiles.ManagedHandoffAnchor, "FanStopGuardian", "pending.json");

    public void Dispose()
    {
        for (int i = held.Count - 1; i >= 0; i--) { held[i].Dispose(); }
    }

    // Everything that Windows can refuse or fail with. None of it says anything
    // about the bytes.
    private static bool IsUnread(Exception error) => error is IOException or UnauthorizedAccessException or Win32Exception;
    internal static NativeStoreSight Unread(string file, Exception error) =>
        new(file, NativeCustodyAdmission.IsContention(error) ? NativeSight.Held : NativeSight.Unreadable, Error: error);

    private static NativeFanStopReservation FanStop(string reservation)
    {
        try { return WindowsNativeEpochFiles.Present(reservation) ? NativeFanStopReservation.Open : NativeFanStopReservation.None; }
        catch (Exception error) when (IsUnread(error)) { return NativeFanStopReservation.Unknown; }
    }

    private void See(string file, NativeSight sight) => sights.Add(new(file, sight, unfinished));

    // False, and seen, when Windows refused.
    private bool Try(string file, Action read)
    {
        try { read(); return true; }
        catch (Exception error) when (IsUnread(error)) { sights.Add(Unread(file, error)); return false; }
    }

    private string PathOf(string file) => Path.Combine(files.Root, file);
    private static string Number(ulong value) => value.ToString(CultureInfo.InvariantCulture);

    // False when the lock is there and cannot be taken. Without it a writer of this
    // version may be writing.
    private bool Lock(string file, Func<FileStream> take) =>
        Try(file, () => { if (WindowsNativeEpochFiles.Present(PathOf(file))) { held.Add(take()); } });

    // The names in a folder, in one order for every look. The folder stays
    // pinned, so none of them can be replaced by another file.
    private List<string> Names(string folder)
    {
        List<string> names = [];
        _ = Try(folder.Length == 0 ? "." : folder, () =>
        {
            held.Add(files.RetainDirectory(folder.Length == 0 ? files.Root : PathOf(folder)));
            names = [.. Directory.EnumerateFileSystemEntries(folder.Length == 0 ? files.Root : PathOf(folder)).Select(path => Path.GetFileName(path)).Order(StringComparer.Ordinal)];
        });
        there.UnionWith(names.Select(name => Path.Combine(folder, name)));
        // What a power loss leaves of a file that was never renamed into place.
        names.RemoveAll(name => name.Length == 44 && name.StartsWith("receipt-", StringComparison.Ordinal) && name.EndsWith(".tmp", StringComparison.Ordinal) && NativeCanonical.IsHex(name[8..40], 32));
        return names;
    }

    // One byte more than `maximum` tells a longer file.
    private byte[]? Read(string file, int maximum = NativeCanonical.MaximumRecordBytes)
    {
        byte[]? bytes = null;
        _ = Try(file, () => { using var stream = files.OpenFile(PathOf(file)); bytes = Read(stream, maximum); });
        return bytes;
    }
    private static byte[] Read(FileStream stream, int maximum)
    {
        byte[] bytes = new byte[Math.Min(stream.Length, maximum + 1L)];
        stream.ReadExactly(bytes);
        return bytes;
    }

    // A record with a name of its own. The words and keys of one that a digest
    // contradicts say nothing about its version; only its first line still does.
    private Record? Look(string file, IReadOnlyCollection<string> digests, params string[] names) => Read(file) is { } bytes ? Look(file, bytes, digests, names) : null;
    private Record Look(string file, byte[] bytes, IReadOnlyCollection<string> digests, params string[] names)
    {
        var (sight, fields) = digests.All(digest => digest == NativeCanonical.Digest(bytes)) ? NativeRecordFormat.Look(bytes, names)
            : (NativeRecordFormat.FirstLine(bytes, names) ?? NativeSight.Differs, []);
        if (sight is { } seen) { See(file, seen); }
        return new(file, bytes, sight, fields);
    }
    private Record? Find(string file, IReadOnlyCollection<string> digests, params string[] names)
    {
        if (there.Contains(file)) { return Look(file, digests, names); }
        if (digests.Count != 0) { See(file, NativeSight.Gone); }
        return null;
    }
    // A field that names the record's own place cannot name another one.
    private Record? Fits(Record? record, Func<string[], bool> fits)
    {
        if (record is not { Whole: true } || fits(record.Fields)) { return record; }
        See(record.File, NativeSight.Broken);
        return record with { Sight = NativeSight.Broken, Fields = [] };
    }
    // A file without a first line of its own, which only a digest can judge.
    private bool Matches(string file, string digest, string? size = null)
    {
        if (!there.Contains(file)) { See(file, NativeSight.Gone); return false; }
        bool same = false;
        if (Try(file, () =>
        {
            using var stream = files.OpenFile(PathOf(file));
            same = (size is null || size == Number((ulong)stream.Length)) && Convert.ToHexStringLower(SHA256.HashData(stream)) == digest;
        }) && !same) { See(file, NativeSight.Differs); }
        return same;
    }

    private static ulong? Numbered(string name, string prefix) =>
        name.Length == prefix.Length + 24 && name.StartsWith(prefix, StringComparison.Ordinal) && name.EndsWith(".bin", StringComparison.Ordinal)
        && ulong.TryParse(name.AsSpan(prefix.Length, 20), NumberStyles.None, CultureInfo.InvariantCulture, out ulong number) && number > 0 ? number : null;

    private void Root()
    {
        if (!Lock("writer.lock", () => files.AcquireExistingWriter()!)) { return; }
        var names = Names("");
        var epochs = new SortedSet<string>(StringComparer.Ordinal);
        foreach (string name in names)
        {
            if (name is "writer.lock" or Owner or NativeSetAsideNote.FileName or NativeSetAsideNote.DoneFileName) { continue; }
            if (name == "root.bin") { _ = Look(name, [], "NativeRoot"); }
            else if (name == "current.bin") { _ = Look(name, [], "NativeEpoch"); }
            else if (name.Length == 36 && name[^6] == '-' && name[^5] is >= '0' and <= '3' && Numbered(name[..^6] + ".bin", "selection-") is not null)
            { selections.Add(name, Fits(Look(name, [], "NativeEpoch"), f => name == SelectionName(f))); }
            else if (NativeCanonical.IsHex(name, 32)) { epochs.Add(name); }
            else if (name.EndsWith(".reserved", StringComparison.Ordinal) && NativeCanonical.IsHex(name[..^9], 32)) { Reservation(name); }
            else { See(name, NativeSight.UnknownName); }
        }
        // The first note alone is a move that Setup has not finished, which is no damage.
        var done = Find(NativeSetAsideNote.DoneFileName, [], "NativeSetAsideDone");
        var begun = Find(NativeSetAsideNote.FileName, done is { Whole: true } ? [done.Fields[1]] : [], "NativeSetAside");
        _ = Fits(done, f => begun is not { Whole: true } || f[0] == begun.Fields[0]);
        var selected = selections.Values.OfType<Record>().Where(record => record.Whole).ToLookup(record => record.Fields[1], StringComparer.Ordinal);
        Predecessors(selected.SelectMany(records => records));
        foreach (string epoch in epochs.Union(selected.Select(records => records.Key)).Order(StringComparer.Ordinal))
        {
            Epoch(epoch, [.. selected[epoch].Select(record => record.Fields)]);
            unfinished = false;
        }
        if (names.Contains(Owner)) { OwnerHistory(); }
    }

    private static string SelectionName(string[] epoch) => $"selection-{epoch[3].PadLeft(20, '0')}-{Array.IndexOf(Enum.GetNames<NativeEpochPhase>(), epoch[0])}.bin";

    private void Reservation(string file)
    {
        if (Read(file) is { Length: > 0 }) { See(file, NativeSight.UnknownFormat); }
    }

    // Each version names the record that was selected before it.
    private void Predecessors(IEnumerable<Record> whole)
    {
        foreach (var record in whole)
        {
            ulong ordinal = ulong.Parse(record.Fields[3], CultureInfo.InvariantCulture);
            if (ordinal <= 1)
            {
                if (ordinal == 0 || record.Fields[2] != NoDigest) { See(record.File, NativeSight.Broken); }
                continue;
            }
            string prefix = $"selection-{ordinal - 1:D20}-";
            var before = selections.Where(entry => entry.Key.StartsWith(prefix, StringComparison.Ordinal)).ToList();
            string retired = prefix + "3.bin";
            // One that is there and could not be read whole may be the one it names.
            if (!before.TrueForAll(entry => entry.Value is { Whole: true } prior && prior.Digest != record.Fields[2])) { continue; }
            See(retired, there.Contains(retired) ? NativeSight.Differs : NativeSight.Gone);
        }
    }

    private void Epoch(string epoch, List<string[]> selected)
    {
        string At(string name) => Path.Combine(epoch, name);
        if (!there.Contains(epoch)) { See(At("package.bin"), NativeSight.Gone); return; }
        string custody = At(Path.Combine(Attempts, "custody.lock"));
        FileStream? custodyLock = null;
        if (!Lock(custody, () => custodyLock = files.AcquireServiceCustody(PathOf(custody)))) { return; }
        var names = Names(epoch);
        var attempts = names.Contains(Attempts) ? Names(At(Attempts)) : [];
        // Nothing starts before it is selected, and a crash can leave anything
        // that Setup was still writing.
        bool started = selected.Count != 0 || names.Exists(name => !WindowsNativeRecoveryState.IsPreparationEntry(name) && name is not ("preparation.bin" or "managed-handoff.bin"))
            || attempts.Exists(name => name != "custody.lock");
        unfinished = !started;
        unselectedRun |= started && selected.Count == 0;
        if (custodyLock is not null)
        {
            byte[]? bytes = null;
            if (Try(custody, () => bytes = Read(custodyLock, NativeCanonical.MaximumRecordBytes))) { _ = Fits(Look(custody, bytes!, [], "NativeServiceCustody"), f => f[0] == epoch); }
        }

        Record? Of(string name, IReadOnlyCollection<string> digests, int place, params string[] kinds) => Fits(Find(At(name), digests, kinds), f => f[place] == epoch);
        var policy = Of("startup-policy.bin", [], 0, "NativeStartupPolicy");
        var submission = Of("submission.bin", [], 0, "NativeStartupSubmission");
        string[] origins = [.. policy is { Whole: true } ? [policy.Fields[1]] : (string[])[], .. submission is { Whole: true } ? [submission.Fields[2]] : (string[])[]];
        var origin = Fits(Of("origin.bin", origins, 1, "NativeEpoch"), f => f[0] == nameof(NativeEpochPhase.Provisional));
        List<string[]> intact = [.. selected];
        if (origin is { Whole: true }) { intact.Add(origin.Fields); }
        foreach (string phase in Enum.GetNames<NativeEpochPhase>())
        { if (Fits(Of(phase + ".bin", [], 1, "NativeEpoch"), f => f[0] == phase) is { Whole: true } record) { intact.Add(record.Fields); } }
        var app = names.Contains("app") ? Names(At("app")) : [];
        Package(epoch, Find(At("package.bin"), [.. intact.Select(f => f[5]).Distinct()], "NativePackage"));
        _ = Of("startup-owner.bin", [.. intact.Select(f => f[10]).Distinct()], 0, "NativeStartupOwner");
        _ = Find(At("preparation.bin"), [], "ManagedNativePreparation");
        _ = Of("managed-handoff.bin", [], 2, "ManagedMailboxEpoch");
        Handback(epoch, Of("handback.resolved", [], 0, "NativeHandbackResolution"));
        Launches(epoch, attempts, origin);
        if (names.Contains(Proofs)) { RetirementProofs(At(Proofs)); }
        foreach (string name in names)
        {
            if (name.EndsWith(".reserved", StringComparison.Ordinal) && name[..^9] is "app" or Attempts or Proofs) { Reservation(At(name)); }
            else if (!WindowsNativeRecoveryState.IsPreparationEntry(name) && name is not (Proofs or "Committed.bin" or "Unresolved.bin" or "Retired.bin" or "submission.bin"
                or "preparation.bin" or "managed-handoff.bin" or WindowsNativeHandbackStorage.RecordName or WindowsNativeHandbackStorage.ResolutionName)) { See(At(name), NativeSight.UnknownName); }
        }
        foreach (string name in app)
        { if (!NativePackageRecipe.KnownImages.Any(image => image.File == name)) { See(At(Path.Combine("app", name)), NativeSight.UnknownName); } }
    }

    private void Package(string epoch, Record? package)
    {
        string At(string name) => Path.Combine(epoch, name);
        bool Known(string installation, string format, string key, string file)
        {
            if (trust.KnowsKey(Guid.ParseExact(installation, format), key)) { return true; }
            See(file, NativeSight.UnknownRelease);
            return false;
        }
        if (package is not { Whole: true })
        {
            if (Find(At("verification.bin"), [], "NativeVerification") is { Whole: true } alone) { _ = Known(alone.Fields[1], "D", alone.Fields[3], alone.File); }
            // Without the record nothing can judge these, but one can be in use.
            foreach (string name in (string[])["roles.bin", "package.exe", "release.json", "release.sig", .. NativePackageRecipe.KnownImages.Select(image => image.Entry)])
            { if (there.Contains(At(name))) { _ = Try(At(name), () => files.OpenFile(PathOf(At(name))).Dispose()); } }
            return;
        }
        string[] f = package.Fields;
        _ = Matches(At("roles.bin"), f[7]);
        _ = Matches(At("package.exe"), f[2], f[3]);
        foreach (var image in NativePackageRecipe.ReadPackageRecord(package.Bytes).Recipe.Images)
        {
            string[] artifact = NativeArtifact.RecordFields(NativeCanonical.Base64(f[image.RecordField], package.File));
            _ = Matches(At(image.Entry), artifact[8], artifact[7]);
        }
        var verification = Find(At("verification.bin"), [f[11]], "NativeVerification");
        // Both are read whatever the key, so that each of them is seen.
        bool signed = Matches(At("release.json"), f[4]) & Matches(At("release.sig"), f[5]);
        if (!Known(f[1], "N", f[6], package.File) || !signed || verification is not { Whole: true }
            || Read(At("release.json")) is not { } manifest || Read(At("release.sig")) is not { } signature) { return; }
        try { _ = trust.AuthenticateKeptRelease(manifest, signature, verification.Bytes); }
        // Every byte is the one that was recorded, so only the trust differs.
        catch (Exception error) when (error is NativePackageTrustRefusedException or InvalidDataException or CryptographicException || trust.IsAuthenticationFailure(error))
        { sights.Add(new(At("release.sig"), NativeSight.UnknownRelease, unfinished, error)); }
    }

    // JSON has no first line. What does not parse at all is broken. What does,
    // but not for this reader, can be another version's as well as damage.
    private bool Json(string file, int maximum, Action<byte[]> parse)
    {
        if (Read(file, maximum) is not { } bytes) { return false; }
        NativeSight? sight = NativeRecordFormat.NameOf(bytes) is not null || bytes.Length > maximum ? NativeSight.UnknownFormat : null;
        if (sight is null)
        {
            try { parse(bytes); return true; }
            catch (Exception error) when (error is JsonException or InvalidOperationException or KeyNotFoundException or FormatException or InvalidDataException)
            { sight = IsJson(bytes) ? NativeSight.UnknownFormat : NativeSight.Broken; }
        }
        See(file, sight.Value);
        return false;
    }
    private static bool IsJson(byte[] bytes)
    {
        try { using var document = JsonDocument.Parse(bytes); return true; }
        catch (JsonException) { return false; }
    }

    private void Handback(string epoch, Record? resolved)
    {
        string file = Path.Combine(epoch, WindowsNativeHandbackStorage.RecordName), commitment = "";
        if (!there.Contains(file))
        {
            if (resolved is { Whole: true }) { See(file, NativeSight.Gone); }
            return;
        }
        if (Json(file, WindowsNativeHandback.MaximumBytes, bytes => (_, _, commitment) = WindowsNativeHandback.Parse(bytes)) && resolved is { Whole: true } && resolved.Fields[1] != commitment)
        { See(resolved.File, NativeSight.Differs); }
    }

    private void Launches(string epoch, List<string> names, Record? origin)
    {
        string At(string name) => Path.Combine(epoch, Attempts, name);
        var launches = new Dictionary<string, Record?>(StringComparer.Ordinal);
        bool isSealed = false;
        foreach (string name in names)
        {
            if (name is "custody.lock" or WindowsNativeAttemptHistory.StageName or NativeSealedLaunches.StageName) { continue; }
            if (NativeSealedLaunches.Number(name) is { } number)
            {
                isSealed = true;
                _ = Fits(Look(At(name), [], "NativeDrainedLaunches"), f => f[0] == epoch && f[1] == Number((ulong)number) && f[2] == Number((ulong)f.Length - 4));
            }
            else if (Process(name, "launch-") is { } process)
            {
                var launch = Fits(Look(At(name), [], "NativeServiceLaunch"), f => f[0] == epoch && $"{f[5]}-{f[6]}" == process);
                launches.Add(process, launch);
                if (launch is { Whole: true } && origin is { Whole: true } && launch.Fields[1] != origin.Digest) { See(origin.File, NativeSight.Differs); }
            }
            else if ((Process(name, "drain-") ?? Process(name, "exited-")) is null) { See(At(name), NativeSight.UnknownName); }
        }
        foreach (string name in names)
        {
            bool exited = Process(name, "exited-") is not null;
            if ((Process(name, "drain-") ?? Process(name, "exited-")) is not { } process
                || Fits(Look(At(name), [], exited ? ["NativeAttemptExited"] : ["NativeTransportDrain", "NativeStatusDrain"]), f => f[0] == epoch && $"{f[2]}-{f[3]}" == process) is not { Whole: true } end) { continue; }
            if (exited) { exits.Add($"{epoch} {process}"); }
            // A sealed file stands for the launches that were deleted after it.
            if (!launches.TryGetValue(process, out var launch)) { if (!isSealed) { See(At($"launch-{process}.bin"), NativeSight.Gone); } }
            else if (launch is { Whole: true } && launch.Digest != end.Fields[1]) { See(launch.File, NativeSight.Differs); }
        }
    }
    private static string? Process(string name, string prefix) => name.StartsWith(prefix, StringComparison.Ordinal) && name.EndsWith(".bin", StringComparison.Ordinal)
        && name[prefix.Length..^4].Split('-') is [var pid, var created] && uint.TryParse(pid, NumberStyles.None, CultureInfo.InvariantCulture, out uint id) && id.ToString(CultureInfo.InvariantCulture) == pid
        && ulong.TryParse(created, NumberStyles.None, CultureInfo.InvariantCulture, out ulong time) && Number(time) == created ? $"{pid}-{created}" : null;

    // Each is named by its own digest.
    private void RetirementProofs(string folder)
    {
        foreach (string name in Names(folder))
        {
            string file = Path.Combine(folder, name);
            if (name.Length == 68 && name.EndsWith(".bin", StringComparison.Ordinal) && NativeCanonical.IsHex(name[..64], 64)) { _ = Look(file, [name[..64]], "NativeRetirementProof"); }
            else { See(file, NativeSight.UnknownName); }
        }
    }

    private void OwnerHistory()
    {
        string At(string name) => Path.Combine(Owner, name);
        if (!Lock(At("writer.lock"), files.AcquireOwnerWriter)) { return; }
        var names = Names(Owner);
        // Every record by its sequence: from a sealed file, or its own. Null is one
        // that is there but not whole.
        var chain = new SortedDictionary<ulong, (string File, string? Digest, string[] Fields)>();
        var records = new List<(ulong Sequence, Record? Record)>();
        bool sealedWhole = true;
        foreach (string name in names)
        {
            if (Numbered(name, "owner-runs-") is { } number) { sealedWhole &= Sealed(At(name), number, chain); }
            else if (Numbered(name, "owner-") is { } sequence) { records.Add((sequence, Fits(Look(At(name), [], "NativeOwner"), f => f[1] == Number(sequence)))); }
            else if (name == WindowsNativeDriverModeHistory.Record.Name) { _ = Look(At(name), [], "NativeDriverMode"); }
            else if (name == WindowsNativeOneShotHistory.Record.Name) { _ = Json(At(name), WindowsNativeOneShotHistory.Record.MaximumBytes, bytes => WindowsNativeOneShotHistory.Parse(bytes)); }
            else if (name is not ("writer.lock" or NativeOwnerCustody.RecordStageName or NativeSealedOwnerRuns.StageName) && !WindowsNativeThermalHistory.IsNamespace(name)
                && name != WindowsNativeDriverModeHistory.Record.StageName && name != WindowsNativeOneShotHistory.Record.StageName) { See(At(name), NativeSight.UnknownName); }
        }
        foreach (var (sequence, record) in records)
        {
            string file = At($"owner-{sequence:D20}.bin");
            // One that a sealed file covers is what an interrupted deletion left.
            if (chain.TryGetValue(sequence, out var sealedRecord)) { if (record is { Whole: true } && record.Digest != sealedRecord.Digest) { See(file, NativeSight.Differs); } }
            else { chain.Add(sequence, (file, record is { Whole: true } ? record.Digest : null, record?.Fields ?? [])); }
        }
        foreach (var (sequence, entry) in chain)
        {
            if (entry.Digest is null) { continue; }
            if (sequence == 1) { if (entry.Fields[2] != NoDigest) { See(entry.File, NativeSight.Broken); } }
            else if (!chain.TryGetValue(sequence - 1, out var before)) { if (sealedWhole) { See(At($"owner-{sequence - 1:D20}.bin"), NativeSight.Gone); } }
            else if (before.Digest is { } digest && digest != entry.Fields[2]) { See(before.File, NativeSight.Differs); }
        }
        if (chain.Count != 0) { lastOwner = chain.Last().Value.Fields; }
        ThermalHistory(names);
    }

    // The records that a sealed file stands for. They follow from it, and it holds
    // the digest of the last one.
    private bool Sealed(string file, ulong number, SortedDictionary<ulong, (string File, string? Digest, string[] Fields)> chain)
    {
        if (Look(file, [], "NativeOwnerRuns") is not { Whole: true } runs) { return false; }
        try
        {
            foreach (byte[] record in NativeSealedOwnerRuns.Records(runs.Bytes, checked((int)number)))
            {
                string[] fields = NativeRecordFormat.Look(record, "NativeOwner").Fields;
                chain[ulong.Parse(fields[1], CultureInfo.InvariantCulture)] = (file, NativeCanonical.Digest(record), fields);
            }
            return true;
        }
        // Nothing is read here: these are the refusals of its content, which has a
        // known version and known words only.
        catch (Exception error) when (error is IOException or InvalidDataException or OverflowException) { See(file, NativeSight.Broken); return false; }
    }

    private void ThermalHistory(List<string> owner)
    {
        ulong sequence = 0;
        string head = NoDigest;
        if (owner.Contains(Path.GetFileName(Journal)) && Read(Journal, WindowsNativeThermalHistory.SegmentBytes + 2048) is { } journal) { (sequence, head) = JournalHead(journal); }
        var left = new HashSet<string>(StringComparer.Ordinal);
        foreach (string name in owner.Contains(Path.GetFileName(History)) ? Names(History) : [])
        {
            if ((Numbered(name, "segment-") ?? Numbered(name, "checkpoint-") ?? Numbered(name, "roll-")) is not null) { left.Add(Path.Combine(History, name)); }
            else { See(Path.Combine(History, name), NativeSight.UnknownName); }
        }
        // The journal names its last checkpoint, and each checkpoint its segment
        // and the one before it. This proves damage, so it ends where a link is not whole.
        for (ulong n = sequence; n > 0; n--)
        {
            string At(string kind) => Path.Combine(History, WindowsNativeThermalHistory.Name(kind, n));
            if (Find(At("checkpoint"), [head], "ThermalCheckpoint") is not { Whole: true } checkpoint) { break; }
            if (Fits(checkpoint, f => f[0] == Number(n)) is not { Whole: true }) { break; }
            _ = left.Remove(checkpoint.File);
            string segment = At("segment");
            if (Matches(segment, checkpoint.Fields[2], checkpoint.Fields[3]) && left.Remove(segment) && Read(segment, WindowsNativeThermalHistory.SegmentBytes) is { } rows) { Rows(segment, rows); }
            _ = left.Remove(At("roll"));
            var roll = Find(At("roll"), [], "ThermalRoll");
            if (roll is { Whole: true } && roll.Fields[2] != checkpoint.Digest) { See(roll.File, NativeSight.Differs); }
            head = checkpoint.Fields[1];
        }
        // What is left belongs to a roll that a crash cut, or is damaged or behind the
        // damage seen above. It proves no more damage, but each can hold a sign of
        // another version. A digest does not count here: the head that starts the
        // chain has none itself, so it can be the one that changed.
        unfinished = true;
        foreach (string file in left.Order(StringComparer.Ordinal))
        {
            string name = Path.GetFileName(file);
            if (!name.StartsWith("segment-", StringComparison.Ordinal)) { _ = Look(file, [], name.StartsWith("roll-", StringComparison.Ordinal) ? "ThermalRoll" : "ThermalCheckpoint"); }
            else if (Read(file, WindowsNativeThermalHistory.SegmentBytes) is { } rows) { Rows(file, rows); }
        }
        unfinished = false;
    }

    // The journal starts with its first row until the first roll, and with the
    // record of the last roll and an empty line after it.
    private (ulong Sequence, string Head) JournalHead(byte[] journal)
    {
        var none = (0UL, NoDigest);
        if (journal is [(byte)'{', ..]) { Rows(Journal, journal); return none; }
        int split = journal.AsSpan().IndexOf("\n\n"u8);
        // Without the empty line the record is cut, wherever its bytes end.
        var record = Fits(Look(Journal, split < 0 ? [.. journal.Take(NativeCanonical.MaximumRecordBytes - 1), 0] : journal[..(split + 1)], [], "ThermalActive"), f => f[0] != "0")!;
        if (!record.Whole)
        {
            // Its rows can still be another version's.
            int row = journal.AsSpan().IndexOf("\n{"u8);
            if (row >= 0) { Rows(Journal, journal[(row + 1)..]); }
            return none;
        }
        Rows(Journal, journal[(split + 2)..]);
        return (ulong.Parse(record.Fields[0], CultureInfo.InvariantCulture), record.Fields[1]);
    }

    // Rows are JSON lines and have no first line of their own. A cut leaves a last
    // line without an end; a row in words that this build does not know is newer.
    private void Rows(string file, byte[] rows)
    {
        NativeSight? sight = rows.Length > WindowsNativeThermalHistory.SegmentBytes ? NativeSight.UnknownFormat : rows is [.., not (byte)'\n'] ? NativeSight.Broken : null;
        for (int at = 0, end; sight != NativeSight.UnknownFormat && (end = rows.AsSpan(at).IndexOf((byte)'\n')) >= 0; at += end + 1)
        {
            try
            {
                using var row = JsonDocument.Parse(rows.AsMemory(at, end));
                if (end >= WindowsNativeThermalHistory.RowBytes || !WindowsNativeThermalHistory.ReadsRow(row.RootElement)) { sight = NativeSight.UnknownFormat; }
            }
            catch (JsonException) { sight = NativeSight.Broken; }
        }
        if (sight is { } seen) { See(file, seen); }
    }

    private NativeRunState Run()
    {
        bool open = selections.Count != 0 && selections.Last().Value is { Whole: true } last && last.Fields[0] != nameof(NativeEpochPhase.Retired)
            || lastOwner is ["Active" or "Retiring", ..] && !exits.Contains($"{lastOwner[4]} {lastOwner[6].Replace(':', '-')}");
        if (open) { return NativeRunState.Unfinished; }
        bool unread = unselectedRun || sights.Exists(sight => sight.File is "." or "writer.lock" or Owner or @"owner\writer.lock"
            || sight.File.StartsWith("selection-", StringComparison.Ordinal) || sight.File.StartsWith(@"owner\owner-", StringComparison.Ordinal));
        return unread ? NativeRunState.Unknown : selections.Count == 0 && lastOwner is null ? NativeRunState.None : NativeRunState.Ended;
    }
}
