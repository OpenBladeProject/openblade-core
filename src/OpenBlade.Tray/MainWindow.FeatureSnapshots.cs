#if OPENBLADE_DEVELOPER_HARNESS
using System.Reflection;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Automation.Provider;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using OpenBlade.Contracts;
using OpenBlade.Session;
using Button = Microsoft.UI.Xaml.Controls.Button;
using ComboBox = Microsoft.UI.Xaml.Controls.ComboBox;
using HorizontalAlignment = Microsoft.UI.Xaml.HorizontalAlignment;
using Orientation = Microsoft.UI.Xaml.Controls.Orientation;
using TextBox = Microsoft.UI.Xaml.Controls.TextBox;

namespace OpenBlade.Tray;

public sealed partial class MainWindow
{
    private static readonly DateTimeOffset FeatureSnapshotTime =
        new(2026, 10, 21, 12, 0, 0, TimeSpan.Zero);

    private FrameworkElement? localizationSnapshotScrollTarget;

    // A scroll requested in the same pass that expands or fills a section is resolved
    // against whatever extent the page has when the request is processed, which varies
    // between processes. The capture re-requests it after layout and verifies the result.
    private void BringLocalizationSnapshotSectionIntoView(FrameworkElement target)
    {
        localizationSnapshotScrollTarget = target;
        target.StartBringIntoView(new BringIntoViewOptions { AnimationDesired = false, VerticalAlignmentRatio = 0 });
    }

    internal FrameworkElement? ReapplyLocalizationSnapshotScroll()
    {
        FrameworkElement? target = localizationSnapshotScrollTarget;
        localizationSnapshotScrollTarget = null;
        target?.StartBringIntoView(new BringIntoViewOptions { AnimationDesired = false, VerticalAlignmentRatio = 0 });
        return target;
    }

    internal static void VerifyLocalizationSnapshotScroll(FrameworkElement target)
    {
        DependencyObject? current = target;
        while (current is not null and not ScrollViewer)
        {
            current = Microsoft.UI.Xaml.Media.VisualTreeHelper.GetParent(current);
        }
        if (current is not ScrollViewer viewer)
        {
            throw new InvalidOperationException($"Snapshot section {target.Name} has no scrolling page.");
        }
        double top = target.TransformToVisual(viewer).TransformPoint(new Windows.Foundation.Point(0, 0)).Y;
        bool aligned = Math.Abs(top) <= 1;
        bool atEnd = top > 0 && viewer.VerticalOffset >= viewer.ScrollableHeight - 1;
        if (!aligned && !atEnd)
        {
            throw new InvalidOperationException(
                $"Snapshot section {target.Name} is not scrolled into view: top {top:0.#}, offset {viewer.VerticalOffset:0.#} of {viewer.ScrollableHeight:0.#}.");
        }
    }

    internal void ShowRz090529LightingZonesSnapshot()
    {
        if (!localizationSnapshotMode)
        {
            throw new InvalidOperationException("Lighting samples require disconnected snapshot mode.");
        }
        ApplyPageLayoutPreferences([]);
        if (!TryRegisterLightingPageSections())
        {
            throw new InvalidOperationException("Lighting sections were not realized.");
        }
        foreach (PageSectionOption section in pageSections[CustomizablePageKind.Lighting])
        {
            section.IsVisible = section.Kind is PageSectionKind.LightingTouchpad
                or PageSectionKind.LightingUnderGlass or PageSectionKind.LightingVaporChamber;
        }
        if (!ViewModel.CanEditTouchpadStatusIndicator || !ViewModel.CanEditVaporChamberLighting
            || pageSectionPresentations[PageSectionKind.LightingTouchpad].Parent is null
            || pageSectionPresentations[PageSectionKind.LightingVaporChamber].Parent is null)
        {
            throw new InvalidOperationException("The lighting-zone controls were removed or are not editable.");
        }
    }

