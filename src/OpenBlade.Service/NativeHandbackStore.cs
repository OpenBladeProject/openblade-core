using System.Text.Json;
using OpenBlade.NativeCustody;

namespace OpenBlade.Service;

// One handback item that managed has not resolved yet. Key is pending,
// ownedFan, liveTemporaryCharge or abandonedPrepared.
// Confirmed marks a temporary charge an earlier start already confirmed as
// active ("continuing"); it is no longer a request native may have sent.
internal sealed record NativeHandbackObligation(string Epoch, string RecordCommitment, string Key, NativeHandbackItem Item,
    bool Confirmed = false);

// What the last native owner left standing and managed has not taken over yet
// (NativeHandbackStanding). None of it is a write managed must confirm.
internal sealed record NativeHandbackInheritance(string Epoch, string RecordCommitment, NativeHandbackStanding Standing);

internal sealed record NativeHandbackAdoption(IReadOnlyList<NativeHandbackObligation> Obligations, string? Failure,
    NativeHandbackInheritance? Inheritance = null)
{
    internal static readonly NativeHandbackAdoption None = new([], null);
    internal NativeSetAsideNote? SetAside { get; init; }
    internal bool RequiresRecovery => Failure is not null || Obligations.Count > 0;
}

// Identifies the items a pending confirmation resolves. An unresolvable claim
// stands for unreadable evidence and keeps its subsystem blocked.
// ActiveChargeOnly: every claimed item is an active charge, either the live
// slot or a charge an earlier start confirmed. Nothing native sent is
// outstanding, so its end is reported rather than treated as a mismatch.
internal sealed record NativeHandbackClaim(string Epoch, string RecordCommitment, IReadOnlyList<string> Keys, string? UserSid,
    bool EnablesTemporaryFullCharge, bool Resolvable = true, bool ActiveChargeOnly = false)
{
    internal static readonly NativeHandbackClaim Unresolvable = new("", "", [], null, false, Resolvable: false);
}

// Setup writes an immutable record into the handed-back generation's directory
// of the native namespace. This store reads it and keeps managed's write-ahead
// resolution beside it; records are never deleted. The binding comes from this
// start's fresh native custody, which refuses a record for any generation it
// does not hand back. An unreadable or missing record for a bound generation
// is a failure, never "resolved". An unopened or refused custody admission is
// not caught here: it is the custody failure it is, never "no handback".
internal sealed class NativeHandbackStore(Func<NativeHandbackBinding> binding)
{
    // No handback binding: Load reports none and no claim resolves. Only the
    // runtime convenience constructors use it; the Service passes its own store.
    internal static NativeHandbackStore Unbound => new(() => NativeHandbackBinding.None);
    internal const string Continuing = NativeHandbackResolution.Continuing, Imported = NativeHandbackResolution.Imported;
    internal const string OneShotKey = NativeHandbackResolution.OneShotKey, DriverModeKey = NativeHandbackResolution.DriverModeKey,
        OwnedHyperBoostKey = NativeHandbackResolution.OwnedHyperBoostKey;
    private const string Unresolved = NativeHandbackResolution.Unresolved;
    private readonly object gate = new();

    internal NativeHandbackAdoption Load()
    {
        lock (gate)
        {
            NativeHandbackBinding bound = binding();
            if (bound.SetAside is { } note) { return NativeHandbackAdoption.None with { SetAside = note }; }
            if (bound.Commitments.Count == 0) { return NativeHandbackAdoption.None; }
            try
            {
                using WindowsNativeEpochFiles files = (bound.Open
                    ?? throw new InvalidDataException("A native handback record is missing for its generation."))();
                var obligations = new List<NativeHandbackObligation>();
                NativeHandbackInheritance? inheritance = null;
                foreach ((string epoch, string history) in bound.Commitments.OrderBy(pair => pair.Key, StringComparer.Ordinal))
                {
                    (WindowsNativeHandback handback, string commitment) = ReadRecord(files, epoch);
                    if (history != handback.Commitment)
                    { throw new InvalidDataException("A native handback record differs from its native history."); }
                    Dictionary<string, string> outcomes = NativeHandbackResolution.Read(files, handback, commitment);
                    (string Key, NativeHandbackItem Item)[] items = [.. Items(handback)];
                    if (outcomes.Any(pair => pair.Value != Unresolved && !PresentKeys(handback).Contains(pair.Key)))
                    { throw new InvalidDataException("A native handback resolution names an item its record lacks."); }
                    if (items.Any(i => outcomes[i.Key] == Continuing && i.Item.Battery is not { Temporary: true }))
                    { throw new InvalidDataException("A native handback resolution continues a change that is not a temporary charge."); }
                    obligations.AddRange(items.Where(i => outcomes[i.Key] is Unresolved or Continuing)
                        .Select(i => new NativeHandbackObligation(epoch, commitment, i.Key, i.Item, outcomes[i.Key] == Continuing)));
                    if (!handback.Standing.IsEmpty)
                    {
                        NativeHandbackStanding left = new(
                            outcomes[OneShotKey] == Unresolved ? handback.Standing.OneShot : null,
                            outcomes[DriverModeKey] == Unresolved ? handback.Standing.DriverMode : null,
                            outcomes[OwnedHyperBoostKey] == Unresolved ? handback.Standing.OwnedHyperBoost : null);
                        if (!left.IsEmpty) { inheritance = new(epoch, commitment, left); }
                    }
                }
                // Only the last generation can hand back; more is unknown history.
                if (obligations.Select(o => o.Epoch).Append(inheritance?.Epoch).OfType<string>().Distinct().Count() > 1)
                { throw new InvalidDataException("More than one native generation has unresolved handback items."); }
                return new(obligations, null, inheritance);
            }
            catch (Exception exception) when (exception is IOException or UnauthorizedAccessException or InvalidDataException
                or JsonException or ArgumentException)
            {
                return new([], $"Native handback evidence could not be read ({exception.Message}).");
            }
        }
    }

