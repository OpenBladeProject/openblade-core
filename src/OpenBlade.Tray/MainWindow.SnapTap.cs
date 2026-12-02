using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace OpenBlade.Tray;

public sealed partial class MainWindow
{
    private bool snapTapEnabled;
    private bool snapTapDriverInstalling;
    private RazerDriverInstallOutcome? snapTapDriverInstallOutcome;
    private SnapTapRuntimeState localizationSnapshotSnapTapState = SnapTapRuntimeState.Off;
    private bool localizationSnapshotSnapTapExperimental;

    internal void ShowLocalizationSnapshotSnapTap(bool showFailure = false, bool showEnabled = false, bool showDriverMissing = false, string? driverSetupState = null)
    {
        if (localizationSnapshotMode)
        {
            localizationSnapshotSnapTapState = showDriverMissing
                ? SnapTapRuntimeState.DriverMissing
                : showFailure ? SnapTapRuntimeState.Failed
                : showEnabled ? SnapTapRuntimeState.Armed : SnapTapRuntimeState.Off;
            snapTapDriverInstalling = driverSetupState == "installing";
            localizationSnapshotSnapTapState = driverSetupState switch
            {
                "manual" => SnapTapRuntimeState.ManualDriverSetupRequired,
                "unsupported" => SnapTapRuntimeState.UnsupportedModel,
                "runtime-unavailable" => SnapTapRuntimeState.Unavailable,
                _ => localizationSnapshotSnapTapState,
            };
            localizationSnapshotSnapTapExperimental = driverSetupState == "experimental";
            snapTapDriverInstallOutcome = driverSetupState switch
            {
                "installed" => RazerDriverInstallOutcome.Installed,
                "unavailable" => RazerDriverInstallOutcome.Unavailable,
                "windows-update-unavailable" => RazerDriverInstallOutcome.WindowsUpdateUnavailable,
                "windows-update-refused" => RazerDriverInstallOutcome.WindowsUpdateRefused,
                "restart" => RazerDriverInstallOutcome.RestartRequired,
                "failed" => RazerDriverInstallOutcome.RecoveryRequired,
                _ => null,
            };
            // Set the backing state first so the preview toggle cannot queue a preference save.
            snapTapEnabled = showFailure || showEnabled || showDriverMissing;
#if OPENBLADE_DEVELOPER_HARNESS
            SetLocalizationSnapshotKeyboardBackends();
#endif
            SnapTapToggle.IsOn = snapTapEnabled;
            RefreshSnapTapStatus();
#if OPENBLADE_DEVELOPER_HARNESS
            BringLocalizationSnapshotSectionIntoView(KeyboardSection);
#else
            KeyboardSection.StartBringIntoView(new BringIntoViewOptions
            {
                AnimationDesired = false,
                VerticalAlignmentRatio = 0,
            });
#endif
        }
    }

    internal Flyout GetLocalizationSnapshotSnapTapInformation()
    {
        if (!localizationSnapshotMode || SnapTapInfoButton.Flyout is not Flyout flyout)
        {
            throw new InvalidOperationException("SnapTap information preview requires snapshot mode.");
        }

        return flyout;
    }

    private void OnSnapTapToggled(object sender, RoutedEventArgs args)
    {
        if (sender is not ToggleSwitch toggle
            || Volatile.Read(ref disposed) != 0
            || toggle.IsOn == snapTapEnabled)
        {
            return;
        }

        snapTapEnabled = toggle.IsOn;
        snapTapDriverInstallOutcome = null;
        QueuePreferenceSave();
        RefreshSnapTapStatus();
    }

    private async void OnInstallSnapTapDriver(object sender, RoutedEventArgs args) =>
        await RunHandlerAsync(InstallSnapTapDriverAsync, nameof(OnInstallSnapTapDriver));

    private async Task InstallSnapTapDriverAsync()
    {
        if (localizationSnapshotMode || Volatile.Read(ref disposed) != 0 || snapTapDriverInstalling
            || !CanInstallSelectedKeyboardDriver())
        {
            return;
        }
        snapTapDriverInstalling = true;
        snapTapDriverInstallOutcome = null;
        RefreshSnapTapStatus();
        try
        {
            snapTapDriverInstallOutcome = await new RazerDriverInstallLauncher().RequestAsync(
                Environment.ProcessPath!, CancellationToken.None);
        }
        finally
        {
            snapTapDriverInstalling = false;
            if (Volatile.Read(ref disposed) == 0)
            {
                RefreshSnapTapStatus();
            }
        }
    }

