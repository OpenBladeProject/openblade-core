using System.Diagnostics;
using Microsoft.Extensions.Logging.Abstractions;
using OpenBlade.Contracts;
using OpenBlade.Platform;

namespace OpenBlade.Service.Tests;

public sealed class DiscreteGpuBlockTests : IDisposable
{
    private const string Game = @"C:\Games\game.exe";
    private readonly string directory = Directory.CreateTempSubdirectory("openblade-gpu-block-").FullName;
    private readonly FakePlatform platform = new();
    private readonly ManualClock clock = new();

    private string StorePath => Path.Combine(directory, "gpu-block.json");

    public void Dispose() => Directory.Delete(directory, recursive: true);

    [Fact]
    public async Task Block_StartsOnlyAfterTheGpuHasSleptOnBattery()
    {
        DiscreteGpuBlockController controller = await CreateAsync(new() { Enabled = true });

        platform.Power = FanStopGpuPowerState.PoweredOn;
        controller.Advance();
        clock.Advance(60);
        controller.Advance();
        Assert.Empty(platform.Held);

        platform.Power = FanStopGpuPowerState.PoweredDown;
        controller.Advance();
        clock.Advance(4);
        controller.Advance();
        Assert.Empty(platform.Held);
        Assert.Equal(DiscreteGpuBlockState.WaitingForSleep, await StateAsync(controller));

        clock.Advance(1);
        controller.Advance();
        Assert.Equal(platform.DriverFiles, platform.Held);
        Assert.Equal(DiscreteGpuBlockState.Blocking, await StateAsync(controller));
    }

    [Fact]
    public async Task Block_NeverStartsWhenTheGpuPowerStateIsUnknown()
    {
        DiscreteGpuBlockController controller = await CreateAsync(new() { Enabled = true });
        platform.Power = FanStopGpuPowerState.Unknown;

        controller.Advance();
        clock.Advance(60);
        controller.Advance();

        Assert.Empty(platform.Held);
    }

    [Fact]
    public async Task Block_SurvivesAShortWakeAndLiftsWhenTheGpuStaysAwake()
    {
        DiscreteGpuBlockController controller = await CreateBlockingAsync();

        platform.Power = FanStopGpuPowerState.PoweredOn;
        controller.Advance();
        clock.Advance(19);
        controller.Advance();
        Assert.NotEmpty(platform.Held);

        clock.Advance(1);
        controller.Advance();
        Assert.Empty(platform.Held);
        Assert.Equal(DiscreteGpuBlockState.WaitingForSleep, await StateAsync(controller));
    }

    [Fact]
    public async Task Block_LiftsWhenPluggedInAndWaitsForSleepAgainAfterwards()
    {
        DiscreteGpuBlockController controller = await CreateBlockingAsync();

        platform.OnBattery = false;
        clock.Advance(1);
        controller.Advance();
        Assert.Empty(platform.Held);
        Assert.Equal(DiscreteGpuBlockState.PluggedIn, await StateAsync(controller));

        platform.OnBattery = true;
        clock.Advance(1);
        controller.Advance();
        Assert.Empty(platform.Held);
        clock.Advance(5);
        controller.Advance();
        Assert.NotEmpty(platform.Held);
    }

    [Fact]
    public async Task AllowedApp_LiftsTheBlockBetweenPowerChecks()
    {
        DiscreteGpuBlockController controller = await CreateBlockingAsync(new() { Enabled = true, AllowedApps = [Game] });
        Assert.Equal(DiscreteGpuBlockController.AllowedAppInterval, controller.Advance());

        platform.RunningApp = Game.ToUpperInvariant();
        clock.Advance(0.1);
        controller.Advance();

        Assert.Empty(platform.Held);
        ControlOperationResult result = await controller.ReadAsync(CancellationToken.None);
        Assert.Equal(DiscreteGpuBlockState.AllowedAppOpen, result.DiscreteGpuBlock!.State);
        Assert.Equal(Game, result.DiscreteGpuBlock.OpenAllowedApp);
        Assert.True(result.DiscreteGpuBlock.IsWellFormed);

        platform.RunningApp = null;
        clock.Advance(1);
        controller.Advance();
        Assert.Empty(platform.Held);
        clock.Advance(5);
        controller.Advance();
        Assert.NotEmpty(platform.Held);
    }

