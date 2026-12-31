using System.Windows.Input;
using OpenBlade.Contracts;

namespace OpenBlade.Tray;

// The two actions of ControlsOffReason.RecordsSetAside: check the fans, then apply
// the saved settings. The Dashboard shows them inside its controls-off notice.
//
// The service decides about both by itself. Here a click sends one request, and
// nothing sends it again: after a doubtful answer the user looks and decides, and
// the service reads the laptop before it changes anything.
public sealed partial class MainViewModel
{
    private enum SetAsideAction
    {
        Fans,
        Apply,
    }

    // One for both, so that neither starts while the other runs.
    private SetAsideAction? runningSetAsideAction;

    public bool ShowSetAsideActions => IsConnected && latestStatus is { } status
        && EffectiveControlsOffReason(status) == ControlsOffReason.RecordsSetAside;

    // Fans that firmware runs already need no command.
    public bool ShowSetAsideFansAction => ShowSetAsideActions
        && latestStatus?.ConfirmedState?.Fans != FanMode.Automatic;

    // Each button has its own progress ring.
    public bool IsSetAsideFansActionInProgress => runningSetAsideAction == SetAsideAction.Fans;

    public bool IsSetAsideApplyInProgress => runningSetAsideAction == SetAsideAction.Apply;

    public ICommand SetAsideFansToAutomaticCommand { get; }

    public ICommand ApplySettingsAfterSetAsideCommand { get; }

    public string SetAsideFansText => !ShowSetAsideActions
        ? string.Empty
        : latestStatus?.ConfirmedState?.Fans switch
        {
            null => TrayText.Get("OpenBlade can’t read the fans. Save your work and shut down if the laptop gets hot."),
            FanMode.Automatic => TrayText.Get("The fans are set to Automatic."),
            _ => string.Join('\n', new[]
            {
                TrayText.Get("The fans are set to a manual speed. OpenBlade doesn’t know who set it."),
                SetAsideFanSpeeds(),
            }.Where(line => line.Length > 0)),
        };

    // What Apply my settings changes, by the service's own rule. Nothing may be left
    // that has one value to name, and then the list and its heading are not shown.
    public bool ShowSetAsideSettings => SetAsideSettingsText.Length > 0;

    public string SetAsideSettingsText => ShowSetAsideActions && latestStatus is { } status
        ? string.Join('\n', SetAsideSettings(status).Select(
            setting => $"{setting.Label}: {setting.Value}"))
        : string.Empty;

    public bool ShowSetAsideHyperBoost => ShowSetAsideActions
        && latestStatus?.ConfirmedState?.HyperBoostActive == true;

    public string SetAsideHyperBoostText =>
        TrayText.Get("HyperBoost is on. Applying your settings won’t change the performance mode or the fans. To turn HyperBoost off afterwards, choose another performance mode on the Laptop page.");

    private bool CanUseSetAsideActions => ShowSetAsideActions && runningSetAsideAction is null;

    private string SetAsideFanSpeeds() => string.Join(" · ", new[]
    {
        (Label: TrayText.Get("Fan 1"), Rpm: LiveReadings?.Fan1Rpm),
        (Label: TrayText.Get("Fan 2"), Rpm: LiveReadings?.Fan2Rpm),
    }.Where(fan => fan.Rpm is not null).Select(fan => FormatFanRpm(fan.Label, fan.Rpm)));

    private static IEnumerable<(string Label, string Value)> SetAsideSettings(ServiceStatusSnapshot status)
    {
        DesiredDeviceState desired = status.DesiredState;
        if (SavedSettingsScope.Changes(status, DeviceSubsystem.Performance))
        {
            // As on the Dashboard: "Power mode" could be read as the one of Windows.
            yield return (TrayText.Get("Laptop performance"), ProfilePresentationFactory.FormatPerformance(
                desired.Performance.Value, desired.CustomPerformance, status.ActivePowerSource));
            // Saved offsets are applied with the performance mode, where this laptop has them.
            if (desired.GpuClockTuning is { Enabled: true } tuning
                && status.Capabilities?.GpuOverclock is { Access: DeviceFeatureAccess.ReadWrite })
            {
                yield return (TrayText.Get("GPU tuning"), ProfilePresentationFactory.FormatGpuClockOffsets(tuning));
            }
        }
        if (SavedSettingsScope.Changes(status, DeviceSubsystem.Fans))
        {
            yield return (SubsystemLabel(DeviceSubsystem.Fans),
                ProfilePresentationFactory.FormatFanControl(desired.Fans.Value, desired.FanControl));
        }
        if (SavedSettingsScope.Changes(status, DeviceSubsystem.Battery))
        {
            yield return (SubsystemLabel(DeviceSubsystem.Battery), desired.Battery.ProtectionEnabled
                ? TrayText.Format("{0}%", desired.Battery.ConfiguredPolicy.ChargeLimitPercent)
                : TrayText.Get("Off"));
        }
        // Independent zones have no single effect to name.
        if (SavedSettingsScope.Changes(status, DeviceSubsystem.Lighting)
            && status.Capabilities is { SupportsIndependentLightingControls: false })
        {
            yield return (SubsystemLabel(DeviceSubsystem.Lighting),
                LightingPresentation.LightingEffectLabel(desired.Lighting.Value.Effect));
        }
    }

