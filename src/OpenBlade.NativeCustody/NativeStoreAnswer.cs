using System.Runtime.Versioning;

namespace OpenBlade.NativeCustody;

// What a reader saw in one place of the native store. It says nothing yet about
// what follows from it: NativeStoreAnswer.Judge alone decides that.
internal enum NativeSight
{
    // No complete first line `OpenBlade.<Name>.v<N>`, or no complete line at all
    // in a file that never has one (the thermal journal and the JSON records).
    NoFirstLine,
    // A known name and version whose content is cut off, or that holds a field
    // which no version can have written.
    Broken,
    // Other bytes than the digest in a whole record names.
    Differs,
    // A whole record names it, and it is not there.
    Gone,
    // Whole as far as this version can tell, but of a format, name, version or
    // word that it does not know.
    UnknownFormat,
    UnknownName,
    // A whole package release that this version's trust does not accept.
    UnknownRelease,
    // A lock or another program kept the reader out.
    Held,
    // Windows refused the read, or it failed.
    Unreadable,
}

// Unfinished: the file belongs to a step that a crash can leave half written, so
// what is wrong with it is no damage. File is relative to the store.
internal sealed record NativeStoreSight(string File, NativeSight Sight, bool Unfinished = false, Exception? Error = null);

internal enum NativeStoreVerdict
{
    // Nothing here proves damage. That is not a promise that the store is whole.
    NotProven,
    AnotherVersion,
    UnknownRelease,
    Held,
    Unreadable,
    // Setup's own note about records that it moved. There is nothing to move.
    DamagedNote,
    Damaged,
}

// Whether a native version may have ended without closing its run.
internal enum NativeRunState { None, Ended, Unfinished, Unknown }

// Managed's Fan Stop reservation, which is no part of the store. Setup's own
// guard judges it; this only says whether it stands beside the damage.
internal enum NativeFanStopReservation { None, Open, Unknown }

// Why the shared reader could not accept the native store. File is the first
// one that decided the verdict, and Sight what was seen there. Run and FanStop
// decide nothing here: whoever offers to set damaged records aside asks them.
[SupportedOSPlatform("windows")]
internal sealed record NativeStoreAnswer(NativeStoreVerdict Verdict, string? File, NativeSight? Sight, Exception? Error,
    NativeRunState Run, NativeFanStopReservation FanStop)
{
    // The only place that decides what proves damage. Damage is proven only when
    // everything was read, and only for what no version can read. A sign of
    // another version comes first: that version may read the store, or know what
    // the damage beside it means. What could not be read may hold such a sign.
    internal static NativeStoreAnswer Judge(IReadOnlyCollection<NativeStoreSight> sights, NativeRunState run, NativeFanStopReservation fanStop)
    {
        foreach (var (verdict, kinds) in Order)
        {
            if (sights.FirstOrDefault(sight => kinds.Contains(sight.Sight) && Counts(sight, verdict)) is { } first)
            { return new(verdict, first.File, first.Sight, first.Error, run, fanStop); }
        }
        return new(NativeStoreVerdict.NotProven, null, null, null, run, fanStop);
    }

    private static bool Counts(NativeStoreSight sight, NativeStoreVerdict verdict) => verdict switch
    {
        NativeStoreVerdict.DamagedNote => sight.File is NativeSetAsideNote.FileName or NativeSetAsideNote.DoneFileName,
        NativeStoreVerdict.Damaged => !sight.Unfinished,
        _ => true,
    };

    private static readonly NativeSight[] Damage = [NativeSight.NoFirstLine, NativeSight.Broken, NativeSight.Differs, NativeSight.Gone];
    private static readonly (NativeStoreVerdict Verdict, NativeSight[] Kinds)[] Order =
    [
        (NativeStoreVerdict.AnotherVersion, [NativeSight.UnknownFormat, NativeSight.UnknownName]),
        (NativeStoreVerdict.UnknownRelease, [NativeSight.UnknownRelease]),
        (NativeStoreVerdict.Held, [NativeSight.Held]),
        (NativeStoreVerdict.Unreadable, [NativeSight.Unreadable]),
        (NativeStoreVerdict.DamagedNote, Damage),
        (NativeStoreVerdict.Damaged, Damage),
    ];
}
