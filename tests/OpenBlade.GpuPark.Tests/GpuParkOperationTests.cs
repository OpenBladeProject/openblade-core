using OpenBlade.Platform;

namespace OpenBlade.GpuPark.Tests;

public sealed class GpuParkOperationTests : IDisposable
{
    private const string Gpu = @"PCI\VEN_10DE&DEV_0001\GPU";
    private const string Audio = @"PCI\VEN_10DE&DEV_0002\AUDIO";
    private const string Port = @"PCI\PORT";

    private readonly string directory = Directory.CreateTempSubdirectory("openblade-gpu-park-").FullName;
    private readonly FakePlatform platform = new();
    private readonly GpuParkStore store;

    public GpuParkOperationTests()
    {
        store = new GpuParkStore(directory);
        platform.ReadPhase = () => store.Read().Journal?.Phase;
    }

    public void Dispose() => Directory.Delete(directory, recursive: true);

    private GpuParkOperation Create() => new(platform, store);

    private void PassTrial() => store.SaveTrial(
        new GpuParkTrial(1, Gpu, "1.00", 8, 7, platform.UtcNow));

    [Fact]
    public void Trial_ThatWorksRecordsThePassAndPutsEverythingBack()
    {
        Assert.Equal(GpuParkOutcome.Completed, Create().Trial());

        AssertRestored();
        GpuParkTrial trial = Assert.IsType<GpuParkTrial>(store.Read().Trial);
        Assert.Equal((Gpu, "1.00"), (trial.HardwareId, trial.BiosVersion));
        Assert.True(trial.NormalWatts > trial.ParkedWatts);
    }

    [Fact]
    public void Trial_ThatSavesNothingLeavesNoPass()
    {
        platform.ParkedWatts = platform.NormalWatts;

        Assert.Equal(GpuParkOutcome.TrialNoSaving, Create().Trial());

        AssertRestored();
        Assert.Null(store.Read().Trial);
        Assert.Equal(GpuParkOutcome.TrialRequired, Create().Park());
    }

    [Fact]
    public void Trial_StopsAndRestoresWhenTheChargerIsPluggedInWhileParked()
    {
        platform.PlugInWhenParked = true;

        Assert.Equal(GpuParkOutcome.MeasurementInterrupted, Create().Trial());

        AssertRestored();
        Assert.Null(store.Read().Trial);
    }

