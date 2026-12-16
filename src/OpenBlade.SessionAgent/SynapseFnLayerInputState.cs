using OpenBlade.Tray;

namespace OpenBlade.SessionAgent;

internal enum Blade18FnReportObservation
{
    None,
    FirstReleased,
    Pressed,
    Released,
}

/// <summary>
/// Identifies whether a Raw Input HID packet comes from the verified model's
/// exact default Fn-layer keyboard, and which report geometry it admits.
/// <paramref name="ProfiledKeyboard"/> marks any profiled model's keyboard,
/// verified or not: its report 4 is never another model's input.
/// </summary>
/// <param name="SharesReportWithModelDecoders">
/// The keyboard's own profile leaves report 4 to its M-key, Gaming Mode,
/// microphone and performance-button decoders too (Driver-mode models).
/// </param>
internal readonly record struct SynapseFnLayerDevice(
    SynapseDefaultFnLayerProfile? Profile,
    bool ProfiledKeyboard = false,
    bool SharesReportWithModelDecoders = false)
{
    public static SynapseFnLayerDevice None => default;

    public bool Matches => Profile is not null;

    public bool OwnsRazerKeyReport => Matches || ProfiledKeyboard;
}

// Every admitted product maps report 4 to razerKeyReportID: a snapshot of held
// Razer key IDs, not an edge packet. See docs/synapse-default-fn-layer.md and
// docs/blade18-fn-decoder.md for the pinned parser and SDK mappings.
internal sealed class SynapseFnLayerInputState
{
    private nint collection;
    private bool ambiguous;
    private bool reportObserved;
    private sealed record Observation(nint Collection, bool Pressed);
    private Observation? observation;

    internal void InvalidateKnowledge() => Volatile.Write(ref observation, null);

    internal bool? Read() => Volatile.Read(ref observation)?.Pressed;

    internal bool? ReadAdmitted(Func<nint, bool> isCurrent)
    {
        Observation? current = Volatile.Read(ref observation);
        if (current is null)
        {
            return null;
        }
        // Native admission can race a topology reset or a newer Fn report.
        // Apply its result only to the observation it actually checked.
        if (!isCurrent(current.Collection))
        {
            Interlocked.CompareExchange(ref observation, null, current);
            return null;
        }
        return ReferenceEquals(current, Volatile.Read(ref observation)) ? current.Pressed : null;
    }

    public bool FunctionHeld { get; private set; }

    public bool IsAmbiguous => ambiguous;

    public void Reset()
    {
        collection = 0;
        ambiguous = false;
        reportObserved = false;
        FunctionHeld = false;
        InvalidateKnowledge();
    }

    public void Invalidate()
    {
        reportObserved = false;
        FunctionHeld = false;
        InvalidateKnowledge();
    }

    public bool IsBoundCollection(nint sourceCollection) =>
        collection != 0 && collection == sourceCollection;

    public Blade18FnReportObservation ObserveHid(
        SynapseFnLayerDevice device,
        nint sourceCollection,
        ReadOnlySpan<byte> report,
        bool admitted)
    {
        if (!admitted || device.Profile is not { } profile)
        {
            // An unverified profiled keyboard leaves Fn unknown.
            Invalidate();
            return Blade18FnReportObservation.None;
        }
        if (report.IsEmpty || !profile.AcceptsReportLength(report.Length) || sourceCollection == 0)
        {
            Invalidate();
            return Blade18FnReportObservation.None;
        }
        if (report[0] != SynapseRazerKeyReport.ReportId)
        {
            return Blade18FnReportObservation.None;
        }
        // Report IDs are unique within one interface only. Bind the first
        // collection that reports Fn snapshots; a second one is ambiguous.
        if (collection != 0 && collection != sourceCollection)
        {
            ambiguous = true;
        }
        if (ambiguous)
        {
            Invalidate();
            return Blade18FnReportObservation.None;
        }
        collection = sourceCollection;
        bool wasObserved = reportObserved;
        bool wasHeld = FunctionHeld;
        FunctionHeld = SynapseRazerKeyReport.IsFunctionHeld(report);
        reportObserved = true;
        Volatile.Write(ref observation, new(collection, FunctionHeld));
        if (!wasObserved)
        {
            return FunctionHeld
                ? Blade18FnReportObservation.Pressed
                : Blade18FnReportObservation.FirstReleased;
        }
        if (wasHeld == FunctionHeld)
        {
            return Blade18FnReportObservation.None;
        }
        return FunctionHeld
            ? Blade18FnReportObservation.Pressed
            : Blade18FnReportObservation.Released;
    }
}
