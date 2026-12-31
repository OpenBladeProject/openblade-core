using System.Globalization;
using System.Security.Cryptography;
using System.Text.Json;

namespace OpenBlade.NativeCustody;

internal sealed record NativeHandbackBattery(int Limit, bool Protection, bool Temporary);

// Family is performance, hyperBoost, fan, battery or temporaryCharge. Targets are the
// native destination; release progress targets firmware Automatic.
internal sealed record NativeHandbackItem(string Request, string Family, int Progress, string UserSid,
    string? Performance, string? FanMode, NativeHandbackBattery? Battery);

internal sealed record NativeHandbackEvidence(string UserSid, string Sha256);

// What a native generation leaves for managed. The slots are the items of a run
// that did not end cleanly; Standing is what any last run can leave. Pending may
// have been submitted; OwnedFan is a retained firmware obligation; LiveTemporaryCharge is
// an active override; AbandonedPrepared and StagedJournal were never submitted.
internal sealed record WindowsNativeHandback(string Epoch, NativeHandbackItem? Pending, NativeHandbackItem? OwnedFan,
    NativeHandbackItem? LiveTemporaryCharge, NativeHandbackItem? AbandonedPrepared, string? StagedJournal)
{
    // WindowsNativeEpochFiles publishes at most 16 KiB per record.
    internal const int MaximumBytes = 16384;
    internal const int MaximumUsers = 32;
    internal NativeHandbackStanding Standing { get; init; } = NativeHandbackStanding.None;
    internal bool HasRunItems => Pending is not null || OwnedFan is not null || LiveTemporaryCharge is not null || AbandonedPrepared is not null || StagedJournal is not null;
    internal bool IsEmpty => !HasRunItems && Standing.IsEmpty;
    // Without standing state a record keeps every byte and digest of schema 1.
    private int Schema => Standing.IsEmpty ? 1 : 2;

    // Derived from native history alone; NativeRetirementProof.v4 commits to it.
    internal string RunCommitment => NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.NativeHandback.v1", Epoch,
        Line(Pending), Line(OwnedFan), Line(LiveTemporaryCharge), Line(AbandonedPrepared), StagedJournal ?? "no-staged-journal"));
    // The whole handback, which custody derives again at every start.
    internal string Commitment => Schema == 1 ? RunCommitment
        : NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.NativeHandback.v2", [RunCommitment, .. Standing.Lines]));

    // The record additionally commits to the override evidence Setup observed.
    internal string RecordCommitment(IReadOnlyList<NativeHandbackEvidence> pendingOverrides) =>
        NativeCanonical.Digest(NativeCanonical.Lines(Schema == 1 ? "OpenBlade.NativeHandbackRecord.v1" : "OpenBlade.NativeHandbackRecord.v2",
            [Commitment, pendingOverrides.Count.ToString(CultureInfo.InvariantCulture), .. pendingOverrides.Select(o => o.UserSid + "," + o.Sha256)]));

    internal static string Line(NativeHandbackItem? item) => item is null ? "none" : string.Join(',', item.Request, item.Family,
        item.Progress.ToString(CultureInfo.InvariantCulture), item.UserSid, item.Performance ?? "-", item.FanMode ?? "-",
        item.Battery is { } b ? $"{b.Limit.ToString(CultureInfo.InvariantCulture)}/{b.Protection}/{b.Temporary}" : "-");

    internal byte[] Serialize(IReadOnlyList<NativeHandbackEvidence> pendingOverrides)
    {
        using var memory = new MemoryStream();
        using (var w = new Utf8JsonWriter(memory))
        {
            w.WriteStartObject();
            w.WriteNumber("schema", Schema);
            w.WriteString("epoch", Epoch);
            w.WriteString("history", Commitment);
            w.WriteString("commitment", RecordCommitment(pendingOverrides));
            WriteItem(w, "pending", Pending); WriteItem(w, "ownedFan", OwnedFan); WriteItem(w, "liveTemporaryCharge", LiveTemporaryCharge);
            WriteItem(w, "abandonedPrepared", AbandonedPrepared);
            w.WriteString("stagedJournal", StagedJournal);
            if (!Standing.IsEmpty) { Standing.Write(w); }
            w.WriteStartArray("pendingOverrides");
            foreach (var evidence in pendingOverrides)
            { w.WriteStartObject(); w.WriteString("userSid", evidence.UserSid); w.WriteString("sha256", evidence.Sha256); w.WriteEndObject(); }
            w.WriteEndArray();
            w.WriteEndObject();
        }
        return memory.ToArray();
    }
    internal static void WriteItem(Utf8JsonWriter w, string name, NativeHandbackItem? item)
    {
        w.WritePropertyName(name);
        if (item is null) { w.WriteNullValue(); return; }
        w.WriteStartObject();
        w.WriteString("request", item.Request); w.WriteString("family", item.Family);
        w.WriteNumber("progress", item.Progress); w.WriteString("userSid", item.UserSid);
        w.WriteString("performance", item.Performance); w.WriteString("fanMode", item.FanMode);
        w.WritePropertyName("battery");
        if (item.Battery is { } b)
        {
            w.WriteStartObject(); w.WriteNumber("limit", b.Limit); w.WriteBoolean("protection", b.Protection);
            w.WriteBoolean("temporary", b.Temporary); w.WriteEndObject();
        }
        else { w.WriteNullValue(); }
        w.WriteEndObject();
    }

    // Strict: any unknown, missing or inconsistent field refuses the record.
    internal static (WindowsNativeHandback Handback, IReadOnlyList<NativeHandbackEvidence> PendingOverrides, string RecordCommitment) Parse(byte[] bytes)
    {
        try { return ParseCore(bytes); }
        catch (Exception error) when (error is JsonException or InvalidOperationException or KeyNotFoundException or FormatException)
        { throw new InvalidDataException("Native handback record is malformed.", error); }
    }
    private static (WindowsNativeHandback, IReadOnlyList<NativeHandbackEvidence>, string) ParseCore(byte[] bytes)
    {
        if (bytes.Length is 0 or > MaximumBytes) { throw new InvalidDataException("Native handback record has an invalid size."); }
        using var document = JsonDocument.Parse(bytes);
        var e = document.RootElement;
        // Judged first, so that a later version's record is named as one and not as damage.
        int schema = e.GetProperty("schema").GetInt32();
        if (schema is not (1 or 2)) { throw new InvalidDataException($"Native handback record has schema {schema.ToString(CultureInfo.InvariantCulture)}, which this version of OpenBlade cannot read."); }
        Members(e, ["schema", "epoch", "history", "commitment", "pending", "ownedFan", "liveTemporaryCharge", "abandonedPrepared", "stagedJournal", "pendingOverrides",
            .. schema == 1 ? [] : NativeHandbackStanding.Names]);
        string epoch = Text(e, "epoch");
        string? staged = e.GetProperty("stagedJournal").ValueKind == JsonValueKind.Null ? null : Text(e, "stagedJournal");
        var handback = new WindowsNativeHandback(epoch, Item(e.GetProperty("pending"), "pending"), Item(e.GetProperty("ownedFan"), "ownedFan"),
            Item(e.GetProperty("liveTemporaryCharge"), "liveTemporaryCharge"), Item(e.GetProperty("abandonedPrepared"), "abandonedPrepared"), staged)
        { Standing = schema == 1 ? NativeHandbackStanding.None : NativeHandbackStanding.Parse(e) };
        var overrides = new List<NativeHandbackEvidence>();
        foreach (var o in e.GetProperty("pendingOverrides").EnumerateArray())
        {
            Members(o, "userSid", "sha256");
            overrides.Add(new(Text(o, "userSid"), Text(o, "sha256")));
        }
        if (!NativeCanonical.IsHex(epoch, 32) || staged is not null && !NativeCanonical.IsHex(staged, 64) || handback.IsEmpty
            || overrides.Count > MaximumUsers || overrides.Any(o => !IsSid(o.UserSid) || !NativeCanonical.IsHex(o.Sha256, 64))
            || overrides.Select(o => o.UserSid).Distinct(StringComparer.Ordinal).Count() != overrides.Count
            || Text(e, "history") != handback.Commitment || Text(e, "commitment") != handback.RecordCommitment(overrides))
        { throw Invalid(); }
        return (handback, overrides, handback.RecordCommitment(overrides));
    }
    internal static bool IsSid(string value) => value.Length <= 184 && value.StartsWith("S-1-5-21-", StringComparison.Ordinal)
        && value.All(c => char.IsAsciiDigit(c) || c is 'S' or '-');
    internal static NativeHandbackItem? Item(JsonElement e, string slot)
    {
        if (e.ValueKind == JsonValueKind.Null) { return null; }
        Members(e, "request", "family", "progress", "userSid", "performance", "fanMode", "battery");
        string? Optional(string name) => e.GetProperty(name).ValueKind == JsonValueKind.Null ? null : Text(e, name);
        var b = e.GetProperty("battery");
        NativeHandbackBattery? battery = null;
        if (b.ValueKind != JsonValueKind.Null)
        {
            Members(b, "limit", "protection", "temporary");
            battery = new(b.GetProperty("limit").GetInt32(), b.GetProperty("protection").GetBoolean(), b.GetProperty("temporary").GetBoolean());
        }
        var item = new NativeHandbackItem(Text(e, "request"), Text(e, "family"), e.GetProperty("progress").GetInt32(), Text(e, "userSid"),
            Optional("performance"), Optional("fanMode"), battery);
        bool valid = Guid.TryParseExact(item.Request, "D", out var request) && request != Guid.Empty && IsSid(item.UserSid)
            && item.Family switch
            {
                "performance" => item.Performance is "Silent" or "Balanced" or "Performance" or "BatterySaver" or "BatteryBalanced" or "Custom" && item.FanMode is null && battery is null,
                // Owned HyperBoost's enable pair names no preset or fan mode.
                "hyperBoost" => item.Performance is null && item.FanMode is null && battery is null,
                "fan" => item.FanMode is "Automatic" or "Fixed" or "ManualCurve" or "Maximum" && item.Performance is null && battery is null,
                // Managed cannot hold a temporary full charge with protection off.
                "battery" or "temporaryCharge" => battery is { Limit: >= 50 and <= 99 } && !(battery.Temporary && !battery.Protection)
                    && item.Performance is null && item.FanMode is null,
                _ => false,
            }
            && ValidSlot(slot, item);
        return valid ? item : throw Invalid();
    }

    // Each slot holds only the family and progress that Classify assigns to it.
    internal static bool ValidSlot(string slot, NativeHandbackItem item) => (slot, item.Family, item.Progress) switch
    {
        ("pending", "performance", >= 1 and <= 4) => true,
        // Custom's CPU and GPU level setters (thermal_mutation.rs Progress).
        ("pending", "performance", >= 7 and <= 10) => item.Performance == "Custom",
        // The HyperBoost restore pair before a battery preset.
        ("pending", "performance", >= 80 and <= 83) => item.Performance is "BatterySaver" or "BatteryBalanced",
        ("pending", "hyperBoost", >= 1 and <= 4) => true,
        ("pending", "fan", >= 10 and <= 17) => true,
        ("pending", "fan", >= 40 and <= 43) => item.FanMode == "Automatic",
        ("pending", "battery", 60 or 61) => true,
        ("pending", "temporaryCharge", 70 or 71) => true,
        ("ownedFan", "fan", 30) => item.FanMode is "Fixed" or "ManualCurve" or "Maximum",
        ("liveTemporaryCharge", "temporaryCharge", 72 or 73) => item.Battery is { Temporary: true },
        ("ownedHyperBoost", "hyperBoost", 5) => true,
        ("abandonedPrepared", _, 0) => true,
        ("abandonedPrepared", "fan", 31) => item.FanMode == "Automatic",
        _ => false,
    };
    internal static string Text(JsonElement e, string name) => e.GetProperty(name).GetString() ?? throw Invalid();
    internal static bool? Flag(JsonElement e, string name) => e.GetProperty(name) is { ValueKind: not JsonValueKind.Null } value ? value.GetBoolean() : null;
    internal static int? Number(JsonElement e, string name) => e.GetProperty(name) is { ValueKind: not JsonValueKind.Null } value ? value.GetInt32() : null;
    internal static void Members(JsonElement e, params string[] names)
    {
        if (e.ValueKind != JsonValueKind.Object) { throw Invalid(); }
        var seen = new HashSet<string>(StringComparer.Ordinal);
        foreach (var p in e.EnumerateObject()) { if (!names.Contains(p.Name, StringComparer.Ordinal) || !seen.Add(p.Name)) { throw Invalid(); } }
        if (seen.Count != names.Length) { throw Invalid(); }
    }
    internal static InvalidDataException Invalid() => new("Native handback record is unsupported or inconsistent.");
}