    [Theory]
    [InlineData(DiscreteGpuParkState.Changing)]
    [InlineData(DiscreteGpuParkState.Parked)]
    [InlineData(DiscreteGpuParkState.RestartRequired)]
    [InlineData(DiscreteGpuParkState.RecoveryRequired)]
    public async Task Parking_ReleasesTheDriverFilesWithinASecondAndKeepsThemFree(DiscreteGpuParkState park)
    {
        DiscreteGpuBlockController controller = await CreateBlockingAsync(new() { Enabled = true, AllowedApps = [Game] });

        platform.Park = park;
        clock.Advance(1);
        Assert.Equal(DiscreteGpuBlockController.BatteryInterval, controller.Advance());
        Assert.Empty(platform.Held);
        clock.Advance(60);
        controller.Advance();
        Assert.Empty(platform.Held);
        Assert.Equal(park, (await controller.ReadAsync(CancellationToken.None)).DiscreteGpuBlock!.Park);

        platform.Park = DiscreteGpuParkState.Ready;
        controller.Advance();
        clock.Advance(5);
        controller.Advance();
        Assert.NotEmpty(platform.Held);
    }

    [Fact]
    public async Task ParkMethod_LiftsTheBlockAndKeepsItsSettings()
    {
        DiscreteGpuBlockController controller = await CreateBlockingAsync();
        await controller.SetAsync(new() { Enabled = true, Method = DiscreteGpuMethod.Park }, CancellationToken.None);

        controller.Advance();
        clock.Advance(60);
        controller.Advance();

        Assert.Empty(platform.Held);
        DiscreteGpuBlockSettings? saved = await new DiscreteGpuBlockStore(StorePath).LoadAsync(CancellationToken.None);
        Assert.Equal((true, DiscreteGpuMethod.Park), (saved!.Enabled, saved.Method));
    }

    [Fact]
    public async Task ParkMethod_IsRefusedOnALaptopThatCannotPark()
    {
        DiscreteGpuBlockController controller = await CreateAsync(new());
        platform.Park = DiscreteGpuParkState.Unsupported;

        ControlOperationResult result = await controller.SetAsync(
            new() { Method = DiscreteGpuMethod.Park }, CancellationToken.None);

        Assert.Equal(ControlOperationStatus.Blocked, result.Status);
        Assert.Equal(DiscreteGpuMethod.BlockApps, result.DiscreteGpuBlock!.Settings.Method);
    }

    [Fact]
    public async Task Store_ReadsADocumentFromBeforeTheMethodAsTheBlock()
    {
        await File.WriteAllTextAsync(StorePath,
            """{"schemaVersion":1,"settings":{"enabled":true,"allowedApps":[]}}""");

        DiscreteGpuBlockSettings? saved = await new DiscreteGpuBlockStore(StorePath).LoadAsync(CancellationToken.None);

        Assert.Equal((true, DiscreteGpuMethod.BlockApps), (saved!.Enabled, saved.Method));
    }

    [Fact]
    public void ParkState_ComesFromTheRecordsAndNeedsATrialWithThisBios()
    {
        var trial = new GpuParkTrial(1, "gpu", "1.00", 8, 7, default);
        DiscreteGpuParkState Classify(GpuParkPhase? phase, bool supported = true, string bios = "1.00") =>
            WindowsDiscreteGpuBlockPlatform.ClassifyPark(new GpuParkRecords(
                phase is { } known ? new GpuParkJournal(1, known, default, []) : null, trial), supported, bios);

        Assert.Equal(DiscreteGpuParkState.Ready, Classify(null));
        Assert.Equal(DiscreteGpuParkState.TrialRequired, Classify(null, bios: "1.01"));
        Assert.Equal(DiscreteGpuParkState.TrialRequired, Classify(null, bios: ""));
        Assert.Equal(DiscreteGpuParkState.Unsupported, Classify(null, supported: false));
        Assert.Equal(DiscreteGpuParkState.Parked, Classify(GpuParkPhase.Parked, supported: false));
        Assert.Equal(DiscreteGpuParkState.RestartRequired, Classify(GpuParkPhase.RestartRequired));
        Assert.All((GpuParkPhase[])[GpuParkPhase.Preparing, GpuParkPhase.MeasuringNormal, GpuParkPhase.Parking,
            GpuParkPhase.MeasuringParked, GpuParkPhase.Restoring],
            phase => Assert.Equal(DiscreteGpuParkState.Changing, Classify(phase)));
        Assert.Equal(DiscreteGpuParkState.RecoveryRequired, WindowsDiscreteGpuBlockPlatform.ClassifyPark(
            new GpuParkRecords(null, trial) { JournalUnreadable = true }, true, "1.00"));
    }