    // Write-ahead: the caller acts only after this returns true. An outcome is
    // never replaced, except that a continuing charge reaches its final outcome.
    internal bool TryResolve(NativeHandbackClaim claim, string outcome)
    {
        if (!claim.Resolvable || claim.Keys.Count == 0 || !claim.Keys.All(key => NativeHandbackResolution.Admits(key, outcome))) { return false; }
        lock (gate)
        {
            NativeHandbackBinding bound = binding();
            if (!bound.Commitments.ContainsKey(claim.Epoch) || bound.Open is null) { return false; }
            try
            {
                using WindowsNativeEpochFiles files = bound.Open();
                (WindowsNativeHandback handback, string commitment) = ReadRecord(files, claim.Epoch);
                if (commitment != claim.RecordCommitment) { return false; }
                if (claim.Keys.Any(key => !PresentKeys(handback).Contains(key))) { return false; }
                Dictionary<string, string> outcomes = NativeHandbackResolution.Read(files, handback, commitment);
                foreach (string key in claim.Keys.Where(key => outcomes[key] == Unresolved
                    || outcomes[key] == Continuing && outcome != Continuing))
                {
                    outcomes[key] = outcome;
                }
                files.Publish(WindowsNativeHandbackStorage.ResolutionPath(files, claim.Epoch),
                    NativeHandbackResolution.Encode(handback, commitment, outcomes),
                    replace: true, privateCustody: true);
                return true;
            }
            catch (Exception exception) when (exception is IOException or UnauthorizedAccessException or InvalidDataException
                or JsonException or ArgumentException)
            {
                return false;
            }
        }
    }

    private static IEnumerable<string> PresentKeys(WindowsNativeHandback handback)
    {
        foreach ((string key, _) in Items(handback)) { yield return key; }
        if (handback.Standing.OneShot is not null) { yield return OneShotKey; }
        if (handback.Standing.DriverMode is not null) { yield return DriverModeKey; }
        if (handback.Standing.OwnedHyperBoost is not null) { yield return OwnedHyperBoostKey; }
    }

    internal static IEnumerable<(string Key, NativeHandbackItem Item)> Items(WindowsNativeHandback handback)
    {
        if (handback.Pending is { } pending) { yield return ("pending", pending); }
        if (handback.OwnedFan is { } ownedFan) { yield return ("ownedFan", ownedFan); }
        if (handback.LiveTemporaryCharge is { } live) { yield return ("liveTemporaryCharge", live); }
        if (handback.AbandonedPrepared is { } prepared) { yield return ("abandonedPrepared", prepared); }
    }

    private static (WindowsNativeHandback Handback, string RecordCommitment) ReadRecord(WindowsNativeEpochFiles files, string epoch)
    {
        byte[] bytes = ManagedMailboxRecovery.ReadOptional(files, WindowsNativeHandbackStorage.RecordPath(files, epoch))
            ?? throw new InvalidDataException("A native handback record is missing for its generation.");
        (WindowsNativeHandback handback, _, string commitment) = WindowsNativeHandback.Parse(bytes);
        if (handback.Epoch != epoch) { throw new InvalidDataException("Native handback record differs from its generation."); }
        return (handback, commitment);
    }
}