    internal void InvokeLabsGuideSnapshot(bool showRefreshRate)
    {
        // Snapshot mode skips loading saved preferences; initialize its isolated layout first.
        ApplyPageLayoutPreferences([]);
        // Exercise a guide from a user layout that has hidden its destination section.
        pageSections[CustomizablePageKind.Lighting]
            .Single(section => section.Kind == PageSectionKind.LightingKeyboard).IsVisible = false;
        Button guide = showRefreshRate ? LabsLightingRateGuideButton : LabsImportGuideButton;
        var peer = new ButtonAutomationPeer(guide);
        if (string.IsNullOrWhiteSpace(peer.GetName()) || peer.GetPattern(PatternInterface.Invoke) is not IInvokeProvider invoke)
        {
            throw new InvalidOperationException("The Labs guide requires an accessible navigation action.");
        }

        invoke.Invoke();
    }

    internal void VerifyLabsGuideSnapshot(bool showRefreshRate)
    {
        Button guide = showRefreshRate ? LabsLightingRateGuideButton : LabsImportGuideButton;
        if (!ReferenceEquals(MainNavigation.SelectedItem, LightingNavigationItem)
            || guide.Tag is not string targetName
            || FindDescendant<Microsoft.UI.Xaml.Controls.Control>(LightingCard, targetName) is not { } target)
        {
            throw new InvalidOperationException("The Labs guide did not open its Lighting control.");
        }

        if (!IsSearchLightingSectionShown(PageSectionKind.LightingKeyboard)
            || !HasVisibleSearchPath(target, LightingPage.Content))
        {
            throw new InvalidOperationException("The Labs guide did not reveal its hidden Keyboard section.");
        }
        if (!target.IsEnabled && !ReferenceEquals(FocusManager.GetFocusedElement(XamlRoot), LightingNavigationItem))
        {
            throw new InvalidOperationException("The disabled Labs destination did not focus Lighting navigation.");
        }

        Windows.Foundation.Rect bounds = target.TransformToVisual(LightingPage).TransformBounds(
            new Windows.Foundation.Rect(0, 0, target.ActualWidth, target.ActualHeight));
        if (bounds.Height <= 0 || bounds.Top < -1 || bounds.Bottom > LightingPage.ViewportHeight + 1)
        {
            throw new InvalidOperationException($"The Labs guide target is outside the Lighting viewport: {bounds}.");
        }
    }