    [Theory]
    [InlineData("PCI\\VEN_10DE&DEV_2C18&CC_030000\0PCI\\VEN_10DE&DEV_2C18&CC_0300\0\0", "WUDFRd\0", true)]
    [InlineData("PCI\\VEN_10DE&DEV_22E9&CC_040300\0\0", "WUDFRd\0", false)]
    [InlineData("PCI\\VEN_10DE&DEV_2C18&CC_030000\0\0", "nvlddmkm\0", false)]
    public void ParkedGpu_IsTheDisplayControllerOnTheUserModeDriverHost(string hardwareIds, string service, bool expected) =>
        Assert.Equal(expected, WindowsNvidiaGpuPowerState.IsParkedGpu(hardwareIds, service));

    [Fact]
    public async Task DisplayConnection_ReleasesAtOnceAndHoldsOffForTheGracePeriod()
    {
        DiscreteGpuBlockController controller = await CreateBlockingAsync();

        controller.OnDisplayConnected();
        Assert.Empty(platform.Held);
        Assert.Equal(DiscreteGpuBlockState.WaitingForSleep, await StateAsync(controller));

        clock.Advance(14);
        controller.Advance();
        Assert.Empty(platform.Held);
        clock.Advance(1);
        controller.Advance();
        Assert.NotEmpty(platform.Held);
    }

    [Fact]
    public async Task PartialHold_IsNotReportedAsBlockingAndIsCompletedLater()
    {
        platform.Busy = platform.DriverFiles[1];
        DiscreteGpuBlockController controller = await CreateBlockingAsync();
        Assert.Equal(DiscreteGpuBlockState.WaitingForSleep, await StateAsync(controller));

        platform.Busy = null;
        clock.Advance(1);
        controller.Advance();
        Assert.Equal(DiscreteGpuBlockState.Blocking, await StateAsync(controller));
    }

    [Fact]
    public async Task Failure_ReleasesEveryHold()
    {
        DiscreteGpuBlockController controller = await CreateBlockingAsync();

        platform.Failure = new InvalidOperationException("synthetic");
        clock.Advance(1);
        controller.Advance();

        Assert.Empty(platform.Held);
        Assert.Equal(DiscreteGpuBlockState.WaitingForSleep, await StateAsync(controller));
    }

    [Fact]
    public async Task NoDriver_IsReportedAsUnavailable()
    {
        platform.DriverFiles = [];
        DiscreteGpuBlockController controller = await CreateAsync(new());

        Assert.Equal(DiscreteGpuBlockState.Unavailable, await StateAsync(controller));
    }

    [Fact]
    public async Task TurningOffWhileRunning_ReleasesBeforeTheReply()
    {
        await RunBlockedAsync(async controller =>
        {
            ControlOperationResult result = await controller.SetAsync(new(), CancellationToken.None);

            Assert.Equal(ControlOperationStatus.Applied, result.Status);
            Assert.Equal(DiscreteGpuBlockState.Off, result.DiscreteGpuBlock!.State);
            Assert.Empty(platform.Held);
        });
    }

    [Fact]
    public async Task StoppingTheService_ReleasesEveryHold()
    {
        await RunBlockedAsync(_ => Task.CompletedTask);

        Assert.Empty(platform.Held);
    }

    [Fact]
    public async Task Set_SavesForTheNextStartAndRejectsMalformedSettings()
    {
        DiscreteGpuBlockController controller = await CreateAsync(new() { Enabled = true, AllowedApps = [Game] });

        ControlOperationResult rejected = await controller.SetAsync(
            new() { AllowedApps = ["game.exe"] }, CancellationToken.None);
        Assert.Equal(ControlOperationStatus.Failed, rejected.Status);

        DiscreteGpuBlockSettings? saved = await new DiscreteGpuBlockStore(StorePath).LoadAsync(CancellationToken.None);
        Assert.True(saved!.Enabled);
        Assert.Equal([Game], saved.AllowedApps);
    }

