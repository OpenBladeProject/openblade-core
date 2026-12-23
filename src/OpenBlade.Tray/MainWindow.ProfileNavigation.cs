using System.ComponentModel;
using Microsoft.UI.Xaml;
using Border = Microsoft.UI.Xaml.Controls.Border;
using Button = Microsoft.UI.Xaml.Controls.Button;
using StackPanel = Microsoft.UI.Xaml.Controls.StackPanel;

namespace OpenBlade.Tray;

public sealed partial class MainWindow
{
    private ProfileSettingRow[] profileSettingRows = [];

    private void InitializeProfileSettingRows()
    {
        profileSettingRows = ProfileSettingRow.CreateAll(ViewModel);
        ProfileSettingRow.Refresh(profileSettingRows, ViewModel);
        ViewModel.PropertyChanged += OnProfilePresentationChanged;
        foreach ((StackPanel panel, ProfileSettingSection section) in new[]
        {
            (ProfilePowerAndCoolingRows, ProfileSettingSection.PowerAndCooling),
            (ProfileBatteryRows, ProfileSettingSection.Battery),
            (ProfileKeyboardLightingRows, ProfileSettingSection.KeyboardLighting),
            (ProfileDisplayRows, ProfileSettingSection.Display),
            (ProfileLaptopBehaviorRows, ProfileSettingSection.LaptopBehavior),
        })
        {
            AddRows(panel, "ProfileComparisonRowTemplate", profileSettingRows.Where(row => row.Section == section));
        }
        AddRows(ProfileCompactRows, "CompactProfileComparisonRowTemplate", profileSettingRows);

        void AddRows(StackPanel panel, string template, IEnumerable<ProfileSettingRow> rows)
        {
            Button? button = null;
            foreach (ProfileSettingRow row in rows)
            {
                button = (Button)((DataTemplate)Root.Resources[template]).LoadContent();
                button.DataContext = row;
                panel.Children.Add(button);
            }
            // The Display group shows a separator below its last row; the others do not.
            if (panel != ProfileDisplayRows)
            {
                ((Border)button!.Content).Style = (Style)Root.Resources["SettingsLastRowStyle"];
            }
        }
    }

    private void OnProfilePresentationChanged(object? sender, PropertyChangedEventArgs args)
    {
        if (Volatile.Read(ref disposed) == 0)
        {
            ProfileSettingRow.Refresh(profileSettingRows, ViewModel, args.PropertyName);
        }
    }

    private void OnProfileSettingClick(object sender, RoutedEventArgs args)
    {
        if (sender is Button { Tag: string setting }
            && GetProfileSettingDestination(setting) is { } destination
            && IsGlobalSearchPageAvailable(destination))
        {
            RevealProfileDestinationSection(destination);
            OpenGlobalSearchResult(destination);
        }
    }

    private void RevealProfileDestinationSection(GlobalSearchResult destination)
    {
        // Like a Labs guide, an explicit profile link requests its target even
        // when Customize removed that section. Lighting can still be unrealized.
        PageSectionKind? section = destination.RowId switch
        {
            "LightingKeyboardSection" => PageSectionKind.LightingKeyboard,
            "LightingLogoSection" => PageSectionKind.LightingLogo,
            "LightingPowerSavingSection" => PageSectionKind.LightingPowerSaving,
            "LightingTouchpadSection" => PageSectionKind.LightingTouchpad,
            "LightingUnderGlassSection" => PageSectionKind.LightingUnderGlass,
            "LightingVaporChamberSection" => PageSectionKind.LightingVaporChamber,
            _ => null,
        };
        for (DependencyObject? current = destination.Anchor; section is null && current is not null;
            current = GetGlobalSearchParent(current))
        {
            foreach (var presentation in pageSectionPresentations)
            {
                if (ReferenceEquals(presentation.Value, current))
                {
                    section = presentation.Key;
                    break;
                }
            }
        }
        if (section is { } kind && pageSections.Values.SelectMany(options => options)
            .FirstOrDefault(option => option.Kind == kind) is { } option)
        {
            option.IsVisible = true;
        }
    }