    internal void ShowLocalizationSnapshotFeature(string destination)
    {
        if (!localizationSnapshotMode)
        {
            throw new InvalidOperationException(
                "Feature sample data requires disconnected snapshot mode.");
        }

        switch (destination)
        {
            case "profiles-applications":
                ApplyApplicationProfileFixture(populated: true);
                BringLocalizationSnapshotSectionIntoView(ApplicationProfilesSection);
                break;
            case "profiles-applications-empty":
                ApplyApplicationProfileFixture(populated: false);
                BringLocalizationSnapshotSectionIntoView(ApplicationProfilesSection);
                break;
            case "profiles-application-editor":
            case "profiles-application-editor-controls":
                ApplyApplicationProfileFixture(populated: true);
                ApplyDisplayFixture(brightnessAvailable: true);
                ShowLocalizationSnapshotApplicationEditorFixture();
                break;
            case "profiles-application-discovery":
            case "profiles-application-discovery-empty":
                ApplyApplicationProfileFixture(populated: false);
                ShowLocalizationSnapshotApplicationDiscoveryFixture(destination != "profiles-application-discovery-empty");
                break;
            case "telemetry-disabled":
                RefreshTelemetryPresentation(FeatureSnapshotTime);
                break;
            case "telemetry":
                ApplyTelemetryFixture(populated: true);
                TelemetryPlot.ShowLocalizationSnapshotInspection(0.4, focusNextSampleButton: true);
                TelemetryPlot.ShowLocalizationSnapshotLayout(destination);
                break;
            case "telemetry-empty":
                ApplyTelemetryFixture(populated: false);
                break;
            case "telemetry-analysis":
            case "telemetry-narrow":
            case "telemetry-recording":
            case "telemetry-replay":
            case "telemetry-controls-narrow":
            case "telemetry-hover-edge":
            case "telemetry-dark":
            case "telemetry-range":
            case "telemetry-metrics":
            case "telemetry-color":
            case "telemetry-expired":
            case "telemetry-retention":
                ApplyTelemetryFixture(populated: true);
                TelemetryPlot.ShowLocalizationSnapshotInspection(
                    destination == "telemetry-hover-edge" ? 1 : 0.4);
                TelemetryPlot.ShowLocalizationSnapshotLayout(destination);
                break;
            case "telemetry-battery-report":
            case "telemetry-battery-report-narrow":
            case "telemetry-battery-report-dark":
            case "telemetry-battery-report-details":
            case "telemetry-battery-report-empty":
            case "telemetry-battery-report-loading":
            case "telemetry-battery-report-error":
            case "telemetry-battery-report-refresh-error":
            case "telemetry-battery-report-gaps":
                if (destination is not ("telemetry-battery-report-empty" or "telemetry-battery-report-loading" or "telemetry-battery-report-error"))
                {
                    ApplyBatteryHistoryFixture(gaps: destination == "telemetry-battery-report-gaps");
                }
                SetBatteryHistorySnapshotField("isLoading", destination == "telemetry-battery-report-loading");
                SetBatteryHistorySnapshotField("error", destination is "telemetry-battery-report-error" or "telemetry-battery-report-refresh-error"
                    ? LocalizedResources.Get("BatteryHistory_SnapshotError", "Battery history is unavailable. Try loading it again.") : null);
                RefreshBatteryHistoryPresentation();
                BatteryHistorySection.IsExpanded = true;
                BatteryHistoryDetails.IsExpanded = destination is "telemetry-battery-report-details" or "telemetry-battery-report-gaps";
                BringLocalizationSnapshotSectionIntoView(BatteryHistorySection);
                break;
            case "display-brightness-known":
                ApplyDisplayFixture(brightnessAvailable: true);
                break;
            case "display-brightness-unavailable":
                ApplyDisplayFixture(brightnessAvailable: false);
                break;
            default:
                throw new ArgumentOutOfRangeException(
                    nameof(destination), destination, "Unknown feature snapshot route.");
        }
    }

    private void SetBatteryHistorySnapshotField(string name, object? value) =>
        (typeof(WindowsBatteryHistoryViewModel).GetField(name, BindingFlags.Instance | BindingFlags.NonPublic)
            ?? throw new InvalidOperationException($"Battery fixture field {name} was not found."))
        .SetValue(BatteryHistoryViewModel, value);

    internal void VerifyLocalizationSnapshotBatteryHistory(string destination)
    {
        bool loaded = BatteryHistoryViewModel.Report is not null;
        if (ViewModel.TelemetryEnabled || TelemetryEnabledToggle.IsOn || TelemetryContent.Visibility != Visibility.Collapsed
            || !BatteryHistorySection.IsExpanded || BatteryHistoryReportBody.Visibility != (loaded ? Visibility.Visible : Visibility.Collapsed)
            || BatteryHistoryProgress.Visibility != (BatteryHistoryViewModel.IsLoading ? Visibility.Visible : Visibility.Collapsed)
            || BatteryHistoryProgress.IsActive != BatteryHistoryViewModel.IsLoading
            || BatteryHistoryLoadButton.IsEnabled == BatteryHistoryViewModel.IsLoading
            || BatteryHistoryError.Visibility != (BatteryHistoryViewModel.Error is null ? Visibility.Collapsed : Visibility.Visible))
        {
            throw new InvalidOperationException("Battery report loading, failure, or empty presentation is inconsistent.");
        }
        if (loaded)
        {
            if (BatteryHistoryRows.Items.Count != 5 || string.IsNullOrWhiteSpace(BatteryHistorySummary.Text)
                || string.IsNullOrWhiteSpace(BatteryHealthText.Text)
                || BatteryHistoryDetails.IsExpanded != (destination is "telemetry-battery-report-details" or "telemetry-battery-report-gaps"))
            {
                throw new InvalidOperationException("Battery report metadata or interval details are missing.");
            }
            BatteryHistoryTimeline.VerifySnapshotLayout();
            WindowsBatteryReport report = BatteryHistoryViewModel.Report!;
            string[] expectedRows = WindowsBatteryReportCoverage.CreateIntervals(report).Select(FormatBatteryInterval).ToArray();
            if (!BatteryHistoryRows.Items.Cast<string>().SequenceEqual(expectedRows)
                || (destination == "telemetry-battery-report-gaps" && report.Intervals.Count != 2))
            {
                throw new InvalidOperationException("Battery interval details do not preserve source data and unknown coverage.");
            }
            VerifyBatteryHistoryTransientPresentation();
        }
        else if (BatteryHistoryReportBody.ActualHeight > 0 || BatteryHistoryTimeline.ActualHeight > 0)
        {
            throw new InvalidOperationException("Unloaded battery report reserves empty graph space.");
        }
        if (BatteryHistoryViewModel.IsLoading)
        {
            // Assert the production busy state above, then use a static native arc for
            // deterministic frames in this disposable disconnected snapshot process.
            BatteryHistoryProgress.IsIndeterminate = false;
            BatteryHistoryProgress.Value = 35;
        }
    }

