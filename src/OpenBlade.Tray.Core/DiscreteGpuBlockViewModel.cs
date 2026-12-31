using System.ComponentModel;
using OpenBlade.Contracts;
using OpenBlade.Platform;

namespace OpenBlade.Tray;

public sealed record DiscreteGpuAllowedApp(string Name, string Path);

public sealed record DiscreteGpuMethodOption(DiscreteGpuMethod Value, string Label);

/// <summary>
/// Keeps the NVIDIA GPU from using power on battery. The service owns the setting and the block. The helper
/// parks the GPU and brings it back, and only when the user asks.
/// </summary>
public sealed class DiscreteGpuBlockViewModel : INotifyPropertyChanged
{
    private readonly IServiceClient client;
    private readonly IUiDispatcher dispatcher;
    private readonly CancellationToken lifetime;
    private readonly IGpuParkLauncher parkLauncher;
    private DiscreteGpuBlockStatus? status;
    private string? failure;
    private bool busy;
    // Separate from busy: a trial takes minutes, and the state must keep refreshing meanwhile.
    private GpuParkAction? parkAction;
    private string? parkResult;
    // A read that started before a change must not put the older settings back.
    private int changes;

    public DiscreteGpuBlockViewModel(
        IServiceClient client,
        IUiDispatcher dispatcher,
        CancellationToken lifetime = default,
        IGpuParkLauncher? parkLauncher = null)
    {
        this.client = client ?? throw new ArgumentNullException(nameof(client));
        this.dispatcher = dispatcher ?? throw new ArgumentNullException(nameof(dispatcher));
        this.lifetime = lifetime;
        this.parkLauncher = parkLauncher ?? new GpuParkLauncher();
        MethodOptions =
        [
            new(DiscreteGpuMethod.BlockApps, TrayText.Get("Block apps")),
            new(DiscreteGpuMethod.Park, TrayText.Get("Park the GPU")),
        ];
    }

    public event PropertyChangedEventHandler? PropertyChanged;

    // A saved setting stays reachable while the driver is missing, so it can still be turned off.
    public bool IsVisible => status is { } known
        && (known.Settings.Enabled || known.State != DiscreteGpuBlockState.Unavailable
            || UsesPark || NeedsGpuBack || parkAction is not null);

    public bool IsOn => status?.Settings.Enabled == true;
    public bool CanEdit => status is not null && !busy;

    public IReadOnlyList<DiscreteGpuMethodOption> MethodOptions { get; }
    public DiscreteGpuMethodOption SelectedMethod => MethodOptions[UsesPark ? 1 : 0];
    public bool ShowMethods => status is { } known && (known.Park != DiscreteGpuParkState.Unsupported || UsesPark);
    public bool CanChooseMethod => CanEdit && parkAction is null && !NeedsGpuBack;

    public bool UsesPark => status?.Settings.Method == DiscreteGpuMethod.Park;
    public bool UsesBlock => !UsesPark;
    /// <summary>The Park controls. They stay while the GPU is parked, whatever the chosen method is.</summary>
    public bool ShowPark => UsesPark || NeedsGpuBack;

    /// <summary>The NVIDIA driver is away, or was being changed when something stopped that.</summary>
    public bool NeedsGpuBack => status?.Park is DiscreteGpuParkState.Changing or DiscreteGpuParkState.Parked
        or DiscreteGpuParkState.RestartRequired or DiscreteGpuParkState.RecoveryRequired;

    public bool ShowTryPark => ShowPark && !NeedsGpuBack;
    public bool IsParkWorking => parkAction is not null;
    public bool CanTryPark => CanEdit && parkAction is null && UsesPark
        && status!.Park is DiscreteGpuParkState.TrialRequired or DiscreteGpuParkState.Ready;
    public bool CanPark => CanTryPark && status!.Park == DiscreteGpuParkState.Ready;
    public bool CanBringGpuBack => CanEdit && parkAction is null && NeedsGpuBack;