    private GlobalSearchResult? GetProfileSettingDestination(string setting) => setting switch
    {
        "PowerMode" or "WindowsPowerMode" or "GpuTuning" =>
            new("", "", LaptopNavigationItem, LaptopPage, PowerModeCard),
        "Fans" => new("", "", LaptopNavigationItem, LaptopPage, FansCard),
        "CoolingPad" => new("", "", CoolingPadNavigationItem, CoolingPadPage, CoolingPadProfileRow),
        "BatteryProtection" or "ChargeLimit" =>
            new("", "", LaptopNavigationItem, LaptopPage, BatteryCard),
        "FunctionKeyBehavior" or "GamingMode" or "GamingModeWindowsKey" or "GamingModeAltTab" =>
            new("", "", LaptopNavigationItem, LaptopPage, KeyboardBehaviorCard),
        "StartupAnimation" => new("", "", LaptopNavigationItem, LaptopPage, StartupAnimationCard),
        "DisplayRefreshRate" or "DisplayHdr" or "DisplayColorProfile" or "DisplayBrightness" =>
            new("", "", DisplayNavigationItem, DisplayPage, DisplayCard),
        "LightingEffect" or "LightingBrightness" or "LightingColor" =>
            new("", "", LightingNavigationItem, LightingPage, LightingCard, "LightingKeyboardSection"),
        "LogoLighting" =>
            new("", "", LightingNavigationItem, LightingPage, LightingCard, "LightingLogoSection"),
        "LightingDisplayOff" or "LightingIdle" =>
            new("", "", LightingNavigationItem, LightingPage, LightingCard, "LightingPowerSavingSection"),
        _ => null,
    };
#if OPENBLADE_DEVELOPER_HARNESS
    internal async Task VerifyProfileNavigationAsync(bool compact)
    {
        double previousWidth = ProfilesPage.Width;
        try
        {
            // Hosted desktops may constrain the outer snapshot window. The
            // image has already been captured; give this interaction check a
            // deterministic page width so it exercises both responsive layouts.
            SelectLocalizationSnapshotPage("profiles");
            ProfilesPage.Width = ProfilesStackThresholdDip + (compact ? -100 : 100);
            ProfilesPage.UpdateLayout();
            UpdateProfilesLayout();
            await VerifyProfileNavigationCoreAsync(compact);
        }
        finally
        {
            ProfilesPage.Width = previousWidth;
            ProfilesPage.UpdateLayout();
            UpdateProfilesLayout();
        }
    }

