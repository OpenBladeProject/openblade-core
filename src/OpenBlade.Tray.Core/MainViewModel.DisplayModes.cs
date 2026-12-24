using OpenBlade.Contracts;

namespace OpenBlade.Tray;

public sealed partial class MainViewModel
{
    // Read-only firmware values. They may be stored rather than running, so the text
    // never calls them active, and an unread value is unknown rather than a default.
    public bool ShowGpuMode => latestStatus?.Capabilities?.GpuModeAccess == DeviceFeatureAccess.ReadOnly;

    public bool HasGpuModeReading => latestStatus?.GpuMode is not null;

    public bool IsGpuModeUnknown => !HasGpuModeReading;

    public string GpuModeText => latestStatus?.GpuMode?.Mode switch
    {
        FirmwareGpuMode.NvidiaOptimus => TrayText.Get("NVIDIA Optimus"),
        FirmwareGpuMode.DedicatedGpuOnly => TrayText.Get("Dedicated GPU only"),
        FirmwareGpuMode.AdvancedOptimus => TrayText.Get("Advanced Optimus"),
        _ => TrayText.Get("Unknown"),
    };

    public string GpuModeDescription => latestStatus?.GpuMode switch
    {
        null => TrayText.Get("OpenBlade doesn’t have a reading for this setting."),
        // Only where the exact model's own Synapse page sends its owner there.
        { ChangesInNvidiaControlPanel: true } => TrayText.Get(
            "The mode your laptop reports. It can differ from the mode in use. Change it in NVIDIA Control Panel."),
        _ => ReadOnlyModeDescription,
    };

    public bool ShowNativePanelMode =>
        latestStatus?.Capabilities?.NativePanelModeAccess == DeviceFeatureAccess.ReadOnly;

    public bool HasNativePanelModeReading => latestStatus?.NativePanelMode is not null;

    public bool IsNativePanelModeUnknown => !HasNativePanelModeReading;

    public string NativePanelModeText => latestStatus?.NativePanelMode is { } mode
        ? TrayText.Format("{0} × {1}, {2} Hz", mode.WidthPixels, mode.HeightPixels, mode.RefreshRateHertz)
        : TrayText.Get("Unknown");

    public string NativePanelModeDescription => latestStatus?.NativePanelMode is null
        ? TrayText.Get("OpenBlade doesn’t have a reading for this setting.")
        : ReadOnlyModeDescription;

    public bool ShowDisplayModes => ShowGpuMode || ShowNativePanelMode;

    private static string ReadOnlyModeDescription => TrayText.Get(
        "The mode your laptop reports. It can differ from the mode in use. OpenBlade can’t change it.");

    private void NotifyDisplayModePresentation()
    {
        NotifyComputed(nameof(ShowDisplayModes), ShowDisplayModes);
        NotifyComputed(nameof(ShowGpuMode), ShowGpuMode);
        NotifyComputed(nameof(HasGpuModeReading), HasGpuModeReading);
        NotifyComputed(nameof(IsGpuModeUnknown), IsGpuModeUnknown);
        NotifyComputed(nameof(GpuModeText), GpuModeText);
        NotifyComputed(nameof(GpuModeDescription), GpuModeDescription);
        NotifyComputed(nameof(ShowNativePanelMode), ShowNativePanelMode);
        NotifyComputed(nameof(HasNativePanelModeReading), HasNativePanelModeReading);
        NotifyComputed(nameof(IsNativePanelModeUnknown), IsNativePanelModeUnknown);
        NotifyComputed(nameof(NativePanelModeText), NativePanelModeText);
        NotifyComputed(nameof(NativePanelModeDescription), NativePanelModeDescription);
    }
}
