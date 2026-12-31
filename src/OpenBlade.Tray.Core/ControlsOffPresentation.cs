using OpenBlade.Contracts;

namespace OpenBlade.Tray;

internal static class ControlsOffPresentation
{
    // What is off, why, and what the laptop's owner can do. A restart is
    // suggested only where the next start can find the cause gone.
    public static string Message(ControlsOffReason reason) => reason switch
    {
        ControlsOffReason.None => string.Empty,
        ControlsOffReason.SessionInterrupted => TrayText.Get(
            "Laptop controls are off because OpenBlade didn’t shut down properly earlier. Restarting won’t turn them back on. In About, select Export diagnostics, then Report a problem and attach the file."),
        ControlsOffReason.SessionRecordUnreadable => TrayText.Get(
            "Laptop controls are off because OpenBlade couldn’t read its record of earlier changes. Restart the laptop. If controls stay off, open About and select Export diagnostics, then Report a problem and attach the file."),
        ControlsOffReason.SessionRecordFull => TrayText.Get(
            "Laptop controls are off because OpenBlade’s record of earlier sessions is full. Restarting won’t turn them back on. In About, select Export diagnostics, then Report a problem and attach the file."),
        ControlsOffReason.ChangeUnconfirmed => TrayText.Get(
            "Laptop controls are off because OpenBlade couldn’t confirm an earlier change. Restarting won’t turn them back on. In About, select Export diagnostics, then Report a problem and attach the file."),
        ControlsOffReason.FansNotReturned => TrayText.Get(
            "Laptop controls are off because OpenBlade closed without returning the fans to automatic control. Restarting won’t turn them back on. In About, select Export diagnostics, then Report a problem and attach the file."),
        ControlsOffReason.LaptopReadUnavailable => TrayText.Get(
            "Laptop controls are off because OpenBlade couldn’t read the laptop’s settings. Restart the laptop. If controls stay off, open About and select Export diagnostics, then Report a problem and attach the file."),
        ControlsOffReason.SavedSettingsUnreadable => TrayText.Get(
            "Laptop controls are off because OpenBlade couldn’t read or save your settings. Restart the laptop. If controls stay off, open About and select Export diagnostics, then Report a problem and attach the file."),
        ControlsOffReason.InstallationUnverified => TrayText.Get(
            "Laptop controls are off because OpenBlade could no longer verify its installed files. Restart the laptop. If controls stay off, repair the installation."),
        ControlsOffReason.ChangeNotRecorded => TrayText.Get(
            "Laptop controls are off because OpenBlade couldn’t save its record of a change. Restart the laptop. If controls stay off, open About and select Export diagnostics, then Report a problem and attach the file."),
        ControlsOffReason.ChangesNotSupported => TrayText.Get(
            "Laptop controls are off because this version of OpenBlade can show this laptop’s settings but can’t change them yet. Restarting won’t turn them on."),
        ControlsOffReason.TakeoverRefused => TrayText.Get(
            "Laptop controls are off because OpenBlade couldn’t confirm the records that another version of OpenBlade left on this computer. Restarting won’t turn them back on. Install the newest version of OpenBlade. If controls stay off, open About and select Export diagnostics, then Report a problem and attach the file."),
        ControlsOffReason.TakeoverRecordsUnavailable => TrayText.Get(
            "Laptop controls are off because OpenBlade couldn’t check its records on this computer. Restart the laptop. If controls stay off, open About and select Export diagnostics, then Report a problem and attach the file."),
        ControlsOffReason.RecordsSetAside => TrayText.Get(
            "Laptop controls are off because Setup moved OpenBlade’s damaged records to a separate folder. Nothing was deleted, but OpenBlade doesn’t know how the fans and other settings were left. On the Dashboard, check the fans first, then select Apply my settings."),
        _ => throw new ArgumentOutOfRangeException(nameof(reason), reason, null),
    };
}

public sealed partial class MainViewModel
{
    public bool HasControlsOffMessage => ControlsOffMessage.Length > 0;

    // Check current state cannot turn the controls back on, so a reason hides it.
    // The exceptions are a laptop that the service only reads, where nothing is wrong,
    // and data that was set aside, where the user has to see the fans: there the check
    // still reads the laptop again.
    private bool ControlsOffHidesStateCheck => HasControlsOffMessage
        && latestStatus?.ControlsOffReason
            is not (ControlsOffReason.ChangesNotSupported or ControlsOffReason.RecordsSetAside);

    // Every page that offers a laptop control shows this text, by itself or through
    // that page's own unavailable message. It stays while a reading is repeated.
    public string ControlsOffMessage => IsConnected && latestStatus is { } status
        ? ControlsOffPresentation.Message(EffectiveControlsOffReason(status))
        : string.Empty;

    // A service that did not take over the laptop has not read anyone's saved
    // settings either. What it sends are the defaults, and a file of them would
    // replace the user's own profiles when it is imported later.
    public bool CanExportProfiles => latestStatus?.ControlsOffReason
        is not (ControlsOffReason.TakeoverRefused or ControlsOffReason.TakeoverRecordsUnavailable);

    // The typed member alone decides. Message carries the same reasons as English text
    // for logs and must not be interpreted.
    private ControlsOffReason EffectiveControlsOffReason(ServiceStatusSnapshot status) =>
        status is { WritesBlocked: true, ControlAccess: SessionControlAccess.Active }
            and not { DeviceVerified: false, UnsupportedLaptop: true }
            ? status.ControlsOffReason
            : ControlsOffReason.None;

    private void NotifyControlsOffPresentation()
    {
        NotifyComputed(nameof(ControlsOffMessage), ControlsOffMessage);
        NotifyComputed(nameof(HasControlsOffMessage), HasControlsOffMessage);
        NotifyComputed(nameof(CanExportProfiles), CanExportProfiles);
        NotifySetAsidePresentation();
    }
}