    [Theory]
    [InlineData("")]
    [InlineData("{")]
    [InlineData("""{"schemaVersion":1}""")]
    [InlineData("""{"schemaVersion":1,"settings":{"enabled":true,"allowedApps":["game.exe"]}}""")]
    [InlineData("""{"schemaVersion":1,"settings":{"enabled":true,"unknown":1}}""")]
    [InlineData("[]")]
    public async Task UnreadableDocument_LeavesTheBlockOff(string content)
    {
        await File.WriteAllTextAsync(StorePath, content);

        DiscreteGpuBlockSettings? loaded = await new DiscreteGpuBlockStore(StorePath).LoadAsync(CancellationToken.None);

        Assert.False(loaded!.Enabled);
        Assert.Empty(loaded.AllowedApps);
    }

    [Fact]
    public async Task NewerDocument_IsPreserved()
    {
        const string newer = """{"schemaVersion":3,"settings":{"mode":"new"}}""";
        await File.WriteAllTextAsync(StorePath, newer);
        DiscreteGpuBlockController controller = Create();

        ControlOperationResult result = await controller.SetAsync(new() { Enabled = true }, CancellationToken.None);

        Assert.Equal(ControlOperationStatus.Blocked, result.Status);
        Assert.False(result.DiscreteGpuBlock!.Settings.Enabled);
        Assert.Equal(newer, await File.ReadAllTextAsync(StorePath));
    }

    [Fact]
    public void DriverFiles_StayInsideTheWindowsSystemFolders()
    {
        const string system = @"C:\Windows\System32";
        const string system32Bit = @"C:\Windows\SysWOW64";
        string driver = system + @"\DriverStore\FileRepository\nv.inf\nvldumdx.dll";
        string driver32Bit = system32Bit + @"\nvldumd.dll";

        IReadOnlyList<string> files = WindowsDiscreteGpuBlockPlatform.SelectDriverFiles(
            [driver, driver.ToUpperInvariant(), driver32Bit, "", "nvldumdx.dll", @"C:\Windows\System32Evil\a.dll",
                @"C:\Windows\System32\..\explorer.exe", @"D:\Tools\b.dll"],
            system, system32Bit, _ => true);

        Assert.Equal([driver, driver32Bit, system + @"\nvcuda.dll", system32Bit + @"\nvcuda.dll"], files);
        Assert.Empty(WindowsDiscreteGpuBlockPlatform.SelectDriverFiles([], system, system32Bit, _ => true));
        Assert.Empty(WindowsDiscreteGpuBlockPlatform.SelectDriverFiles([driver], system, system32Bit, _ => false));
    }

    [Fact]
    public void Hold_DeniesReadersAllowsReplacementAndLeavesTheFileUnchanged()
    {
        string path = Path.Combine(directory, "driver.dll");
        string moved = Path.Combine(directory, "driver.old");
        File.WriteAllText(path, "driver");

        using (IDisposable? hold = WindowsDiscreteGpuBlockPlatform.TryHoldFile(path))
        {
            Assert.NotNull(hold);
            Assert.Throws<IOException>(() => File.ReadAllText(path));
            // A driver installer must still be able to move the old file aside.
            File.Move(path, moved);
        }

        Assert.Equal("driver", File.ReadAllText(moved));
    }

    [Fact]
    public void Hold_IsNotTakenWhileAnotherProgramReadsTheFile()
    {
        string path = Path.Combine(directory, "driver.dll");
        File.WriteAllText(path, "driver");
        using (File.OpenRead(path))
        {
            Assert.Null(WindowsDiscreteGpuBlockPlatform.TryHoldFile(path));
        }
        Assert.Null(WindowsDiscreteGpuBlockPlatform.TryHoldFile(Path.Combine(directory, "missing.dll")));
    }

    [Fact]
    public void RunningApp_IsFoundByItsFullPath()
    {
        var windows = new WindowsDiscreteGpuBlockPlatform(new UnusedPowerState());
        string shell = Path.Combine(Environment.SystemDirectory, "cmd.exe");
        // It waits for input that never comes, and exits when the pipe closes.
        using Process process = Process.Start(new ProcessStartInfo(shell, "/d /q")
        {
            RedirectStandardInput = true,
            RedirectStandardOutput = true,
            CreateNoWindow = true,
        })!;

        Assert.Equal(shell, windows.FindRunningApp([shell]), ignoreCase: true);
        process.StandardInput.Close();
        Assert.True(process.WaitForExit(30_000));
        Assert.Null(windows.FindRunningApp([@"C:\Missing\never-running.exe"]));
    }

