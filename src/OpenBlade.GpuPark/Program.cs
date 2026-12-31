using System.Diagnostics;
using System.Security.AccessControl;
using System.Security.Principal;
using OpenBlade.Platform;

namespace OpenBlade.GpuPark;

/// <summary>
/// Runs elevated, for one operation that a person asked for, or as the restore task. It never starts by itself.
/// </summary>
internal static class Program
{
    internal const string Trial = "--trial";
    internal const string Park = "--park";
    internal const string Restore = "--restore";
    internal const string RestoreFromTask = "--restore-from-task";

    private const string MutexName = @"Global\OpenBlade.GpuPark";
    private const long MaximumLogBytes = 512 * 1024;

    private static int Main(string[] args)
    {
        if (args is not [Trial or Park or Restore or RestoreFromTask])
        {
            return (int)GpuParkOutcome.InvalidArguments;
        }
        string install = Path.TrimEndingDirectorySeparator(AppContext.BaseDirectory);
        if (!IsElevated() || !IsInstalled(install)) { return (int)GpuParkOutcome.Unavailable; }

        bool fromTask = args[0] == RestoreFromTask;
        // Taken before waiting, so that a waiting task can tell what was parked in the meantime.
        var platform = new WindowsGpuParkPlatform(new GpuParkLocations(Path.Combine(install, "gpu-park-driver"),
            GpuParkStore.DefaultDirectory, Environment.ProcessPath!));
        var operation = new GpuParkOperation(platform, new GpuParkStore(GpuParkStore.DefaultDirectory));
        using Mutex mutex = CreateMutex();
        bool owned;
        try { owned = mutex.WaitOne(fromTask ? TimeSpan.FromMinutes(20) : TimeSpan.FromSeconds(2)); }
        catch (AbandonedMutexException) { owned = true; }
        if (!owned) { return (int)GpuParkOutcome.AlreadyRunning; }
        try
        {
            StartLog();
            Trace.TraceInformation("GPU park helper: {0}.", args[0]);
            GpuParkOutcome outcome = args[0] switch
            {
                Trial => operation.Trial(),
                Park => operation.Park(),
                _ => operation.Restore(fromTask),
            };
            Trace.TraceInformation("GPU park helper finished: {0}.", outcome);
            return (int)outcome;
        }
        catch (Exception exception) when (exception is not OutOfMemoryException)
        {
            // Everything after the first change handles its own failures, so nothing was changed here.
            Trace.TraceError("GPU park helper stopped: {0}", exception);
            return (int)GpuParkOutcome.Unavailable;
        }
        finally
        {
            Trace.Flush();
            mutex.ReleaseMutex();
        }
    }

    private static bool IsElevated()
    {
        using WindowsIdentity identity = WindowsIdentity.GetCurrent();
        return new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator);
    }

    /// <summary>The restore task runs this program as the system, so it must be the protected installed copy.</summary>
    private static bool IsInstalled(string directory) => string.Equals(directory,
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "OpenBlade"),
        StringComparison.OrdinalIgnoreCase);

    private static Mutex CreateMutex()
    {
        var security = new MutexSecurity();
        foreach (WellKnownSidType sid in (WellKnownSidType[])
            [WellKnownSidType.LocalSystemSid, WellKnownSidType.BuiltinAdministratorsSid])
        {
            security.AddAccessRule(new MutexAccessRule(new SecurityIdentifier(sid, null),
                MutexRights.FullControl, AccessControlType.Allow));
        }
        return MutexAcl.Create(initiallyOwned: false, MutexName, out _, security);
    }

    private static void StartLog()
    {
        string directory = GpuParkStore.DefaultDirectory;
        if (!Directory.Exists(directory)) { return; }
        string path = Path.Combine(directory, "park.log");
        try
        {
            if (File.Exists(path) && new FileInfo(path).Length > MaximumLogBytes)
            {
                File.Move(path, path + ".old", overwrite: true);
            }
            Trace.Listeners.Add(new TextWriterTraceListener(path) { TraceOutputOptions = TraceOptions.DateTime });
            Trace.AutoFlush = true;
        }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
        {
            // The change matters more than its log.
        }
    }
}
