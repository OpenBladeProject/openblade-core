using OpenBlade.Contracts;
using OpenBlade.NativeCustody;

namespace OpenBlade.Service;

// The one-shot laptop controls whose outcome the native Service never confirmed,
// on their way into managed's own recovery record. Resolve makes the import
// durable in the native handback's resolution; the caller saves the merged
// document first. A crash between the two repeats the import, which then finds
// every entry in place.
internal sealed record NativeOneShotImport(NativeHandbackOneShot OneShot, Func<bool> Resolve)
{
    // Null when managed's record holds entries of another laptop: neither side's
    // entries may be dropped, so the import waits.
    internal LaptopControlPendingDocument? MergeInto(LaptopControlPendingDocument? current)
    {
        if (current is null || current.Entries.Length == 0)
        {
            return new(1, Environment.MachineName, OneShot.Identity, [.. Requests().Select(request => new LaptopControlPendingEntry(request, true))]);
        }
        if (!string.Equals(current.Identity, OneShot.Identity, StringComparison.Ordinal)) { return null; }
        var entries = current.Entries.ToList();
        foreach (ApplyOneShotLaptopControl request in Requests())
        {
            int index = entries.FindIndex(entry => entry.Requested.Control == request.Control);
            if (index < 0) { entries.Add(new(request, true)); }
            // Managed's own request stays. Native may have changed the control
            // since, so the entry waits for a fresh read again.
            else { entries[index] = entries[index] with { ReconciliationRequired = true }; }
        }
        return current with { Entries = [.. entries] };
    }

    private IEnumerable<ApplyOneShotLaptopControl> Requests()
    {
        if (OneShot.StartupAnimation is { } animation) { yield return new(OneShotLaptopControl.StartupAnimation, Enabled: animation); }
        if (OneShot.FunctionKeyPrimary is { } mode) { yield return new(OneShotLaptopControl.FunctionKeyPrimary, FunctionKeyMode: (FunctionKeyPrimaryMode)mode); }
        if (OneShot.GamingMode is { } gaming) { yield return new(OneShotLaptopControl.GamingMode, Enabled: gaming); }
    }
}
