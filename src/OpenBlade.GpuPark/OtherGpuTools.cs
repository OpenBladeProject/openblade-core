using System.Diagnostics;
using System.Security.AccessControl;
using System.Security.Principal;

namespace OpenBlade.GpuPark;

/// <summary>
/// The locks of GPU Valet and BladeEco, which also replace the NVIDIA driver. While this is held, they do not.
/// </summary>
internal sealed class OtherGpuTools : IDisposable
{
    private static readonly string[] Names = [@"Global\GpuValetEngineLock", @"Global\BladeEcoEngineLock"];
    // Shorter than the parked driver keeps the GPU on after a start, so that it is still on for the restore task.
    private static readonly TimeSpan Patience = TimeSpan.FromMinutes(1);
    private static readonly TimeSpan Turn = TimeSpan.FromMilliseconds(250);

    private readonly List<Mutex> held = [];

    /// <summary>
    /// Null if one of them is at work for longer than <paramref name="wait"/>. Any program can make a lock with such a
    /// name, though, and must not keep the GPU off: bringing it back goes on after a minute without a lock that
    /// administrators do not own. Both times count for all locks together.
    /// </summary>
    internal static OtherGpuTools? TryTake(TimeSpan wait, bool bringingBack) =>
        TryTake(Names, wait, bringingBack, Patience, IsOwnedByAdministrators);

    internal static OtherGpuTools? TryTake(IReadOnlyList<string> names, TimeSpan wait, bool bringingBack,
        TimeSpan patience, Func<Mutex, bool> isTrusted)
    {
        var tools = new OtherGpuTools();
        var clock = Stopwatch.StartNew();
        foreach (string name in names)
        {
            if (tools.TryTakeOne(name, clock, wait, bringingBack, patience, isTrusted)) { continue; }
            tools.Dispose();
            return null;
        }
        return tools;
    }

    private bool TryTakeOne(string name, Stopwatch clock, TimeSpan wait, bool bringingBack, TimeSpan patience,
        Func<Mutex, bool> isTrusted)
    {
        while (true)
        {
            // Opened again each time: whoever made it may be gone by now.
            Mutex? mutex = Open(name);
            bool trusted = mutex is not null && isTrusted(mutex);
            if (mutex is null) { Thread.Sleep(Turn); }
            else if (Wait(mutex))
            {
                held.Add(mutex);
                return true;
            }
            else { mutex.Dispose(); }
            if (!trusted && bringingBack)
            {
                if (clock.Elapsed < patience) { continue; }
                Trace.TraceWarning("The GPU comes back without the lock {0}, which does not belong to administrators.", name);
                return true;
            }
            if (clock.Elapsed >= wait) { return false; }
        }
    }

    private static bool Wait(Mutex mutex)
    {
        try { return mutex.WaitOne(Turn); }
        catch (AbandonedMutexException) { return true; }
    }

    /// <summary>Null if this process may not use what has that name.</summary>
    private static Mutex? Open(string name)
    {
        try { return MutexAcl.Create(initiallyOwned: false, name, out _, AdministratorsOnly()); }
        catch (Exception exception) when (exception is
            UnauthorizedAccessException or WaitHandleCannotBeOpenedException or IOException)
        {
            return null;
        }
    }

    private static MutexSecurity AdministratorsOnly()
    {
        var security = new MutexSecurity();
        foreach (WellKnownSidType sid in (WellKnownSidType[])
            [WellKnownSidType.LocalSystemSid, WellKnownSidType.BuiltinAdministratorsSid])
        {
            security.AddAccessRule(new MutexAccessRule(new SecurityIdentifier(sid, null),
                MutexRights.FullControl, AccessControlType.Allow));
        }
        return security;
    }

    private static bool IsOwnedByAdministrators(Mutex mutex)
    {
        try { return IsOwnedByAdministrators(mutex.GetAccessControl()); }
        catch (UnauthorizedAccessException) { return false; }
    }

    internal static bool IsOwnedByAdministrators(MutexSecurity security) =>
        security.GetOwner(typeof(SecurityIdentifier)) is SecurityIdentifier owner
        && (owner.IsWellKnown(WellKnownSidType.LocalSystemSid)
            || owner.IsWellKnown(WellKnownSidType.BuiltinAdministratorsSid));

    public void Dispose()
    {
        foreach (Mutex mutex in held)
        {
            mutex.ReleaseMutex();
            mutex.Dispose();
        }
        held.Clear();
    }
}