    public bool CanAddApp => CanEdit && AllowedApps.Count < DiscreteGpuBlockSettings.MaximumAllowedApps;

    public IReadOnlyList<DiscreteGpuAllowedApp> AllowedApps { get; private set; } = [];

    public string StatusText => failure ?? ParkProgressText() ?? parkResult ?? ParkStateText() ?? status?.State switch
    {
        DiscreteGpuBlockState.Unavailable => TrayText.Get("OpenBlade can't find an NVIDIA GPU that works with this setting."),
        DiscreteGpuBlockState.PluggedIn => TrayText.Get("Plugged in. Apps can use the NVIDIA GPU."),
        DiscreteGpuBlockState.WaitingForSleep => TrayText.Get(
            "Not active yet. If this stays, close the apps that use the NVIDIA GPU."),
        DiscreteGpuBlockState.Blocking => TrayText.Get(
            "The NVIDIA GPU is asleep. Apps you open use the built-in graphics."),
        DiscreteGpuBlockState.AllowedAppOpen => TrayText.Format(
            "Paused while {0} is open.", AppName(status.OpenAllowedApp!)),
        _ => TrayText.Get("Off"),
    };

    /// <summary>Reads the current state. Safe to call from a background loop.</summary>
    public async Task RefreshAsync(CancellationToken token)
    {
        int seen = Volatile.Read(ref changes);
        ControlOperationResult result = await client.ReadDiscreteGpuBlockAsync(token).ConfigureAwait(false);
        await dispatcher.InvokeAsync(() =>
        {
            if (busy || seen != changes || result.DiscreteGpuBlock is not { } current) { return; }
            ApplyStatus(current);
        }, token).ConfigureAwait(false);
    }

    public Task SetEnabledAsync(bool enabled) => ChangeAsync(settings => settings with { Enabled = enabled });

    public Task SetMethodAsync(DiscreteGpuMethod method)
    {
        parkResult = null;
        return ChangeAsync(settings => settings with { Method = method });
    }

    public Task TryParkAsync() => CanTryPark ? RunParkAsync(GpuParkAction.Trial) : Task.CompletedTask;

    public Task ParkAsync() => CanPark ? RunParkAsync(GpuParkAction.Park) : Task.CompletedTask;

    public Task BringGpuBackAsync() => CanBringGpuBack ? RunParkAsync(GpuParkAction.Restore) : Task.CompletedTask;

    // Awaits resume on the UI context: the finally block changes bound state.
    private async Task RunParkAsync(GpuParkAction action)
    {
        parkAction = action;
        parkResult = null;
        failure = null;
        Notify();
        GpuParkOutcome outcome = GpuParkOutcome.Unavailable;
        try
        {
            outcome = await parkLauncher.RunAsync(action);
            // The buttons depend on the new state, so read it before they come back.
            await RefreshAsync(lifetime);
        }
        catch (OperationCanceledException) when (lifetime.IsCancellationRequested)
        {
        }
        catch (Exception exception) when (exception is not OutOfMemoryException)
        {
            // The background read tries again. The helper's answer is still worth showing.
            DiagnosticTrace.TraceException(nameof(DiscreteGpuBlockViewModel), nameof(RunParkAsync), exception);
        }
        finally
        {
            parkAction = null;
            parkResult = ParkResultText(action, outcome);
            Notify();
        }
    }

    private string? ParkProgressText() => parkAction switch
    {
        GpuParkAction.Trial => TrayText.Get("Trying it. This takes about 6 minutes. Leave the laptop on battery and don't use it."),
        GpuParkAction.Park => TrayText.Get("Parking the NVIDIA GPU…"),
        GpuParkAction.Restore => TrayText.Get("Bringing the NVIDIA GPU back…"),
        _ => null,
    };

