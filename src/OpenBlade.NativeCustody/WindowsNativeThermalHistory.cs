using System.Globalization;
using System.Text;
using System.Text.Json;

namespace OpenBlade.NativeCustody;

// Same portable grammar as thermal_history.rs. Called only with owner writer
// and original generation custody held. Checkpoints never replace raw evidence.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed class WindowsNativeThermalHistory
{
    internal const int SegmentBytes = 1024 * 1024;
    internal const int RowBytes = 16384;
    internal const string Contract = "service-thermal-mutation-v1/rows-v1";
    private Dictionary<string, string> generations = new(StringComparer.Ordinal);
    internal IEnumerable<string> Epochs => generations.Keys;
    internal bool Present { get; private set; }
    internal string Commitment { get; private set; } = "";
    internal static bool IsNamespace(string name) => name is "thermal-history" or "thermal-mutation.journal" or "thermal-mutation.journal.pending" or "thermal-mutation.journal.rollover";
    internal static string Name(string kind, ulong sequence) => $"{kind}-{sequence:D20}.bin";
    internal static byte[] Envelope(ulong sequence, string head, byte[] tail) => Envelope(sequence, head, Dropped.None, tail);
    private static byte[] Envelope(ulong sequence, string head, Dropped dropped, byte[] tail) =>
        [.. NativeCanonical.Lines("OpenBlade.ThermalActive." + dropped.Version, [sequence.ToString(CultureInfo.InvariantCulture), head, .. dropped.Fields, Contract]), 10, .. tail];
    // The whole journal file: the rows alone before the first segment, unless a compaction took some out.
    private static byte[] Journal(ulong sequence, string head, Dropped dropped, byte[] tail) => sequence == 0 && !dropped.Any ? tail : Envelope(sequence, head, dropped, tail);
    private static byte[] Checkpoint(ulong sequence, string previous, byte[] segment, ulong rows, Dropped dropped) => NativeCanonical.Lines("OpenBlade.ThermalCheckpoint." + dropped.Version,
        [sequence.ToString(CultureInfo.InvariantCulture), previous, NativeCanonical.Digest(segment), segment.Length.ToString(CultureInfo.InvariantCulture), rows.ToString(CultureInfo.InvariantCulture), .. dropped.Fields, Contract]);
    // The roll that takes the journal old to the one after checkpoint that holds only carried.
    private static byte[] Roll(byte[] old, ulong sequence, string checkpoint, byte[] carried) => NativeCanonical.Lines(carried.Length == 0 ? "OpenBlade.ThermalRoll.v1" : "OpenBlade.ThermalRoll.v2",
        [NativeCanonical.Digest(old), NativeCanonical.Digest(Envelope(sequence, checkpoint, carried)), checkpoint,
            .. carried.Length == 0 ? Array.Empty<string>() : [carried.Length.ToString(CultureInfo.InvariantCulture), NativeCanonical.Digest(carried)], Contract]);

    // The curve steps that compactions took out of a journal since its last checkpoint
    // (thermal_history.rs Dropped). A record names them, as a v2 one, only where there are any.
    private sealed record Dropped(ulong Requests, string Digest)
    {
        internal static readonly Dropped None = new(0, new('0', 64));
        internal bool Any => Requests != 0;
        internal string Version => Any ? "v2" : "v1";
        internal string[] Fields => Any ? [Requests.ToString(CultureInfo.InvariantCulture), Digest] : [];
        internal static Dropped Parse(string requests, string digest) => Number(requests) is > 0 and var n && NativeCanonical.IsHex(digest, 64) ? new(n, digest) : throw Denied();
        internal Dropped And(byte[] rows) => new(checked(Requests + 1), NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.ThermalDroppedRequest.v1", Digest, NativeCanonical.Digest(rows))));
    }

    // The rows that a split roll carried over (thermal_history.rs Carried). They begin the
    // journal after it, and later the next segment, until a compaction takes some out:
    // then its count says so and the digests of whole journals compare with nothing.
    private sealed record Carried(ulong Sequence, string Head, byte[] Before, int Length, string Rows, string Old, string New)
    {
        internal static Carried Parse(byte[] roll, ulong sequence, string head, byte[] before, int room)
        {
            var f = NativeCanonical.ParseLines(roll, "OpenBlade.ThermalRoll.v2", 7);
            ulong length = Number(f[3]);
            if (length == 0 || length > (ulong)room || f[2] != head || f[5] != Contract || new[] { f[0], f[1], f[4] }.Any(digest => !NativeCanonical.IsHex(digest, 64))) { throw Denied(); }
            return new(sequence, head, before, (int)length, f[4], f[0], f[1]);
        }
        internal void Begin(byte[] rows, Dropped dropped)
        {
            if (dropped.Any) { return; }
            if (rows.Length < Length) { throw Denied(); }
            byte[] first = rows[..Length];
            if (first[^1] != 10 || NativeCanonical.Digest(first) != Rows || NativeCanonical.Digest([.. Before, .. first]) != Old
                || NativeCanonical.Digest(Envelope(Sequence, Head, first)) != New) { throw Denied(); }
        }
    }
    private static ulong Number(string value)
    {
        if (!ulong.TryParse(value, NumberStyles.None, CultureInfo.InvariantCulture, out ulong n) || value != n.ToString(CultureInfo.InvariantCulture)) { throw Denied(); }
        return n;
    }
    private static IOException Denied() => new("Thermal history is incomplete, unsettled, unsupported or differs from its original producer.");
    private static IOException RollDenied() => new("Thermal history holds files of a roll that its journal does not explain.");
    // exited is the terminal owner whose process exit was proven under custody.
    // Only its own unsettled tail and never-renamed staging are handed back, and
    // only it can have left a roll unfinished.
    internal static WindowsNativeThermalHistory Read(WindowsNativeEpochFiles files, IReadOnlyList<NativeOwnerCustody.OwnerReference> owners, NativeOwnerCustody.OwnerReference? exited = null)
    {
        var result = new WindowsNativeThermalHistory();
        var byNonce = owners.ToLookup(o => o.Nonce, StringComparer.Ordinal);
        string owner = Path.Combine(files.Root, "owner");
        byte[]? Read(string name, int max, bool mayBeEmpty = false)
        {
            string path = Path.Combine(owner, name);
            try { _ = File.GetAttributes(path); }
            catch (FileNotFoundException) { return null; }
            catch (DirectoryNotFoundException) { return null; }
            using var held = files.OpenFile(path);
            return mayBeEmpty && held.Length == 0 ? [] : WindowsNativeEpochFiles.ReadBounded(held, max);
        }
        // journal_replace renames .pending before its caller submits, so staging
        // is never-submitted evidence.
        // Only this file, and the last one of an unfinished roll, may hold no bytes: a process that ends between creating
        // and writing it, or a full disk, leaves it empty, and nothing reads its
        // content, so any cut of it is handed back alike. Every other file here
        // counts under its own name, where no bytes means damage.
        byte[]? staged = Read("thermal-mutation.journal.pending", SegmentBytes + 2048, mayBeEmpty: true);
        if (staged is not null && exited is null) { throw Denied(); }
        const string rollover = "thermal-mutation.journal.rollover";
        // Which files of the next roll are there, in the order the Service writes them.
        bool[] unfinished = [false, false, false, Read(rollover, SegmentBytes + 2048, mayBeEmpty: true) is not null];
        byte[]? physical = Read("thermal-mutation.journal", SegmentBytes + 2048);
        byte[] tail = physical ?? [];
        var dropped = Dropped.None;
        ulong sequence = 0;
        string head = new('0', 64);
        if (tail.AsSpan().StartsWith("OpenBlade.ThermalActive."u8))
        {
            int split = tail.AsSpan().IndexOf("\n\n"u8);
            if (split < 0) { throw Denied(); }
            // Only a compacted journal has a header before the first segment, and it always keeps rows.
            bool compacted = tail.AsSpan().StartsWith("OpenBlade.ThermalActive.v2\n"u8);
            var f = NativeCanonical.ParseLines(tail[..(split + 1)], compacted ? "OpenBlade.ThermalActive.v2" : "OpenBlade.ThermalActive.v1", compacted ? 6 : 4);
            if (compacted) { dropped = Dropped.Parse(f[2], f[3]); result.secondFormat = true; }
            sequence = Number(f[0]); head = f[1];
            tail = tail[(split + 2)..];
            if (sequence == 0 && !compacted || !NativeCanonical.IsHex(head, 64) || f[^1] != Contract || compacted && tail.Length == 0) { throw Denied(); }
        }
        result.Present = physical is not null;
        string previous = new('0', 64);
        string directory = Path.Combine(owner, "thermal-history");
        bool hasDirectory = WindowsNativeEpochFiles.IsPresentDirectory(directory);
        using var pinned = hasDirectory ? files.RetainDirectory(directory) : null;
        if (sequence > 0 && !hasDirectory) { throw Denied(); }
        Carried? carried = null;
        for (ulong n = 1; n <= sequence; n = checked(n + 1))
        {
            byte[] descriptor = Read(Path.Combine("thermal-history", Name("checkpoint", n)), 2048) ?? throw Denied();
            var removed = Dropped.None;
            if (descriptor.AsSpan().StartsWith("OpenBlade.ThermalCheckpoint.v2\n"u8))
            {
                var f = NativeCanonical.ParseLines(descriptor, "OpenBlade.ThermalCheckpoint.v2", 9);
                removed = Dropped.Parse(f[5], f[6]); result.secondFormat = true;
            }
            byte[] segment = Read(Path.Combine("thermal-history", Name("segment", n)), SegmentBytes) ?? throw Denied();
            carried?.Begin(segment, removed);
            ulong rows = result.Rows(segment, byNonce, requireSettled: true);
            if (rows == 0 || !descriptor.AsSpan().SequenceEqual(Checkpoint(n, previous, segment, rows, removed))) { throw Denied(); }
            byte[] roll = Read(Path.Combine("thermal-history", Name("roll", n)), 2048) ?? throw Denied();
            byte[] old = Journal(n - 1, previous, removed, segment);
            previous = NativeCanonical.Digest(descriptor);
            carried = null;
            if (roll.AsSpan().StartsWith("OpenBlade.ThermalRoll.v2\n"u8))
            {
                // Unlike a v1 roll it seals only rows that leave nothing live.
                if (result.hyperBoost is not null || result.liveTemporary is not null) { throw Denied(); }
                carried = Carried.Parse(roll, n, previous, old, SegmentBytes - segment.Length);
                result.secondFormat = true;
            }
            else if (!roll.AsSpan().SequenceEqual(Roll(old, n, previous, []))) { throw Denied(); }
        }
        if (head != previous) { throw Denied(); }
        carried?.Begin(tail, dropped);
        // For a second reading of the rows after them, without a cut compaction's.
        var compactedRows = result.AfterSegments();
        var placed = new List<Placed>();
        result.Rows(tail, byNonce, requireSettled: exited is null, placed);
        if (result.hyperBoost is { } entered) { (result.OwnedHyperBoost, result.OwnedHyperBoostOwner) = (Item(entered), entered.Owner); }
        if (exited is not null) { result.Handback = result.Classify(exited, staged is null ? null : NativeCanonical.Digest(staged)); }
        if (hasDirectory)
        {
            ulong count = 0;
            foreach (string path in Directory.EnumerateFileSystemEntries(directory))
            {
                string name = Path.GetFileName(path);
                int split = name.IndexOf('-');
                if (split < 0 || name.Length != split + 25 || !name.EndsWith(".bin", StringComparison.Ordinal)) { throw Denied(); }
                string kind = name[..split];
                int part = Array.IndexOf(RollFiles, kind);
                if (part < 0 || !ulong.TryParse(name.AsSpan(split + 1, 20), NumberStyles.None, CultureInfo.InvariantCulture, out ulong n)
                    || n == 0 || name != Name(kind, n)) { throw Denied(); }
                if (n <= sequence) { count = checked(count + 1); }
                else if (n - sequence == 1) { unfinished[part] = true; }
                else { throw RollDenied(); }
            }
            if (count != checked(sequence * 3)) { throw Denied(); }
        }
        string[] committed = [sequence.ToString(CultureInfo.InvariantCulture), head, physical is null ? "known-empty" : NativeCanonical.Digest(physical)];
        // As thermal_history.rs Roll::explained judges it. The journal stays the
        // authority until the last rename, so the files of a cut roll repeat
        // its rows and change nothing. The stage alone is a compaction's. The Service starts a file only once the one
        // before it is flushed and read back: every file but the last must hold
        // exactly what follows from the journal, and the last anything a cut write of
        // that length leaves. None starts over an unsettled row, a staged row or
        // where it would make no room. Setup changes none of these files and commits to their bytes.
        bool compaction = unfinished is [false, false, false, true];
        int left = compaction ? 1 : Array.IndexOf(unfinished, false) is >= 0 and var end ? end : unfinished.Length;
        if (!compaction && unfinished.AsSpan(left).Contains(true)) { throw RollDenied(); }
        if (left > 0)
        {
            if (exited is null || staged is not null || result.frontier is not { } last || !Settled(last.Progress)) { throw RollDenied(); }
            ulong n = checked(sequence + 1);
            byte[][] whole;
            if (compaction)
            {
                (byte[] kept, dropped) = Compacted(tail, dropped, placed, result.ownedFan) ?? throw RollDenied();
                whole = [Journal(sequence, head, dropped, kept)];
                // No later process finishes it today. One that is to write beside it has to, before it adds
                // a row, and the rows of the run that ended are then the kept ones. Its proof must hold
                // after that too, so the generations are those of the kept rows. They leave the same owners.
                compactedRows.Rows(kept, byNonce, requireSettled: false);
                if ((compactedRows.frontier, compactedRows.ownedFan, compactedRows.hyperBoost, compactedRows.liveTemporary) != (result.frontier, result.ownedFan, result.hyperBoost, result.liveTemporary)) { throw RollDenied(); }
                result.generations = compactedRows.generations;
                result.secondFormat = true;
            }
            else
            {
                // A full roll seals every row, also those of a live charge or HyperBoost; only held fans refuse it.
                // A split one ends its segment at the last row that settled with nothing live after it. A segment
                // that is still being written may be either's and counts as the full one's, as in Roll::explained:
                // no v2 record is there yet, so no build has to read those.
                bool full = result.ownedFan is null;
                if (full && left > 1) { using var written = files.OpenFile(Path.Combine(directory, Name("segment", n))); full = written.Length == tail.Length; }
                int rows = full ? placed.Count : placed.FindLastIndex(row => row.Boundary) + 1;
                if (rows == 0) { throw RollDenied(); }
                byte[] segment = tail[..placed[rows - 1].End], rest = tail[segment.Length..];
                byte[] checkpoint = Checkpoint(n, head, segment, (ulong)rows, dropped);
                string named = NativeCanonical.Digest(checkpoint);
                whole = [segment, checkpoint, Roll(physical!, n, named, rest), Envelope(n, named, rest)];
                result.secondFormat |= dropped.Any || rest.Length != 0;
            }
            for (int i = 0; i < left; i++)
            {
                byte[] found = Read(!compaction && i < RollFiles.Length ? Path.Combine("thermal-history", Name(RollFiles[i], n)) : rollover, whole[i].Length, mayBeEmpty: true) ?? throw RollDenied();
                if (i + 1 < left && !found.AsSpan().SequenceEqual(whole[i])) { throw RollDenied(); }
                committed = [.. committed, NativeCanonical.Digest(found)];
            }
        }
        result.Commitment = NativeCanonical.Digest(NativeCanonical.Lines(left == 0 ? "OpenBlade.ThermalHistory.v1" : compaction ? "OpenBlade.ThermalHistory.v3" : "OpenBlade.ThermalHistory.v2", committed));
        return result;
    }
    private static readonly string[] RollFiles = ["segment", "checkpoint", "roll"];
    // What the rows of the segments leave, for rows that follow them. Nothing is live there.
    private WindowsNativeThermalHistory AfterSegments()
    {
        var copy = new WindowsNativeThermalHistory { frontier = frontier, generations = new(generations, StringComparer.Ordinal) };
        copy.batteryGenerations.UnionWith(batteryGenerations);
        copy.fanGenerations.UnionWith(fanGenerations);
        copy.temporaryGenerations.UnionWith(temporaryGenerations);
        copy.hyperBoostExitGenerations.UnionWith(hyperBoostExitGenerations);
        copy.hyperBoostGenerations.UnionWith(hyperBoostGenerations);
        return copy;
    }
    // A row of the active journal, as a roll or a compaction judges it: where it is, whether nothing is
    // live after it, whether it is a curve's step and not its entry, and the fans' owner it names.
    private sealed record Placed(Row Row, byte Written, int Start, int End, bool Boundary, bool Step, string? FanOwner);
    // thermal_history.rs compacted: the rows without the curve steps that later ones
    // replaced, or null where there is none. A step goes only as a whole request, applied
    // (0, 10-13, 30) or never sent (0, 6), older than the owner of the fans and of the same
    // run, and named by no battery or temporary-charge row as the fans' owner.
    private static (byte[] Rows, Dropped Dropped)? Compacted(byte[] tail, Dropped dropped, List<Placed> placed, Row? owner)
    {
        if (owner is null) { return null; }
        var bound = placed.Select(row => row.FanOwner).OfType<string>().ToHashSet(StringComparer.Ordinal);
        var gone = new HashSet<string>(StringComparer.Ordinal);
        // GroupBy keeps the order of the first rows, and so does the chained digest.
        foreach (var request in placed.GroupBy(row => row.Row.Request, StringComparer.Ordinal).TakeWhile(request => request.Key != owner.Request))
        {
            var rows = request.ToArray();
            byte[] progress = [.. rows.Select(row => row.Written)];
            if (!rows.All(row => row.Step && row.Row.Owner == owner.Owner && !bound.Contains(FanBinding(row.Row)))
                || !progress.AsSpan().SequenceEqual((ReadOnlySpan<byte>)[0, 10, 11, 12, 13, 30]) && !progress.AsSpan().SequenceEqual((ReadOnlySpan<byte>)[0, 6])) { continue; }
            dropped = dropped.And([.. rows.SelectMany(row => tail[row.Start..row.End])]);
            gone.Add(request.Key);
        }
        return gone.Count == 0 ? null : ([.. placed.Where(row => !gone.Contains(row.Row.Request)).SelectMany(row => tail[row.Start..row.End])], dropped);
    }
    // What a battery or temporary-charge row holds that names row as the fans' owner.
    private static string FanBinding(Row row)
    {
        using var document = JsonDocument.Parse(row.Fan ?? throw Denied());
        return NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.BatteryFanOwner.v1", row.Request, row.Owner, row.Sid, row.Pid.ToString(CultureInfo.InvariantCulture), row.Session.ToString(CultureInfo.InvariantCulture), NativeCanonical.Digest(WindowsNativeFanHistory.Canonical(document.RootElement))));
    }
    // A request that is over, also one that leaves the fans held (30).
    private static bool Settled(byte progress) => progress is 5 or 6 or 30 or 50 or 51 or 62 or 63 or 72 or 73;
    // Whether any record here is a v2 one, or a cut operation's files that only a reader of them explains.
    private bool secondFormat;
    // The name that a build which reads the v2 records has among its features (Cargo.toml).
    internal const string SecondFormat = "thermal-history-record-v2";
    private Row? frontier;
    private Row? ownedFan;
    private Row? hyperBoost;
    // The confirmed entry that leaves HyperBoost owned, as thermal_history.rs
    // hyperboost_owner reads it: from the rows after the last sealed segment only.
    internal NativeHandbackItem? OwnedHyperBoost { get; private set; }
    // The run that wrote that entry.
    internal string? OwnedHyperBoostOwner { get; private set; }
    // What here a build does not read, or null where it reads everything. The native reader
    // refuses the HyperBoost rows without the features that write them (thermal_history.rs
    // destination), and a v2 record where it was built before there were any.
    internal string? NotReadBy(NativeArtifact build) =>
        hyperBoostGenerations.Count != 0 && !build.HyperBoostMutation || hyperBoostExitGenerations.Count != 0 && !build.HyperBoostExitMutation ? "HyperBoost record"
        : secondFormat && !build.Features.Split(',').Contains(SecondFormat, StringComparer.Ordinal) ? "thermal record in a newer format" : null;
    private Row? liveTemporary;
    internal WindowsNativeHandback? Handback { get; private set; }
    private WindowsNativeHandback Classify(NativeOwnerCustody.OwnerReference exited, string? staged)
    {
        // Chronology admits at most one unsettled row, always the last one.
        Row? open = frontier is { } last && !Settled(last.Progress) ? last : null;
        if (open is not null && open.Owner != exited.Nonce || ownedFan is not null && ownedFan.Owner != exited.Nonce) { throw Denied(); }
        // Prepared (0) and release preparation (31) precede any setter.
        bool prepared = open is { Progress: 0 or 31 };
        return new(exited.Epoch, open is not null && !prepared ? Item(open) : null, ownedFan is null ? null : Item(ownedFan),
            liveTemporary is not null && liveTemporary.Owner == exited.Nonce ? Item(liveTemporary) : null, prepared ? Item(open!) : null, staged);
    }
    private static NativeHandbackItem Item(Row row)
    {
        if ((row.Temporary ?? row.Battery) is { } family)
        {
            using var document = JsonDocument.Parse(family);
            var desired = document.RootElement.GetProperty("desired");
            return new(row.Request, row.Temporary is null ? "battery" : "temporaryCharge", row.Progress, row.Sid, null, null,
                new(desired.GetProperty("limit").GetInt32(), desired.GetProperty("protection").GetBoolean(), desired.GetProperty("temporary").GetBoolean()));
        }
        if (row.Fan is { } fan)
        {
            using var document = JsonDocument.Parse(fan);
            // Release preparation and release setters target firmware Automatic.
            int mode = row.Progress is 31 or (>= 40 and <= 43) ? 0 : document.RootElement.GetProperty("intent").GetProperty("mode").GetInt32();
            return new(row.Request, "fan", row.Progress, row.Sid, null, mode switch { 0 => "Automatic", 1 => "Fixed", 2 => "ManualCurve", 3 => "Maximum", _ => throw Denied() }, null);
        }
        // Owned HyperBoost's enable pair: its target is HyperBoost with Automatic fans.
        if (row.Destination == HyperBoost) { return new(row.Request, "hyperBoost", row.Progress, row.Sid, null, null, null); }
        return new(row.Request, "performance", row.Progress, row.Sid, PresetName(row.Destination) ?? throw Denied(), null, null);
    }
    private readonly HashSet<string> batteryGenerations = new(StringComparer.Ordinal);
    private readonly HashSet<string> fanGenerations = new(StringComparer.Ordinal);
    private readonly HashSet<string> temporaryGenerations = new(StringComparer.Ordinal);
    private readonly HashSet<string> hyperBoostExitGenerations = new(StringComparer.Ordinal);
    private readonly HashSet<string> hyperBoostGenerations = new(StringComparer.Ordinal);
    private sealed record Row(string Request, string Owner, string Sid, uint Pid, uint Session, int Destination, string Intent, byte Progress, string? Fan, string? Battery, string? Temporary);
    // Progress is the stage a row leaves its request at: a Reconciled row stands for the
    // settled row its reading proves, as thermal_history.rs Entry::stage.
    // Each segment ends positively settled; chronology cannot be split by rolling.
    private ulong Rows(byte[] bytes, ILookup<string, NativeOwnerCustody.OwnerReference> owners, bool requireSettled, List<Placed>? placed = null)
    {
        if (bytes.Length > SegmentBytes || bytes.Length != 0 && bytes[^1] != 10) { throw Denied(); }
        Row? last = frontier;
        Row? temporaryOwner = null;
        // The automatic cancel that replaced the live enable's reserved IDs; no other
        // automatic cancel of that enable may follow it (thermal_history.rs replaced_by).
        string? replacedBy = null;
        hyperBoost = null;
        ulong count = 0;
        int position = 0;
        while (position < bytes.Length)
        {
            int length = bytes.AsSpan(position).IndexOf((byte)10) + 1;
            if (length is < 2 or > RowBytes) { throw Denied(); }
            byte[] raw = bytes[position..(position + length)]; position += length;
            using var document = JsonDocument.Parse(raw);
            JsonElement e = document.RootElement;
            Members(e, ["request", "owner", "user_sid", "caller_pid", "session", "requested", "destination", "intent", "progress", "fan", "battery", "tfc", "reconciled"]);
            string Text(string key) => e.GetProperty(key).GetString() ?? throw Denied();
            byte[]? fan = e.TryGetProperty("fan", out var f) ? WindowsNativeFanHistory.Canonical(f) : null;
            byte[]? battery = e.TryGetProperty("battery", out var b) ? WindowsNativeBatteryHistory.Canonical(b) : null;
            byte[]? temporary = e.TryGetProperty("tfc", out var t) ? WindowsNativeTemporaryChargeHistory.Canonical(t) : null;
            if (temporary is not null && (e.TryGetProperty("fan", out _) || e.TryGetProperty("battery", out _))) { throw Denied(); }
            // Present exactly on a Reconciled row, which a temporary-charge request never has.
            byte progress = e.GetProperty("progress").GetByte();
            byte? closes = null;
            if (e.TryGetProperty("reconciled", out var reading) != (progress == WindowsNativeFanHistory.Reconciled)) { throw Denied(); }
            if (progress == WindowsNativeFanHistory.Reconciled)
            {
                progress = temporary is not null ? throw Denied()
                    : fan is not null ? WindowsNativeFanHistory.Reconciles(f, reading)
                    : battery is not null ? WindowsNativeBatteryHistory.Reconciles(b, reading)
                    : PerformanceReconciles(e.GetProperty("destination").GetInt32(), reading);
                closes = reading.GetProperty("of").GetByte();
            }
            var row = new Row(Text("request"), Text("owner"), Text("user_sid"), e.GetProperty("caller_pid").GetUInt32(), e.GetProperty("session").GetUInt32(), e.GetProperty("destination").GetInt32(), Text("intent"), progress, fan is null ? null : Encoding.UTF8.GetString(fan), battery is null ? null : Encoding.UTF8.GetString(battery), temporary is null ? null : Encoding.UTF8.GetString(temporary));
            if (!Guid.TryParseExact(row.Request, "D", out var request) || request == Guid.Empty || !NativeCanonical.IsHex(row.Owner, 64) || !NativeCanonical.IsHex(row.Intent, 64)
                || !row.Sid.StartsWith("S-1-5-21-", StringComparison.Ordinal) || row.Sid.Any(c => !char.IsAsciiDigit(c) && c is not ('S' or '-'))
                || row.Pid == 0 || row.Session == 0 || (temporary is not null ? fan is not null || battery is not null || row.Destination != 0 || !WindowsNativeTemporaryChargeHistory.ValidProgress(row.Progress) : battery is not null ? fan is not null || row.Destination != 0 || !WindowsNativeBatteryHistory.ValidProgress(row.Progress) : fan is null ? !ValidPerformanceProgress(row.Destination, row.Progress) : row.Destination != 0 || !WindowsNativeFanHistory.ValidProgress(f, row.Progress))) { throw Denied(); }
            JsonElement requested = e.TryGetProperty("requested", out var v) ? v : default;
            // An owned HyperBoost entry (thermal_history.rs hyperboost_requested) stores no override.
            if ((fan is not null || battery is not null || temporary is not null || row.Destination == HyperBoost) && requested.ValueKind != JsonValueKind.Null || NativeCanonical.Digest(temporary ?? battery ?? fan ?? Intent(requested)) != row.Intent) { throw Denied(); }
            if (temporary is not null && t.GetProperty("origin").ValueKind != JsonValueKind.Null)
            {
                var origin = t.GetProperty("origin");
                if (temporaryOwner is null || origin.GetProperty("request").GetString() != temporaryOwner.Request || origin.GetProperty("intent").GetString() != temporaryOwner.Intent
                    || row.Owner != temporaryOwner.Owner || row.Sid != temporaryOwner.Sid || row.Pid != temporaryOwner.Pid || row.Session != temporaryOwner.Session) { throw Denied(); }
                using var enabled = JsonDocument.Parse(temporaryOwner.Temporary ?? throw Denied());
                // Reserved IDs bind the cancel itself; fresh IDs name the reserved set they replace.
                bool fresh = t.TryGetProperty("superseded_ids", out var superseded);
                if (!enabled.RootElement.GetProperty("cancel_ids").EnumerateArray().Select(v => v.GetByte()).SequenceEqual((fresh ? superseded : t.GetProperty("ids")).EnumerateArray().Select(v => v.GetByte()))
                    || replacedBy is not null && replacedBy != row.Request) { throw Denied(); }
                if (fresh) { replacedBy ??= row.Request; }
            }
            bool coupled = false;
            if (battery is not null || temporary is not null)
            {
                var family = temporary is not null ? t : b;
                string? expected = null;
                if (ownedFan is not null)
                {
                    using var ownerDoc = JsonDocument.Parse(ownedFan.Fan ?? throw Denied()); var ownerFan = ownerDoc.RootElement;
                    coupled = WindowsNativeFanHistory.Coexists(ownerFan.GetProperty("contract").GetString());
                    expected = FanBinding(ownedFan);
                    var ids = family.GetProperty("ids").EnumerateArray().Select(v => v.GetByte()).ToHashSet();
                    if (temporary is not null && t.GetProperty("cancel_ids").ValueKind != JsonValueKind.Null) { ids.UnionWith(t.GetProperty("cancel_ids").EnumerateArray().Select(v => v.GetByte())); }
                    foreach (string k in new[] { "preflight", "ids", "cleanup" }) { foreach (var pair in ownerFan.GetProperty(k).EnumerateArray()) { foreach (var id in pair.EnumerateArray()) { if (ids.Contains(id.GetByte())) { throw Denied(); } } } }
                }
                if (family.GetProperty("fan_owner").GetString() != expected) { throw Denied(); }
            }
            if (ownedFan is not null && (row.Owner != ownedFan.Owner || row.Sid != ownedFan.Sid || row.Session != ownedFan.Session || fan is null && !coupled)) { throw Denied(); }
            bool resumedRelease = row.Progress is 31 or 51 && ownedFan is not null && ownedFan with { Progress = row.Progress } == row;
            if (last is not null && last.Request == row.Request)
            {
                if (last with { Progress = row.Progress } != row || !(closes is not null ? last.Progress == closes : temporary is not null ? WindowsNativeTemporaryChargeHistory.Follows(t, last.Progress, row.Progress) : battery is not null ? WindowsNativeBatteryHistory.Follows(b, last.Progress, row.Progress) : fan is null ? PerformanceFollows(row.Destination, last.Progress, row.Progress) : WindowsNativeFanHistory.Follows(f, last.Progress, row.Progress))) { throw Denied(); }
            }
            else if (last is not null && !Settled(last.Progress) || !resumedRelease && (row.Progress != 0 || last?.Progress == 30 && (fan is null && !coupled || row.Owner != last.Owner || row.Sid != last.Sid || row.Session != last.Session))) { throw Denied(); }
            if (fan is not null) { if (row.Progress == 30) { ownedFan = row; } else if (row.Progress is 50 or 51) { ownedFan = null; } }
            var matches = owners[row.Owner].ToArray();
            if (matches.Length != 1) { throw Denied(); }
            var original = matches[0];
            string key = original.Epoch;
            if (temporary is not null) { temporaryGenerations.Add(key); }
            if (fan is not null) { fanGenerations.Add(key); }
            // The HyperBoost restore pair's rows (thermal_mutation.rs Progress 80-83).
            if (fan is null && battery is null && temporary is null && row.Progress is >= 80 and <= 83) { hyperBoostExitGenerations.Add(key); }
            // Owned HyperBoost's enable rows (thermal_mutation.rs HYPERBOOST).
            if (fan is null && battery is null && temporary is null && row.Destination == HyperBoost) { hyperBoostGenerations.Add(key); }
            // A confirmed exit ends it, and so does a HyperBoost row that settled unsent.
            if (fan is null && battery is null && temporary is null && (row.Progress == 5 || row is { Progress: 6, Destination: HyperBoost }))
            { hyperBoost = row is { Progress: 5, Destination: HyperBoost } ? row : null; }
            if (battery is not null || fan is not null && WindowsNativeFanHistory.Coexists(f.GetProperty("contract").GetString())) { batteryGenerations.Add(key); }
            string prior = generations.GetValueOrDefault(key) ?? Empty(original.Installation, original.Epoch, original.Service);
            generations[key] = NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.ThermalGenerationRow.v1", prior, NativeCanonical.Digest(raw), original.Active));
            if (temporary is not null && row.Progress is 72 or 73) { temporaryOwner = t.GetProperty("desired").GetProperty("temporary").GetBoolean() ? row : null; replacedBy = null; }
            placed?.Add(new(row, e.GetProperty("progress").GetByte(), position - length, position, Settled(row.Progress) && ownedFan is null && temporaryOwner is null && hyperBoost is null,
                fan is not null && f.GetProperty("contract").GetString() == WindowsNativeFanHistory.CurveContract && !f.GetProperty("entry").GetBoolean(),
                temporary is not null || battery is not null ? (temporary is not null ? t : b).GetProperty("fan_owner").GetString() : null));
            last = row; count = checked(count + 1);
        }
        if (requireSettled && (ownedFan is not null || last is not null && !Settled(last.Progress))) { throw Denied(); }
        frontier = last;
        liveTemporary = temporaryOwner;
        return count;
    }
    internal static string Empty(string installation, string epoch, string service) => NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.ThermalGeneration.v1", installation, epoch, service));
    internal string Generation<T>(NativeEpochRecord record, NativeArtifact service, IReadOnlyList<NativeOwnerCustody.OwnerReference> owners, IReadOnlyDictionary<string, T> launches)
    {
        if (temporaryGenerations.Contains(record.Epoch) && !service.TemporaryChargeMutation) { throw Denied(); }
        if (batteryGenerations.Contains(record.Epoch) && !service.BatteryMutation) { throw Denied(); }
        if (fanGenerations.Contains(record.Epoch) && !service.FanMutation) { throw Denied(); }
        if (hyperBoostExitGenerations.Contains(record.Epoch) && !service.HyperBoostExitMutation) { throw Denied(); }
        if (hyperBoostGenerations.Contains(record.Epoch) && !service.HyperBoostMutation) { throw Denied(); }
        if (service.Id != record.ServiceId) { throw Denied(); }
        var original = owners.Where(o => o.Epoch == record.Epoch).ToArray();
        foreach (var owner in original.Where(_ => service.ThermalMutation || generations.ContainsKey(record.Epoch)))
        {
            if (owner.Installation != record.Installation || owner.Service != record.ServiceId || !launches.ContainsKey(owner.Process.Replace(':', '-') + ".bin")) { throw Denied(); }
        }
        if (generations.ContainsKey(record.Epoch) && (!service.ThermalMutation || original.Length == 0)) { throw Denied(); }
        return generations.GetValueOrDefault(record.Epoch) ?? Empty(record.Installation, record.Epoch, record.ServiceId);
    }
    // The native RZ09-0581 destinations, by managed PerformancePreset wire
    // value and name. The unadmitted presets are not native rows.
    internal static string? PresetName(int value) => value switch
    {
        0 => "Silent",
        1 => "Balanced",
        2 => "Performance",
        3 => "BatterySaver",
        4 => "BatteryBalanced",
        Custom => "Custom",
        _ => null,
    };
    private const int Custom = 5;
    // Owned HyperBoost's enable pair (thermal_mutation.rs HYPERBOOST), never a saved intent.
    private const int HyperBoost = 100;
    // thermal_mutation.rs Progress::chain: each destination's setter chains. A
    // preset is one pair (0, 1-4, 5); Custom adds the 0D/07 CPU and GPU level
    // setters (7-10) before its final read. Leaving HyperBoost for a battery
    // preset (3 or 4) first writes the restore pair (80-83), then its own pair.
    // Prepared (0) may also retire as 6.
    private static readonly byte[] PairChain = [0, 1, 2, 3, 4, 5];
    private static readonly byte[] CustomChain = [0, 1, 2, 3, 4, 7, 8, 9, 10, 5];
    private static readonly byte[] RestoreChain = [0, 80, 81, 82, 83, 1, 2, 3, 4, 5];
    private static readonly byte[][] PairChains = [PairChain];
    private static readonly byte[][] CustomChains = [CustomChain];
    private static readonly byte[][] BatteryChains = [PairChain, RestoreChain];
    private static byte[][]? Chains(int destination) => destination switch
    {
        Custom => CustomChains,
        3 or 4 => BatteryChains,
        HyperBoost => PairChains,
        _ => PresetName(destination) is null ? null : PairChains,
    };
    // thermal_mutation.rs reconciles: both fans Automatic under one selector. A mode other than
    // HyperBoost confirms the row (5), or ends a HyperBoost entry that left nothing (6).
    // HyperBoost confirms only an entry whose every setter was acknowledged.
    private static byte PerformanceReconciles(int destination, JsonElement reading)
    {
        var (of, selector, manual) = WindowsNativeFanHistory.Look(reading);
        if (of is < 1 or 5 or 6 or > 83 || !ValidPerformanceProgress(destination, (byte)of) || manual != 0) { throw Denied(); }
        bool entry = destination == HyperBoost;
        return selector switch
        {
            0 or (>= 2 and <= 6) => (byte)(entry ? 6 : 5),
            HyperBoostSelector when !entry => 6,
            HyperBoostSelector when of == 4 => 5,
            _ => throw Denied(),
        };
    }
    private const int HyperBoostSelector = 7;
    internal static bool ValidPerformanceProgress(int destination, byte progress) => Chains(destination) is { } chains
        && (progress == 6 || chains.Any(chain => chain.Contains(progress)));
    internal static bool PerformanceFollows(int destination, byte prior, byte next) => Chains(destination) is { } chains
        && (prior == 0 && next == 6 || chains.Any(chain => Array.IndexOf(chain, prior) is int at && at >= 0 && at + 1 < chain.Length && chain[at + 1] == next));
    private static void Members(JsonElement value, string[] allowed)
    {
        if (value.ValueKind != JsonValueKind.Object) { throw Denied(); }
        var names = new HashSet<string>(StringComparer.Ordinal);
        foreach (var p in value.EnumerateObject()) { if (!allowed.Contains(p.Name, StringComparer.Ordinal) || !names.Add(p.Name)) { throw Denied(); } }
    }
    internal static byte[] Intent(JsonElement requested)
    {
        if (requested.ValueKind is JsonValueKind.Null or JsonValueKind.Undefined) { return "null"u8.ToArray(); }
        Members(requested, ["value", "lifetime", "customPerformance", "gpuClockTuning"]);
        int value = requested.GetProperty("value").GetInt32();
        byte lifetime = requested.GetProperty("lifetime").GetByte();
        var custom = requested.TryGetProperty("customPerformance", out var c) && c.ValueKind != JsonValueKind.Null ? c : default;
        // thermal_history.rs PerformanceOverride::validate: Custom carries its
        // settings and a preset none.
        if (PresetName(value) is null || lifetime > 1 || (value == Custom) != (custom.ValueKind != JsonValueKind.Undefined)) { throw Denied(); }
        var gpu = requested.TryGetProperty("gpuClockTuning", out var g) ? g : default;
        if (custom.ValueKind != JsonValueKind.Undefined)
        {
            // validate_custom_performance: canonical integer levels (CPU Low 0
            // to Boost 3, GPU Low 0 to High 2), an optional maximum-fan flag and
            // optional legacy offsets, which GPU clock tuning excludes.
            Members(custom, ["cpu", "gpu", "maximumFans", "gpuClockOffsets"]);
            foreach ((string k, ulong max) in new[] { ("cpu", 3UL), ("gpu", 2UL) })
            {
                if (!custom.TryGetProperty(k, out var level) || !Canonical(level, out long n) || n < 0 || (ulong)n > max) { throw Denied(); }
            }
            if (custom.TryGetProperty("maximumFans", out var fans) && fans.ValueKind is not (JsonValueKind.True or JsonValueKind.False)) { throw Denied(); }
            if (custom.TryGetProperty("gpuClockOffsets", out var legacy) && legacy.ValueKind != JsonValueKind.Null)
            {
                Members(legacy, ["coreMegahertz", "memoryMegahertz"]);
                foreach (string k in new[] { "coreMegahertz", "memoryMegahertz" })
                {
                    if (!legacy.TryGetProperty(k, out var o) || !Canonical(o, out long n) || n is < -10000 or > 10000) { throw Denied(); }
                }
                if (gpu.ValueKind is not (JsonValueKind.Null or JsonValueKind.Undefined)) { throw Denied(); }
            }
        }
        if (gpu.ValueKind is not (JsonValueKind.Null or JsonValueKind.Undefined))
        {
            Members(gpu, ["enabled", "offsets", "effectiveOffsets"]);
            bool enabled = gpu.GetProperty("enabled").GetBoolean();
            var offsets = gpu.GetProperty("offsets");
            void Offsets(JsonElement o)
            {
                Members(o, ["coreMegahertz", "memoryMegahertz"]);
                foreach (string k in new[] { "coreMegahertz", "memoryMegahertz" }) { if (o.GetProperty(k).GetInt64() is < -10000 or > 10000) { throw Denied(); } }
            }
            Offsets(offsets);
            if (gpu.TryGetProperty("effectiveOffsets", out var effective))
            {
                Offsets(effective);
                foreach (string k in new[] { "coreMegahertz", "memoryMegahertz" }) { if (effective.GetProperty(k).GetInt64() != (enabled ? offsets.GetProperty(k).GetInt64() : 0)) { throw Denied(); } }
            }
        }
        using var memory = new MemoryStream();
        using (var writer = new Utf8JsonWriter(memory))
        {
            void Sorted(JsonElement e)
            {
                if (e.ValueKind == JsonValueKind.Object) { writer.WriteStartObject(); foreach (var p in e.EnumerateObject().OrderBy(p => p.Name, StringComparer.Ordinal)) { writer.WritePropertyName(p.Name); Sorted(p.Value); } writer.WriteEndObject(); }
                else if (e.ValueKind == JsonValueKind.Number) { writer.WriteNumberValue(e.GetInt64()); }
                else { e.WriteTo(writer); }
            }
            writer.WriteStartObject(); writer.WriteNumber("value", value); writer.WriteNumber("lifetime", lifetime);
            writer.WritePropertyName("customPerformance");
            if (custom.ValueKind == JsonValueKind.Undefined) { writer.WriteNullValue(); } else { Sorted(custom); }
            writer.WritePropertyName("gpuClockTuning");
            if (gpu.ValueKind is JsonValueKind.Undefined or JsonValueKind.Null) { writer.WriteNullValue(); } else { Sorted(gpu); }
            writer.WriteEndObject();
        }
        return memory.ToArray();
    }
    // A JSON integer in its canonical form, as serde_json writes it back.
    private static bool Canonical(JsonElement e, out long n)
    {
        n = 0;
        return e.ValueKind == JsonValueKind.Number && e.TryGetInt64(out n) && e.GetRawText() == n.ToString(CultureInfo.InvariantCulture);
    }
}
