using System.ComponentModel;
using System.Runtime.CompilerServices;

namespace OpenBlade.Tray;

public enum ProfileSettingSection
{
    PowerAndCooling,
    Battery,
    KeyboardLighting,
    Display,
    LaptopBehavior,
}

/// <summary>One setting on the Profiles page, shown by both the wide and the compact layout.</summary>
public sealed class ProfileSettingRow(
    ProfileSettingSection section,
    string setting,
    string title,
    Func<ProfilePresentation, ProfileValuePresentation> read,
    string? compactTitle = null) : INotifyPropertyChanged
{
    public event PropertyChangedEventHandler? PropertyChanged;

    public ProfileSettingSection Section => section;

    public string Setting => setting;

    public string Title => title;

    /// <summary>The compact layout has no section headings, so some titles name their section.</summary>
    public string CompactTitle => compactTitle ?? title;

    public ProfileValuePresentation? PluggedIn { get; private set => Set(ref field, value, nameof(AccessibleName)); }

    public ProfileValuePresentation? UsbC { get; private set => Set(ref field, value, nameof(AccessibleName)); }

    public ProfileValuePresentation? Battery { get; private set => Set(ref field, value, nameof(AccessibleName)); }

    public ProfileValuePresentation? Selected { get; private set => Set(ref field, value, nameof(CompactAccessibleName)); }

    public bool IsVisible { get; private set => Set(ref field, value); } = true;

    public string AccessibleName => Describe(Title, PluggedIn, UsbC, Battery);

    public string CompactAccessibleName => Describe(CompactTitle, Selected);

    /// <summary>
    /// The rows in compact order. The wide layout shows each section's rows in this same order.
    /// </summary>
    internal static ProfileSettingRow[] CreateAll(MainViewModel viewModel) =>
    [
        new(ProfileSettingSection.PowerAndCooling, "PowerMode",
            LocalizedResources.Get("MainWindow_TextBlockLaptopPerformance2.Text", "Laptop performance"), profile => profile.PowerMode),
        new(ProfileSettingSection.PowerAndCooling, "WindowsPowerMode",
            LocalizedResources.Get("MainWindow_TextBlockWindowsPowerMode2.Text", "Windows power mode"), profile => profile.WindowsPowerMode),
        new(ProfileSettingSection.PowerAndCooling, "GpuTuning",
            LocalizedResources.Get("MainWindow_TextBlockGPUTuning2.Text", "GPU tuning"), profile => profile.GpuTuning),
        new(ProfileSettingSection.PowerAndCooling, "CoolingPad",
            LocalizedResources.Get("MainWindow_CoolingPadProfileComparisonTitle.Text", "Cooling pad"), profile => profile.CoolingPad),
        new(ProfileSettingSection.PowerAndCooling, "Fans",
            LocalizedResources.Get("MainWindow_TextBlockFans3.Text", "Fans"), profile => profile.Fans),
        new(ProfileSettingSection.Battery, "BatteryProtection",
            LocalizedResources.Get("MainWindow_TextBlockBatteryProtection2.Text", "Battery protection"), profile => profile.BatteryProtection),
        // The charge limit is one policy shared by every profile.
        new(ProfileSettingSection.Battery, "ChargeLimit",
            LocalizedResources.Get("MainWindow_TextBlockChargeLimit2.Text", "Charge limit"), _ => viewModel.BatteryPolicyPresentation),
        new(ProfileSettingSection.KeyboardLighting, "LightingEffect",
            LocalizedResources.Get("MainWindow_TextBlockEffect2.Text", "Effect"), profile => profile.LightingEffect,
            LocalizedResources.Get("MainWindow_TextBlockLightingEffect.Text", "Lighting effect")),
        new(ProfileSettingSection.KeyboardLighting, "LightingBrightness",
            LocalizedResources.Get("MainWindow_TextBlockBrightness2.Text", "Brightness"), profile => profile.LightingBrightness,
            LocalizedResources.Get("MainWindow_TextBlockLightingBrightness.Text", "Lighting brightness")),
        new(ProfileSettingSection.KeyboardLighting, "LightingColor",
            LocalizedResources.Get("MainWindow_TextBlockColor.Text", "Color"), profile => profile.LightingColor,
            LocalizedResources.Get("MainWindow_TextBlockLightingColor.Text", "Lighting color")),
        new(ProfileSettingSection.KeyboardLighting, "LogoLighting",
            LocalizedResources.Get("MainWindow_TextBlockLaptopLidLogo.Text", "Laptop lid logo"), profile => profile.LogoLighting),
        new(ProfileSettingSection.Display, "DisplayRefreshRate",
            LocalizedResources.Get("MainWindow_TextBlockRefreshRate2.Text", "Refresh rate"), profile => profile.DisplayRefreshRate),
        new(ProfileSettingSection.Display, "DisplayHdr",
            LocalizedResources.Get("MainWindow_TextBlockHDR.Text", "HDR"), profile => profile.DisplayHdr),
        new(ProfileSettingSection.Display, "DisplayColorProfile",
            LocalizedResources.Get("MainWindow_TextBlockColorProfile2.Text", "Color profile"), profile => profile.DisplayColorProfile),
        new(ProfileSettingSection.Display, "DisplayBrightness",
            LocalizedResources.Get("MainWindow_ProfileDisplayBrightnessTitle.Text", "Display brightness"), profile => profile.DisplayBrightness),
        new(ProfileSettingSection.KeyboardLighting, "LightingDisplayOff",
            LocalizedResources.Get("MainWindow_TextBlockDisplayTurnsOff.Text", "Display turns off"), profile => profile.LightingDisplayOff),
        new(ProfileSettingSection.KeyboardLighting, "LightingIdle",
            LocalizedResources.Get("MainWindow_TextBlockInactivityTimeout2.Text", "Inactivity timeout"), profile => profile.LightingIdle),
        new(ProfileSettingSection.LaptopBehavior, "FunctionKeyBehavior",
            LocalizedResources.Get("MainWindow_TextBlockFunctionKeys.Text", "Function keys"), profile => profile.FunctionKeyBehavior),
        new(ProfileSettingSection.LaptopBehavior, "GamingMode",
            LocalizedResources.Get("MainWindow_TextBlockGamingMode2.Text", "Gaming mode"), profile => profile.GamingMode),
        new(ProfileSettingSection.LaptopBehavior, "GamingModeWindowsKey",
            LocalizedResources.Get("MainWindow_TextBlockBlockWindowsKey.Text", "Block Windows key"), profile => profile.GamingModeWindowsKey),
        new(ProfileSettingSection.LaptopBehavior, "GamingModeAltTab",
            LocalizedResources.Get("MainWindow_TextBlockBlockAltTab2.Text", "Block Alt+Tab"), profile => profile.GamingModeAltTab),
        new(ProfileSettingSection.LaptopBehavior, "StartupAnimation",
            LocalizedResources.Get("MainWindow_TextBlockStartupAnimation2.Text", "Startup animation"), profile => profile.StartupAnimation),
    ];

    /// <summary>
    /// Updates the rows for one changed view-model property, or all of them when it is null.
    /// Each presentation is read once because building one formats the complete profile.
    /// </summary>
    internal static void Refresh(ProfileSettingRow[] rows, MainViewModel viewModel, string? property = null)
    {
        // The shared charge limit appears in every column.
        bool all = property is null or nameof(MainViewModel.BatteryPolicyPresentation);
        ProfilePresentation? pluggedIn = all || property == nameof(MainViewModel.PluggedInProfilePresentation)
            ? viewModel.PluggedInProfilePresentation : null;
        ProfilePresentation? usbC = all || property == nameof(MainViewModel.UsbCProfilePresentation)
            ? viewModel.UsbCProfilePresentation : null;
        ProfilePresentation? battery = all || property == nameof(MainViewModel.BatteryProfilePresentation)
            ? viewModel.BatteryProfilePresentation : null;
        ProfilePresentation? selected = all || property == nameof(MainViewModel.SelectedProfilePresentation)
            ? viewModel.SelectedProfilePresentation : null;
        if (pluggedIn is null && usbC is null && battery is null && selected is null
            && property != nameof(MainViewModel.ShowCoolingPadProfile))
        {
            return;
        }
        foreach (ProfileSettingRow row in rows)
        {
            row.PluggedIn = row.Read(pluggedIn) ?? row.PluggedIn;
            row.UsbC = row.Read(usbC) ?? row.UsbC;
            row.Battery = row.Read(battery) ?? row.Battery;
            row.Selected = row.Read(selected) ?? row.Selected;
            if (row.Setting == "CoolingPad")
            {
                row.IsVisible = viewModel.ShowCoolingPadProfile;
            }
        }
    }

    private ProfileValuePresentation? Read(ProfilePresentation? profile) => profile is null ? null : read(profile);

    private static string Describe(string title, params ProfileValuePresentation?[] values) =>
        string.Join(". ", values.Select(value => value?.AccessibilityDescription)
            .Prepend(title).Where(text => !string.IsNullOrEmpty(text)));

    private void Set<T>(ref T field, T value, string? accessibleName = null, [CallerMemberName] string? property = null)
    {
        if (EqualityComparer<T>.Default.Equals(field, value))
        {
            return;
        }
        field = value;
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(property));
        if (accessibleName is not null)
        {
            PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(accessibleName));
        }
    }
}
