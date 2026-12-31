using System.Diagnostics;

namespace OpenBlade.GpuPark;

/// <summary>Every step of a driver change, for a report when something goes wrong.</summary>
internal static class GpuParkLog
{
    private const long MaximumBytes = 512 * 1024;
    private static bool started;

    /// <summary>Call only once the folder is known to be protected.</summary>
    internal static void Start(string directory)
    {
        if (started) { return; }
        string path = Path.Combine(directory, "park.log");
        try
        {
            if (File.Exists(path) && new FileInfo(path).Length > MaximumBytes)
            {
                File.Move(path, path + ".old", overwrite: true);
            }
            Trace.Listeners.Add(new TextWriterTraceListener(path) { TraceOutputOptions = TraceOptions.DateTime });
            Trace.AutoFlush = true;
            started = true;
        }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
        {
            // The change matters more than its log.
        }
    }
}
