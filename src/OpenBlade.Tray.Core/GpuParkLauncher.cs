using System.ComponentModel;
using System.Diagnostics;
using OpenBlade.Contracts;
using OpenBlade.Platform;

namespace OpenBlade.Tray;

public enum GpuParkAction
{
    Trial,
    Park,
    Restore,
}

public interface IGpuParkLauncher
{
    Task<GpuParkOutcome> RunAsync(GpuParkAction action);
}

/// <summary>Runs the installed helper as administrator. It is the only program that changes the NVIDIA driver.</summary>
internal sealed class GpuParkLauncher(Func<ProcessStartInfo, Task<int>>? run = null) : IGpuParkLauncher
{
    private const int PromptClosed = 1223;

    internal static ProcessStartInfo CreateStartInfo(GpuParkAction action)
    {
        // A fixed place that only administrators can change, so the prompt never approves another program.
        string folder = Path.Combine(
            Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), "OpenBlade");
        return new ProcessStartInfo(Path.Combine(folder, "OpenBlade.GpuPark.exe"))
        {
            Arguments = action switch
            {
                GpuParkAction.Trial => "--trial",
                GpuParkAction.Park => "--park",
                GpuParkAction.Restore => "--restore",
                _ => throw new ArgumentOutOfRangeException(nameof(action)),
            },
            WorkingDirectory = folder,
            UseShellExecute = true,
            Verb = "runas",
            WindowStyle = ProcessWindowStyle.Hidden,
        };
    }

    public async Task<GpuParkOutcome> RunAsync(GpuParkAction action)
    {
        try
        {
            int code = await (run ?? RunProcessAsync)(CreateStartInfo(action)).ConfigureAwait(false);
            // An unknown code means the helper ended early. Its record tells the rest.
            return Enum.IsDefined((GpuParkOutcome)code) ? (GpuParkOutcome)code : GpuParkOutcome.RecoveryRequired;
        }
        catch (Win32Exception exception) when (exception.NativeErrorCode == PromptClosed)
        {
            return GpuParkOutcome.Canceled;
        }
        catch (Exception exception) when (exception is Win32Exception or InvalidOperationException)
        {
            DiagnosticTrace.TraceException(nameof(GpuParkLauncher), nameof(RunAsync), exception);
            return GpuParkOutcome.Unavailable;
        }
    }

    private static async Task<int> RunProcessAsync(ProcessStartInfo start)
    {
        using Process process = Process.Start(start)
            ?? throw new InvalidOperationException("The GPU helper did not start.");
        // Never stopped from here: closing OpenBlade must not cut off a driver change.
        await process.WaitForExitAsync().ConfigureAwait(false);
        return process.ExitCode;
    }
}