    private void VerifyBatteryHistoryTransientPresentation()
    {
        object rows = BatteryHistoryRows.ItemsSource;
        object[] segments = BatteryHistoryTimeline.SnapshotSegments();
        bool wasLoading = BatteryHistoryViewModel.IsLoading;
        string? error = BatteryHistoryViewModel.Error;
        try
        {
            SetBatteryHistorySnapshotField("isLoading", true);
            RefreshBatteryHistoryPresentation();
            if (BatteryHistoryLoadButton.IsEnabled || !BatteryHistoryProgress.IsActive
                || BatteryHistoryProgress.Visibility != Visibility.Visible)
            {
                throw new InvalidOperationException("Retained battery report did not expose its busy state.");
            }
            SetBatteryHistorySnapshotField("isLoading", false);
            SetBatteryHistorySnapshotField("error", "Disconnected refresh failure fixture");
            RefreshBatteryHistoryPresentation();
            if (!BatteryHistoryLoadButton.IsEnabled || BatteryHistoryProgress.IsActive
                || BatteryHistoryError.Visibility != Visibility.Visible)
            {
                throw new InvalidOperationException("Retained battery report did not expose its refresh failure.");
            }
            object[] retainedSegments = BatteryHistoryTimeline.SnapshotSegments();
            if (!ReferenceEquals(rows, BatteryHistoryRows.ItemsSource)
                || segments.Length != retainedSegments.Length
                || !segments.Zip(retainedSegments).All(pair => ReferenceEquals(pair.First, pair.Second)))
            {
                throw new InvalidOperationException("Transient battery report state replaced confirmed rows or plot segments.");
            }
        }
        finally
        {
            SetBatteryHistorySnapshotField("isLoading", wasLoading);
            SetBatteryHistorySnapshotField("error", error);
            RefreshBatteryHistoryPresentation();
        }
    }
    internal void VerifyLocalizationSnapshotTelemetry()
    {
        TelemetryPageHeader.VerifyLocalizationSnapshotLayout();
        if (!ViewModel.TelemetryEnabled)
        {
            if (TelemetryEnabledToggle.IsOn || TelemetryContent.Visibility != Visibility.Collapsed
                || TelemetryDisabledText.Visibility != Visibility.Visible)
            {
                throw new InvalidOperationException("Disabled telemetry still presents collection controls.");
            }
            return;
        }
        TelemetrySourceHeader.VerifyLocalizationSnapshotLayout();
        foreach ((Microsoft.UI.Xaml.Controls.Button button, TextBlock label) in new[]
        {
            (TelemetryRecordButton, TelemetryRecordLabel), (TelemetryStopButton, TelemetryStopLabel),
            (TelemetryLiveButton, TelemetryLiveLabel), (TelemetryOpenButton, TelemetryOpenLabel),
        })
        {
            if (button.Visibility != Visibility.Visible) { continue; }
            if (Microsoft.UI.Xaml.Controls.Grid.GetRow(TelemetrySourceCommands) == 0
                && TelemetryRecordingText.Visibility == Visibility.Collapsed
                && Math.Abs(TelemetrySourceText.ActualHeight - label.ActualHeight) <= 0.5)
            {
                double statusTop = TelemetrySourceText.TransformToVisual(TelemetrySourceHeader)
                    .TransformPoint(new Windows.Foundation.Point()).Y;
                double commandTop = label.TransformToVisual(TelemetrySourceHeader)
                    .TransformPoint(new Windows.Foundation.Point()).Y;
                if (Math.Abs(statusTop - commandTop) > 0.75)
                {
                    throw new InvalidOperationException(
                        $"Telemetry status and command text are misaligned: status={statusTop}; command={commandTop}; scale={TelemetrySourceHeader.XamlRoot?.RasterizationScale}.");
                }
            }
            Windows.Foundation.Point origin = label.TransformToVisual(button).TransformPoint(new Windows.Foundation.Point());
            if (label.ActualWidth <= 0 || label.ActualHeight <= 0 || label.IsTextTrimmed
                || origin.X < -0.5 || origin.Y < -0.5
                || origin.X + label.ActualWidth > button.ActualWidth + 0.5
                || origin.Y + label.ActualHeight > button.ActualHeight + 0.5)
            {
                throw new InvalidOperationException("A contextual source command did not render its complete localized label.");
            }
        }
        Microsoft.UI.Xaml.Controls.Button[] visibleCommands = new[]
        {
            TelemetryRecordButton, TelemetryStopButton, TelemetryLiveButton, TelemetryOpenButton,
        }.Where(button => button.Visibility == Visibility.Visible).ToArray();
        double naturalWidth = visibleCommands.Sum(button => button.DesiredSize.Width)
            + Math.Max(0, visibleCommands.Length - 1) * 8;
        if (naturalWidth <= TelemetrySourceCommands.ActualWidth)
        {
            double[] tops = visibleCommands.Select(button => button.TransformToVisual(TelemetrySourceCommands)
                .TransformPoint(new Windows.Foundation.Point()).Y).ToArray();
            if (tops.Length > 1 && tops.Max() - tops.Min() > 0.5)
            {
                throw new InvalidOperationException("Commands that fit their measured width wrapped at native DPI.");
            }
        }
        VerifyLocalizationSnapshotTelemetrySourceState();
        TelemetryPlot.VerifyLocalizationSnapshotAnalysis();
    }

