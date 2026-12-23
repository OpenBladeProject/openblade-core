using OpenBlade.Contracts;

namespace OpenBlade.Tray;

// Why the service keeps every laptop control off for as long as it runs, where no
// typed status member says so. The native service has such reasons; the managed
// service has none. The status carries them only as English text in Message, which
// must not be interpreted, so each value waits for a typed status member.
internal enum ControlsOffReason
{
    None,
    SessionInterrupted,
    SessionRecordUnreadable,
    SessionRecordFull,
    ChangeUnconfirmed,
    FansNotReturned,
    LaptopReadUnavailable,
    SavedSettingsUnreadable,
}

internal static class ControlsOffPresentation
{
    // What is off, why, and what the laptop's owner can do. A restart helps only
    // where the reason can be a read that failed for a moment.
    public static string Message(ControlsOffReason reason) => reason switch
    {
        ControlsOffReason.None => string.Empty,
        ControlsOffReason.SessionInterrupted => TrayText.Get(
            "Laptop controls are off because OpenBlade didn’t shut down properly earlier. Restarting won’t turn them back on. In About, select Export diagnostics, then Report a problem."),
        ControlsOffReason.SessionRecordUnreadable => TrayText.Get(
            "Laptop controls are off because OpenBlade couldn’t read its record of earlier changes. Restart the laptop. If controls stay off, open About and select Export diagnostics, then Report a problem."),
        ControlsOffReason.SessionRecordFull => TrayText.Get(
            "Laptop controls are off because OpenBlade’s record of earlier sessions is full. Restarting won’t turn them back on. In About, select Export diagnostics, then Report a problem."),
        ControlsOffReason.ChangeUnconfirmed => TrayText.Get(
            "Laptop controls are off because OpenBlade couldn’t confirm an earlier change. Restarting won’t turn them back on. In About, select Export diagnostics, then Report a problem."),
        ControlsOffReason.FansNotReturned => TrayText.Get(
            "Laptop controls are off because OpenBlade closed without returning the fans to automatic control. Restarting won’t turn them back on. In About, select Export diagnostics, then Report a problem."),
        ControlsOffReason.LaptopReadUnavailable => TrayText.Get(
            "Laptop controls are off because OpenBlade couldn’t start reading the laptop’s settings. Restart the laptop. If controls stay off, open About and select Export diagnostics, then Report a problem."),
        ControlsOffReason.SavedSettingsUnreadable => TrayText.Get(
            "Laptop controls are off because OpenBlade couldn’t read your saved settings. Restart the laptop. If controls stay off, open About and select Export diagnostics, then Report a problem."),
        _ => throw new ArgumentOutOfRangeException(nameof(reason), reason, null),
    };
}

public sealed partial class MainViewModel
{
    // The one place that reads the reason from a status. No status member carries it
    // yet, so no service reports one.
    internal Func<ServiceStatusSnapshot, ControlsOffReason> ReadControlsOffReason { get; set; } =
        static _ => ControlsOffReason.None;

    public bool HasControlsOffMessage => ControlsOffMessage.Length > 0;

    // Every page that offers a laptop control shows this text, by itself or through
    // that page's own unavailable message. It stays while a reading is repeated.
    public string ControlsOffMessage => IsConnected && latestStatus is { } status
        ? ControlsOffPresentation.Message(EffectiveControlsOffReason(status))
        : string.Empty;

    private ControlsOffReason EffectiveControlsOffReason(ServiceStatusSnapshot status) =>
        status is { WritesBlocked: true, ControlAccess: SessionControlAccess.Active }
            and not { DeviceVerified: false, UnsupportedLaptop: true }
            ? ReadControlsOffReason(status)
            : ControlsOffReason.None;

    private void NotifyControlsOffPresentation()
    {
        NotifyComputed(nameof(ControlsOffMessage), ControlsOffMessage);
        NotifyComputed(nameof(HasControlsOffMessage), HasControlsOffMessage);
    }
}
