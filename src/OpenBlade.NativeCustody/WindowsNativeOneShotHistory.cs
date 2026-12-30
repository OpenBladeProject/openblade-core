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

// Setup's reader of owner\laptop-control-pending.json and its stage: managed's
// document as one_shot_mutation.rs writes and validates it.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed class WindowsNativeOneShotHistory
{
    internal static readonly NativeOwnerStagedRecord Record = new("laptop-control-pending.json", "one-time laptop-control", 8192);
    private const int StartupAnimation = 0, FunctionKeyPrimary = 1, GamingMode = 2, MicrophoneMuteIndicator = 3;
    private readonly byte[]? bytes;
    private readonly string? doubt;
    private WindowsNativeOneShotHistory(byte[]? bytes = null, NativeHandbackOneShot? unmet = null, string? doubt = null)
    { this.bytes = bytes; Unmet = unmet; this.doubt = doubt; }
    // Null when the record is absent or names no control that can be read back.
    internal NativeHandbackOneShot? Unmet { get; }

    // Only an Active owner writes the record, so one without any is unknown.
    internal static WindowsNativeOneShotHistory Read(WindowsNativeEpochFiles files, bool hadActiveOwner)
    {
        var (presence, bytes) = Record.Read(files);
        switch (presence)
        {
            case NativeOwnerRecordPresence.Absent: return new();
            case NativeOwnerRecordPresence.UnknownStage: return new(doubt: "has a stage that the native service did not write");
            case NativeOwnerRecordPresence.Present when hadActiveOwner:
                try { return new(bytes, Parse(bytes)); }
                catch (Exception error) when (error is JsonException or InvalidOperationException or KeyNotFoundException or FormatException or InvalidDataException) { break; }
        }
        return new(doubt: "is unknown, corrupt or has no Active owner");
    }

    internal void RequireReadable() { if (doubt is not null) { throw Record.Refused(doubt); } }

    // The record joins the owner commitment, so a retirement proof attests it.
    // History without the record keeps its exact commitment.
    internal string Commit(string ownerCommitment) => bytes is null ? ownerCommitment
        : NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.NativeOwnerOneShot.v1", ownerCommitment, NativeCanonical.Digest(bytes)));

    private static NativeHandbackOneShot? Parse(byte[] bytes)
    {
        using var document = JsonDocument.Parse(bytes);
        var e = document.RootElement;
        WindowsNativeHandback.Members(e, "Version", "Machine", "Identity", "Entries");
        if (e.GetProperty("Version").GetInt32() != 1) { throw Invalid(); }
        string Bounded(string name) => e.GetProperty(name).GetString() is { Length: <= 256 } text && !string.IsNullOrWhiteSpace(text) ? text : throw Invalid();
        _ = Bounded("Machine");
        var unmet = new NativeHandbackOneShot(Bounded("Identity"), null, null, null);
        var controls = new HashSet<int>();
        foreach (var entry in e.GetProperty("Entries").EnumerateArray())
        {
            WindowsNativeHandback.Members(entry, "Requested", "ReconciliationRequired");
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
            if (!wellFormed || !controls.Add(control)) { throw Invalid(); }
            // Read for its type alone: managed reads each of these controls again.
            _ = entry.GetProperty("ReconciliationRequired").GetBoolean();
            unmet = control switch
            {
                StartupAnimation => unmet with { StartupAnimation = enabled },
                FunctionKeyPrimary => unmet with { FunctionKeyPrimary = mode },
                GamingMode => unmet with { GamingMode = enabled },
                _ => unmet,
            };
        }
        return unmet.IsEmpty ? null : unmet.IsValid ? unmet : throw Invalid();
    }
    private static InvalidDataException Invalid() => new("The one-time laptop-control record is unsupported or invalid.");
}