    private void VerifyLocalizationSnapshotTelemetrySourceState()
    {
        bool replay = ViewModel.DisplayedTelemetrySource == TelemetrySource.LocalCsvReplay;
        bool recording = ViewModel.IsTelemetryRecording;
        if (string.IsNullOrWhiteSpace(TelemetrySourceText.Text)
            || TelemetrySourceText.Visibility != Visibility.Visible
            || TelemetryRecordButton.Visibility != (!recording && !replay
                ? Visibility.Visible : Visibility.Collapsed)
            || TelemetryStopButton.Visibility != (recording
                ? Visibility.Visible : Visibility.Collapsed)
            || TelemetryLiveButton.Visibility != (replay
                ? Visibility.Visible : Visibility.Collapsed)
            || TelemetryOpenButton.Visibility != Visibility.Visible
            || TelemetryRecordingText.Visibility != (recording
                ? Visibility.Visible : Visibility.Collapsed))
        {
            throw new InvalidOperationException(
                "Telemetry source status and contextual commands do not match the displayed source state.");
        }
    }

    internal Flyout GetLocalizationSnapshotTelemetryFlyout(bool color) =>
        TelemetryPlot.GetLocalizationSnapshotFlyout(color);

    private void ShowLocalizationSnapshotApplicationEditorFixture()
    {
        var draft = new ApplicationProfileDraft
        {
            Name = "Creative rendering and competitive game profile with a long localized name",
            ExecutablePath = @"C:\Program Files\OpenBlade Snapshot Fixtures\Very Long Application Folder\Creative Rendering and Competitive Game.exe",
            ActivationMode = ApplicationActivationMode.WhileRunningAfterActivation,
        };
        draft.SetSource(PowerSource.PluggedIn, new ApplicationPowerProfileOverride
        {
            Performance = PerformancePreset.Performance,
            Fans = FanMode.Automatic,
            GamingModeEnabled = true,
            Display = new DisplayProfileSettings("fixed-60", false, "srgb") { BrightnessPercent = 65 },
        });
        ShowLocalizationSnapshotApplicationEditor(draft);
    }