    private void RefreshSnapTapStatus()
    {
        SnapTapRuntimeStatus? status = localizationSnapshotMode
            ? new SnapTapRuntimeStatus(localizationSnapshotSnapTapState, DateTimeOffset.UnixEpoch,
                ExperimentalDriver: localizationSnapshotSnapTapExperimental)
            : SelectedBackendStatus(SnapTapStatusStore.Read(), snapTapBackend);
        SnapTapStatusText.Text = snapTapBackend == KeyboardInputBackend.Unknown
            ? LocalizedResources.Get("KeyboardBackend_Unknown", "Choose an input method to resume.")
            : snapTapDriverInstalling && snapTapBackend == KeyboardInputBackend.RazerDriver
            ? LocalizedResources.Get("SnapTap_Driver_Installing", "Installing driver…")
            : snapTapDriverInstallOutcome is { } outcome && snapTapBackend == KeyboardInputBackend.RazerDriver ? DriverSetupResultText(outcome)
            : status?.State switch
            {
                SnapTapRuntimeState.DriverMissing => LocalizedResources.Get(
                    "SnapTap_Status_DriverMissing", "SnapTap needs the Razer keyboard driver."),
                SnapTapRuntimeState.UnsupportedModel => LocalizedResources.Get(
                    "SnapTap_Status_UnsupportedModel", "SnapTap driver support has not been established for this laptop."),
                SnapTapRuntimeState.ManualDriverSetupRequired => LocalizedResources.Get(
                    "SnapTap_Status_ManualDriverSetup", "Install this laptop’s Razer keyboard driver through Synapse, then turn SnapTap off and on."),
                SnapTapRuntimeState.RecoveryRequired when status.WaitsForDriverRelease => LocalizedResources.Get(
                    "KeyboardBackend_DriverStillOwns", "Razer driver is still holding these keys. Switch to Razer driver, then back to Windows hook. If this keeps appearing, restart Windows."),
                SnapTapRuntimeState.RecoveryRequired => LocalizedResources.Get(
                    "SnapTap_Status_RecoveryRequired", "Turn SnapTap off and on to retry. If this keeps appearing, restart Windows."),
                SnapTapRuntimeState.Unavailable when snapTapBackend == KeyboardInputBackend.RazerDriver => LocalizedResources.Get(
                    "SnapTap_Status_DriverUnavailable", "The supported Razer keyboard driver is unavailable."),
                SnapTapRuntimeState.Unavailable => LocalizedResources.Get(
                    "KeyboardBackend_Paused", "Input handling is paused. Export diagnostics for details."),
                SnapTapRuntimeState.Starting => LocalizedResources.Get(
                    "SnapTap_Status_Starting", "Starting…"),
                SnapTapRuntimeState.WaitingForFunctionKey => LocalizedResources.Get(
                    "KeyboardBackend_PrimeFn", "Press Fn once to activate multimedia keys."),
                SnapTapRuntimeState.WaitingForRelease => LocalizedResources.Get(
                    "SnapTap_Status_WaitingForRelease", "Release keys and mouse buttons to activate."),
                SnapTapRuntimeState.Armed or SnapTapRuntimeState.Active when status.Backend == KeyboardInputBackend.RazerDriver && status.ExperimentalDriver => LocalizedResources.Get(
                    "SnapTap_Status_Experimental", "Experimental driver support"),
                SnapTapRuntimeState.Armed or SnapTapRuntimeState.Active => string.Empty,
                SnapTapRuntimeState.Paused => LocalizedResources.Get(
                    "SnapTap_Status_Paused", "Paused — input handling is unavailable."),
                SnapTapRuntimeState.Failed => LocalizedResources.Get(
                    "SnapTap_Status_Failed", "Paused after an input error. Release A and D, then turn SnapTap off and on."),
                SnapTapRuntimeState.Off when !snapTapEnabled => string.Empty,
                _ when snapTapEnabled => LocalizedResources.Get(
                    "SnapTap_Status_Unavailable", "Waiting for the input helper…"),
                _ => string.Empty,
            };
        SnapTapDriverActions.Visibility = snapTapEnabled && snapTapBackend == KeyboardInputBackend.RazerDriver && CanOfferSnapTapDriverSetup(status?.State)
            && snapTapDriverInstallOutcome != RazerDriverInstallOutcome.Installed
            ? Visibility.Visible
            : Visibility.Collapsed;
        SnapTapToggle.IsEnabled = !snapTapDriverInstalling;
        SnapTapInstallDriverButton.IsEnabled = !snapTapDriverInstalling;
        SnapTapInstallDriverButton.Visibility = snapTapDriverInstallOutcome is
            RazerDriverInstallOutcome.Installed or RazerDriverInstallOutcome.RestartRequired
                or RazerDriverInstallOutcome.RecoveryRequired
            ? Visibility.Collapsed
            : Visibility.Visible;
        SnapTapStatusText.Visibility = string.IsNullOrEmpty(SnapTapStatusText.Text)
            ? Visibility.Collapsed
            : Visibility.Visible;
        RefreshKeyboardBackendStatus();
    }

    private static string DriverSetupResultText(RazerDriverInstallOutcome outcome) => outcome switch
    {
        RazerDriverInstallOutcome.Installed => LocalizedResources.Get(
            "SnapTap_Driver_Installed", "Driver installed. Turn SnapTap off and on."),
        RazerDriverInstallOutcome.RestartRequired => LocalizedResources.Get(
            "SnapTap_Driver_Restart", "Restart Windows, then follow the setup guide."),
        RazerDriverInstallOutcome.Canceled => LocalizedResources.Get(
            "SnapTap_Driver_Canceled", "Driver setup canceled."),
        RazerDriverInstallOutcome.AcPowerRequired => LocalizedResources.Get(
            "SnapTap_Driver_AcPower", "Connect AC power to install the driver."),
        RazerDriverInstallOutcome.RazerSoftwareRunning => LocalizedResources.Get(
            "SnapTap_Driver_CloseSynapse", "Close Razer Synapse, then try again."),
        RazerDriverInstallOutcome.WindowsUpdateUnavailable => LocalizedResources.Get(
            "SnapTap_Driver_WindowsUpdateUnavailable", "Windows Update is unavailable. Check Windows Update, then try again."),
        RazerDriverInstallOutcome.WindowsUpdateRefused => LocalizedResources.Get(
            "SnapTap_Driver_WindowsUpdateRefused", "The available driver could not be installed safely. Export diagnostics for help."),
        _ => LocalizedResources.Get(
            "SnapTap_Driver_Failed", "Driver setup couldn't finish. Open the setup guide."),
    };

    private static bool CanOfferSnapTapDriverSetup(SnapTapRuntimeState? state) => state is
        SnapTapRuntimeState.DriverMissing or SnapTapRuntimeState.Unavailable;

}
