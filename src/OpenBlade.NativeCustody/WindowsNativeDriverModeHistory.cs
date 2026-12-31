using System.Globalization;

namespace OpenBlade.NativeCustody;

internal enum NativeDriverModeState { AcquireIntent, Owned, ReleaseIntent, Clear }

// The native Service's keyboard Driver-mode ownership record, with the same
// strict grammar as openblade-domain driver_mode_history.rs: canonical ASCII,
// one LF-terminated field per line (header, contract, sequence, owner, state,
// prior, ids). The native Service is its only writer; Setup only reads it.
internal sealed class NativeDriverModeRecord
{
    internal const string Header = "OpenBlade.NativeDriverMode.v1";
    internal const string Contract = "service-keyboard-driver-mode-v1/rz09-0581-v1";
    internal const int MaxBytes = 2048;
    private NativeDriverModeRecord(ulong sequence, string owner, NativeDriverModeState state, NativeDriverModeState prior, byte[] ids)
    { Sequence = sequence; Owner = owner; State = state; Prior = prior; Ids = ids; }
    internal ulong Sequence { get; }
    // The writing generation's Active owner nonce.
    internal string Owner { get; }
    internal NativeDriverModeState State { get; }
    // What an intent reverts to when known not submitted; a settled record's own state.
    internal NativeDriverModeState Prior { get; }
    // The baseline, setter, readback and spare IDs of the job that wrote the last intent.
    internal IReadOnlyList<byte> Ids { get; }

    internal byte[] Encode() => NativeCanonical.Lines(Header, Contract, Sequence.ToString(CultureInfo.InvariantCulture), Owner,
        State.ToString(), Prior.ToString(), string.Join(',', Ids.Select(id => id.ToString(CultureInfo.InvariantCulture))));

    // Refuses every byte outside the grammar. Only the canonical spelling is
    // admitted: the re-encoding must equal the input exactly.
    internal static NativeDriverModeRecord Parse(byte[] bytes)
    {
        if (bytes.Length > MaxBytes) { throw Denied(); }
        string[] f;
        try { f = NativeCanonical.ParseLines(bytes, Header, 7); }
        catch (InvalidDataException) { throw Denied(); }
        // A settled state is its own prior; an intent reverts to a settled one.
        if (f[0] != Contract || !ulong.TryParse(f[1], NumberStyles.None, CultureInfo.InvariantCulture, out ulong sequence) || sequence == 0
            || !NativeCanonical.IsHex(f[2], 64) || StateNamed(f[3]) is not { } state || StateNamed(f[4]) is not { } prior
            || prior is not (NativeDriverModeState.Owned or NativeDriverModeState.Clear)
            || (state is NativeDriverModeState.Owned or NativeDriverModeState.Clear && state != prior)
            || ParseIds(f[5]) is not { } ids)
        { throw Denied(); }
        var record = new NativeDriverModeRecord(sequence, f[2], state, prior, ids);
        if (!record.Encode().AsSpan().SequenceEqual(bytes)) { throw Denied(); }
        return record;
    }
    // Four distinct IDs a transaction pool can issue (1-254).
    private static byte[]? ParseIds(string field)
    {
        string[] values = field.Split(',');
        if (values.Length != 4) { return null; }
        var ids = new byte[4];
        for (int i = 0; i < ids.Length; i++)
        {
            if (!byte.TryParse(values[i], NumberStyles.None, CultureInfo.InvariantCulture, out ids[i]) || ids[i] is 0 or 255 || Array.IndexOf(ids, ids[i], 0, i) >= 0)
            { return null; }
        }
        return ids;
    }
    private static NativeDriverModeState? StateNamed(string name) => name switch
    {
        nameof(NativeDriverModeState.AcquireIntent) => NativeDriverModeState.AcquireIntent,
        nameof(NativeDriverModeState.Owned) => NativeDriverModeState.Owned,
        nameof(NativeDriverModeState.ReleaseIntent) => NativeDriverModeState.ReleaseIntent,
        nameof(NativeDriverModeState.Clear) => NativeDriverModeState.Clear,
        _ => null,
    };
    private static InvalidDataException Denied() => new("The keyboard Driver-mode record is invalid or unsupported.");
}