    private async Task VerifyProfileNavigationCoreAsync(bool compact)
    {
        if (pageSections.Count == 0)
        {
            ApplyPageLayoutPreferences([]);
        }
        SelectLocalizationSnapshotPage("profiles");
        await Task.Delay(100);
        FrameworkElement layout = (FrameworkElement)Root.FindName(
            compact ? "ProfilesCompactLayout" : "ProfilesComparisonLayout");
        Button[] rows = Descendants(layout).OfType<Button>()
            .Where(button => button.Tag is string).ToArray();
        if (layout.Visibility != Visibility.Visible || rows.Length != 22)
        {
            throw new InvalidOperationException(
                $"The profile comparison layout was not realized: compact={compact}, "
                + $"width={ProfilesPage.ActualWidth}, visibility={layout.Visibility}, rows={rows.Length}.");
        }
        ViewModel.SelectedProfileComparisonOption = ViewModel.ProfileComparisonOptions[1];
        SelectLocalizationSnapshotPage("laptop");
        SelectLocalizationSnapshotPage("profiles");
        if (!ViewModel.IsSelectedProfileActive)
        {
            throw new InvalidOperationException("Profiles did not open with the active profile selected.");
        }
        // Hidden destinations must preserve the current page, including when an
        // availability change arrives after the profile summaries were rendered.
        Visibility lightingVisibility = LightingNavigationItem.Visibility;
        LightingNavigationItem.Visibility = Visibility.Collapsed;
        OnProfileSettingClick(rows.Single(row => (string)row.Tag == "LightingEffect"), new RoutedEventArgs());
        if (!ReferenceEquals(MainNavigation.SelectedItem, ProfilesNavigationItem)
            || ProfilesPage.Visibility != Visibility.Visible)
        {
            throw new InvalidOperationException("A hidden profile destination blanked the current page.");
        }
        LightingNavigationItem.Visibility = lightingVisibility;
        PageSectionOption fansSection = pageSections[CustomizablePageKind.Laptop]
            .Single(option => option.Kind == PageSectionKind.LaptopFans);
        fansSection.IsVisible = false;
        OnProfileSettingClick(rows.Single(row => (string)row.Tag == "Fans"), new RoutedEventArgs());
        await Task.Delay(150);
        if (!fansSection.IsVisible || !ReferenceEquals(MainNavigation.SelectedItem, LaptopNavigationItem)
            || !HasVisibleSearchPath(FansCard, LaptopPage.Content))
        {
            throw new InvalidOperationException("The profile link did not reveal its hidden Fans section.");
        }
        SelectLocalizationSnapshotPage("profiles");
        PageSectionOption lightingSection = pageSections[CustomizablePageKind.Lighting]
            .Single(option => option.Kind == PageSectionKind.LightingKeyboard);
        lightingSection.IsVisible = false;
        OnProfileSettingClick(rows.Single(row => (string)row.Tag == "LightingEffect"), new RoutedEventArgs());
        await Task.Delay(150);
        FrameworkElement? keyboardSection = FindGlobalSearchRow(LightingCard, "LightingKeyboardSection");
        if (!lightingSection.IsVisible || !ReferenceEquals(MainNavigation.SelectedItem, LightingNavigationItem)
            || keyboardSection is null || !HasVisibleSearchPath(keyboardSection, LightingPage.Content))
        {
            throw new InvalidOperationException("The profile link did not reveal its hidden Lighting section.");
        }
        foreach (Button row in rows)
        {
            SelectLocalizationSnapshotPage("profiles");
            GlobalSearchResult destination = GetProfileSettingDestination((string)row.Tag)
                ?? throw new InvalidOperationException($"Missing destination: {row.Tag}");
            if (!IsGlobalSearchResultAvailable(destination))
            {
                continue;
            }
            string accessibleName = Microsoft.UI.Xaml.Automation.AutomationProperties.GetName(row);
            if (string.IsNullOrWhiteSpace(accessibleName) || !accessibleName.Contains(". ", StringComparison.Ordinal))
            {
                throw new InvalidOperationException($"Missing profile summary accessibility: {row.Tag}");
            }
            var peer = new Microsoft.UI.Xaml.Automation.Peers.ButtonAutomationPeer(row);
            ((Microsoft.UI.Xaml.Automation.Provider.IInvokeProvider)peer.GetPattern(
                Microsoft.UI.Xaml.Automation.Peers.PatternInterface.Invoke)).Invoke();
            await Task.Delay(150);
            if (!ReferenceEquals(MainNavigation.SelectedItem, destination.Navigation)
                || destination.Page!.Visibility != Visibility.Visible)
            {
                throw new InvalidOperationException($"Profile navigation failed: {row.Tag}");
            }
            FrameworkElement target = destination.RowId is { } id
                ? FindGlobalSearchRow(destination.Anchor!, id)! : destination.Anchor!;
            if (target is not null && HasVisibleSearchPath(target, destination.Page.Content))
            {
                var bounds = target.TransformToVisual(destination.Page).TransformBounds(
                    new Windows.Foundation.Rect(0, 0, target.ActualWidth, target.ActualHeight));
                if (bounds.Bottom <= 0 || bounds.Top >= destination.Page.ActualHeight)
                {
                    throw new InvalidOperationException($"Profile destination did not scroll into view: {row.Tag}");
                }
            }
        }
        SelectLocalizationSnapshotPage("profiles");

        static IEnumerable<DependencyObject> Descendants(DependencyObject root)
        {
            for (int index = 0; index < Microsoft.UI.Xaml.Media.VisualTreeHelper.GetChildrenCount(root); index++)
            {
                DependencyObject child = Microsoft.UI.Xaml.Media.VisualTreeHelper.GetChild(root, index);
                yield return child;
                foreach (DependencyObject descendant in Descendants(child))
                {
                    yield return descendant;
                }
            }
        }
    }
#endif
}