    private string? ParkStateText() => status?.Park switch
    {
        DiscreteGpuParkState.Changing => TrayText.Get("The NVIDIA driver is being changed…"),
        DiscreteGpuParkState.Parked => TrayText.Get("The NVIDIA GPU is parked. It stays off until you bring it back or restart Windows."),
        DiscreteGpuParkState.RestartRequired => TrayText.Get("Restart Windows to finish bringing the NVIDIA GPU back."),
        DiscreteGpuParkState.RecoveryRequired => TrayText.Get("The NVIDIA GPU is not back yet. Select Bring the GPU back, or restart Windows."),
        DiscreteGpuParkState.TrialRequired when UsesPark => TrayText.Get("Not parked. Try it first to see whether it saves power on this laptop."),
        DiscreteGpuParkState.Ready when UsesPark => TrayText.Get("Not parked. The NVIDIA GPU works as usual."),
        DiscreteGpuParkState.Unsupported when UsesPark => TrayText.Get("OpenBlade can't park the GPU on this laptop. Choose Block apps."),
        _ => null,
    };

    /// <summary>Null when the state itself says what happened.</summary>
    private string? ParkResultText(GpuParkAction action, GpuParkOutcome outcome) => outcome switch
    {
        GpuParkOutcome.Completed when action == GpuParkAction.Trial =>
            TrayText.Get("Parking saves power on this laptop. You can park the GPU now."),
        GpuParkOutcome.Completed or GpuParkOutcome.Canceled or GpuParkOutcome.AlreadyParked => null,
        GpuParkOutcome.RestartRequired or GpuParkOutcome.RecoveryRequired when NeedsGpuBack => null,
        GpuParkOutcome.AlreadyRunning => TrayText.Get("OpenBlade is already changing the NVIDIA driver. Wait until it has finished."),
        GpuParkOutcome.UnsupportedLaptop => TrayText.Get("OpenBlade can't park the GPU on this laptop. Choose Block apps."),
        GpuParkOutcome.GpuNotReady => TrayText.Get("The NVIDIA GPU isn't ready. Check that its driver works in Device Manager, then try again."),
        GpuParkOutcome.SmartAppControlOn => TrayText.Get("Smart App Control is on, so Windows won't load the driver that parks the GPU. Use Block apps instead."),
        GpuParkOutcome.WindowsJustStarted => TrayText.Get("Windows has just started. Try again in a few minutes."),
        GpuParkOutcome.PluggedIn => TrayText.Get("Unplug the charger, then try again."),
        GpuParkOutcome.BatteryLow => TrayText.Get("Charge the battery to at least 40%, unplug the charger, then try again."),
        GpuParkOutcome.DisplayConnected => TrayText.Get("A display uses the NVIDIA GPU. Disconnect it, then try again."),
        GpuParkOutcome.TrialRequired => TrayText.Get("Try it first. A new GPU or BIOS version needs a new trial."),
        GpuParkOutcome.DriverFilesInUse => TrayText.Get("The NVIDIA driver files are still in use. Try again in a minute."),
        GpuParkOutcome.MeasurementInterrupted => TrayText.Get("The trial was interrupted, and the NVIDIA GPU works as usual. Leave the laptop on battery and don't use it during the trial."),
        GpuParkOutcome.TrialNoSaving => TrayText.Get("Parking doesn't save power on this laptop. The NVIDIA GPU works as usual."),
        GpuParkOutcome.TrialUnclear => TrayText.Get("The trial couldn't tell whether parking saves power. Close other apps, then try again."),
        GpuParkOutcome.FailedAndRestored => TrayText.Get("The NVIDIA GPU couldn't be parked. It works as usual again."),
        _ => TrayText.Get("OpenBlade couldn't do this. Restart Windows, then try again."),
    };

