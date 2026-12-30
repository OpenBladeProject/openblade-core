namespace OpenBlade.NativeCustody;

// Managed's answers to one handback record, beside it in the generation that it
// hands back: one outcome for each item, or "-" while managed has not finished it.
// Managed writes it (NativeHandbackStore) and never changes a final outcome. It can
// answer only the last generation, so once a later one had a run, the file is final.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal static class NativeHandbackResolution
{
    internal const string Unresolved = "-";
    // A temporary full charge confirmed while its owner had not signed in. A later
    // start confirms it again by a fresh read, because it may have ended in between;
    // only then is it continued or reported.
    internal const string Continuing = "continuing";
    internal static readonly string[] Keys = ["pending", "ownedFan", "liveTemporaryCharge", "abandonedPrepared"];
    internal static readonly string[] Outcomes = ["matched", "mismatched", "reported", Continuing];
    // Standing one-shot entries now are managed's own (NativeOneShotImport).
    internal const string Imported = "imported";
    internal const string OneShotKey = "oneShot", DriverModeKey = "driverMode", OwnedHyperBoostKey = "ownedHyperBoost";
    internal static readonly string[] StandingKeys = [OneShotKey, DriverModeKey, OwnedHyperBoostKey];

    // Beside a schema 1 record the resolution keeps its schema 1 bytes.
    private static string Header(WindowsNativeHandback handback) =>
        handback.Standing.IsEmpty ? "OpenBlade.NativeHandbackResolution.v1" : "OpenBlade.NativeHandbackResolution.v2";
    internal static string[] KeysOf(WindowsNativeHandback handback) => handback.Standing.IsEmpty ? Keys : [.. Keys, .. StandingKeys];
    internal static bool Admits(string key, string outcome) => key switch
    {
        OneShotKey => outcome == Imported,
        DriverModeKey or OwnedHyperBoostKey => outcome == "reported",
        _ => Outcomes.Contains(outcome),
    };

    internal static byte[] Encode(WindowsNativeHandback handback, string commitment, IReadOnlyDictionary<string, string> outcomes) =>
        NativeCanonical.Lines(Header(handback), [handback.Epoch, commitment, .. KeysOf(handback).Select(key => outcomes[key])]);

    // One outcome per key. A resolution written for a different record is a failure.
    internal static Dictionary<string, string> Read(WindowsNativeEpochFiles files, WindowsNativeHandback handback, string commitment)
    {
        string[] keys = KeysOf(handback);
        var outcomes = keys.ToDictionary(key => key, _ => Unresolved, StringComparer.Ordinal);
        if (ManagedMailboxRecovery.ReadOptional(files, WindowsNativeHandbackStorage.ResolutionPath(files, handback.Epoch)) is not { } bytes) { return outcomes; }
        string[] fields = NativeCanonical.ParseLines(bytes, Header(handback), 3 + keys.Length);
        if (fields[0] != handback.Epoch || fields[1] != commitment)
        { throw new InvalidDataException("A native handback resolution belongs to a different record."); }
        for (int index = 0; index < keys.Length; index++)
        {
            string value = fields[2 + index];
            if (value != Unresolved && !Admits(keys[index], value)) { throw new InvalidDataException("A native handback resolution is invalid."); }
            outcomes[keys[index]] = value;
        }
        return outcomes;
    }
}

// The standing state that managed already took over from an earlier native
// generation. It stays in the owner directory, so the handback of a later one would
// name it again, and managed could have a newer request by then. Each item names the
// run that left it. Whatever a generation at or after that run handed over, with
// managed's outcome beside it, is not handed over again.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
internal sealed class NativeHandbackTakeovers(WindowsNativeEpochFiles files, IReadOnlyList<NativeOwnerCustody.OwnerReference> owners, bool throughLast)
{
    private readonly Dictionary<string, Dictionary<string, string>?> resolutions = new(StringComparer.Ordinal);

    // throughLast counts the last generation too. Its own handback never does: the
    // resolution is bound to that handback, so it must not change what it contains.
    internal bool Covers(string key, string owner) => owners.SkipWhile(reference => reference.Nonce != owner)
        .Select(reference => reference.Epoch).Where(epoch => throughLast || epoch != owners[^1].Epoch)
        .Distinct(StringComparer.Ordinal).Any(epoch => Resolution(epoch) is { } outcomes && outcomes.GetValueOrDefault(key, NativeHandbackResolution.Unresolved) != NativeHandbackResolution.Unresolved);

    private Dictionary<string, string>? Resolution(string epoch)
    {
        if (resolutions.TryGetValue(epoch, out var known)) { return known; }
        Dictionary<string, string>? outcomes = null;
        if (ManagedMailboxRecovery.ReadOptional(files, WindowsNativeHandbackStorage.RecordPath(files, epoch)) is { } bytes)
        {
            (WindowsNativeHandback handback, _, string commitment) = WindowsNativeHandback.Parse(bytes);
            if (handback.Epoch != epoch) { throw new InvalidDataException("Native handback record differs from its generation."); }
            outcomes = NativeHandbackResolution.Read(files, handback, commitment);
        }
        return resolutions[epoch] = outcomes;
    }
}