    private Task SetAsideFansToAutomaticAsync(CancellationToken token) => RunSetAsideActionAsync(
        SetAsideAction.Fans,
        cancellationToken => serviceClient.SetFanOverrideAsync(
            new ManualOverride<FanMode>(FanMode.Automatic, OverrideLifetime.UntilPowerSourceChange),
            cancellationToken),
        reason => TrayText.Format(
            "OpenBlade doesn’t know whether the fans were changed. Check the fans before you try again. Details: {0}",
            reason),
        static _ => string.Empty,
        token);

    private Task ApplySettingsAfterSetAsideAsync(CancellationToken token) => RunSetAsideActionAsync(
        SetAsideAction.Apply,
        serviceClient.ApplySettingsAfterSetAsideAsync,
        reason => TrayText.Format(
            "OpenBlade doesn’t know whether your settings were applied. Check your settings before you try again. Details: {0}",
            reason),
        // The answer names HyperBoost as the cause. The notice that said how to turn
        // it off may be gone, because the attempt ends the state either way.
        result => result.Status == ControlOperationStatus.Failed && HyperBoostActive
            ? $" {TrayText.Get("To turn HyperBoost off, choose another performance mode on the Laptop page.")}"
            : string.Empty,
        token);

    private async Task RunSetAsideActionAsync(
        SetAsideAction action,
        Func<CancellationToken, Task<ControlOperationResult>> send,
        Func<string, string> describeLostAnswer,
        Func<ControlOperationResult, string> adviseAfter,
        CancellationToken token)
    {
        if (!CanUseSetAsideActions)
        {
            return;
        }

        SetRunningSetAsideAction(action);
        try
        {
            await RunOperationAsync(
                async cancellationToken =>
                {
                    try
                    {
                        return await send(cancellationToken);
                    }
                    catch (Exception exception) when (!cancellationToken.IsCancellationRequested)
                    {
                        // The request may have reached the laptop.
                        DiagnosticTrace.TraceException("OpenBlade.Tray.MainViewModel", "SetAsideAction", exception);
                        return new ControlOperationResult(
                            ControlOperationStatus.Failed, describeLostAnswer(exception.Message));
                    }
                },
                token,
                // Nothing was saved for later, so the shared texts for a refused or
                // failed change would be wrong. The answer itself is shown.
                onCompleted: result => OperationFeedbackMessage =
                    result.Status is ControlOperationStatus.Applied or ControlOperationStatus.Stored
                        ? string.Empty
                        : result.Message + adviseAfter(result));
        }
        finally
        {
            SetRunningSetAsideAction(null);
        }
    }

    private void SetRunningSetAsideAction(SetAsideAction? action)
    {
        runningSetAsideAction = action;
        Notify(nameof(IsSetAsideFansActionInProgress));
        Notify(nameof(IsSetAsideApplyInProgress));
        NotifyCommands();
    }

    private void NotifySetAsidePresentation()
    {
        NotifyComputed(nameof(ShowSetAsideActions), ShowSetAsideActions);
        NotifyComputed(nameof(ShowSetAsideFansAction), ShowSetAsideFansAction);
        NotifyComputed(nameof(SetAsideFansText), SetAsideFansText);
        NotifyComputed(nameof(SetAsideSettingsText), SetAsideSettingsText);
        NotifyComputed(nameof(ShowSetAsideSettings), ShowSetAsideSettings);
        NotifyComputed(nameof(ShowSetAsideHyperBoost), ShowSetAsideHyperBoost);
    }
}
