using System.ComponentModel;
using OpenBlade.Contracts;

namespace OpenBlade.Tray;

public sealed record DiscreteGpuAllowedApp(string Name, string Path);

/// <summary>Keeps apps off the NVIDIA GPU on battery. The service owns the setting and the block.</summary>
public sealed class DiscreteGpuBlockViewModel : INotifyPropertyChanged
{
    private readonly IServiceClient client;
    private readonly IUiDispatcher dispatcher;
    private readonly CancellationToken lifetime;
    private DiscreteGpuBlockStatus? status;
    private string? failure;
    private bool busy;
    // A read that started before a change must not put the older settings back.
    private int changes;

    public DiscreteGpuBlockViewModel(
        IServiceClient client,
        IUiDispatcher dispatcher,
        CancellationToken lifetime = default)
    {
        this.client = client ?? throw new ArgumentNullException(nameof(client));
        this.dispatcher = dispatcher ?? throw new ArgumentNullException(nameof(dispatcher));
        this.lifetime = lifetime;
    }

    public event PropertyChangedEventHandler? PropertyChanged;

    // A saved setting stays reachable while the driver is missing, so it can still be turned off.
    public bool IsVisible => status is { } known
        && (known.Settings.Enabled || known.State != DiscreteGpuBlockState.Unavailable);

    public bool IsOn => status?.Settings.Enabled == true;
    public bool CanEdit => status is not null && !busy;
    public bool CanAddApp => CanEdit && AllowedApps.Count < DiscreteGpuBlockSettings.MaximumAllowedApps;

    public IReadOnlyList<DiscreteGpuAllowedApp> AllowedApps { get; private set; } = [];

    public string StatusText => failure ?? status?.State switch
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
        status = current;
        this.failure = failure;
        Notify();
    }

    private static string AppName(string path) => Path.GetFileNameWithoutExtension(path);

    private void Notify()
    {
        foreach (string name in (string[])[nameof(IsVisible), nameof(IsOn), nameof(CanEdit), nameof(CanAddApp),
            nameof(AllowedApps), nameof(StatusText)])
        {
            PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(name));
        }
    }
}
