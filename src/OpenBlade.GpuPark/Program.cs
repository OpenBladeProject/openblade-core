using System.Diagnostics;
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

    private static int Main(string[] args)
    {
        if (args is not [Trial or Park or Restore or RestoreFromTask])
        {
            return (int)GpuParkOutcome.InvalidArguments;
        }
        string install = Path.TrimEndingDirectorySeparator(AppContext.BaseDirectory);
        if (!IsElevated() || !IsInstalled(install)) { return (int)GpuParkOutcome.Unavailable; }

        bool fromTask = args[0] == RestoreFromTask;
        // Reads the record before waiting, so that a waiting task can tell what was parked in the meantime.
        var platform = new WindowsGpuParkPlatform(new GpuParkLocations(Path.Combine(install, "gpu-park-driver"),
            GpuParkStore.DefaultDirectory, Environment.ProcessPath!));
        var operation = new GpuParkOperation(platform, new GpuParkStore(GpuParkStore.DefaultDirectory));
        using Mutex? mutex = CreateMutex();
        if (mutex is null) { return (int)GpuParkOutcome.AlreadyRunning; }
        TimeSpan wait = fromTask ? TimeSpan.FromMinutes(20) : TimeSpan.FromSeconds(2);
        bool owned;
        try { owned = mutex.WaitOne(wait); }
        catch (AbandonedMutexException) { owned = true; }
        if (!owned) { return (int)GpuParkOutcome.AlreadyRunning; }
        try
        {
            if (WindowsGpuParkPlatform.AreRecordsProtected(GpuParkStore.DefaultDirectory))
            {
                GpuParkLog.Start(GpuParkStore.DefaultDirectory);
            }
            Trace.TraceInformation("GPU park helper: {0}.", args[0]);
            using OtherGpuTools? others = OtherGpuTools.TryTake(wait, bringingBack: args[0] is Restore or RestoreFromTask);
            if (others is null)
            {
                Trace.TraceWarning("GPU Valet or BladeEco is changing the NVIDIA driver.");
                return (int)GpuParkOutcome.AlreadyRunning;
            }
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

    /// <summary>Null when another program holds the name.</summary>
    private static Mutex? CreateMutex()
    {
        try { return MutexAcl.Create(initiallyOwned: false, MutexName, out _, OtherGpuTools.AdministratorsOnly()); }
        catch (Exception exception) when (exception is UnauthorizedAccessException or WaitHandleCannotBeOpenedException)
        {
            return null;
        }
    }
}
