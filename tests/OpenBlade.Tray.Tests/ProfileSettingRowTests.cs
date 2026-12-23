using System.Text.RegularExpressions;
using OpenBlade.Contracts;

namespace OpenBlade.Tray.Tests;

public sealed partial class MainViewModelTests
{
    [Fact]
    public async Task ProfileSettingRows_ListEverySettingOnceWithItsTitleAndDestination()
    {
        // Rows follow the compact order; the wide layout shows them under the named section.
        (string Section, string Setting, string Key, string Title, string CompactTitle)[] expected =
        [
            ("PowerAndCooling", "PowerMode", "TextBlockLaptopPerformance2", "Laptop performance", "Laptop performance"),
            ("PowerAndCooling", "WindowsPowerMode", "TextBlockWindowsPowerMode2", "Windows power mode", "Windows power mode"),
            ("PowerAndCooling", "GpuTuning", "TextBlockGPUTuning2", "GPU tuning", "GPU tuning"),
            ("PowerAndCooling", "CoolingPad", "CoolingPadProfileComparisonTitle", "Cooling pad", "Cooling pad"),
            ("PowerAndCooling", "Fans", "TextBlockFans3", "Fans", "Fans"),
            ("Battery", "BatteryProtection", "TextBlockBatteryProtection2", "Battery protection", "Battery protection"),
            ("Battery", "ChargeLimit", "TextBlockChargeLimit2", "Charge limit", "Charge limit"),
            ("KeyboardLighting", "LightingEffect", "TextBlockEffect2", "Effect", "Lighting effect"),
            ("KeyboardLighting", "LightingBrightness", "TextBlockBrightness2", "Brightness", "Lighting brightness"),
            ("KeyboardLighting", "LightingColor", "TextBlockColor", "Color", "Lighting color"),
            ("KeyboardLighting", "LogoLighting", "TextBlockLaptopLidLogo", "Laptop lid logo", "Laptop lid logo"),
            ("Display", "DisplayRefreshRate", "TextBlockRefreshRate2", "Refresh rate", "Refresh rate"),
            ("Display", "DisplayHdr", "TextBlockHDR", "HDR", "HDR"),
            ("Display", "DisplayColorProfile", "TextBlockColorProfile2", "Color profile", "Color profile"),
            ("Display", "DisplayBrightness", "ProfileDisplayBrightnessTitle", "Display brightness", "Display brightness"),
            ("KeyboardLighting", "LightingDisplayOff", "TextBlockDisplayTurnsOff", "Display turns off", "Display turns off"),
            ("KeyboardLighting", "LightingIdle", "TextBlockInactivityTimeout2", "Inactivity timeout", "Inactivity timeout"),
            ("LaptopBehavior", "FunctionKeyBehavior", "TextBlockFunctionKeys", "Function keys", "Function keys"),
            ("LaptopBehavior", "GamingMode", "TextBlockGamingMode2", "Gaming mode", "Gaming mode"),
            ("LaptopBehavior", "GamingModeWindowsKey", "TextBlockBlockWindowsKey", "Block Windows key", "Block Windows key"),
            ("LaptopBehavior", "GamingModeAltTab", "TextBlockBlockAltTab2", "Block Alt+Tab", "Block Alt+Tab"),
            ("LaptopBehavior", "StartupAnimation", "TextBlockStartupAnimation2", "Startup animation", "Startup animation"),
        ];
        await using var viewModel = new MainViewModel(new FakeServiceClient(), new RecordingDispatcher());

        ProfileSettingRow[] rows = ProfileSettingRow.CreateAll(viewModel);

        Assert.Equal(22, rows.Length);
        Assert.Equal(
            expected.Select(row => (row.Section, row.Setting, row.Title, row.CompactTitle)),
            rows.Select(row => (row.Section.ToString(), row.Setting, row.Title, row.CompactTitle)));

        string tray = Path.Combine(CanonicalLocalizedXaml.RepositoryRoot(), "src", "OpenBlade.Tray");
        Assert.Equal(
            expected.Select(row => (row.Setting, $"MainWindow_{row.Key}.Text")),
            Regex.Matches(File.ReadAllText(Path.Combine(tray, "ProfileSettingRow.cs")),
                    "Section\\.\\w+, \"(\\w+)\",\\s*LocalizedResources\\.Get\\(\"([^\"]+)\"")
                .Select(match => (match.Groups[1].Value, match.Groups[2].Value)));

        string navigation = File.ReadAllText(Path.Combine(tray, "MainWindow.ProfileNavigation.cs"));
        int start = navigation.IndexOf("GetProfileSettingDestination(string setting) => setting switch", StringComparison.Ordinal);
        string destinations = navigation[start..navigation.IndexOf("};", start, StringComparison.Ordinal)];
        Assert.All(rows, row => Assert.Contains($"\"{row.Setting}\"", destinations, StringComparison.Ordinal));
    }

