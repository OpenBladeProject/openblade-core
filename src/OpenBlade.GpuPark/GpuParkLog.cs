using System.Diagnostics;

namespace OpenBlade.GpuPark;

/// <summary>Every step of a driver change, for a report when something goes wrong.</summary>
internal static class GpuParkLog
{
    private const long MaximumBytes = 512 * 1024;
    private static TextWriterTraceListener? listener;

    /// <summary>Call only once the folder is known to be protected.</summary>
    internal static void Start(string directory)
    {
        if (listener is not null) { return; }
        string path = Path.Combine(directory, "park.log");
        try
        {
            if (File.Exists(path) && new FileInfo(path).Length > MaximumBytes)
            {
                File.Move(path, path + ".old", overwrite: true);
            }
            listener = new TextWriterTraceListener(path) { TraceOutputOptions = TraceOptions.DateTime };
            Trace.Listeners.Add(listener);
            Trace.AutoFlush = true;
        }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
        {
            // The change matters more than its log.
        }
    }
}
