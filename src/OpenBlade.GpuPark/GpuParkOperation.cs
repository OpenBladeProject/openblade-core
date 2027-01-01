using System.Diagnostics;
using OpenBlade.Platform;

namespace OpenBlade.GpuPark;

/// <summary>One function of the NVIDIA card as Windows reports it now.</summary>
internal sealed record GpuParkFunction(
    string InstanceId,
    string HardwareId,
    bool IsGpu,
    string PortId,
    string Inf,
    string Service,
    bool Working,
    bool PackageStored);

internal readonly record struct GpuParkBattery(bool OnBattery, double MilliwattHours, int Percent);

internal enum GpuParkInstallResult { Done, RestartNeeded, Failed, TimedOut }

/// <summary>When Windows starts the restore task.</summary>
internal enum GpuParkRestoreTrigger
{
    /// <summary>At startup.</summary>
    Restart,
    /// <summary>Also at sign-in, as the startup trigger does not fire after a Fast Startup shutdown.</summary>
    Unfinished,
    /// <summary>Also after ten minutes, in case the helper is closed.</summary>
    Changing,
}

/// <summary>Everything the sequence needs from Windows. Nothing here decides anything.</summary>
internal interface IGpuParkPlatform
{
    DateTimeOffset UtcNow { get; }
    TimeSpan Uptime { get; }
    void Sleep(TimeSpan duration);
    void KeepAwake(bool on);

    bool IsSupportedLaptop();
    bool IsSmartAppControlOn();
    string ReadBiosVersion();
    GpuParkBattery? ReadBattery();

    /// <summary>The GPU's card, with the GPU last. Empty unless there is exactly one NVIDIA GPU.</summary>
    IReadOnlyList<GpuParkFunction> FindCard();
    bool HasConnectedDisplay(string gpuId);
    /// <summary>0 for D0 to 3 for D3, or null. Does not wake the device.</summary>
    int? ReadPowerState(string instanceId);
    bool AreDriverFilesFree();
    IReadOnlyList<string> ReadD3ColdKeys(string instanceId);

    /// <summary>Some firmware needs the driver change to start from a GPU that is on.</summary>
    void WakeGpu(string gpuId);
    /// <summary>
    /// Limits the records to administrators. False if others could write to them until now, so they were cleared.
    /// </summary>
    bool ProtectRecords();
    /// <summary>
    /// Marks that Windows is changing a driver. The mark stays until Windows really restarts or the call returns.
    /// </summary>
    void BeginDriverCall();
    void EndDriverCall();
    bool HasUnfinishedDriverCall();
    void SignPackage();
    GpuParkInstallResult InstallParkedDriver(GpuParkDevice device);
    bool RunsParkedDriver(string instanceId);
    /// <summary>Whether Windows accepted the parked driver's power settings.</summary>
    bool AcceptedPowerSettings(string instanceId);
    int ReadExtraCycles(string gpuId);

    IReadOnlyList<string> FindParkedPackages();
    /// <summary>The devices that run the parked driver, for when the record of them is lost.</summary>
    IReadOnlyList<GpuParkDevice> FindParkedDevices();
    void RemoveAddedD3ColdKeys(GpuParkDevice device);
    GpuParkInstallResult ReinstallOriginalDriver(GpuParkDevice device);
    GpuParkInstallResult DeleteParkedPackage(string inf);
    GpuParkInstallResult ScanForDevices();
    GpuParkInstallResult RemoveDevice(string instanceId);
    bool HasOriginalDriver(GpuParkDevice device);
    /// <summary>What Windows says about the device, for the log.</summary>
    string Describe(string instanceId);

    void RemoveCertificates();
    bool HasCertificates();
    void RegisterRestoreTask(GpuParkRestoreTrigger trigger);
    void DeleteRestoreTask();
}