    [Fact]
    public void Park_KeepsTheRecordAndOnlyAStartupTask()
    {
        PassTrial();

        Assert.Equal(GpuParkOutcome.Completed, Create().Park());

        GpuParkJournal journal = Assert.IsType<GpuParkJournal>(store.Read().Journal);
        Assert.Equal(GpuParkPhase.Parked, journal.Phase);
        Assert.Equal([Audio, Gpu], journal.Devices.Select(device => device.InstanceId));
        Assert.All(platform.Devices.Values, device => Assert.True(device.Parked));
        Assert.Equal(GpuParkRestoreTrigger.Restart, platform.Task);
        Assert.Equal(GpuParkOutcome.AlreadyParked, Create().Park());

        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: false));
        AssertRestored();
    }

    [Fact]
    public void Park_RegistersTheRestoreTaskBeforeItChangesAnything()
    {
        PassTrial();
        platform.BeforeInstall = () =>
        {
            Assert.Equal(GpuParkRestoreTrigger.Changing, platform.Task);
            Assert.Equal(GpuParkPhase.Parking, store.Read().Journal?.Phase);
        };

        Assert.Equal(GpuParkOutcome.Completed, Create().Park());
        Assert.Equal(2, platform.Installs);
    }

    [Fact]
    public void Park_ChangesNothingWhenTheRestoreTaskCannotBeCreated()
    {
        PassTrial();
        platform.TaskFailure = new InvalidOperationException("synthetic");

        Assert.Equal(GpuParkOutcome.Unavailable, Create().Park());

        Assert.Equal(0, platform.Installs);
        Assert.False(platform.Certificates);
        AssertRestored();
    }

    [Fact]
    public void Park_WaitsForTheServiceToReleaseTheDriverFiles()
    {
        PassTrial();
        platform.DriverFilesFree = false;

        Assert.Equal(GpuParkOutcome.DriverFilesInUse, Create().Park());

        Assert.Equal(0, platform.Installs);
        AssertRestored();
    }

    [Theory]
    [InlineData(nameof(GpuParkInstallResult.Failed))]
    [InlineData(nameof(GpuParkInstallResult.RestartNeeded))]
    public void Park_GoesBackWhenTheSecondDeviceIsRefused(string result)
    {
        PassTrial();
        platform.InstallResult = id => id == Gpu ? Enum.Parse<GpuParkInstallResult>(result) : GpuParkInstallResult.Done;

        Assert.Equal(GpuParkOutcome.FailedAndRestored, Create().Park());
        AssertRestored();
    }

    [Fact]
    public void Park_GoesBackWhenTheGpuDoesNotTurnOff()
    {
        PassTrial();
        platform.SlotStaysOn = true;

        Assert.Equal(GpuParkOutcome.FailedAndRestored, Create().Park());
        AssertRestored();
    }

    [Fact]
    public void Park_MakesNoFurtherDriverCallAfterOneThatNeverAnswers()
    {
        PassTrial();
        platform.InstallResult = _ => GpuParkInstallResult.TimedOut;

        Assert.Equal(GpuParkOutcome.RestartRequired, Create().Park());

        Assert.Equal(1, platform.Installs);
        Assert.Equal(0, platform.Reinstalls);
        Assert.Equal(GpuParkPhase.RestartRequired, store.Read().Journal?.Phase);
        Assert.Equal(GpuParkRestoreTrigger.Unfinished, platform.Task);

        // Nothing makes another one before Windows restarts: the button, the uninstaller, the task or a new try.
        platform.InstallResult = _ => GpuParkInstallResult.Done;
        Assert.Equal(GpuParkOutcome.RestartRequired, Create().Restore(fromTask: false));
        Assert.Equal(GpuParkOutcome.RestartRequired, Create().Restore(fromTask: true));
        Assert.Equal(GpuParkOutcome.RestartRequired, Create().Park());
        Assert.Equal((1, 1), (platform.Installs, platform.DriverCalls));
        Assert.NotEmpty(store.Read().Journal!.Devices);

        // After the restart, the task finishes the job.
        platform.UnfinishedCall = false;
        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: true));
        AssertRestored();
    }

    [Fact]
    public void Restore_KeepsTheTaskAndTheRecordUntilEverythingIsBack()
    {
        PassTrial();
        Create().Park();
        platform.PackageStays = true;

        Assert.Equal(GpuParkOutcome.RecoveryRequired, Create().Restore(fromTask: false));
        Assert.Equal(GpuParkPhase.RecoveryRequired, store.Read().Journal?.Phase);
        Assert.NotNull(platform.Task);
        // The package that is still there was signed with it.
        Assert.False(platform.Certificates);

        platform.PackageStays = false;
        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: true));
        AssertRestored();
    }

    [Fact]
    public void Restore_FindsTheDevicesWhenTheRecordIsLostOrUnreadable()
    {
        PassTrial();
        Create().Park();
        File.WriteAllText(Path.Combine(directory, "journal.json"), "{");
        Assert.True(store.Read().OwnsGpu);

        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: false));
        AssertRestored();
    }

    [Fact]
    public void Restore_WithNothingParkedTouchesNoDevice()
    {
        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: false));
        Assert.Equal(0, platform.Reinstalls + platform.Scans + platform.Removals);
    }

    [Theory]
    [InlineData(GpuParkPhase.Preparing)]
    [InlineData(GpuParkPhase.MeasuringNormal)]
    public void Restore_OfAnOperationThatEndedBeforeItsFirstChangeTouchesNoDevice(GpuParkPhase phase)
    {
        // The user turned the GPU off in Device Manager since. That is not ours to undo.
        platform.Devices[Gpu].Broken = true;
        store.SaveJournal(phase, [new(Gpu, Gpu, true, "oem1.inf", "nvlddmkm", [], [])], platform.UtcNow);

        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: true));

        Assert.Equal(0, platform.Reinstalls + platform.Scans + platform.Removals);
        Assert.Null(store.Read().Journal);
    }

    [Fact]
    public void RestoreTask_LeavesAloneWhatWasParkedAfterItStarted()
    {
        PassTrial();
        GpuParkOperation waitingTask = Create();
        platform.Sleep(TimeSpan.FromSeconds(1));
        Create().Park();

        Assert.Equal(GpuParkOutcome.Completed, waitingTask.Restore(fromTask: true));
        Assert.Equal(GpuParkPhase.Parked, store.Read().Journal?.Phase);

        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: true));
        AssertRestored();
    }

    [Fact]
    public void RestoreTask_BringsTheGpuBackWhenTheClockIsBehindAfterARestart()
    {
        PassTrial();
        Create().Park();
        platform.SetClock(platform.UtcNow.AddHours(-8));

        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: true));
        AssertRestored();
    }

    [Fact]
    public void RestoreTask_BringsTheGpuBackWhenTheRecordWasBusyAtFirst()
    {
        PassTrial();
        Create().Park();
        GpuParkOperation task;
        using (File.Open(Path.Combine(directory, "journal.json"), FileMode.Open, FileAccess.ReadWrite, FileShare.None))
        {
            task = Create();
        }

        Assert.Equal(GpuParkOutcome.Completed, task.Restore(fromTask: true));
        AssertRestored();
    }

    [Fact]
    public void Restore_ByThePersonAlsoRunsAtTheNextSignInIfItIsCutOff()
    {
        PassTrial();
        Create().Park();
        platform.BeforeReinstall = () => Assert.Equal(GpuParkRestoreTrigger.Unfinished, platform.Task);

        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: false));
        Assert.Equal(1, platform.Reinstalls);
    }

    [Fact]
    public void Restore_GoesBackWithoutRecordsThatCannotBeTrusted()
    {
        PassTrial();
        Create().Park();
        string before = File.ReadAllText(Path.Combine(directory, "journal.json"));
        platform.Protect = () => throw new UnauthorizedAccessException("synthetic");

        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: false));

        Assert.All(platform.Devices.Values, device => Assert.False(device.Parked));
        Assert.False(platform.Certificates);
        Assert.Null(platform.Task);
        // It writes nothing where others may have redirected it.
        Assert.Equal(before, File.ReadAllText(Path.Combine(directory, "journal.json")));
    }

    [Fact]
    public void RecordsThatOthersCouldWriteToCountForNothing()
    {
        PassTrial();
        platform.Protect = () =>
        {
            foreach (string file in Directory.GetFiles(directory)) { File.Delete(file); }
            return false;
        };
        Assert.Equal(GpuParkOutcome.TrialRequired, Create().Park());
        Assert.Equal(0, platform.DriverCalls);

        platform.Protect = () => true;
        PassTrial();
        Create().Park();
        platform.Protect = () => { store.DeleteJournal(); return false; };
        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: true));
        AssertRestored();
    }

    [Fact]
    public void Park_OffersTheWayBackWhenTheRecordIsLost()
    {
        PassTrial();
        Create().Park();
        store.DeleteJournal();

        Assert.Equal(GpuParkOutcome.AlreadyParked, Create().Park());
        Assert.Equal(GpuParkPhase.RecoveryRequired, store.Read().Journal?.Phase);

        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: false));
        AssertRestored();
    }

    [Fact]
    public void Restore_WithADamagedRecordChecksTheOriginalDriver()
    {
        File.WriteAllText(Path.Combine(directory, "journal.json"), "{");
        platform.Devices[Gpu].Broken = true;
        platform.D3ColdKeys = ["D3ColdSupported"];

        Assert.Equal(GpuParkOutcome.RecoveryRequired, Create().Restore(fromTask: false));
        // Nothing shows that parking added them.
        Assert.All(store.Read().Journal!.Devices, device => Assert.Equal(["D3ColdSupported"], device.OriginalD3ColdKeys));

        platform.Devices[Gpu].Broken = false;
        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: false));
        AssertRestored();
    }

    [Fact]
    public void Restore_WithNothingParkedLeavesNoRecordWhenWindowsFails()
    {
        platform.PackagesFailure = new IOException("synthetic");

        Assert.Equal(GpuParkOutcome.Unavailable, Create().Restore(fromTask: false));
        Assert.Null(store.Read().Journal);
    }

    [Fact]
    public void Restore_KeepsTheDevicesInTheRecordWhenWindowsFails()
    {
        PassTrial();
        Create().Park();
        platform.PackagesFailure = new IOException("synthetic");

        Assert.Equal(GpuParkOutcome.RecoveryRequired, Create().Restore(fromTask: true));
        Assert.Equal(2, store.Read().Journal?.Devices.Count);
    }

    [Fact]
    public void Park_TrustsTheCertificateOnlyDuringTheDriverChange()
    {
        PassTrial();
        platform.BeforeInstall = () => Assert.True(platform.Certificates);

        Assert.Equal(GpuParkOutcome.Completed, Create().Park());

        Assert.Equal(2, platform.Installs);
        Assert.False(platform.Certificates);
    }

    [Fact]
    public void Park_GoesBackWhenTheCertificateStays()
    {
        PassTrial();
        platform.CertificatesStay = true;

        // The next start tries to remove it again.
        Assert.Equal(GpuParkOutcome.RecoveryRequired, Create().Park());
        Assert.All(platform.Devices.Values, device => Assert.False(device.Parked));
        Assert.Equal(GpuParkRestoreTrigger.Unfinished, platform.Task);

        platform.CertificatesStay = false;
        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: true));
        AssertRestored();
    }

    [Theory]
    [InlineData(0)]
    [InlineData(1)]
    public void Park_GoesBackWhenADisplayAppearsBeforeADriverChange(int installs)
    {
        PassTrial();
        platform.DisplayAfterSigning = installs == 0;
        platform.BeforeInstall = () => platform.Display = true;

        Assert.Equal(GpuParkOutcome.DisplayConnected, Create().Park());

        Assert.Equal(installs, platform.Installs);
        AssertRestored();
    }

    [Theory]
    [InlineData(false, "")]
    [InlineData(true, "NewAudio")]
    public void Restore_AcceptsAnotherDeviceThatSomethingElseChanged(bool present, string service)
    {
        PassTrial();
        Create().Park();
        // The firmware hides it, or an NVIDIA update gave it another driver.
        FakeDevice audio = platform.Devices[Audio];
        (audio.Present, audio.Parked, audio.Inf, audio.Service) = (present, false, "oem5.inf", service);

        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: false));
        AssertRestored();
        Assert.Equal(0, platform.Removals);
        Assert.Equal(present ? 0 : 1, platform.Scans);
    }

    [Fact]
    public void Restore_LooksAgainForADeviceThatTheFirmwareHid()
    {
        PassTrial();
        Create().Park();
        platform.Devices[Audio].Present = false;
        // Its driver takes longer to start than the device to show up.
        platform.BeforeScan = () =>
            (platform.Devices[Audio].Present, platform.Devices[Audio].BrokenUntil) = (true, platform.UtcNow.AddSeconds(60));

        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: false));
        Assert.True(platform.Devices[Audio].Present);
        AssertRestored();
    }

    [Theory]
    [InlineData(true, false)] // given another driver that does not work
    [InlineData(false, true)] // still parked
    public void Restore_DoesNotAcceptAChangedDeviceThatDoesNotWork(bool broken, bool parked)
    {
        PassTrial();
        Create().Park();
        FakeDevice audio = platform.Devices[Audio];
        (audio.Inf, audio.Service, audio.Broken, audio.Parked) = ("oem5.inf", "OtherAudio", broken, parked);

        Assert.Equal(GpuParkOutcome.RecoveryRequired, Create().Restore(fromTask: false));
        Assert.True(store.Read().OwnsGpu);
    }

    [Fact]
    public void Restore_WithoutARecordDoesNotOverlookAMissingGpu()
    {
        PassTrial();
        Create().Park();
        File.WriteAllText(Path.Combine(directory, "journal.json"), "{");
        platform.Devices[Gpu].Present = false;

        // The second try reads what the first one saved.
        Assert.Equal(GpuParkOutcome.RecoveryRequired, Create().Restore(fromTask: false));
        Assert.Equal(GpuParkOutcome.RecoveryRequired, Create().Restore(fromTask: true));
        Assert.True(store.Read().OwnsGpu);
    }

    [Fact]
    public void Restore_RemovesTheCertificateEvenWhenOnlyARestartHelps()
    {
        PassTrial();
        Create().Park();
        platform.SignPackage();
        platform.UnfinishedCall = true;

        Assert.Equal(GpuParkOutcome.RestartRequired, Create().Restore(fromTask: false));
        Assert.False(platform.Certificates);
    }

    [Fact]
    public void Restore_NeverAcceptsAMissingGpu()
    {
        PassTrial();
        Create().Park();
        platform.Devices[Gpu].Present = false;

        Assert.Equal(GpuParkOutcome.RecoveryRequired, Create().Restore(fromTask: false));
        Assert.True(store.Read().OwnsGpu);
    }

    [Fact]
    public void Restore_BlamesNobodyElseForWhatAnEarlierTryDid()
    {
        PassTrial();
        Create().Park();
        platform.PackageStays = true;
        Assert.Equal(GpuParkOutcome.RecoveryRequired, Create().Restore(fromTask: false));
        platform.PackageStays = false;
        platform.Devices[Audio].Present = false;
        Assert.Equal(GpuParkOutcome.RecoveryRequired, Create().Restore(fromTask: false));

        // Windows really restarted, and the device is still not there.
        platform.UnfinishedRestore = false;
        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: true));
        AssertRestored();
    }

    [Fact]
    public void Park_RecordsWhereThePowerSettingWasOff()
    {
        PassTrial();
        platform.D3ColdKeys = ["a", "b"];
        platform.D3ColdOffKeys = ["b"];
        Create().Park();

        GpuParkDevice gpu = store.Read().Journal!.Devices.Single(device => device.IsGpu);
        Assert.Equal(["a", "b"], gpu.OriginalD3ColdKeys);
        Assert.Equal(["b"], gpu.OriginalD3ColdOffKeys);
    }

    [Fact]
    public void Restore_BringsTheGpuBackBeforeItGivesUpOnAPowerSetting()
    {
        PassTrial();
        Create().Park();
        platform.SettingFailure = new UnauthorizedAccessException("synthetic");

        Assert.Equal(GpuParkOutcome.RecoveryRequired, Create().Restore(fromTask: false));
        Assert.All(platform.Devices.Values, device => Assert.False(device.Parked));

        platform.SettingFailure = null;
        Assert.Equal(GpuParkOutcome.Completed, Create().Restore(fromTask: true));
        AssertRestored();
    }

    [Fact]
    public void CheckReady_RefusesWithoutChangingAnything()
    {
        PassTrial();
        (GpuParkOutcome Expected, bool Trial, Action<FakePlatform> Arrange)[] cases =
        [
            (GpuParkOutcome.UnsupportedLaptop, false, p => p.Supported = false),
            (GpuParkOutcome.SmartAppControlOn, false, p => p.SmartAppControl = true),
            (GpuParkOutcome.WindowsJustStarted, false, p => p.Uptime = TimeSpan.FromMinutes(5)),
            (GpuParkOutcome.PluggedIn, true, p => p.OnBattery = false),
            (GpuParkOutcome.BatteryLow, true, p => p.Percent = 39),
            (GpuParkOutcome.DisplayConnected, false, p => p.Display = true),
            (GpuParkOutcome.TrialRequired, false, p => p.BiosVersion = "1.01"),
            (GpuParkOutcome.GpuNotReady, false, p => p.Devices[Audio].Broken = true),
            (GpuParkOutcome.GpuNotReady, false, p => p.Devices[Gpu].Service = "BasicDisplay"),
            (GpuParkOutcome.GpuNotReady, false, p => p.Devices[Gpu].PackageStored = false),
            (GpuParkOutcome.GpuNotReady, false, p => p.Devices.Clear()),
        ];
        foreach ((GpuParkOutcome expected, bool trial, Action<FakePlatform> arrange) in cases)
        {
            var refused = new FakePlatform();
            arrange(refused);
            var operation = new GpuParkOperation(refused, store);
            Assert.Equal(expected, trial ? operation.Trial() : operation.Park());
            Assert.Equal(0, refused.Installs);
            Assert.Null(refused.Task);
            Assert.Null(store.Read().Journal);
        }
    }

    private void AssertRestored()
    {
        Assert.All(platform.Devices.Values, device => Assert.False(device.Parked));
        Assert.Empty(platform.Packages);
        Assert.False(platform.Certificates);
        Assert.Null(platform.Task);
        Assert.False(store.Read().OwnsGpu);
    }

    private sealed class FakeDevice
    {
        public bool Parked { get; set; }
        public bool Broken { get; set; }
        public DateTimeOffset BrokenUntil { get; set; }
        public bool PackageStored { get; set; } = true;
        public bool Present { get; set; } = true;
        public string Inf { get; set; } = "oem1.inf";
        public required string Service { get; set; }
    }

    private sealed class FakePlatform : IGpuParkPlatform
    {
        public Dictionary<string, FakeDevice> Devices { get; } = new()
        {
            [Audio] = new() { Service = "HDAudBus" },
            [Gpu] = new() { Service = "nvlddmkm" },
        };
        public List<string> Packages { get; } = [];
        public bool Supported { get; set; } = true;
        public bool SmartAppControl { get; set; }
        public bool OnBattery { get; set; } = true;
        public int Percent { get; set; } = 80;
        public bool Display { get; set; }
        public bool DisplayAfterSigning { get; set; }
        public bool CertificatesStay { get; set; }
        public Exception? SettingFailure { get; set; }
        public string BiosVersion { get; set; } = "1.00";
        public double NormalWatts { get; set; } = 20;
        public double ParkedWatts { get; set; } = 7;
        public bool PlugInWhenParked { get; set; }
        public bool DriverFilesFree { get; set; } = true;
        public bool SlotStaysOn { get; set; }
        public bool PackageStays { get; set; }
        public bool Certificates { get; private set; }
        public GpuParkRestoreTrigger? Task { get; private set; }
        public Exception? TaskFailure { get; set; }
        public Action? BeforeInstall { get; set; }
        public Action? BeforeReinstall { get; set; }
        public Action? BeforeScan { get; set; }
        public Exception? PackagesFailure { get; set; }
        public Func<string, GpuParkInstallResult> InstallResult { get; set; } = _ => GpuParkInstallResult.Done;
        public Func<GpuParkPhase?>? ReadPhase { get; set; }
        public int Installs { get; private set; }
        public int Reinstalls { get; private set; }
        public int Scans { get; private set; }
        public int Removals { get; private set; }

        private double energy = 60_000;

        public DateTimeOffset UtcNow { get; private set; } = new(2027, 1, 1, 0, 0, 0, TimeSpan.Zero);
        public TimeSpan Uptime { get; set; } = TimeSpan.FromHours(1);

        public void SetClock(DateTimeOffset now) => UtcNow = now;

        private bool AllParked => Devices.Values.All(device => device.Parked);

        public void Sleep(TimeSpan duration)
        {
            UtcNow += duration;
            energy -= (AllParked ? ParkedWatts : NormalWatts) * duration.TotalSeconds / 3.6;
        }

        public void KeepAwake(bool on) { }
        public bool IsSupportedLaptop() => Supported;
        public bool IsSmartAppControlOn() => SmartAppControl;
        public string ReadBiosVersion() => BiosVersion;
        public GpuParkBattery? ReadBattery() => new(OnBattery && !(PlugInWhenParked && AllParked), energy, Percent);

        public IReadOnlyList<GpuParkFunction> FindCard() => [.. Devices.Where(entry => entry.Value.Present).Select(entry => new GpuParkFunction(
            entry.Key, entry.Key, entry.Key == Gpu, Port, entry.Value.Inf, entry.Value.Service,
            !entry.Value.Broken, entry.Value.PackageStored))];

        public bool HasConnectedDisplay(string gpuId) => Display;

        // The normal driver keeps the GPU awake here, so parking has something to save.
        public int? ReadPowerState(string instanceId) => instanceId == Port
            ? AllParked && !SlotStaysOn ? 3 : 0
            : Devices[instanceId].Parked ? 3 : 0;

        public bool AreDriverFilesFree() => DriverFilesFree;
        public IReadOnlyList<string> ReadD3ColdKeys(string instanceId) => D3ColdKeys;
        public IReadOnlyList<string> D3ColdKeys { get; set; } = [];
        public IReadOnlyList<string> ReadD3ColdOffKeys(string instanceId) => D3ColdOffKeys;
        public IReadOnlyList<string> D3ColdOffKeys { get; set; } = [];
        public void WakeGpu(string gpuId) { }
        public Func<bool> Protect { get; set; } = () => true;
        public bool ProtectRecords() => Protect();
        public bool UnfinishedCall { get; set; }
        public int DriverCalls { get; private set; }

        public void BeginDriverCall()
        {
            Assert.False(UnfinishedCall);
            UnfinishedCall = true;
            DriverCalls++;
        }

        public void EndDriverCall() => UnfinishedCall = false;
        public bool HasUnfinishedDriverCall() => UnfinishedCall;
        public bool UnfinishedRestore { get; set; }
        public void BeginRestore() => UnfinishedRestore = true;
        public void EndRestore() => UnfinishedRestore = false;
        public bool HasUnfinishedRestore() => UnfinishedRestore;

        public void SignPackage()
        {
            Certificates = true;
            Display |= DisplayAfterSigning;
        }

        public GpuParkInstallResult InstallParkedDriver(GpuParkDevice device)
        {
            Assert.True(UnfinishedCall);
            BeforeInstall?.Invoke();
            Installs++;
            GpuParkInstallResult result = InstallResult(device.InstanceId);
            if (!Packages.Contains("oem9.inf")) { Packages.Add("oem9.inf"); }
            if (result == GpuParkInstallResult.Done) { Devices[device.InstanceId].Parked = true; }
            return result;
        }

        public bool RunsParkedDriver(string instanceId) => Devices[instanceId].Parked;
        public bool AcceptedPowerSettings(string instanceId) => true;
        public int ReadExtraCycles(string gpuId) => 1;
        public IReadOnlyList<string> FindParkedPackages() =>
            PackagesFailure is null ? [.. Packages] : throw PackagesFailure;

        public IReadOnlyList<GpuParkDevice> FindParkedDevices() => [.. Devices.Where(entry => entry.Value is { Present: true, Parked: true })
            .Select(entry => new GpuParkDevice(entry.Key, entry.Key, entry.Key == Gpu, "", "", [], []))];

        public void RestoreD3ColdKeys(GpuParkDevice device)
        {
            if (SettingFailure is not null) { throw SettingFailure; }
        }

        public GpuParkInstallResult ReinstallOriginalDriver(GpuParkDevice device)
        {
            BeforeReinstall?.Invoke();
            Reinstalls++;
            Devices[device.InstanceId].Parked = false;
            return GpuParkInstallResult.Done;
        }

        public GpuParkInstallResult DeleteParkedPackage(string inf)
        {
            if (PackageStays) { return GpuParkInstallResult.Failed; }
            Packages.Remove(inf);
            foreach (FakeDevice device in Devices.Values) { device.Parked = false; }
            return GpuParkInstallResult.Done;
        }

        public GpuParkInstallResult ScanForDevices()
        {
            BeforeScan?.Invoke();
            Scans++;
            return GpuParkInstallResult.Done;
        }

        public GpuParkInstallResult RemoveDevice(string instanceId)
        {
            Removals++;
            return GpuParkInstallResult.Done;
        }

        public string Describe(string instanceId) => instanceId;

        public bool HasOriginalDriver(GpuParkDevice device) =>
            Devices[device.InstanceId] is { Present: true, Parked: false, Broken: false } now
            && now.BrokenUntil <= UtcNow
            && (device.OriginalService.Length == 0 || device.OriginalService == now.Service);

        public bool IsPresent(string instanceId) => Devices[instanceId].Present;
        public string ReadInf(string instanceId) => Devices[instanceId] is { Parked: true } ? "oem9.inf" : Devices[instanceId].Inf;

        public void RemoveCertificates() => Certificates &= CertificatesStay;
        public bool HasCertificates() => Certificates;

        public void RegisterRestoreTask(GpuParkRestoreTrigger trigger)
        {
            if (TaskFailure is not null) { throw TaskFailure; }
            Task = trigger;
        }

        public void DeleteRestoreTask() => Task = null;
    }
}