    [Fact]
    public async Task ProfileSettingRows_FollowEachProfileValueAndAccessibleName()
    {
        var running = new CoolingPadSettings { FanMode = CoolingPadFanMode.Fixed, FixedRpm = 900 };
        ServiceStatusSnapshot status = PersistenceStatus();
        status = status with
        {
            CoolingPad = new() { Connected = true, Active = true, Requested = running, ConfirmedTargetRpm = 900 },
            Profiles = status.Profiles with { PluggedIn = status.Profiles.PluggedIn with { CoolingPad = running } },
        };
        var client = new GatedProfileServiceClient(status);
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        ProfileSettingRow[] rows = ProfileSettingRow.CreateAll(viewModel);
        ProfileSettingRow.Refresh(rows, viewModel);
        ProfileSettingRow Row(string setting) => rows.Single(row => row.Setting == setting);
        AssertRowsMatchTheViewModel();
        Assert.False(Row("CoolingPad").IsVisible);
        viewModel.PropertyChanged += (_, args) => ProfileSettingRow.Refresh(rows, viewModel, args.PropertyName);

        await viewModel.StartAsync();
        await WaitUntilAsync(() => Row("CoolingPad").IsVisible
            && Row("CoolingPad").PluggedIn!.Text.Contains("900", StringComparison.Ordinal));
        AssertRowsMatchTheViewModel();
        Assert.All(rows, row => Assert.True(row.IsVisible));

        var changed = new System.Collections.Concurrent.ConcurrentQueue<string>();
        foreach (ProfileSettingRow row in rows)
        {
            row.PropertyChanged += (_, args) => changed.Enqueue($"{row.Setting}.{args.PropertyName}");
        }
        viewModel.SelectedProfileComparisonOption = viewModel.ProfileComparisonOptions.Single(
            option => option.Source == PowerSource.Battery);
        AssertRowsMatchTheViewModel();
        Assert.Contains("PowerMode.Selected", changed);
        Assert.Contains("PowerMode.CompactAccessibleName", changed);
        Assert.DoesNotContain("PowerMode.PluggedIn", changed);
        // Every profile shows the same charge limit, so its value is not replaced.
        Assert.DoesNotContain("ChargeLimit.Selected", changed);

        client.PublishCurrentStatus(status with
        {
            Revision = status.Revision + 1,
            CoolingPad = new() { Connection = CoolingPadConnectionState.Absent, Requested = running },
            Profiles = status.Profiles with { BatteryPolicy = BatteryPolicy.Create(65) },
        });
        await WaitUntilAsync(() => !Row("CoolingPad").IsVisible && Row("ChargeLimit").Selected!.Text == "65%");
        AssertRowsMatchTheViewModel();
        Assert.Contains("ChargeLimit.AccessibleName", changed);

        void AssertRowsMatchTheViewModel()
        {
            Assert.All(rows, row =>
            {
                Assert.Equal(Value(viewModel.PluggedInProfilePresentation), row.PluggedIn);
                Assert.Equal(Value(viewModel.UsbCProfilePresentation), row.UsbC);
                Assert.Equal(Value(viewModel.BatteryProfilePresentation), row.Battery);
                Assert.Equal(Value(viewModel.SelectedProfilePresentation), row.Selected);
                Assert.Equal(
                    $"{row.Title}. {row.PluggedIn!.AccessibilityDescription}. {row.UsbC!.AccessibilityDescription}. "
                        + row.Battery!.AccessibilityDescription,
                    row.AccessibleName);
                Assert.Equal($"{row.CompactTitle}. {row.Selected!.AccessibilityDescription}", row.CompactAccessibleName);

                // Each setting is named after the presentation property that it shows.
                ProfileValuePresentation Value(ProfilePresentation profile) => row.Setting == "ChargeLimit"
                    ? viewModel.BatteryPolicyPresentation
                    : (ProfileValuePresentation)typeof(ProfilePresentation).GetProperty(row.Setting)!.GetValue(profile)!;
            });
        }
    }
}