    internal void ShowLocalizationSnapshotApplicationEditorControls() =>
        ApplicationProfileEditorPage.ChangeView(
            null, ApplicationProfileEditorPage.ScrollableHeight, null, disableAnimation: true);

    internal void VerifyLocalizationSnapshotApplicationEditorLock()
    {
        ApplicationProfileEditorForm.IsEnabled = false;
        if (applicationProfileNameEditor is null || applicationProfileNameEditor.IsEnabled
            || !ApplicationProfileEditorBackButton.IsEnabled || !ApplicationProfileCancelButton.IsEnabled)
        {
            throw new InvalidOperationException("The saving form must lock its fields while keeping Back and Cancel available.");
        }
        ApplicationProfileEditorForm.IsEnabled = true;
        if (!applicationProfileNameEditor.IsEnabled)
        {
            throw new InvalidOperationException("The application form did not unlock.");
        }
    }

    private void ShowLocalizationSnapshotApplicationDiscoveryFixture(bool populated)
    {
        IReadOnlyList<InstalledApplicationCandidate> candidates = populated
            ? (InstalledApplicationCandidate[])[
                new("Elden Ring", @"C:\Games\Elden Ring\Game\eldenring.exe", "Steam", @"C:\Games\Elden Ring"),
                new("Elden Ring", @"C:\Games\Elden Ring\Game\eldenring.exe", "Steam", @"C:\Games\Elden Ring"),
                new("Baldur's Gate 3", @"C:\Games\Baldurs Gate 3\bin\bg3.exe", "Steam", @"C:\Games\Baldurs Gate 3"),
                new("Baldur's Gate 3", @"C:\Games\Baldurs Gate 3\bin\bg3_dx11.exe", "Steam", @"C:\Games\Baldurs Gate 3"),
                new("Control Ultimate Edition", @"C:\Games\Control\Control_DX12.exe", "Epic Games", @"C:\Games\Control"),
                new("Creative rendering and competitive game with a long installed title", @"C:\XboxGames\Creative Rendering\Content\Game.exe", "Xbox", @"C:\XboxGames\Creative Rendering"),
            ] : [];
        ShowLocalizationSnapshotApplicationDiscovery(candidates);
    }

    private void ApplyApplicationProfileFixture(bool populated)
    {
        ProfilesComparisonSection.Visibility = Visibility.Collapsed;
        var profile = new ApplicationProfileDefinition(
            new Guid("750BA955-D609-47A3-87B9-3B635F6D86C2"),
            "Creative rendering and competitive game profile with a long localized name",
            @"C:\Program Files\OpenBlade Snapshot Fixtures\Very Long Application Folder\Creative Rendering and Competitive Game.exe",
            ApplicationActivationMode.WhileRunningAfterActivation,
            new ApplicationProfileOverrideSet
            {
                PluggedIn = new ApplicationPowerProfileOverride
                {
                    Performance = PerformancePreset.Performance,
                    Fans = FanMode.Automatic,
                    GamingModeEnabled = true,
                },
                Battery = new ApplicationPowerProfileOverride
                {
                    Performance = PerformancePreset.BatterySaver,
                },
            });
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults() with
        {
            ApplicationProfiles = populated ? (ApplicationProfileDefinition[])[profile] : [],
        };
        ApplySnapshotStatus(profiles, populated ? profile.Id : null);
        RefreshApplicationProfiles();
    }

