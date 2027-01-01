using System.Diagnostics;
using OpenBlade.Platform;

namespace OpenBlade.Setup.Tests;

public sealed class SetupParkedGpuTests : IDisposable
{
    private readonly string root = Directory.CreateTempSubdirectory("openblade-setup-park-").FullName;
    private readonly SetupPaths paths;
    private readonly Processes processes = new();
    private readonly List<string> runs = [];

    public SetupParkedGpuTests() => paths = SetupPaths.Create(
        Path.Combine(root, "Program Files"), Path.Combine(root, "ProgramData"),
        Path.Combine(root, "User"), Path.Combine(root, "Startup"), Path.Combine(root, "Programs"));

    public void Dispose() => Directory.Delete(root, recursive: true);

    private SetupParkedGpu Create(GpuParkOutcome outcome) => new(paths, processes, (start, _) =>
    {
        runs.Add($"{Path.GetFileName(start.FileName)} {start.Arguments}");
        return Task.FromResult((int)outcome);
    });

    private void Install(bool helper = true)
    {
        Directory.CreateDirectory(Path.Combine(paths.MachineDataDirectory, "GpuPark"));
        Directory.CreateDirectory(paths.InstallDirectory);
        if (helper) { File.WriteAllText(Path.Combine(paths.InstallDirectory, "OpenBlade.GpuPark.exe"), ""); }
    }

    [Fact]
    public async Task Restore_DoesNothingWhenParkingWasNeverUsed()
    {
        await Create(GpuParkOutcome.RecoveryRequired).RestoreAsync(CancellationToken.None);
        Assert.Empty(runs);
    }

    [Fact]
    public async Task Restore_RunsTheInstalledHelper()
    {
        Install();
        await Create(GpuParkOutcome.Completed).RestoreAsync(CancellationToken.None);
        Assert.Equal(["OpenBlade.GpuPark.exe --restore"], runs);
    }

    [Theory]
    [InlineData(GpuParkOutcome.RestartRequired, "Restart Windows to finish")]
    [InlineData(GpuParkOutcome.AlreadyRunning, "Wait until that has finished")]
    [InlineData(GpuParkOutcome.RecoveryRequired, "could not be brought back")]
    [InlineData(GpuParkOutcome.Unavailable, "could not be brought back")]
    public async Task Restore_StopsTheRemovalUntilTheDriverIsBack(GpuParkOutcome outcome, string message)
    {
        Install();
        InvalidOperationException exception = await Assert.ThrowsAsync<InvalidOperationException>(
            () => Create(outcome).RestoreAsync(CancellationToken.None));
        Assert.Contains(message, exception.Message, StringComparison.Ordinal);
    }

    [Fact]
    public async Task Restore_WithoutTheHelperStopsOnlyWhileTheGpuIsParked()
    {
        Install(helper: false);
        await Create(GpuParkOutcome.Completed).RestoreAsync(CancellationToken.None);

        new GpuParkStore(Path.Combine(paths.MachineDataDirectory, "GpuPark")).SaveJournal(GpuParkPhase.Parked, [], default);
        await Assert.ThrowsAsync<InvalidOperationException>(
            () => Create(GpuParkOutcome.Completed).RestoreAsync(CancellationToken.None));
        Assert.Empty(runs);
    }

    [Fact]
    public async Task ARunningDriverChangeStopsSetup()
    {
        Install();
        processes.Running = true;
        Assert.Throws<InvalidOperationException>(() => Create(GpuParkOutcome.Completed).EnsureIdle());
        await Assert.ThrowsAsync<InvalidOperationException>(
            () => Create(GpuParkOutcome.Completed).RestoreAsync(CancellationToken.None));
        Assert.Empty(runs);
    }

    private sealed class Processes : ISetupProcessOperations
    {
        public bool Running { get; set; }
        public IReadOnlyList<ISetupProcess> GetProcessesByName(string processName) =>
            Running && processName == "OpenBlade.GpuPark" ? [new RunningProcess()] : [];
        public ISetupProcess GetProcessById(int processId) => throw new NotSupportedException();
        public bool TrySignalEvent(string eventName) => false;
    }

    private sealed class RunningProcess : ISetupProcess
    {
        public int Id => 1;
        public bool TryRetainLifetime() => true;
        public string? ExecutablePath => null;
        public Task WaitForExitAsync(CancellationToken cancellationToken) => Task.CompletedTask;
        public void Dispose() { }
    }
}