    public Task AddAppAsync(string path)
    {
        string normalized;
        try
        {
            normalized = ApplicationProfileDefinition.NormalizeExecutablePath(path);
            if (normalized.Length > DiscreteGpuBlockSettings.MaximumAllowedAppPathLength)
            {
                throw new PathTooLongException();
            }
        }
        catch (Exception exception) when (exception is
            ArgumentException or NotSupportedException or PathTooLongException)
        {
            failure = TrayText.Get("This file can't be added. Choose a program file (.exe).");
            Notify();
            return Task.CompletedTask;
        }
        return ChangeAsync(settings => settings.AllowedApps.Contains(normalized, StringComparer.OrdinalIgnoreCase)
            ? settings
            : settings with { AllowedApps = [.. settings.AllowedApps, normalized] });
    }

    public Task RemoveAppAsync(string path) => ChangeAsync(settings => settings with
    {
        AllowedApps = [.. settings.AllowedApps.Where(
            app => !string.Equals(app, path, StringComparison.OrdinalIgnoreCase))],
    });

    // Awaits resume on the UI context: the finally block changes bound state.
    private async Task ChangeAsync(Func<DiscreteGpuBlockSettings, DiscreteGpuBlockSettings> edit)
    {
        if (busy || status is not { } current) { return; }
        DiscreteGpuBlockSettings requested = edit(current.Settings);
        if (requested == current.Settings) { return; }
        if (!DiscreteGpuBlockSettings.IsWellFormed(requested))
        {
            failure = TrayText.Get("The allowed app list is full. Remove an app first.");
            Notify();
            return;
        }
        busy = true;
        changes++;
        failure = null;
        Notify();
        DiscreteGpuBlockStatus shown = current;
        string? problem = TrayText.Get("The GPU setting could not be changed. Try again.");
        try
        {
            ControlOperationResult result = await client.SetDiscreteGpuBlockAsync(requested, lifetime);
            shown = result.DiscreteGpuBlock ?? current;
            if (result.Status == ControlOperationStatus.Applied) { problem = null; }
        }
        catch (OperationCanceledException) when (lifetime.IsCancellationRequested)
        {
            problem = null;
        }
        catch (Exception exception) when (exception is not OutOfMemoryException)
        {
            DiagnosticTrace.TraceException(nameof(DiscreteGpuBlockViewModel), nameof(ChangeAsync), exception);
        }
        finally
        {
            busy = false;
            // Also outdates a read that the service answered before this change.
            changes++;
            Show(shown, problem);
        }
    }

    /// <summary>Shows a status that was read elsewhere, without a request.</summary>
    /// <remarks>A problem stays visible until the next change attempt.</remarks>
    public void ApplyStatus(DiscreteGpuBlockStatus current) => Show(current, failure);

    private void Show(DiscreteGpuBlockStatus current, string? failure)
    {
        // Rebuilding an unchanged list would drop keyboard focus from its buttons on every read.
        if (status is null || !status.Settings.AllowedApps.SequenceEqual(current.Settings.AllowedApps))
        {
            AllowedApps = [.. current.Settings.AllowedApps.Select(
                path => new DiscreteGpuAllowedApp(AppName(path), path))];
        }
        // An older answer from the helper no longer fits once the GPU's state moves on.
        if (status?.Park != current.Park) { parkResult = null; }
        status = current;
        this.failure = failure;
        Notify();
    }

    private static string AppName(string path) => Path.GetFileNameWithoutExtension(path);

    private void Notify()
    {
        foreach (string name in (string[])[nameof(IsVisible), nameof(IsOn), nameof(CanEdit), nameof(CanAddApp),
            nameof(AllowedApps), nameof(StatusText), nameof(SelectedMethod), nameof(ShowMethods),
            nameof(CanChooseMethod), nameof(UsesPark), nameof(UsesBlock), nameof(ShowPark), nameof(NeedsGpuBack),
            nameof(ShowTryPark), nameof(IsParkWorking), nameof(CanTryPark), nameof(CanPark), nameof(CanBringGpuBack)])
        {
            PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
        }
    }
}