    private void ApplySnapshotStatus(ProfileSet profiles, Guid? activeApplicationProfileId)
    {
        var status = new ServiceStatusSnapshot(
            41,
            DeviceVerified: true,
            WritesBlocked: false,
            PotentialControllers: [],
            ControllerDetectionWarning: null,
            ExternalChanges: [],
            Message: "Disconnected feature snapshot fixture",
            Capabilities: DeviceCapabilities.SafeTargetDefaults(),
            ConfirmedState: new ConfirmedDeviceState(
                PerformancePreset.Balanced,
                FanMode.Automatic,
                new ConfirmedBatteryState(true, 80, false),
                null),
            Profiles: profiles,
            DesiredState: new DesiredDeviceState(
                new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Balanced,
                    SettingValueSource.PowerProfile),
                new ResolvedSetting<FanMode>(
                    FanMode.Automatic,
                    SettingValueSource.PowerProfile),
                new ResolvedSetting<LightingSettings>(
                    profiles.PluggedIn.Lighting,
                    SettingValueSource.PowerProfile),
                new DesiredBatteryState(profiles.BatteryPolicy, true, false)),
            ActivePowerSource: PowerSource.PluggedIn,
            LiveReadings: null,
            PerformanceOverride: null,
            FanOverride: null,
            LightingOverride: null,
            FullChargeOverride: false)
        {
            ActiveApplicationProfileId = activeApplicationProfileId,
        };
        MethodInfo applyStatus = typeof(MainViewModel).GetMethod(
            "ApplyStatus",
            BindingFlags.Instance | BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Status presentation hook was not found.");
        applyStatus.Invoke(ViewModel, [status, false]);
    }

    private void ApplyTelemetryFixture(bool populated)
    {
        if (populated)
        {
            FieldInfo historyField = typeof(MainViewModel).GetField(
                "telemetryHistory",
                BindingFlags.Instance | BindingFlags.NonPublic)
                ?? throw new InvalidOperationException("Telemetry history fixture hook was not found.");
            var history = (TelemetryHistory)(historyField.GetValue(ViewModel)
                ?? throw new InvalidOperationException("Telemetry history was unavailable."));
            // Keep connected fixture segments horizontal: native diagonal
            // stroke antialiasing can vary by one channel across processes.
            // Separate levels, gaps, missing readings and both power-flow
            // directions still exercise the real chart and inspection UI.
            TelemetrySample[] samples =
            [
                Sample(0, PowerSource.Battery, "Battery profile", 42_000, 2_350, 2_280, 67, 59),
                Sample(2, PowerSource.Battery, "Creative rendering profile", 42_000, 2_350, 2_280, 67, 59),
                Sample(14, PowerSource.Battery, "Creative rendering profile", 45_000, 2_920, 2_840, 75, 66)
                    with { CpuTemperatureCelsius = null, Fan2Rpm = null },
                Sample(20, PowerSource.PluggedIn, "Creative rendering profile", -18_000, 3_120, 3_050, 78, 69),
                Sample(22, PowerSource.PluggedIn, "Plugged-in profile", -18_000, 3_120, 3_050, 78, 69),
                Sample(28, PowerSource.PluggedIn, "Plugged-in profile", -22_000, 2_450, 2_400, 68, 61),
            ];
            foreach (TelemetrySample sample in samples)
            {
                history.AddSample(sample);
            }
            FieldInfo latestField = typeof(MainViewModel).GetField(
                "latestLiveTelemetrySample",
                BindingFlags.Instance | BindingFlags.NonPublic)
                ?? throw new InvalidOperationException("Latest telemetry fixture hook was not found.");
            latestField.SetValue(ViewModel, samples[^1]);
        }
        RefreshTelemetryPresentation(rangeEndOverride: FeatureSnapshotTime.AddSeconds(35));

        static TelemetrySample Sample(
            int seconds,
            PowerSource source,
            string profile,
            int power,
            int fan1,
            int fan2,
            int cpu,
            int gpu) => new(
                FeatureSnapshotTime.AddSeconds(seconds),
                seconds + 1,
                TelemetrySource.LiveService,
                source,
                profile,
                power,
                fan1,
                fan2,
                cpu,
                gpu);
    }

