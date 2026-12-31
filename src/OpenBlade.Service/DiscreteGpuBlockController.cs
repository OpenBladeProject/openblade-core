using Microsoft.Extensions.Logging;
using OpenBlade.Contracts;

namespace OpenBlade.Service;

public interface IDiscreteGpuBlockController
{
    Task<ControlOperationResult> ReadAsync(CancellationToken token);

    Task<ControlOperationResult> SetAsync(DiscreteGpuBlockSettings settings, CancellationToken token);
}

/// <summary>The Windows facts and the one action the block needs.</summary>
internal interface IDiscreteGpuBlockPlatform
{
    /// <summary>The driver files an app must load to open the NVIDIA GPU. Empty when there is no single GPU.</summary>
    IReadOnlyList<string> FindDriverFiles();

    FanStopGpuPowerState ReadGpuPower();

    bool IsOnBattery();

    string? FindRunningApp(IReadOnlyList<string> executablePaths);

    /// <summary>Denies the file to other programs until disposed. Null when it cannot be denied right now.</summary>
    IDisposable? TryHold(string path);

    IDisposable? WatchDisplayConnections(Action connected);

    DiscreteGpuParkState ReadPark();
}

/// <summary>
/// Keeps apps off the NVIDIA GPU on battery, so it can stay asleep. An app has to load NVIDIA's
/// user-mode driver before it can open the GPU. While the service holds those files for itself,
/// Windows reports the GPU as unsupported and the app uses the built-in graphics. Nothing on disk
/// changes, the GPU stays enabled, and Windows drops every hold if the service stops for any reason.
/// This sends no laptop command and never calls the NVIDIA driver, which would wake the GPU.
/// </summary>
internal sealed class DiscreteGpuBlockController : IDiscreteGpuBlockController
{
    // An allowed app must be seen before it picks its graphics, so its start is polled faster
    // than everything else. Only the process list is read that often.
    internal static readonly TimeSpan AllowedAppInterval = TimeSpan.FromMilliseconds(100);
    internal static readonly TimeSpan BatteryInterval = TimeSpan.FromSeconds(1);
    internal static readonly TimeSpan PluggedInInterval = TimeSpan.FromSeconds(2);
    internal static readonly TimeSpan UnavailableInterval = TimeSpan.FromSeconds(30);

    private readonly DiscreteGpuBlockStore store;
    private readonly IDiscreteGpuBlockPlatform platform;
    private readonly TimeProvider clock;
    private readonly ILogger<DiscreteGpuBlockController> logger;
    private readonly long started;
    private readonly SemaphoreSlim settingsGate = new(1, 1);
    private readonly SemaphoreSlim wake = new(0, 1);

    // Everything below is guarded by sync. Steps are short and never await.
    private readonly object sync = new();
    private readonly DiscreteGpuBlockPolicy policy = new();
    private readonly Dictionary<string, IDisposable> holds = new(StringComparer.OrdinalIgnoreCase);
    private IReadOnlyList<string>? driverFiles;
    private DiscreteGpuBlockSettings settings = DiscreteGpuBlockSettings.Default;
    private DiscreteGpuBlockState state = DiscreteGpuBlockState.Off;
    private string? openAllowedApp;
    private TimeSpan? nextPowerCheck;
    private bool loaded;
    private bool preserveNewerDocument;
    private bool running;

    public DiscreteGpuBlockController(DiscreteGpuBlockStore store, IDiscreteGpuBlockPlatform platform,
        TimeProvider clock, ILogger<DiscreteGpuBlockController> logger)
    {
        this.store = store ?? throw new ArgumentNullException(nameof(store));
        this.platform = platform ?? throw new ArgumentNullException(nameof(platform));
        this.clock = clock ?? throw new ArgumentNullException(nameof(clock));
        this.logger = logger ?? throw new ArgumentNullException(nameof(logger));
        started = clock.GetTimestamp();
    }

    private TimeSpan Now => clock.GetElapsedTime(started);

    public async Task<ControlOperationResult> ReadAsync(CancellationToken token)
    {
        await EnsureLoadedAsync(token).ConfigureAwait(false);
        return Result(ControlOperationStatus.Applied, "GPU block status read.");
    }