/// <summary>
/// Parks the NVIDIA GPU: replaces its driver with one that only lets it power off, so that Windows cuts the
/// power of its slot. The sequence and its limits come from BladeEco (MIT License, see native/gpu-park-driver/LICENSE.txt).
/// The original driver comes back when asked, and by itself after any restart.
/// </summary>
internal sealed class GpuParkOperation(
    IGpuParkPlatform platform, GpuParkStore store, string gpuService = "nvlddmkm")
{
    internal const int MinimumBatteryPercent = 40; // Energy saver may start at 30% and would spoil the comparison.
    internal static readonly TimeSpan MinimumUptime = TimeSpan.FromSeconds(330); // The driver holds off until then.
    private static readonly TimeSpan BlockReleaseTime = TimeSpan.FromMilliseconds(2500);
    private static readonly TimeSpan PollInterval = TimeSpan.FromMilliseconds(250);

    // From before this process waited for another one. The clock cannot tell: it may be wrong after a restart.
    private readonly GpuParkRecords recordsAtStart = store.Read();
    private bool recordsUsable = true;

    internal GpuParkOutcome Trial() => Run(trial: true);

    internal GpuParkOutcome Park() => Run(trial: false);

    private GpuParkOutcome Run(bool trial)
    {
        if (platform.HasUnfinishedDriverCall()) { return GpuParkOutcome.RestartRequired; }
        GpuParkOutcome readiness = CheckReady(trial, out IReadOnlyList<GpuParkFunction> card);
        if (readiness == GpuParkOutcome.AlreadyParked && !store.Read().OwnsGpu)
        {
            // The record is lost. A new one lets the app offer to bring the GPU back.
            _ = TryProtectRecords();
            return Leave(GpuParkPhase.RecoveryRequired, [], readiness);
        }
        if (readiness != GpuParkOutcome.Completed) { return readiness; }
        GpuParkDevice[] devices = [.. card.Select(function => new GpuParkDevice(function.InstanceId,
            function.HardwareId, function.IsGpu, function.Inf, function.Service,
            platform.ReadD3ColdKeys(function.InstanceId)))];
        string gpu = card[^1].InstanceId;
        string port = card[^1].PortId;

        // The trial went with the records that others could write to.
        if (!platform.ProtectRecords() && !trial) { return GpuParkOutcome.TrialRequired; }
        platform.KeepAwake(true);
        try
        {
            // The service lets go of the NVIDIA driver files once it sees this record.
            Save(GpuParkPhase.Preparing, devices);
            GpuParkReading? normal = null;
            try
            {
                // Also clears the record if this process ends before it changes anything.
                platform.RegisterRestoreTask(GpuParkRestoreTrigger.Changing);
                if (!WaitForDriverFiles()) { return Unchanged(GpuParkOutcome.DriverFilesInUse); }
                if (trial)
                {
                    Save(GpuParkPhase.MeasuringNormal, devices);
                    normal = MeasureNormal(gpu, port);
                }
                platform.WakeGpu(gpu);
            }
            catch (GpuParkMeasurementException exception)
            {
                Trace.TraceWarning("GPU park measurement stopped: {0}", exception.Message);
                return Unchanged(GpuParkOutcome.MeasurementInterrupted);
            }
            catch (Exception exception) when (exception is not OutOfMemoryException)
            {
                Trace.TraceError("GPU park stopped before any change: {0}", exception);
                return Unchanged(GpuParkOutcome.Unavailable);
            }
            return ChangeAndFinish(devices, gpu, port, normal);
        }
        finally
        {
            platform.KeepAwake(false);
        }
    }

    private GpuParkOutcome ChangeAndFinish(GpuParkDevice[] devices, string gpu, string port, GpuParkReading? normal)
    {
        GpuParkReading? parked = null;
        bool interrupted = false;
        bool isParked = false;
        try
        {
            Save(GpuParkPhase.Parking, devices);
            // Never change anything without a way back that does not depend on this process. This also restarts its clock.
            platform.RegisterRestoreTask(GpuParkRestoreTrigger.Changing);
            isParked = Swap(devices, gpu) && WaitUntilPowered(devices, port);
            if (isParked && normal is null)
            {
                Save(GpuParkPhase.Parked, devices);
                // A restart always brings the NVIDIA driver back.
                platform.RegisterRestoreTask(GpuParkRestoreTrigger.Restart);
                return GpuParkOutcome.Completed;
            }
            if (isParked)
            {
                Save(GpuParkPhase.MeasuringParked, devices);
                WaitForExtraCycle(gpu);
                parked = Measure(gpu, port, requireGpuAsleep: true);
                if (!devices.All(device => platform.RunsParkedDriver(device.InstanceId)))
                {
                    throw new InvalidOperationException("Something replaced the parked driver during the measurement.");
                }
            }
        }
        catch (GpuParkStuckException exception)
        {
            // The firmware did not answer. Another driver call would wait for the same answer.
            Trace.TraceError("GPU park: {0}", exception.Message);
            return Leave(GpuParkPhase.RestartRequired, devices, GpuParkOutcome.RestartRequired);
        }
        catch (GpuParkMeasurementException exception)
        {
            Trace.TraceWarning("GPU park measurement stopped: {0}", exception.Message);
            (interrupted, parked) = (true, null);
        }
        catch (Exception exception) when (exception is not OutOfMemoryException)
        {
            Trace.TraceError("GPU park failed: {0}", exception);
            (isParked, parked) = (false, null);
        }

        GpuParkOutcome restored = RestoreCore(byUser: false);
        // The answer counts even when Windows needs a restart to finish going back.
        GpuParkVerdict? verdict = normal is not null && parked is not null
            ? GpuParkMeasurement.Judge(normal, parked) : null;
        if (verdict is not null)
        {
            Trace.TraceInformation("GPU park trial: {0}, {1:F1} W before and {2:F1} W parked.",
                verdict, normal!.Watts, parked!.Watts);
        }
        if (verdict == GpuParkVerdict.Works
            && restored is GpuParkOutcome.Completed or GpuParkOutcome.RestartRequired)
        {
            store.SaveTrial(new GpuParkTrial(GpuParkTrial.CurrentSchemaVersion, devices[^1].HardwareId,
                platform.ReadBiosVersion(), normal!.Watts, parked!.Watts, platform.UtcNow));
        }
        if (restored != GpuParkOutcome.Completed) { return restored; }
        return verdict switch
        {
            GpuParkVerdict.Works => GpuParkOutcome.Completed,
            GpuParkVerdict.NoSaving => GpuParkOutcome.TrialNoSaving,
            GpuParkVerdict.Unclear => GpuParkOutcome.TrialUnclear,
            _ => interrupted ? GpuParkOutcome.MeasurementInterrupted : GpuParkOutcome.FailedAndRestored,
        };
    }

    internal GpuParkOutcome CheckReady(bool trial, out IReadOnlyList<GpuParkFunction> card)
    {
        card = [];
        if (!platform.IsSupportedLaptop()) { return GpuParkOutcome.UnsupportedLaptop; }
        GpuParkRecords records = store.Read();
        if (records.OwnsGpu || platform.FindParkedPackages().Count > 0) { return GpuParkOutcome.AlreadyParked; }
        if (platform.IsSmartAppControlOn()) { return GpuParkOutcome.SmartAppControlOn; }
        if (platform.Uptime < MinimumUptime) { return GpuParkOutcome.WindowsJustStarted; }
        if (trial)
        {
            if (platform.ReadBattery() is not { OnBattery: true } battery) { return GpuParkOutcome.PluggedIn; }
            if (battery.Percent < MinimumBatteryPercent) { return GpuParkOutcome.BatteryLow; }
        }
        IReadOnlyList<GpuParkFunction> found = platform.FindCard();
        if (found.Count == 0 || !found[^1].IsGpu || found.Count(function => function.IsGpu) != 1
            || !string.Equals(found[^1].Service, gpuService, StringComparison.OrdinalIgnoreCase)
            // A driver that is not stored on this PC could not be put back.
            || !found.All(function => function.Working && function.PackageStored && function.Inf.Length > 0))
        {
            return GpuParkOutcome.GpuNotReady;
        }
        if (platform.HasConnectedDisplay(found[^1].InstanceId)) { return GpuParkOutcome.DisplayConnected; }
        if (!trial && !TrialPassed(records.Trial, found[^1].HardwareId, platform.ReadBiosVersion()))
        {
            return GpuParkOutcome.TrialRequired;
        }
        card = found;
        return GpuParkOutcome.Completed;
    }

    internal static bool TrialPassed(GpuParkTrial? trial, string hardwareId, string biosVersion) =>
        trial is not null && biosVersion.Length > 0
        && string.Equals(trial.HardwareId, hardwareId, StringComparison.OrdinalIgnoreCase)
        && string.Equals(trial.BiosVersion, biosVersion, StringComparison.Ordinal);

    /// <summary>Gives every device its driver back and removes everything parking added. Safe at any time.</summary>
    /// <param name="fromTask">The restore task started this. It leaves alone what was parked after it started.</param>
    internal GpuParkOutcome Restore(bool fromTask)
    {
        if (fromTask && store.Read().Journal is { Phase: GpuParkPhase.Parked } journal
            // A record that could not be read then may have been this one.
            && !recordsAtStart.JournalUnreadable
            && (recordsAtStart.Journal?.Phase != journal.Phase || recordsAtStart.Journal.UpdatedAt != journal.UpdatedAt))
        {
            return GpuParkOutcome.Completed;
        }
        return RestoreCore(byUser: !fromTask);
    }

    private GpuParkOutcome RestoreCore(bool byUser)
    {
        GpuParkRecords records = store.Read();
        bool owned = records.OwnsGpu;
        GpuParkJournal? journal = records.Journal;
        IReadOnlyList<GpuParkDevice> devices = journal?.Devices ?? [];
        try
        {
            // Nothing about the records may stop the way back.
            if (owned && !TryProtectRecords()) { (journal, devices) = (null, []); }
            if (platform.HasUnfinishedDriverCall())
            {
                Trace.TraceWarning("A driver change did not finish since Windows started. Only a restart helps.");
                return owned ? Leave(GpuParkPhase.RestartRequired, devices, GpuParkOutcome.RestartRequired)
                    : GpuParkOutcome.RestartRequired;
            }
            IReadOnlyList<string> packages = platform.FindParkedPackages();
            if (packages.Count > 0 && !owned)
            {
                owned = true;
                _ = TryProtectRecords();
            }
            // An operation that ended before its first change has nothing to put back.
            if (packages.Count == 0
                && journal?.Phase is GpuParkPhase.Preparing or GpuParkPhase.MeasuringNormal) { devices = []; }
            else if (owned && devices.Count == 0) { devices = FindDevicesWithoutRecord(packages); }
            if (owned)
            {
                try
                {
                    Save(GpuParkPhase.Restoring, devices);
                    // Parking left only the startup trigger. The other callers have more already.
                    if (byUser) { platform.RegisterRestoreTask(GpuParkRestoreTrigger.Unfinished); }
                }
                catch (Exception exception) when (exception is not OutOfMemoryException)
                {
                    Trace.TraceError("GPU park could not record the restore: {0}", exception);
                }
            }
            bool restart = PutBack(devices, packages);
            bool back = devices.All(platform.HasOriginalDriver);
            bool gone = platform.FindParkedPackages().Count == 0;
            // The certificate must outlive the last package that it signed.
            if (gone) { platform.RemoveCertificates(); }
            if (restart) { return Leave(GpuParkPhase.RestartRequired, devices, GpuParkOutcome.RestartRequired); }
            if (!back || !gone || platform.HasCertificates())
            {
                Trace.TraceError("GPU park restore is incomplete: back={0}, packagesGone={1}. {2}", back, gone,
                    string.Join(" | ", devices.Select(device => platform.Describe(device.InstanceId))));
                return Leave(GpuParkPhase.RecoveryRequired, devices, GpuParkOutcome.RecoveryRequired);
            }
            return Unchanged(GpuParkOutcome.Completed);
        }
        catch (GpuParkStuckException exception)
        {
            Trace.TraceError("GPU park restore: {0}", exception.Message);
            return Leave(GpuParkPhase.RestartRequired, devices, GpuParkOutcome.RestartRequired);
        }
        catch (Exception exception) when (exception is not OutOfMemoryException)
        {
            Trace.TraceError("GPU park restore failed: {0}", exception);
            // Without a sign of parking there is nothing to recover, so leave no record that says so.
            return !owned ? GpuParkOutcome.Unavailable : Leave(GpuParkPhase.RecoveryRequired, devices, GpuParkOutcome.RecoveryRequired);
        }
    }

    private bool TryProtectRecords()
    {
        try { return platform.ProtectRecords(); }
        catch (Exception exception) when (exception is not OutOfMemoryException)
        {
            Trace.TraceError("GPU park cannot trust its records and leaves them alone: {0}", exception);
            recordsUsable = false;
            return false;
        }
    }

    /// <summary>The kind of GPU still says which service its driver has.</summary>
    private IReadOnlyList<GpuParkDevice> FindDevicesWithoutRecord(IReadOnlyList<string> packages)
    {
        // Without a parked package, a damaged record may still mean that the original driver is missing.
        IEnumerable<GpuParkDevice> found = packages.Count > 0 ? platform.FindParkedDevices()
            : platform.FindCard().Select(function => new GpuParkDevice(function.InstanceId, function.HardwareId,
                function.IsGpu, string.Empty, string.Empty, platform.ReadD3ColdKeys(function.InstanceId)));
        return [.. found.Select(device => device.IsGpu ? device with { OriginalService = gpuService } : device)];
    }

    private bool PutBack(IReadOnlyList<GpuParkDevice> devices, IReadOnlyList<string> packages)
    {
        bool restart = false;
        // Before the original driver starts, so that it does not see the setting.
        foreach (GpuParkDevice device in devices) { platform.RemoveAddedD3ColdKeys(device); }
        // The GPU first, from the package that is still on this PC. Windows does the rest when the parked one goes.
        foreach (GpuParkDevice device in devices.Where(device => device.IsGpu && device.OriginalInf.Length > 0
            && platform.RunsParkedDriver(device.InstanceId)))
        {
            restart |= Change(() => platform.ReinstallOriginalDriver(device)) == GpuParkInstallResult.RestartNeeded;
        }
        foreach (string inf in packages)
        {
            restart |= Change(() => platform.DeleteParkedPackage(inf)) == GpuParkInstallResult.RestartNeeded;
        }
        if (devices.Count == 0 || devices.All(platform.HasOriginalDriver)) { return restart; }
        _ = Change(platform.ScanForDevices);
        // The NVIDIA driver took about a minute after a restart.
        if (WaitUntil(() => devices.All(platform.HasOriginalDriver), TimeSpan.FromSeconds(120)) || restart)
        {
            return restart;
        }
        foreach (GpuParkDevice device in devices.Where(device => !platform.HasOriginalDriver(device)))
        {
            restart |= Change(() => platform.RemoveDevice(device.InstanceId)) == GpuParkInstallResult.RestartNeeded;
        }
        _ = Change(platform.ScanForDevices);
        _ = WaitUntil(() => devices.All(platform.HasOriginalDriver), TimeSpan.FromSeconds(120));
        foreach (GpuParkDevice device in devices) { platform.RemoveAddedD3ColdKeys(device); }
        return restart;
    }

    /// <summary>False if Windows wants a restart to finish, so the caller goes back.</summary>
    private bool Swap(GpuParkDevice[] devices, string gpu)
    {
        platform.SignPackage();
        foreach (GpuParkDevice device in devices)
        {
            platform.WakeGpu(gpu);
            switch (Change(() => platform.InstallParkedDriver(device)))
            {
                case GpuParkInstallResult.RestartNeeded:
                    Trace.TraceWarning("Something still holds the GPU: Windows wants a restart to change its driver. {0}",
                        platform.Describe(device.InstanceId));
                    return false;
                case GpuParkInstallResult.Failed:
                    throw new InvalidOperationException("Windows refused the parked driver.");
                default:
                    if (!platform.RunsParkedDriver(device.InstanceId))
                    {
                        throw new InvalidOperationException(
                            "A device did not take the parked driver: " + platform.Describe(device.InstanceId));
                    }
                    break;
            }
        }
        return true;
    }

    private bool WaitUntilPowered(GpuParkDevice[] devices, string port)
    {
        if (!WaitUntil(() => devices.All(device => platform.AcceptedPowerSettings(device.InstanceId)),
            TimeSpan.FromSeconds(5)))
        {
            Trace.TraceError("Windows did not accept the parked driver's power settings.");
            return false;
        }
        // Only once every function sleeps can the slot lose its power.
        bool off = WaitUntil(() => devices.All(device => platform.ReadPowerState(device.InstanceId) == 3)
            && platform.ReadPowerState(port) is > 0, TimeSpan.FromSeconds(45));
        if (!off) { Trace.TraceError("The GPU did not turn off."); }
        return off;
    }

    private void WaitForExtraCycle(string gpu)
    {
        // The driver turns the GPU on and off once more, as some firmware ignores the first power-off.
        if (!WaitUntil(() => platform.ReadExtraCycles(gpu) >= 1, TimeSpan.FromSeconds(40)))
        {
            Trace.TraceWarning("The parked driver's extra power cycle was not seen.");
        }
    }

    private bool WaitForDriverFiles()
    {
        // The service looks every second. Give it time to see the record before trusting a free file.
        platform.Sleep(BlockReleaseTime);
        return WaitUntil(platform.AreDriverFilesFree, TimeSpan.FromSeconds(12));
    }

    private GpuParkReading MeasureNormal(string gpu, string port)
    {
        bool asleep = WaitUntil(() => platform.ReadPowerState(gpu) == 3, TimeSpan.FromSeconds(45));
        return Measure(gpu, port, asleep);
    }

    private GpuParkReading Measure(string gpu, string port, bool requireGpuAsleep)
    {
        var measurement = new GpuParkMeasurement(requireGpuAsleep);
        DateTimeOffset begin = platform.UtcNow;
        while (true)
        {
            if (platform.ReadBattery() is not { } battery)
            {
                throw new GpuParkMeasurementException("The battery cannot be read.");
            }
            GpuParkReading? reading = measurement.Add(new GpuParkSample(platform.UtcNow - begin,
                battery.MilliwattHours, battery.OnBattery,
                platform.ReadPowerState(gpu) is { } state ? state == 3 : null,
                platform.ReadPowerState(port) is { } slot ? slot > 0 : null));
            if (reading is not null) { return reading; }
            platform.Sleep(TimeSpan.FromSeconds(1));
        }
    }

    private bool WaitUntil(Func<bool> condition, TimeSpan limit)
    {
        TimeSpan waited = TimeSpan.Zero;
        while (!condition())
        {
            if (waited >= limit) { return false; }
            platform.Sleep(PollInterval);
            waited += PollInterval;
        }
        return true;
    }

    /// <summary>
    /// Every driver change goes through here. If one does not return, or this process ends during it, the mark
    /// keeps every later run from making another one before Windows restarts.
    /// </summary>
    private GpuParkInstallResult Change(Func<GpuParkInstallResult> call)
    {
        platform.BeginDriverCall();
        GpuParkInstallResult result = GpuParkInstallResult.Failed;
        try { result = call(); }
        finally
        {
            if (result != GpuParkInstallResult.TimedOut) { platform.EndDriverCall(); }
        }
        return result == GpuParkInstallResult.TimedOut
            ? throw new GpuParkStuckException("Windows did not finish a driver change in time.") : result;
    }

    private void Save(GpuParkPhase phase, IReadOnlyList<GpuParkDevice> devices)
    {
        if (!recordsUsable) { return; }
        store.SaveJournal(phase, devices, platform.UtcNow);
        Trace.TraceInformation("GPU park: {0}.", phase);
    }

    private GpuParkOutcome Unchanged(GpuParkOutcome outcome)
    {
        // In this order: a task without a record removes itself, but nothing would act on a record without a task.
        if (recordsUsable) { store.DeleteJournal(); }
        try { platform.DeleteRestoreTask(); }
        catch (Exception exception) when (exception is not OutOfMemoryException)
        {
            Trace.TraceWarning("The restore task stays until the next restart: {0}", exception);
        }
        return outcome;
    }

    /// <summary>Keeps the record and the restore task, so the next start tries again.</summary>
    private GpuParkOutcome Leave(GpuParkPhase phase, IReadOnlyList<GpuParkDevice> devices, GpuParkOutcome outcome)
    {
        try
        {
            Save(phase, devices);
            platform.RegisterRestoreTask(GpuParkRestoreTrigger.Unfinished);
        }
        catch (Exception exception) when (exception is not OutOfMemoryException)
        {
            Trace.TraceError("GPU park could not record its state: {0}", exception);
        }
        return outcome;
    }
}

internal sealed class GpuParkStuckException(string message) : Exception(message);