// The record and managed's resolutions live in the handed-back generation's
// own directory of the native epoch namespace, beside the history that binds
// them, so record and binding share one lifetime. Uninstall-and-purge removes
// OpenBlade's machine data but never the native namespace. Every access uses
// the exact-path, non-reparse, trusted-ACL checks of WindowsNativeEpochFiles.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal static class WindowsNativeHandbackStorage
{
    internal const string RecordName = "handback.json";
    internal const string ResolutionName = "handback.resolved";
    internal static string RecordPath(WindowsNativeEpochFiles files, string epoch) => Path.Combine(files.Root, epoch, RecordName);
    internal static string ResolutionPath(WindowsNativeEpochFiles files, string epoch) => Path.Combine(files.Root, epoch, ResolutionName);

    // The handback files of a generation that is not handed back today. Setup
    // writes a record only for the last owner. Run items are final, so a record
    // with any belongs only to the generation that is handed back. A record of
    // standing state alone stays behind once a later owner took that state over.
    internal static void RequireAbsentOrSuperseded(WindowsNativeEpochFiles files, string epoch, bool ownedARun)
    {
        if (ownedARun && ManagedMailboxRecovery.ReadOptional(files, RecordPath(files, epoch)) is { } bytes)
        {
            WindowsNativeHandback record;
            try { record = WindowsNativeHandback.Parse(bytes).Handback; }
            catch (InvalidDataException error) { throw new IOException($"A native handback record beside a generation that hands nothing back could not be read ({error.Message}); it was preserved.", error); }
            if (record.Epoch == epoch && !record.HasRunItems) { return; }
        }
        WindowsNativeEpochFiles.RequireAbsent(RecordPath(files, epoch));
        WindowsNativeEpochFiles.RequireAbsent(ResolutionPath(files, epoch));
    }
}