    public async Task<ControlOperationResult> SetAsync(DiscreteGpuBlockSettings requested, CancellationToken token)
    {
        if (!DiscreteGpuBlockSettings.IsWellFormed(requested))
        {
            return Result(ControlOperationStatus.Failed, "The GPU block settings are invalid.");
        }
        await EnsureLoadedAsync(token).ConfigureAwait(false);
        await settingsGate.WaitAsync(token).ConfigureAwait(false);
        try
        {
            if (requested.Method == DiscreteGpuMethod.Park && settings.Method != DiscreteGpuMethod.Park
                && ReadPark() == DiscreteGpuParkState.Unsupported)
            {
                return Result(ControlOperationStatus.Blocked, "The NVIDIA GPU of this laptop model cannot be parked.");
            }
            if (preserveNewerDocument)
            {
                return Result(ControlOperationStatus.Blocked,
                    "The saved GPU block settings come from a newer OpenBlade version and were left unchanged.");
            }
            try
            {
                await store.SaveAsync(requested, token).ConfigureAwait(false);
            }
            catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
            {
                logger.LogWarning(exception, "The GPU block settings could not be saved.");
                return Result(ControlOperationStatus.Failed, "The GPU block settings could not be saved.");
            }
            lock (sync)
            {
                settings = requested;
                nextPowerCheck = null;
                // Turning it off, or allowing an app that is already open, takes effect now.
                if (running) { _ = StepSafely(); }
            }
        }
        finally
        {
            settingsGate.Release();
        }
        Wake();
        return Result(ControlOperationStatus.Applied, "GPU block settings saved.");
    }

    internal async Task RunAsync(CancellationToken token)
    {
        try
        {
            await EnsureLoadedAsync(token).ConfigureAwait(false);
            using IDisposable? displays = WatchDisplays();
            lock (sync) { running = true; }
            while (true)
            {
                TimeSpan delay = Advance();
                using var waiting = CancellationTokenSource.CreateLinkedTokenSource(token);
                Task signal = wake.WaitAsync(waiting.Token);
                Task timer = Task.Delay(delay, clock, waiting.Token);
                await Task.WhenAny(signal, timer).ConfigureAwait(false);
                await waiting.CancelAsync().ConfigureAwait(false);
                await signal.ConfigureAwait(ConfigureAwaitOptions.SuppressThrowing);
                token.ThrowIfCancellationRequested();
            }
        }
        catch (OperationCanceledException) when (token.IsCancellationRequested)
        {
        }
        finally
        {
            lock (sync)
            {
                running = false;
                Release();
            }
        }
    }

    /// <summary>Brings the block in line with the current state and returns when to look again.</summary>
    internal TimeSpan Advance()
    {
        lock (sync) { return StepSafely(); }
    }

    private IDisposable? WatchDisplays()
    {
        try
        {
            return platform.WatchDisplayConnections(OnDisplayConnected);
        }
        catch (Exception exception) when (exception is not OutOfMemoryException)
        {
            // Without the notification an awake GPU still lifts the block, only later.
            logger.LogWarning(exception, "Display connections cannot be watched for the GPU block.");
            return null;
        }
    }

    internal void OnDisplayConnected()
    {
        // Let go at once. Windows is about to open the GPU if this display is wired to it.
        lock (sync)
        {
            policy.DisplayConnected(Now);
            nextPowerCheck = null;
            Release();
            if (state == DiscreteGpuBlockState.Blocking) { Enter(DiscreteGpuBlockState.WaitingForSleep); }
        }
        Wake();
    }

    private async Task EnsureLoadedAsync(CancellationToken token)
    {
        if (Volatile.Read(ref loaded)) { return; }
        await settingsGate.WaitAsync(token).ConfigureAwait(false);
        try
        {
            if (loaded) { return; }
            DiscreteGpuBlockSettings? saved = await store.LoadAsync(token).ConfigureAwait(false);
            preserveNewerDocument = saved is null;
            lock (sync) { settings = saved ?? DiscreteGpuBlockSettings.Default; }
            Volatile.Write(ref loaded, true);
        }
        finally
        {
            settingsGate.Release();
        }
    }

    private ControlOperationResult Result(ControlOperationStatus status, string message)
    {
        lock (sync)
        {
            DiscreteGpuBlockState shown = state;
            if (holds.Count == 0 && !HasDriverFiles())
            {
                shown = DiscreteGpuBlockState.Unavailable;
            }
            return new ControlOperationResult(status, message)
            {
                DiscreteGpuBlock = new DiscreteGpuBlockStatus(settings, shown)
                {
                    OpenAllowedApp = shown == DiscreteGpuBlockState.AllowedAppOpen ? openAllowedApp : null,
                    Park = ReadPark(),
                },
            };
        }
    }

    private DiscreteGpuParkState ReadPark()
    {
        try
        {
            return platform.ReadPark();
        }
        catch (Exception exception) when (exception is not OutOfMemoryException)
        {
            DiagnosticTrace.TraceException(nameof(DiscreteGpuBlockController), nameof(ReadPark), exception);
            return DiscreteGpuParkState.Unsupported;
        }
    }

