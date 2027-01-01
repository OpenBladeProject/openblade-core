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
    private static readonly TimeSpan Patience = TimeSpan.FromMinutes(2);
    private static readonly TimeSpan Turn = TimeSpan.FromMilliseconds(250);

    private readonly List<Mutex> held = [];

    /// <summary>
    /// Null if one of them is at work for longer than <paramref name="wait"/>. Any program can make a lock with such a
    /// name, though, and must not keep the GPU off: bringing it back goes on after two minutes without a lock that
    /// administrators do not own.
    /// </summary>
    internal static OtherGpuTools? TryTake(TimeSpan wait, bool bringingBack) =>
        TryTake(Names, wait, bringingBack, Patience, IsOwnedByAdministrators);

    internal static OtherGpuTools? TryTake(IReadOnlyList<string> names, TimeSpan wait, bool bringingBack,
        TimeSpan patience, Func<Mutex, bool> isTrusted)
    {
        var tools = new OtherGpuTools();
        foreach (string name in names)
        {
            if (tools.TryTakeOne(name, wait, bringingBack, patience, isTrusted)) { continue; }
            tools.Dispose();
            return null;
        }
        return tools;
    }

    private bool TryTakeOne(string name, TimeSpan wait, bool bringingBack, TimeSpan patience, Func<Mutex, bool> isTrusted)
    {
        var clock = Stopwatch.StartNew();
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

    internal static MutexSecurity AdministratorsOnly()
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
        try
        {
            return mutex.GetAccessControl().GetOwner(typeof(SecurityIdentifier)) is SecurityIdentifier owner
                && (owner.IsWellKnown(WellKnownSidType.LocalSystemSid)
                    || owner.IsWellKnown(WellKnownSidType.BuiltinAdministratorsSid));
        }
        catch (UnauthorizedAccessException) { return false; }
    }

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