// What owner custody holds under the record's two names.
internal enum NativeDriverModeFinding { Absent, Clear, Owned, AcquireIntent, ReleaseIntent, Unknown, UnknownStage }

// Setup's reader of owner\keyboard-driver-mode.bin and its stage.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed class WindowsNativeDriverModeHistory
{
    internal static readonly NativeOwnerStagedRecord Record = new("keyboard-driver-mode.bin", "keyboard Driver-mode", NativeDriverModeRecord.MaxBytes,
        "service-keyboard-driver-mode-v1", "keyboard-driver-mode-record-v1");
    private readonly byte[]? bytes;
    private WindowsNativeDriverModeHistory(NativeDriverModeFinding finding, byte[]? bytes = null, string? owner = null) { Finding = finding; this.bytes = bytes; Owner = owner; }
    internal NativeDriverModeFinding Finding { get; }
    // The run that wrote the record, null unless it can be read.
    internal string? Owner { get; }
    // A setter may have been sent and nobody read the outcome.
    internal bool Unsettled => Finding is NativeDriverModeFinding.AcquireIntent or NativeDriverModeFinding.ReleaseIntent;

    // What managed must know of: Driver mode may be on. The outcome of an intent is
    // unknown and nobody guesses it. Managed reads the keyboard mode before any
    // Driver-mode write of its own.
    internal NativeDriverModeState? Standing => Finding switch
    {
        NativeDriverModeFinding.Owned => NativeDriverModeState.Owned,
        NativeDriverModeFinding.AcquireIntent => NativeDriverModeState.AcquireIntent,
        NativeDriverModeFinding.ReleaseIntent => NativeDriverModeState.ReleaseIntent,
        _ => null,
    };

    // A record that does not parse, or names an owner this history never made
    // Active, is Unknown, as the native reader refuses it.
    internal static WindowsNativeDriverModeHistory Read(WindowsNativeEpochFiles files, IReadOnlyList<NativeOwnerCustody.OwnerReference> owners)
    {
        var (presence, bytes) = Record.Read(files);
        switch (presence)
        {
            case NativeOwnerRecordPresence.Absent: return new(NativeDriverModeFinding.Absent);
            case NativeOwnerRecordPresence.UnknownStage: return new(NativeDriverModeFinding.UnknownStage);
            case NativeOwnerRecordPresence.Unreadable: return new(NativeDriverModeFinding.Unknown);
        }
        NativeDriverModeRecord record;
        try { record = NativeDriverModeRecord.Parse(bytes); }
        catch (InvalidDataException) { return new(NativeDriverModeFinding.Unknown); }
        if (!owners.Any(o => o.Nonce == record.Owner)) { return new(NativeDriverModeFinding.Unknown); }
        return new(record.State switch
        {
            NativeDriverModeState.AcquireIntent => NativeDriverModeFinding.AcquireIntent,
            NativeDriverModeState.ReleaseIntent => NativeDriverModeFinding.ReleaseIntent,
            NativeDriverModeState.Owned => NativeDriverModeFinding.Owned,
            _ => NativeDriverModeFinding.Clear,
        }, bytes, record.Owner);
    }

    // Retirement, handback and every other owner admission. Each state the record
    // can name passes: Clear leaves nothing and the others are handed back.
    internal void RequireReadable()
    {
        string? doubt = Finding switch
        {
            NativeDriverModeFinding.Unknown => "is unknown, corrupt or names no Active owner",
            NativeDriverModeFinding.UnknownStage => "has a stage that the native service did not write",
            _ => null,
        };
        if (doubt is not null) { throw Record.Refused(doubt); }
    }

    // The record joins the owner commitment, so a retirement proof attests it.
    // History without the record keeps its exact commitment.
    internal string Commit(string ownerCommitment) => bytes is null ? ownerCommitment
        : NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.NativeOwnerDriverMode.v1", ownerCommitment, NativeCanonical.Digest(bytes)));
}