    [Fact]
    public void DisplayWatch_RegistersWithWindowsAndUnregisters()
    {
        var windows = new WindowsDiscreteGpuBlockPlatform(new UnusedPowerState());

        using IDisposable? watch = windows.WatchDisplayConnections(() => { });

        Assert.NotNull(watch);
    }

    private DiscreteGpuBlockController Create() => new(new DiscreteGpuBlockStore(StorePath), platform, clock,
        NullLogger<DiscreteGpuBlockController>.Instance);

    private async Task<DiscreteGpuBlockController> CreateAsync(DiscreteGpuBlockSettings settings)
    {
        DiscreteGpuBlockController controller = Create();
        ControlOperationResult result = await controller.SetAsync(settings, CancellationToken.None);
        Assert.Equal(ControlOperationStatus.Applied, result.Status);
        return controller;
    }

    private async Task<DiscreteGpuBlockController> CreateBlockingAsync(DiscreteGpuBlockSettings? settings = null)
    {
        DiscreteGpuBlockController controller = await CreateAsync(settings ?? new() { Enabled = true });
        controller.Advance();
        clock.Advance(5);
        controller.Advance();
        Assert.NotEmpty(platform.Held);
        return controller;
    }

    private async Task RunBlockedAsync(Func<DiscreteGpuBlockController, Task> whileBlocked)
    {
        DiscreteGpuBlockController controller = await CreateAsync(new() { Enabled = true });
        using var stop = new CancellationTokenSource();
        Task run = controller.RunAsync(stop.Token);
        Assert.True(SpinWait.SpinUntil(() => platform.PowerReads > 0, TimeSpan.FromSeconds(30)));
        clock.Advance(5);
        // A change steps the running controller at once.
        await controller.SetAsync(new() { Enabled = true }, CancellationToken.None);
        Assert.Equal(platform.DriverFiles, platform.Held);
        await whileBlocked(controller);
        await stop.CancelAsync();
        await run.WaitAsync(TimeSpan.FromSeconds(30));
    }

    private static async Task<DiscreteGpuBlockState> StateAsync(DiscreteGpuBlockController controller) =>
        (await controller.ReadAsync(CancellationToken.None)).DiscreteGpuBlock!.State;

    private sealed class ManualClock : TimeProvider
    {
        private long milliseconds;

        public override long TimestampFrequency => 1000;
        public override long GetTimestamp() => Interlocked.Read(ref milliseconds);
        public void Advance(double seconds) => Interlocked.Add(ref milliseconds, (long)(seconds * 1000));
    }

    private sealed class UnusedPowerState : IPowerStateProvider
    {
        public PowerSource CapturePowerSource() => throw new NotSupportedException();
        public int? CaptureBatteryPowerFlowMilliwatts() => throw new NotSupportedException();
    }

    private sealed class FakePlatform : IDiscreteGpuBlockPlatform
    {
        private int powerReads;

        public string[] DriverFiles { get; set; } = [@"C:\Windows\System32\a.dll", @"C:\Windows\SysWOW64\b.dll"];
        public FanStopGpuPowerState Power { get; set; } = FanStopGpuPowerState.PoweredDown;
        public bool OnBattery { get; set; } = true;
        public string? RunningApp { get; set; }
        public string? Busy { get; set; }
        public Exception? Failure { get; set; }
        public List<string> Held { get; } = [];
        public int PowerReads => Volatile.Read(ref powerReads);

        public IReadOnlyList<string> FindDriverFiles() => DriverFiles;

        public FanStopGpuPowerState ReadGpuPower()
        {
            Interlocked.Increment(ref powerReads);
            return Power;
        }

        public bool IsOnBattery() => Failure is null ? OnBattery : throw Failure;
        public string? FindRunningApp(IReadOnlyList<string> executablePaths) => RunningApp;
        public IDisposable? WatchDisplayConnections(Action connected) => null;
        public DiscreteGpuParkState Park { get; set; } = DiscreteGpuParkState.Ready;
        public DiscreteGpuParkState ReadPark() => Park;

        public IDisposable? TryHold(string path)
        {
            if (path == Busy) { return null; }
            Held.Add(path);
            return new Hold(() => Held.Remove(path));
        }

        private sealed class Hold(Action release) : IDisposable
        {
            public void Dispose() => release();
        }
    }
}
