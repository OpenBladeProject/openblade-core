using System.Text.Json;

namespace OpenBlade.NativeCustody;

// The one-shot laptop controls that the native Service asked for and never saw
// take effect, by the value it asked for. An answered request, whose reading
// differed, is among them: managed keeps its own ones too, so that no profile
// sends the same request again. Only controls that can be read back are here. The
// microphone light has no reading, and no profile sends it.
internal sealed record NativeHandbackOneShot(string Identity, bool? StartupAnimation, int? FunctionKeyPrimary, bool? GamingMode)
{
    internal bool IsEmpty => StartupAnimation is null && FunctionKeyPrimary is null && GamingMode is null;
    // FunctionKeyPrimary is managed's FunctionKeyPrimaryMode. The identity is the
    // reviewed device's, as one_shot_mutation.rs IDENTITY writes it.
    internal bool IsValid => !IsEmpty && FunctionKeyPrimary is null or 0 or 1
        && Identity.Length is > 0 and <= 256 && Identity.All(c => char.IsAsciiLetterOrDigit(c) || c is '-' or '|' or ':');
}

// One request of the record. Unread is one that the native Service still has to read
// back. Owner is the run that made it, whichever later run read it.
internal sealed record NativeOneShotEntry(int Control, bool? Enabled, int? Mode, bool Unread, string Owner);

// Setup's reader of owner\laptop-control-pending.json and its stage: managed's
// document with an owner for each entry, as one_shot_mutation.rs writes and
// validates it.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed class WindowsNativeOneShotHistory
{
    // one_shot_mutation.rs VERSION. The format's name ends in it.
    internal const int Version = 2;
    internal static readonly NativeOwnerStagedRecord Record = new("laptop-control-pending.json", "one-time laptop-control", 8192,
        "service-one-shot-laptop-controls-v1", "laptop-control-record-v2");
    private const int StartupAnimation = 0, FunctionKeyPrimary = 1, GamingMode = 2, MicrophoneMuteIndicator = 3;
    private readonly byte[]? bytes;
    private readonly string identity;
    private readonly string? doubt;
    private WindowsNativeOneShotHistory(byte[]? bytes = null, string identity = "", IReadOnlyList<NativeOneShotEntry>? entries = null, string? doubt = null)
    { this.bytes = bytes; this.identity = identity; Entries = entries ?? []; this.doubt = doubt; }
    internal IReadOnlyList<NativeOneShotEntry> Entries { get; }
    // The requests for a control that can be read back, without those of the owners
    // that takenOver names. Null when there is none.
    internal NativeHandbackOneShot? Unmet(Func<string, bool> takenOver) => Unmet(identity, Entries.Where(entry => !takenOver(entry.Owner)));
    private static NativeHandbackOneShot? Unmet(string identity, IEnumerable<NativeOneShotEntry> entries)
    {
        var unmet = new NativeHandbackOneShot(identity, null, null, null);
        foreach (var entry in entries)
        {
            unmet = entry.Control switch
            {
                StartupAnimation => unmet with { StartupAnimation = entry.Enabled },
                FunctionKeyPrimary => unmet with { FunctionKeyPrimary = entry.Mode },
                GamingMode => unmet with { GamingMode = entry.Enabled },
                _ => unmet,
            };
        }
        return unmet.IsEmpty ? null : unmet;
    }

    // Only an Active owner writes the record and each entry names one, so a record
    // without any and an owner that this history never made Active are unknown.
    internal static WindowsNativeOneShotHistory Read(WindowsNativeEpochFiles files, IReadOnlyList<NativeOwnerCustody.OwnerReference> owners)
    {
        var (presence, bytes) = Record.Read(files);
        switch (presence)
        {
            case NativeOwnerRecordPresence.Absent: return new();
            case NativeOwnerRecordPresence.UnknownStage: return new(doubt: "has a stage that the native service did not write");
            case NativeOwnerRecordPresence.Present when owners.Count != 0:
                try
                {
                    var (identity, entries) = Parse(bytes);
                    if (entries.All(entry => owners.Any(owner => owner.Nonce == entry.Owner))) { return new(bytes, identity, entries); }
                    break;
                }
                catch (Exception error) when (error is JsonException or InvalidOperationException or KeyNotFoundException or FormatException or InvalidDataException) { break; }
        }
        return new(doubt: "is unknown, corrupt or names no Active owner");
    }

    internal void RequireReadable() { if (doubt is not null) { throw Record.Refused(doubt); } }

    // The record joins the owner commitment, so a retirement proof attests it.
    // History without the record keeps its exact commitment.
    internal string Commit(string ownerCommitment) => bytes is null ? ownerCommitment
        : NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.NativeOwnerOneShot.v1", ownerCommitment, NativeCanonical.Digest(bytes)));

    internal static (string Identity, IReadOnlyList<NativeOneShotEntry> Entries) Parse(byte[] bytes)
    {
        using var document = JsonDocument.Parse(bytes);
        var e = document.RootElement;
        WindowsNativeHandback.Members(e, "Version", "Machine", "Identity", "Entries");
        if (e.GetProperty("Version").GetInt32() != Version) { throw Invalid(); }
        string Bounded(string name) => e.GetProperty(name).GetString() is { Length: <= 256 } text && !string.IsNullOrWhiteSpace(text) ? text : throw Invalid();
        _ = Bounded("Machine");
        string identity = Bounded("Identity");
        var entries = new List<NativeOneShotEntry>();
        foreach (var entry in e.GetProperty("Entries").EnumerateArray())
        {
            WindowsNativeHandback.Members(entry, "Requested", "ReconciliationRequired", "Owner");
            var requested = entry.GetProperty("Requested");
            WindowsNativeHandback.Members(requested, "Control", "Enabled", "FunctionKeyMode");
            int control = requested.GetProperty("Control").GetInt32();
            bool? enabled = WindowsNativeHandback.Flag(requested, "Enabled");
            int? mode = WindowsNativeHandback.Number(requested, "FunctionKeyMode");
            bool wellFormed = control switch
            {
                FunctionKeyPrimary => enabled is null && mode is 0 or 1,
                StartupAnimation or GamingMode or MicrophoneMuteIndicator => enabled is not null && mode is null,
                _ => false,
            };
            string owner = WindowsNativeHandback.Text(entry, "Owner");
            if (!wellFormed || entries.Any(earlier => earlier.Control == control)) { throw Invalid(); }
            // The microphone light has no reading, so its entry waits for none.
            entries.Add(new(control, enabled, mode, entry.GetProperty("ReconciliationRequired").GetBoolean() && control != MicrophoneMuteIndicator, owner));
        }
        return Unmet(identity, entries) is { IsValid: false } ? throw Invalid() : (identity, entries);
    }
    private static InvalidDataException Invalid() => new("The one-time laptop-control record is unsupported or invalid.");
}
