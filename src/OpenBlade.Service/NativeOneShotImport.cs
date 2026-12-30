using OpenBlade.Contracts;
using OpenBlade.NativeCustody;

namespace OpenBlade.Service;

// The one-shot laptop controls whose outcome the native Service never confirmed,
// on their way into managed's own recovery record. Resolve makes the import
// durable in the native handback's resolution; the caller saves the merged
// document first. A crash between the two repeats the import.
//
// Native's request is newer than any entry managed has for the same control.
// Managed wrote its entry before native took over, and it submits no one-shot
// while the import is not resolved: LaptopControlExecutor blocks on the import,
// also after a restart, and on native evidence it cannot read. So a repeated
// import never replaces a later request of managed.
internal sealed record NativeOneShotImport(NativeHandbackOneShot OneShot, Func<bool> Resolve)
{
    // Null when managed's record holds entries of another laptop: neither side's
    // entries may be dropped, so the import waits. Write-only entries of another
    // laptop mean nothing on this one, and ExecuteAsync drops them as well.
    internal LaptopControlPendingDocument? MergeInto(LaptopControlPendingDocument? current)
    {
        bool sameLaptop = string.Equals(current?.Identity, OneShot.Identity, StringComparison.Ordinal);
        if (current is null || current.Entries.Length == 0
            || !sameLaptop && current.Entries.All(entry => LaptopControlPendingEntry.IsWriteOnly(entry.Requested.Control)))
        {
            return new(1, Environment.MachineName, OneShot.Identity, [.. Requests().Select(request => new LaptopControlPendingEntry(request, true))]);
        }
        if (!sameLaptop) { return null; }
        var entries = current.Entries.ToList();
        foreach (ApplyOneShotLaptopControl request in Requests())
        {
            int index = entries.FindIndex(entry => entry.Requested.Control == request.Control);
            // The reading decides about native's request. Kept instead, managed's
            // older one would leave no trace that native's was already sent.
            if (index < 0) { entries.Add(new(request, true)); }
            else { entries[index] = new(request, true); }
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
