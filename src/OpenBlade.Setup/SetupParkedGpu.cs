using System.Diagnostics;
using OpenBlade.Platform;

namespace OpenBlade.Setup;

public interface ISetupParkedGpu
{
    /// <summary>Stops Setup while the installed helper is changing the NVIDIA driver.</summary>
    void EnsureIdle();

    /// <summary>Brings the NVIDIA driver back while the installed files that do it still exist.</summary>
    Task RestoreAsync(CancellationToken cancellationToken);
}

internal sealed class SetupParkedGpu(
    SetupPaths paths,
    ISetupProcessOperations processes,
    Func<ProcessStartInfo, CancellationToken, Task<int>>? run = null) : ISetupParkedGpu
{
    private const string ProcessName = "OpenBlade.GpuPark";

    public void EnsureIdle()
    {
        IReadOnlyList<ISetupProcess> running = processes.GetProcessesByName(ProcessName);
        try
        {
            if (running.Count > 0)
            {
                throw new InvalidOperationException(
                    "OpenBlade is changing the NVIDIA driver. Wait until it has finished, then try again.");
            }
        }
        finally
        {
            foreach (ISetupProcess process in running) { process.Dispose(); }
        }
    }

    public async Task RestoreAsync(CancellationToken cancellationToken)
    {
        EnsureIdle();
        // The helper creates this folder before its first change. Without it, nothing was ever parked.
        if (!Directory.Exists(Path.Combine(paths.MachineDataDirectory, "GpuPark"))) { return; }
        string helper = Path.Combine(paths.InstallDirectory, ProcessName + ".exe");
        if (!File.Exists(helper))
        {
            if (!new GpuParkStore(Path.Combine(paths.MachineDataDirectory, "GpuPark")).Read().OwnsGpu) { return; }
            throw new InvalidOperationException(
                "The NVIDIA GPU is parked, but the program that brings it back is missing. Install OpenBlade again, then remove it.");
        }
        // No deadline: stopping a driver change halfway is worse than waiting. The helper limits its own steps.
        int exitCode = await (run ?? RunAsync)(
            new ProcessStartInfo(helper, "--restore") { UseShellExecute = false, CreateNoWindow = true }, cancellationToken);
        switch ((GpuParkOutcome)exitCode)
        {
            case GpuParkOutcome.Completed:
                return;
            case GpuParkOutcome.RestartRequired:
                throw new InvalidOperationException(
                    "Restart Windows to finish bringing the NVIDIA driver back, then remove OpenBlade again.");
            case GpuParkOutcome.AlreadyRunning:
                throw new InvalidOperationException(
                    "The NVIDIA driver is already being changed. Wait until that has finished, then remove OpenBlade again.");
            default:
                throw new InvalidOperationException(
                    "The NVIDIA driver could not be brought back, so OpenBlade was not removed. "
                    + $"Restart Windows, then try again. (Code {exitCode})");
        }
    }

    private static async Task<int> RunAsync(ProcessStartInfo start, CancellationToken cancellationToken)
    {
        using Process process = Process.Start(start)
            ?? throw new InvalidOperationException("The program that brings the NVIDIA driver back did not start.");
        await process.WaitForExitAsync(cancellationToken);
        return process.ExitCode;
    }
}