    private void ApplyBatteryHistoryFixture(bool gaps = false)
    {
        DateTimeOffset start = FeatureSnapshotTime.AddHours(-24);
        var report = new WindowsBatteryReport(
            WindowsBatteryReportSource.WindowsPowerCfg,
            FeatureSnapshotTime,
            start,
            FeatureSnapshotTime,
            new WindowsBatteryStatus(95_200, 82_600, 86.8, 184),
            gaps ?
            (WindowsBatteryReportInterval[])[
                Interval(2, 8, WindowsBatteryPowerSource.Battery,
                    WindowsBatteryActivity.Active, 86, 11_700),
                Interval(10, 22, WindowsBatteryPowerSource.Ac,
                    WindowsBatteryActivity.Active, 61, null),
            ] :
            (WindowsBatteryReportInterval[])[
                Interval(0, 4, WindowsBatteryPowerSource.Battery,
                    WindowsBatteryActivity.Active, 86, 11_700),
                Interval(4, 6, WindowsBatteryPowerSource.Unknown,
                    WindowsBatteryActivity.Unknown, null, null),
                Interval(6, 12, WindowsBatteryPowerSource.Ac,
                    WindowsBatteryActivity.Active, 61, null),
                Interval(12, 17, WindowsBatteryPowerSource.Battery,
                    WindowsBatteryActivity.Suspended, 96, null),
                Interval(17, 24, WindowsBatteryPowerSource.Battery,
                    WindowsBatteryActivity.Active, 94, 18_900),
            ]);
        FieldInfo reportField = typeof(WindowsBatteryHistoryViewModel).GetField(
            "report",
            BindingFlags.Instance | BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Battery report fixture hook was not found.");
        reportField.SetValue(BatteryHistoryViewModel, report);
        RefreshBatteryHistoryPresentation();

        WindowsBatteryReportInterval Interval(
            int startHour,
            int endHour,
            WindowsBatteryPowerSource source,
            WindowsBatteryActivity activity,
            double? chargePercent,
            long? discharged) => new(
                start.AddHours(startHour),
                start.AddHours(endHour),
                source,
                activity,
                chargePercent is { } percent ? (long)(82_600 * percent / 100) : null,
                82_600,
                discharged,
                chargePercent);
    }

    private void ApplyDisplayFixture(bool brightnessAvailable)
    {
        DisplayViewModel.ActivePowerSource = PowerSource.PluggedIn;
        DisplayViewModel.ProfilePersistenceAvailable = true;
        var snapshot = new DisplaySettingsSnapshot(
            IsAvailable: true,
            RefreshRateOptions:
            (DisplayRefreshRateOption[])[
                new DisplayRefreshRateOption("fixed-60", "60 Hz"),
                new DisplayRefreshRateOption("dynamic-48-240", "Dynamic (48â€“240 Hz)", true),
            ],
            SelectedRefreshRateKey: "dynamic-48-240",
            IsHdrSupported: true,
            IsHdrEnabled: false,
            ColorProfileOptions:
            (DisplayColorProfileOption[])[
                new DisplayColorProfileOption("native", "Native"),
                new DisplayColorProfileOption("srgb", "sRGB"),
            ],
            SelectedColorProfileKey: "srgb",
            DisplayName: "Built-in Razer display",
            Width: 2560,
            Height: 1600,
            BitsPerColorChannel: 10)
        {
            BrightnessPercent = brightnessAvailable ? (byte)65 : null,
            SupportedBrightnessLevels = brightnessAvailable
                ? (byte[])[0, 20, 35, 50, 65, 80, 100]
                : [],
        };
        MethodInfo apply = typeof(DisplaySettingsViewModel).GetMethod(
            "Apply",
            BindingFlags.Instance | BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Display presentation hook was not found.");
        apply.Invoke(DisplayViewModel, [snapshot, true]);
    }
}
#endif