    private bool HasDriverFiles()
    {
        try
        {
            return platform.FindDriverFiles().Count > 0;
        }
        catch (Exception exception) when (exception is not OutOfMemoryException)
        {
            DiagnosticTrace.TraceException(nameof(DiscreteGpuBlockController), nameof(HasDriverFiles), exception);
            return false;
        }
    }

    private TimeSpan StepSafely()
    {
        try
        {
            return Step();
        }
        catch (Exception exception) when (exception is not OutOfMemoryException)
        {
            // Never keep a hold that the current state no longer justifies.
            Release();
            policy.Reset();
            nextPowerCheck = null;
            openAllowedApp = null;
            Enter(settings.Enabled ? DiscreteGpuBlockState.WaitingForSleep : DiscreteGpuBlockState.Off);
            logger.LogWarning(exception, "The GPU block could not be updated and was lifted.");
            return UnavailableInterval;
        }
    }

    private TimeSpan Step()
    {
        if (!settings.Enabled || settings.Method != DiscreteGpuMethod.BlockApps)
        {
            return Lift(DiscreteGpuBlockState.Off, Timeout.InfiniteTimeSpan);
        }

        // An allowed app needs a fast answer while files are held, so look for one on every step
        // and leave the other readings at their own pace.
        TimeSpan now = Now;
        bool watchingApps = settings.AllowedApps.Count > 0 && holds.Count > 0;
        string? app = watchingApps ? platform.FindRunningApp(settings.AllowedApps) : null;
        if (watchingApps && app is null && nextPowerCheck is { } due && now < due)
        {
            return AllowedAppInterval;
        }
        nextPowerCheck = now + BatteryInterval;

        // Parking replaces the driver whose files these are. Its helper waits until they are free,
        // so this must come before anything that could hold them again.
        if (platform.ReadPark() is DiscreteGpuParkState.Changing or DiscreteGpuParkState.Parked
            or DiscreteGpuParkState.RestartRequired or DiscreteGpuParkState.RecoveryRequired)
        {
            return Lift(DiscreteGpuBlockState.Off, BatteryInterval);
        }
        if (!platform.IsOnBattery())
        {
            return Lift(DiscreteGpuBlockState.PluggedIn, PluggedInInterval);
        }
        if (!watchingApps && settings.AllowedApps.Count > 0)
        {
            app = platform.FindRunningApp(settings.AllowedApps);
        }
        if (app is not null)
        {
            openAllowedApp = settings.AllowedApps.First(
                allowed => string.Equals(allowed, app, StringComparison.OrdinalIgnoreCase));
            return Lift(DiscreteGpuBlockState.AllowedAppOpen, BatteryInterval);
        }
        if (!policy.ShouldBlock(now, platform.ReadGpuPower()))
        {
            Release();
            Enter(DiscreteGpuBlockState.WaitingForSleep);
            return BatteryInterval;
        }

        // Look the files up for each block: a driver update moves them.
        driverFiles ??= platform.FindDriverFiles();
        if (driverFiles.Count == 0)
        {
            return Lift(DiscreteGpuBlockState.Unavailable, UnavailableInterval);
        }
        foreach (string file in driverFiles)
        {
            // A file someone is reading at this moment is tried again on the next step.
            if (!holds.ContainsKey(file) && platform.TryHold(file) is { } hold) { holds.Add(file, hold); }
        }
        Enter(holds.Count == driverFiles.Count
            ? DiscreteGpuBlockState.Blocking
            : DiscreteGpuBlockState.WaitingForSleep);
        return NextInterval();
    }

    private TimeSpan NextInterval() =>
        settings.AllowedApps.Count > 0 && holds.Count > 0 ? AllowedAppInterval : BatteryInterval;

    private TimeSpan Lift(DiscreteGpuBlockState reason, TimeSpan delay)
    {
        Release();
        policy.Reset();
        Enter(reason);
        return delay;
    }

    private void Release()
    {
        foreach (IDisposable hold in holds.Values) { hold.Dispose(); }
        holds.Clear();
        driverFiles = null;
    }

    private void Enter(DiscreteGpuBlockState next)
    {
        if (next != DiscreteGpuBlockState.AllowedAppOpen) { openAllowedApp = null; }
        if (state == next) { return; }
        state = next;
        // No app path here: this reaches exported diagnostics.
        logger.LogInformation("NVIDIA GPU block: {State}.", next);
    }

    private void Wake()
    {
        try { wake.Release(); }
        catch (SemaphoreFullException) { } // A wake is already pending.
    }
}