// Fresh native custody's handback binding: the history commitment of each
// handed-back generation, and a view of the namespace that holds its record.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed record NativeHandbackBinding(IReadOnlyDictionary<string, string> Commitments, Func<WindowsNativeEpochFiles>? Open)
{
    internal static readonly NativeHandbackBinding None = new(new Dictionary<string, string>(StringComparer.Ordinal), null);
    // Setup set the native records aside, so nothing can be handed back.
    internal NativeSetAsideNote? SetAside { get; init; }
}

// Setup-owned writer. A rerun keeps a record with the same epoch and history
// commitment. It refuses a different one that holds items of a run.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed class WindowsNativeHandbackWriter(string? usersDirectory)
{
    internal static WindowsNativeHandbackWriter ForMachineData(string machineDataDirectory) =>
        new(Path.Combine(Path.GetFullPath(machineDataDirectory), "users"));

    // files is the native namespace whose epoch custody the caller holds.
    internal void Persist(WindowsNativeEpochFiles files, WindowsNativeHandback handback)
    {
        string path = WindowsNativeHandbackStorage.RecordPath(files, handback.Epoch);
        byte[]? existing = ManagedMailboxRecovery.ReadOptional(files, path);
        if (existing is not null)
        {
            var preserved = WindowsNativeHandback.Parse(existing).Handback;
            if (preserved.Epoch == handback.Epoch && preserved.Commitment == handback.Commitment) { return; }
            // A Setup that stopped before it closed the generation left the record,
            // and the Service may have run again since. Standing state is read
            // anew from the owner directory, so a record of it alone is replaced.
            // Managed never read it: no managed start gets past an open generation.
            if (preserved.Epoch != handback.Epoch || preserved.HasRunItems)
            { throw new IOException("A different native handback record is already preserved for this generation."); }
        }
        // Resolutions follow their record. One that predates it was not written
        // for this record and is never adopted.
        WindowsNativeEpochFiles.RequireAbsent(WindowsNativeHandbackStorage.ResolutionPath(files, handback.Epoch));
        // Private custody: the record names user SIDs, requested settings and
        // override digests, so it must not inherit the namespace's Users read.
        files.Publish(path, handback.Serialize(PendingOverrides()), replace: existing is not null, privateCustody: true);
    }

    // manual-overrides.json.pending is preserved for review; only its digest is recorded.
    private List<NativeHandbackEvidence> PendingOverrides()
    {
        var result = new List<NativeHandbackEvidence>();
        if (usersDirectory is null || !Directory.Exists(usersDirectory)) { return result; }
        foreach (string user in Directory.EnumerateDirectories(usersDirectory).Order(StringComparer.Ordinal))
        {
            string sid = Path.GetFileName(user);
            string pending = Path.Combine(user, "manual-overrides.json.pending");
            if (!WindowsNativeHandback.IsSid(sid) || !File.Exists(pending)) { continue; }
            if (result.Count == WindowsNativeHandback.MaximumUsers) { throw new IOException("Pending native override evidence exceeds its bound."); }
            using var stream = new FileStream(pending, FileMode.Open, FileAccess.Read, FileShare.Read);
            result.Add(new(sid, Convert.ToHexStringLower(SHA256.HashData(stream))));
        }
        return result;
    }
}
