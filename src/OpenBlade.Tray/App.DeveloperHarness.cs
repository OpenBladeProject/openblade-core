using System.Diagnostics;
using System.Security.Principal;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using Microsoft.Windows.Globalization;
using OpenBlade.Contracts;
#if OPENBLADE_DEVELOPER_HARNESS
using OpenBlade.Localization;
#endif
using OpenBlade.Platform;
using OpenBlade.Session;
using Windows.Graphics;
using Windows.Graphics.Imaging;
using Windows.Storage.Streams;
using WinRT.Interop;
using XamlBorder = Microsoft.UI.Xaml.Controls.Border;
using XamlButton = Microsoft.UI.Xaml.Controls.Button;
using XamlContentDialog = Microsoft.UI.Xaml.Controls.ContentDialog;
using XamlColumnDefinition = Microsoft.UI.Xaml.Controls.ColumnDefinition;
using XamlGrid = Microsoft.UI.Xaml.Controls.Grid;
using XamlOrientation = Microsoft.UI.Xaml.Controls.Orientation;
using XamlRowDefinition = Microsoft.UI.Xaml.Controls.RowDefinition;
using XamlStackPanel = Microsoft.UI.Xaml.Controls.StackPanel;
using XamlTextBlock = Microsoft.UI.Xaml.Controls.TextBlock;

namespace OpenBlade.Tray;

/// <summary>
/// The one hook the product launch path accepts from the live-localization
/// smoke. It is compiled into every build so <c>RefreshLanguageAsync</c> keeps
/// one signature; only harness builds ever create an instance.
/// </summary>
public partial class App
{
    private sealed class LiveLocalizationSmokeContext(
        string reportPath,
        UiPreferenceStore preferenceStore)
    {
        public static readonly TimeSpan RefreshTimeout = TimeSpan.FromSeconds(8);
        public static readonly TimeSpan CleanupTimeout = TimeSpan.FromSeconds(5);

        public UiPreferenceStore PreferenceStore { get; } = preferenceStore;

        public void Report(string phase) => File.AppendAllText(
            reportPath,
            $"{DateTimeOffset.UtcNow:O} {phase}{Environment.NewLine}");

        public async Task RunPhaseAsync(
            string phase,
            Func<Task> operation,
            TimeSpan timeout)
        {
            Report(phase);
            try
            {
                await operation().WaitAsync(timeout);
            }
            catch (TimeoutException exception)
            {
                throw new LiveLocalizationSmokePhaseTimeoutException(
                    $"Live localization smoke phase '{phase}' exceeded "
                    + $"{timeout.TotalSeconds:0} seconds.",
                    exception);
            }
        }
    }

    private sealed class LiveLocalizationSmokePhaseTimeoutException(
        string message,
        Exception innerException)
        : TimeoutException(message, innerException);
}

#if OPENBLADE_DEVELOPER_HARNESS
/// <summary>
/// Developer-only smoke and localization-snapshot harnesses. Build checks
/// and the translator workflow start the Tray with one of the arguments or
/// environment variables below; an ordinary launch never enters this file.
/// </summary>
public partial class App
{
    private const string XamlStartupSmokeArgument = "--xaml-startup-smoke";
    private const string CaptionThemeSmokeArgument = "--caption-theme-smoke";
    private const string ResponsivePageHeaderSmokeArgument =
        "--responsive-page-header-smoke";
    private const string ResponsiveChoiceSelectorSmokeArgument =
        "--responsive-choice-selector-smoke";
    private const string PerformanceRowLayoutSmokeArgument =
        "--performance-row-layout-smoke";
    private const string LiveLocalizationSmokeArgument =
        "--live-localization-smoke";
    private const string LiveLocalizationSmokePreferencePathVariable =
        "OPENBLADE_LIVE_LOCALIZATION_SMOKE_PREFERENCE_PATH";
    private const string LocalizationSnapshotDirectoryVariable =
        "OPENBLADE_LOCALIZATION_SNAPSHOT_DIR";
    private const string LocalizationSnapshotPageVariable =
        "OPENBLADE_LOCALIZATION_SNAPSHOT_PAGE";

    /// <summary>
    /// Runs a developer harness when the launch requests one and returns
    /// whether the harness claimed the launch. The product launch sequence
    /// continues only when this returns <see langword="false"/>.
    /// </summary>
    private bool TryRunDeveloperHarness(string[] commandLineArguments)
    {
        if (commandLineArguments is [_, "--window-close-smoke", string closeReportPath])
        {
            _ = RunWindowCloseSmokeAsync(closeReportPath);
            return true;
        }
        if (commandLineArguments is [_, "--window-size-smoke", string sizeReportPath])
        {
            _ = RunWindowSizeSmokeAsync(sizeReportPath);
            return true;
        }
        if (commandLineArguments is [_, "--resource-performance-audit", string resourceReportPath])
        {
            _ = RunResourcePerformanceAuditAsync(resourceReportPath);
            return true;
        }
        if (commandLineArguments is [_, "--gpu-startup-smoke", string gpuStartupReportPath])
        {
            _ = RunGpuStartupSmokeAsync(gpuStartupReportPath);
            return true;
        }
        if (commandLineArguments is [_, "--performance-audit", string performanceReportPath])
        {
            _ = RunPerformanceAuditAsync(performanceReportPath);
            return true;
        }

        bool pseudoLocalizationRequested = string.Equals(
            Environment.GetEnvironmentVariable("OPENBLADE_PSEUDO_LOCALIZATION"),
            "1",
            StringComparison.Ordinal);
        string? localizationLanguage = Environment.GetEnvironmentVariable(
            LocalizationLanguageVariable);
        string? localizationSnapshotDirectory = Environment.GetEnvironmentVariable(
            LocalizationSnapshotDirectoryVariable);
        if (!string.IsNullOrWhiteSpace(localizationSnapshotDirectory))
        {
            _ = RunLocalizationSnapshotAsync(
                localizationSnapshotDirectory,
                pseudoLocalizationRequested,
                localizationLanguage);
            return true;
        }
        if (commandLineArguments is
            [_, "--live-reorder-smoke", string reorderReportPath])
        {
            _ = RunLiveReorderSmokeAsync(reorderReportPath);
            return true;
        }
        if (commandLineArguments is
            [_, ResponsivePageHeaderSmokeArgument, string headerSmokeReportPath])
        {
            _ = RunResponsivePageHeaderSmokeAsync(headerSmokeReportPath);
            return true;
        }
        if (commandLineArguments is
            [_, ResponsiveChoiceSelectorSmokeArgument, string selectorSmokeReportPath])
        {
            _ = RunResponsiveChoiceSelectorSmokeAsync(selectorSmokeReportPath);
            return true;
        }
        if (commandLineArguments is
            [_, PerformanceRowLayoutSmokeArgument, string performanceRowSmokeReportPath])
        {
            _ = RunPerformanceRowLayoutSmokeAsync(performanceRowSmokeReportPath);
            return true;
        }
        if (commandLineArguments is
            [_, PerformanceRowLayoutSmokeArgument, string performanceRowCapturePath, "--capture"])
        {
            _ = RunPerformanceRowLayoutSmokeAsync(performanceRowCapturePath, captureSnapshots: true);
            return true;
        }
        if (commandLineArguments is
            [_, LiveLocalizationSmokeArgument, string localizationSmokeReportPath])
        {
            _ = RunLiveLocalizationSmokeAsync(
                localizationSmokeReportPath,
                Environment.GetEnvironmentVariable(
                    LiveLocalizationSmokePreferencePathVariable));
            return true;
        }
        if (commandLineArguments is [_, CaptionThemeSmokeArgument, string captionReportPath])
        {
            _ = RunCaptionThemeSmokeAsync(captionReportPath);
            return true;
        }
        if (commandLineArguments is [_, XamlStartupSmokeArgument, string smokeReportPath])
        {
            try
            {
                RunXamlStartupSmoke(
                    smokeReportPath,
                    pseudoLocalizationRequested,
                    localizationLanguage);
            }
            catch (Exception exception)
            {
                File.WriteAllText(smokeReportPath, exception.ToString());
                Environment.Exit(1);
            }
            return true;
        }

        return false;
    }

    private static async Task RunCaptionThemeSmokeAsync(string reportPath)
    {
        try
        {
            MainWindow window = MainWindow.CreateLocalizationSnapshot();
            var root = (FrameworkElement)window.Content;
            ShowNoninteractiveSnapshotWindow(window);
            await WaitForSnapshotLayoutAsync();
            System.Reflection.MethodInfo applyTheme = typeof(MainWindow).GetMethod(
                "ApplyTheme",
                System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)
                ?? throw new InvalidOperationException("The window theme hook was not found.");

            async Task VerifyAsync(string phase)
            {
                await WaitForSnapshotLayoutAsync();
                TitleBarTheme expected = root.ActualTheme == ElementTheme.Dark
                    ? TitleBarTheme.Dark : TitleBarTheme.Light;
                RequireResponsiveSelector(
                    root.ActualTheme is ElementTheme.Light or ElementTheme.Dark
                        && window.AppWindow.TitleBar.PreferredTheme == expected,
                    $"{phase}: native captions did not match the resolved XAML theme.");
                File.AppendAllText(reportPath,
                    $"{phase}: XAML={root.ActualTheme}, captions={expected}{Environment.NewLine}");
            }

            File.WriteAllText(reportPath, "caption theme synchronization" + Environment.NewLine);
            foreach (ThemePreference preference in new[]
                { ThemePreference.Dark, ThemePreference.Light, ThemePreference.FollowWindows })
            {
                applyTheme.Invoke(window, [preference]);
                await VerifyAsync(preference.ToString());
            }
            // Change only the resolved XAML theme, leaving the saved preference alone.
            // This exercises the ActualThemeChanged path independently of ApplyTheme.
            foreach (ElementTheme theme in new[] { ElementTheme.Dark, ElementTheme.Light })
            {
                root.RequestedTheme = theme;
                await VerifyAsync("resolved theme change " + theme);
            }
            await window.DisposeAsync();
            window.Close();
            File.AppendAllText(reportPath, "completed" + Environment.NewLine);
            Environment.Exit(0);
        }
        catch (Exception exception)
        {
            File.AppendAllText(reportPath, exception.ToString());
            Environment.Exit(1);
        }
    }

    private void RunXamlStartupSmoke(
        string smokeReportPath,
        bool pseudoLocalizationRequested,
        string? localizationLanguage)
    {
        if (pseudoLocalizationRequested)
        {
            AssertPseudoResourcesLoaded();
        }
        else if (!string.IsNullOrWhiteSpace(localizationLanguage))
        {
            AssertRequestedResourcesLoaded(localizationLanguage);
        }
        File.WriteAllText(smokeReportPath, "enable visual styles");
        System.Windows.Forms.Application.EnableVisualStyles();
        File.WriteAllText(smokeReportPath, "construct main window");
        var smokeMainWindow = new MainWindow();
        if (pseudoLocalizationRequested ||
            !string.IsNullOrWhiteSpace(localizationLanguage))
        {
            AssertLocalizedXamlApplied(smokeMainWindow);
        }
        File.WriteAllText(smokeReportPath, "construct dashboard window");
        var smokeDashboardWindow = new TrayDashboardWindow(
            smokeMainWindow.ViewModel,
                WindowNative.GetWindowHandle(smokeMainWindow.HostWindow),
            _ => { });
        File.WriteAllText(smokeReportPath, "apply all-visible preferences");
        TrayDashboardPreference defaults = TrayDashboardPreferenceDefaults.Preference;
        smokeDashboardWindow.ApplyPreferences(defaults with
        {
            Controls = defaults.Controls!
                .Select(control => control with { IsVisible = true })
                .ToArray(),
            StatusItems = defaults.StatusItems!
                .Select(status => status with { IsVisible = true })
                .ToArray(),
            Sliders = defaults.Sliders!
                .Select(slider => slider with { IsVisible = true })
                .ToArray(),
        });
        File.WriteAllText(smokeReportPath, "dispose dashboard window");
        smokeDashboardWindow.Dispose();
        File.WriteAllText(smokeReportPath, "close main window");
        smokeMainWindow.Close();
        File.WriteAllText(smokeReportPath, "completed");
        Environment.Exit(0);
    }


    private async Task RunLiveLocalizationSmokeAsync(
        string smokeReportPath,
        string? preferencePath)
    {
        LiveLocalizationSmokeContext? smokeContext = null;
        try
        {
            smokeContext = new LiveLocalizationSmokeContext(
                smokeReportPath,
                string.IsNullOrWhiteSpace(preferencePath)
                    ? UiPreferenceStore.CreateDefault()
                    : new UiPreferenceStore(preferencePath));
            UnhandledException += (_, eventArgs) => smokeContext.Report(
                $"WinUI unhandled exception: {eventArgs.Exception}");
            smokeContext.Report("initialize smoke infrastructure");
            smokeContext.Report("load expected smoke preferences");
            UiPreferences expectedPreferences = await smokeContext.PreferenceStore
                .LoadAsync()
                .WaitAsync(LiveLocalizationSmokeContext.RefreshTimeout);
            SpecialKeyBindingPreference[] expectedBindings = expectedPreferences
                .EffectiveSpecialKeyBindings
                .ToArray();
            System.Windows.Forms.Application.EnableVisualStyles();
            processorPolicy = WindowsProcessorEfficiencyPolicy.Discover();
            uiDispatcherQueue = DispatcherQueue.GetForCurrentThread()
                ?? throw new InvalidOperationException(
                    "The localization smoke test requires a dispatcher thread.");
            startupRegistration = new WindowsStartupRegistration();
            string userSid = WindowsIdentity.GetCurrent().User?.Value
                ?? throw new InvalidOperationException("Current user SID is unavailable.");
            using Process currentProcess = Process.GetCurrentProcess();
            sessionAgentEventEndpoint = SessionAgentEventEndpoint.Create(
                new SecurityIdentifier(userSid),
                currentProcess.SessionId);
            trayIconThemeSource = new WindowsShellThemeSource(uiDispatcherQueue);

            LiveLocalizationSmokeCase[] cases =
            [
                new(
                    UiLanguagePreference.Russian,
                    "Язык приложения",
                    "Используйте язык интерфейса Windows или выберите язык. Изменения применяются сразу.",
                    "Как в Windows",
                    "Открыть",
                    "От аккумулятора",
                    "Сохраняет текущий параметр Windows.",
                    "По умолчанию",
                    "Сочетание клавиш",
                    "Действие клавиши M1"),
                new(
                    UiLanguagePreference.SimplifiedChinese,
                    "应用语言",
                    "使用 Windows 显示语言，或选择一种语言。更改会立即生效。",
                    "跟随 Windows 设置",
                    "打开",
                    "使用电池",
                    "保留当前 Windows 设置。",
                    "默认",
                    "键盘快捷键",
                    "M1 操作"),
                new(
                    UiLanguagePreference.English,
                    "App language",
                    "Use your Windows display language, or choose a language. Changes apply immediately.",
                    "Follow Windows",
                    "Open",
                    "On battery",
                    "Keeps the current Windows setting.",
                    "Default",
                    "Keyboard shortcut",
                    "Action for M1"),
            ];

            ApplyRuntimeLocalizationPreference(cases[0].Preference);
            MainWindow initialWindow = CreateMainWindow(
                startupRegistration,
                cases[0].Preference,
                smokeContext.PreferenceStore,
                UpdateCheckInterval.ManualOnly,
                suppressWhatsNew: true);
            AttachWindowSurfaces(initialWindow, sessionAgentEventEndpoint);
            await smokeContext.RunPhaseAsync(
                "initialize Russian window",
                () => windowInitializationTask,
                LiveLocalizationSmokeContext.RefreshTimeout);
            initialWindow.ShowAndActivate();
            CreateTrayIconHost();
            AssertLiveLocalizationState(cases[0], previousWindow: null);
            SpecialKeyBindingPreference[] initialBindings = initialWindow
                .SpecialKeyBindings
                .Select(binding => binding.ToPreference())
                .ToArray();
            if (!expectedBindings.SequenceEqual(initialBindings))
            {
                throw new InvalidOperationException(
                    "The localization smoke did not load the isolated M-key preferences.");
            }

            ITrayIconHost initialTrayIcon = trayIconHost
                ?? throw new InvalidOperationException(
                    "The localization smoke test did not create a tray icon.");
            await smokeContext.RunPhaseAsync(
                "refresh Russian to failed Chinese rollback",
                () => RefreshLanguageAsync(
                    UiLanguagePreference.SimplifiedChinese,
                    _ => throw new InvalidOperationException(
                        "Injected replacement tray icon failure."),
                    smokeContext),
                LiveLocalizationSmokeContext.RefreshTimeout);
            if (!ReferenceEquals(mainWindow, initialWindow)
                || !ReferenceEquals(trayIconHost, initialTrayIcon)
                || !initialWindow.IsWindowVisible)
            {
                throw new InvalidOperationException(
                    "A failed language refresh did not preserve the reachable tray shell.");
            }
            AssertLiveLocalizationState(cases[0], previousWindow: null);

            foreach (LiveLocalizationSmokeCase smokeCase in cases[1..])
            {
                MainWindow previousWindow = mainWindow
                    ?? throw new InvalidOperationException(
                        "The localization smoke test lost the main window.");
                SpecialKeyBindingPreference[] previousBindings = previousWindow
                    .SpecialKeyBindings
                    .Select(binding => binding.ToPreference())
                    .ToArray();
                bool expectMaximized = smokeCase.Preference
                    == UiLanguagePreference.SimplifiedChinese;
                if (expectMaximized
                    && previousWindow.AppWindow.Presenter is OverlappedPresenter presenter)
                {
                    presenter.Maximize();
                }

                await smokeContext.RunPhaseAsync(
                    $"refresh to {smokeCase.Preference}",
                    () => RefreshLanguageAsync(
                        smokeCase.Preference,
                        liveLocalizationSmokeContext: smokeContext),
                    LiveLocalizationSmokeContext.RefreshTimeout);
                AssertLiveLocalizationState(
                    smokeCase,
                    previousWindow,
                    expectMaximized);
                SpecialKeyBindingPreference[] refreshedBindings = mainWindow!
                    .SpecialKeyBindings
                    .Select(binding => binding.ToPreference())
                    .ToArray();
                if (!previousBindings.SequenceEqual(refreshedBindings))
                {
                    throw new InvalidOperationException(
                        "The language refresh changed invariant M-key bindings.");
                }
            }

            await smokeContext.RunPhaseAsync(
                "dispose live localization smoke surfaces",
                () => DisposeLiveLocalizationSmokeSurfacesAsync(smokeContext),
                LiveLocalizationSmokeContext.CleanupTimeout);
            smokeContext.Report("completed");
            Environment.Exit(0);
        }
        catch (Exception exception)
        {
            ReportLiveLocalizationSmokeFailure(
                smokeContext,
                smokeReportPath,
                exception);
            if (exception is LiveLocalizationSmokePhaseTimeoutException)
            {
                Environment.Exit(1);
                return;
            }
            if (smokeContext is not null)
            {
                try
                {
                    await smokeContext.RunPhaseAsync(
                        "dispose live localization smoke surfaces after failure",
                        () => DisposeLiveLocalizationSmokeSurfacesAsync(smokeContext),
                        LiveLocalizationSmokeContext.CleanupTimeout);
                }
                catch (Exception cleanupException)
                {
                    smokeContext.Report($"cleanup failed: {cleanupException}");
                }
            }
            Environment.Exit(1);
        }
    }

    private static void ReportLiveLocalizationSmokeFailure(
        LiveLocalizationSmokeContext? smokeContext,
        string smokeReportPath,
        Exception exception)
    {
        if (smokeContext is not null)
        {
            smokeContext.Report($"failed: {exception}");
            return;
        }

        File.WriteAllText(smokeReportPath, exception.ToString());
    }

    private void AssertLiveLocalizationState(
        LiveLocalizationSmokeCase smokeCase,
        MainWindow? previousWindow,
        bool expectMaximized = false)
    {
        MainWindow window = mainWindow
            ?? throw new InvalidOperationException(
                "The localization smoke test lost the main window.");
        if (previousWindow is not null && ReferenceEquals(window, previousWindow))
        {
            throw new InvalidOperationException(
                "The localization smoke test did not replace the main window.");
        }
        if (!window.IsWindowVisible
            || trayIconHost is not WinFormsTrayIconHost iconHost
            || trayDashboardWindow is null)
        {
            throw new InvalidOperationException(
                "The language refresh did not leave every interactive tray surface reachable.");
        }
        if (expectMaximized
            && window.AppWindow.Presenter is not OverlappedPresenter
            {
                State: OverlappedPresenterState.Maximized,
            })
        {
            throw new InvalidOperationException(
                "The language refresh did not preserve the maximized window state.");
        }

        AssertLiveLocalizationValue(
            smokeCase.ExpectedHeading,
            window.LocalizedAppLanguageHeading,
            "settings heading");
        AssertLiveLocalizationValue(
            smokeCase.ExpectedDescription,
            window.LocalizedAppLanguageDescription,
            "settings description");
        AssertLiveLocalizationValue(
            smokeCase.ExpectedSystemChoice,
            window.ViewModel.LanguageSelectionOptions[0].Label,
            "system language choice");
        AssertLiveLocalizationValue(
            smokeCase.ExpectedOpenMenuItem,
            iconHost.OpenMenuText,
            "tray menu");
        AssertLiveLocalizationValue(
            smokeCase.ExpectedBatteryProfile,
            window.ViewModel.ProfileComparisonOptions.Single(
                option => option.Source == PowerSource.Battery).Label,
            "battery profile option");
        AssertLiveLocalizationValue(
            smokeCase.ExpectedWindowsPowerModeDescription,
            window.ViewModel.AvailableWindowsPowerModeOptions[0].Description,
            "Windows power mode description");
        if (window.SpecialKeyBindings.Count != Enum.GetValues<SpecialKeySlot>().Length)
        {
            throw new InvalidOperationException(
                "The language refresh did not preserve every M-key binding row.");
        }

        SpecialKeyBindingViewModel m1 = window.SpecialKeyBindings.Single(
            binding => binding.Slot == SpecialKeySlot.M1);
        AssertLiveLocalizationValue(
            smokeCase.ExpectedDefaultAction,
            m1.AvailableActions.Single(
                option => option.Kind == SpecialKeyActionKind.Default).Label,
            "M1 default action");
        AssertLiveLocalizationValue(
            smokeCase.ExpectedKeyboardShortcutAction,
            m1.AvailableActions.Single(
                option => option.Kind == SpecialKeyActionKind.KeyboardShortcut).Label,
            "M1 keyboard shortcut action");
        AssertLiveLocalizationValue(
            smokeCase.ExpectedActionAccessibleName,
            m1.ActionAccessibleName,
            "M1 action accessibility name");
        AssertLiveLocalizationValue(
            m1.AvailableActions.Single(option => option.Kind == m1.SelectedAction.Kind).Label,
            m1.SelectedAction.Label,
            "M1 selected action");
    }

    private async Task DisposeLiveLocalizationSmokeSurfacesAsync(
        LiveLocalizationSmokeContext smokeContext)
    {
        DisposeSurfaceSafely("localization smoke tray icon", trayIconHost);
        trayIconHost = null;
        DisposeSurfaceSafely(
            "localization smoke performance notification host",
            performanceNotificationHost);
        performanceNotificationHost = null;
        DisposeSurfaceSafely(
            "localization smoke brightness OSD host",
            brightnessOsdHost);
        brightnessOsdHost = null;
        DisposeSurfaceSafely(
            "localization smoke dashboard window",
            trayDashboardWindow);
        trayDashboardWindow = null;
        if (mainWindow is not null)
        {
            DetachWindowEvents(mainWindow);
            smokeContext.Report("dispose current localization smoke window");
            await DisposeWindowSafelyAsync(mainWindow);
            await CloseWindowSafelyAsync(mainWindow);
            mainWindow = null;
        }
        DisposeSurfaceSafely(
            "localization smoke tray icon theme source",
            trayIconThemeSource);
        trayIconThemeSource = null;
    }

    private static void AssertLiveLocalizationValue(
        string expected,
        string actual,
        string surface)
    {
        if (!string.Equals(expected, actual, StringComparison.Ordinal))
        {
            throw new InvalidOperationException(
                $"Live localization did not update the {surface}: "
                + $"expected '{expected}', actual '{actual}'.");
        }
    }

    private async Task RunLocalizationSnapshotAsync(
        string outputDirectory,
        bool pseudoLocalizationRequested,
        string? localizationLanguage)
    {
        string? reportPath = null;
        string? requestedPage = Environment.GetEnvironmentVariable(
            LocalizationSnapshotPageVariable);
        bool captureGlobalSearch = requestedPage is "global-search" or "global-search-compact";
        bool compactGlobalSearch = requestedPage == "global-search-compact";
        MainWindow? snapshotMainWindow = null;
        TrayDashboardWindow? snapshotDashboardWindow = null;
        try
        {
            string resolvedDirectory = Path.GetFullPath(outputDirectory);
            reportPath = Path.Combine(resolvedDirectory, "snapshot-report.txt");
            Directory.CreateDirectory(resolvedDirectory);
            if (pseudoLocalizationRequested)
            {
                AssertPseudoResourcesLoaded();
            }
            else if (!string.IsNullOrWhiteSpace(localizationLanguage))
            {
                AssertRequestedResourcesLoaded(localizationLanguage);
            }

            System.Windows.Forms.Application.EnableVisualStyles();
            snapshotMainWindow = MainWindow.CreateLocalizationSnapshot();
            ApplyControlAvailabilitySnapshotState(snapshotMainWindow);
            if (pseudoLocalizationRequested ||
                !string.IsNullOrWhiteSpace(localizationLanguage))
            {
                AssertLocalizedXamlApplied(snapshotMainWindow);
            }
            snapshotMainWindow.AppWindow.Resize(new Windows.Graphics.SizeInt32(1120, 820));
            ShowNoninteractiveSnapshotWindow(snapshotMainWindow);
            await WaitForSnapshotLayoutAsync();
            string[] mainDestinations =
            {
                "home",
                "profiles",
                "telemetry",
                "laptop",
                "thx-audio",
                "thx-audio-headphones",
                "thx-audio-enhancements",
                "thx-audio-applications",
                "lighting",
                "display",
                "settings",
                "settings-appearance",
                "labs",
                "about",
                "whats-new",
                "stop-razer-software",
            };
            bool captureNarrowProfiles = string.Equals(
                requestedPage,
                "profiles-narrow",
                StringComparison.Ordinal);
            bool captureWideProfiles = string.Equals(
                requestedPage,
                "profiles-wide",
                StringComparison.Ordinal);
            bool captureProfilesVariant = captureNarrowProfiles || captureWideProfiles;
            bool captureTelemetryVariant = requestedPage is
                "telemetry-analysis" or "telemetry-narrow" or "telemetry-controls-narrow"
                or "telemetry-hover-edge" or "telemetry-dark"
                or "telemetry-range" or "telemetry-metrics" or "telemetry-color"
                or "telemetry-expired" or "telemetry-retention"
                or "telemetry-recording" or "telemetry-replay";
            bool captureBatteryReport = requestedPage?.StartsWith("telemetry-battery-report", StringComparison.Ordinal) == true;
            bool captureCoolingPad = requestedPage?.StartsWith("cooling-pad-", StringComparison.Ordinal) == true;
            bool captureLabsTarget = requestedPage is "labs-import-target" or "labs-60hz-target";
            bool captureFeatureSnapshot = captureCoolingPad || captureBatteryReport || captureTelemetryVariant || requestedPage is
                "profiles-applications" or "profiles-applications-empty"
                or "profiles-application-editor" or "profiles-application-editor-controls" or "profiles-application-discovery"
                or "profiles-application-discovery-empty" or "telemetry-empty" or "telemetry-disabled"
                or "display-brightness-known"
                or "display-brightness-unavailable";
            bool captureSnapTapFailure = string.Equals(
                requestedPage, "laptop-snap-tap-failed", StringComparison.Ordinal);
            bool captureSnapTapEnabled = string.Equals(
                requestedPage, "laptop-snap-tap-on", StringComparison.Ordinal)
                || requestedPage is "laptop-snap-tap-manual-driver" or "laptop-snap-tap-unsupported"
                    or "laptop-snap-tap-experimental";
            bool captureSnapTapInformation = string.Equals(
                requestedPage, "laptop-snap-tap-info", StringComparison.Ordinal);
            bool captureSnapTapDriverMissing = requestedPage is "laptop-snap-tap-driver"
                or "laptop-snap-tap-driver-installing" or "laptop-snap-tap-driver-installed"
                or "laptop-snap-tap-driver-unavailable" or "laptop-snap-tap-driver-restart"
                or "laptop-snap-tap-driver-failed" or "laptop-snap-tap-runtime-unavailable"
                or "laptop-snap-tap-driver-windows-update-unavailable"
                or "laptop-snap-tap-driver-windows-update-refused";
            string? driverSetupState = requestedPage switch
            {
                "laptop-snap-tap-manual-driver" => "manual",
                "laptop-snap-tap-unsupported" => "unsupported",
                "laptop-snap-tap-experimental" => "experimental",
                "laptop-snap-tap-driver-installing" => "installing",
                "laptop-snap-tap-driver-installed" => "installed",
                "laptop-snap-tap-driver-unavailable" => "unavailable",
                "laptop-snap-tap-runtime-unavailable" => "runtime-unavailable",
                "laptop-snap-tap-driver-windows-update-unavailable" => "windows-update-unavailable",
                "laptop-snap-tap-driver-windows-update-refused" => "windows-update-refused",
                "laptop-snap-tap-driver-restart" => "restart",
                "laptop-snap-tap-driver-failed" => "failed",
                _ => null,
            };
            bool captureSnapTap = captureSnapTapFailure || captureSnapTapEnabled || captureSnapTapInformation || captureSnapTapDriverMissing
                || string.Equals(requestedPage, "laptop-snap-tap", StringComparison.Ordinal);
            bool captureDischargeSettings = requestedPage == "settings-notifications";
            bool captureFanStop = requestedPage == "fan-stop";
            if (captureFanStop)
            {
                snapshotMainWindow.AppWindow.Resize(new Windows.Graphics.SizeInt32(1000, 1500));
            }
            if (!string.IsNullOrWhiteSpace(requestedPage)
                && !captureFanStop && !mainDestinations.Contains(requestedPage, StringComparer.Ordinal)
                && !captureProfilesVariant
                && !captureFeatureSnapshot
                && !captureLabsTarget
                && !captureSnapTap
                && !captureDischargeSettings
                && !captureGlobalSearch
                && !string.Equals(
                    requestedPage,
                    "tray-dashboard",
                    StringComparison.Ordinal))
            {
                throw new InvalidOperationException(
                    $"Unknown localization snapshot page '{requestedPage}'.");
            }
            IEnumerable<string> destinations = captureProfilesVariant || captureFeatureSnapshot || captureSnapTap
                || captureDischargeSettings || captureFanStop || captureLabsTarget || captureGlobalSearch
                ? (string[])[requestedPage!]
                : string.IsNullOrWhiteSpace(requestedPage)
                    ? mainDestinations
                    : mainDestinations.Where(destination => string.Equals(
                        destination,
                        requestedPage,
                        StringComparison.Ordinal));
            foreach (string destination in destinations)
            {
                bool captureTelemetrySource = destination is
                    "telemetry-recording" or "telemetry-replay";
                try
                {
                    Windows.Graphics.SizeInt32 snapshotSize = string.Equals(
                        destination,
                        "settings-appearance",
                        StringComparison.Ordinal)
                        ? new Windows.Graphics.SizeInt32(1920, 1000)
                        : string.Equals(
                            destination,
                            "profiles-narrow",
                            StringComparison.Ordinal)
                            ? new Windows.Graphics.SizeInt32(800, 820)
                            : string.Equals(
                                destination,
                                "profiles-wide",
                                StringComparison.Ordinal)
                                ? new Windows.Graphics.SizeInt32(1600, 900)
                                : new Windows.Graphics.SizeInt32(1120, 820);
                    if (captureCoolingPad && destination.EndsWith("-wide", StringComparison.Ordinal))
                    {
                        snapshotSize = new Windows.Graphics.SizeInt32(1600, 900);
                    }
                    if (captureCoolingPad && destination.EndsWith("-narrow", StringComparison.Ordinal))
                    {
                        snapshotSize = new Windows.Graphics.SizeInt32(800, 820);
                    }
                    if (destination is "profiles-applications"
                        or "profiles-applications-empty"
                        or "profiles-application-editor")
                    {
                        snapshotSize = new Windows.Graphics.SizeInt32(800, 900);
                    }
                    if (destination is "profiles-application-editor" or "profiles-application-editor-controls")
                    {
                        snapshotSize = new Windows.Graphics.SizeInt32(1120, 1100);
                    }
                    else if (destination is "profiles-application-discovery" or "profiles-application-discovery-empty")
                    {
                        snapshotSize = new Windows.Graphics.SizeInt32(1120, 900);
                    }
                    else if (destination is "telemetry-narrow" or "telemetry-controls-narrow" or "telemetry-battery-report-narrow"
                        or "telemetry-battery-report-gaps")
                    {
                        snapshotSize = new Windows.Graphics.SizeInt32(800, 1120);
                    }
                    else if (destination == "telemetry"
                        || destination.StartsWith("telemetry-", StringComparison.Ordinal))
                    {
                        snapshotSize = new Windows.Graphics.SizeInt32(1120, 1120);
                    }

                    else if (destination == "thx-audio-headphones")
                    {
                        snapshotSize = new Windows.Graphics.SizeInt32(800, 820);
                    }
                    if (captureGlobalSearch)
                    {
                        snapshotSize = new Windows.Graphics.SizeInt32(
                            (int)Math.Ceiling((compactGlobalSearch ? 800 : 1120)
                                * snapshotMainWindow.XamlRoot.RasterizationScale),
                            (int)Math.Ceiling(820 * snapshotMainWindow.XamlRoot.RasterizationScale));
                    }
                    if (captureSnapTap && !string.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable(
                        "OPENBLADE_LOCALIZATION_SNAPSHOT_KEYBOARD_INPUTS")))
                    {
                        snapshotSize = new Windows.Graphics.SizeInt32(800, 1120);
                    }
                    snapshotMainWindow.AppWindow.Resize(snapshotSize);
                    if (captureDischargeSettings)
                    {
                        snapshotMainWindow.AppWindow.Resize(new Windows.Graphics.SizeInt32(800, 1600));
                    }
                    if (destination is "telemetry-dark" or "telemetry-battery-report-dark"
                        && snapshotMainWindow.Content is XamlGrid telemetryRoot)
                    {
                        telemetryRoot.RequestedTheme = ElementTheme.Dark;
                        telemetryRoot.Background = new SolidColorBrush(Microsoft.UI.Colors.Black);
                    }
                    await WaitForSnapshotLayoutAsync();
                    string navigationDestination = destination switch
                    {
                        "settings-appearance" or "settings-notifications"
                            or "global-search" or "global-search-compact" => "settings",
                        "labs-import-target" or "labs-60hz-target" => "labs",
                        "profiles-applications" or "profiles-applications-empty"
                            or "profiles-application-editor" or "profiles-application-editor-controls" or "profiles-application-discovery"
                            or "profiles-application-discovery-empty" => "profiles",
                        _ when destination.StartsWith("telemetry-", StringComparison.Ordinal) => "telemetry",
                        "whats-new" => "about",
                        "stop-razer-software" => "home",
                        "fan-stop" => "home",

                        "display-brightness-known" or "display-brightness-unavailable" => "display",
                        _ when captureCoolingPad => "home",
                        _ when captureSnapTap => "laptop",
                        _ when destination.StartsWith("thx-audio", StringComparison.Ordinal) => "thx-audio",
                        _ when captureProfilesVariant => "profiles",
                        _ => destination,
                    };
                    snapshotMainWindow.SelectLocalizationSnapshotPage(navigationDestination);
                    await WaitForSnapshotLayoutAsync();
                    if (captureLabsTarget)
                    {
                        bool showRefreshRate = destination == "labs-60hz-target";
                        snapshotMainWindow.InvokeLabsGuideSnapshot(showRefreshRate);
                        await WaitForSnapshotLayoutAsync();
                        snapshotMainWindow.VerifyLabsGuideSnapshot(showRefreshRate);
                    }
                    if (string.Equals(
                        destination,
                        "settings-appearance",
                        StringComparison.Ordinal))
                    {
                        snapshotMainWindow.ShowLocalizationSnapshotSettingsAppearance();
                        await WaitForSnapshotLayoutAsync();
                    }
                    if (destination.StartsWith("thx-audio", StringComparison.Ordinal))
                    {
                        await snapshotMainWindow.ShowLocalizationSnapshotThxAudioAsync(destination);
                        await WaitForSnapshotLayoutAsync();
                    }
                    string? controlSnapshot = Environment.GetEnvironmentVariable(
                        "OPENBLADE_CONTROL_AVAILABILITY_SNAPSHOT_STATE");
                    if (destination == "lighting" && controlSnapshot == "rz0529-lighting")
                    {
                        snapshotMainWindow.ShowRz090529LightingZonesSnapshot();
                        await WaitForSnapshotLayoutAsync();
                    }
                    if (destination == "laptop" && (controlSnapshot?.StartsWith(
                            "one-shot-", StringComparison.Ordinal) == true
                        || controlSnapshot == "blade18-function-row"))
                    {
                        snapshotMainWindow.ShowLocalizationSnapshotOneShotControls();
                        await WaitForSnapshotLayoutAsync();
                    }
                    if (captureCoolingPad)
                    {
                        snapshotMainWindow.ShowCoolingPadSnapshot(destination["cooling-pad-".Length..]);
                        await WaitForSnapshotLayoutAsync();
                    }
                    if (captureSnapTap)
                    {
                        snapshotMainWindow.ShowLocalizationSnapshotSnapTap(captureSnapTapFailure, captureSnapTapEnabled, captureSnapTapDriverMissing, driverSetupState);
                        await WaitForSnapshotLayoutAsync();
                    }
                    if (captureGlobalSearch)
                    {
                        snapshotMainWindow.ShowGlobalSearchSnapshot(compactGlobalSearch);
                        await WaitForSnapshotLayoutAsync();
                        snapshotMainWindow.SetGlobalSearchSnapshotQuery("nightly", compactGlobalSearch);
                        await WaitForSnapshotLayoutAsync();
                    }
                    if ((captureFeatureSnapshot && !captureCoolingPad) || destination == "telemetry")
                    {
                        if (destination == "display-brightness-unavailable")
                        {
                            // Verify the known-to-unknown binding transition after template realization.
                            snapshotMainWindow.ShowLocalizationSnapshotFeature("display-brightness-known");
                            await WaitForSnapshotLayoutAsync();
                        }
                        if (destination == "telemetry" || destination.StartsWith("telemetry-", StringComparison.Ordinal))
                        {
                            await snapshotMainWindow.ViewModel.SetTelemetryEnabledAsync(
                                !captureBatteryReport && destination != "telemetry-disabled");
                        }
                        snapshotMainWindow.ShowLocalizationSnapshotFeature(destination);
                        if (captureTelemetrySource)
                        {
                            await snapshotMainWindow.PrepareLocalizationSnapshotTelemetrySourceAsync(
                                destination,
                                resolvedDirectory);
                        }
                        await WaitForSnapshotLayoutAsync();
                        if (destination is "profiles-application-editor" or "profiles-application-editor-controls")
                        {
                            snapshotMainWindow.VerifyLocalizationSnapshotApplicationEditorLock();
                        }
                        if (destination is "display-brightness-known" or "display-brightness-unavailable")
                        {
                            var slider = FindPerformanceSmokeDescendant<Microsoft.UI.Xaml.Controls.Slider>(
                                snapshotMainWindow.Content, "DisplayBrightnessSlider")
                                ?? throw new InvalidOperationException("The brightness slider was not realized.");
                            Visibility expected = destination == "display-brightness-known"
                                ? Visibility.Visible : Visibility.Collapsed;
                            if (slider.Parent is not XamlGrid host || host.Visibility != expected)
                            {
                                throw new InvalidOperationException("Brightness availability did not update the rendered slider host.");
                            }
                        }
                        if (destination == "profiles-application-editor-controls")
                        {
                            snapshotMainWindow.ShowLocalizationSnapshotApplicationEditorControls();
                            await WaitForSnapshotLayoutAsync();
                        }
                        if (destination == "profiles-application-discovery")
                        {
                            // Exercise real icon decoding using only this known local executable.
                            // Fictional game fixtures keep their neutral fallback icons.
                            var icon = await ApplicationExecutableIconLoader.LoadAsync(
                                Environment.ProcessPath!, CancellationToken.None)
                                ?? throw new InvalidOperationException("The local executable icon did not decode.");
                            if (icon.PixelWidth <= 0 || icon.PixelHeight <= 0)
                            {
                                throw new InvalidOperationException("The decoded executable icon was empty.");
                            }
                        }
                    }
                    if (captureSnapTapInformation)
                    {
                        await SaveFlyoutSnapshotAsync(
                            snapshotMainWindow,
                            snapshotMainWindow.GetLocalizationSnapshotSnapTapInformation(),
                            Path.Combine(resolvedDirectory, "snap-tap-information.png"));
                    }
                    if (destination is "telemetry-metrics" or "telemetry-color")
                    {
                        await SaveFlyoutSnapshotAsync(
                            snapshotMainWindow,
                            snapshotMainWindow.GetLocalizationSnapshotTelemetryFlyout(
                                color: destination == "telemetry-color"),
                            Path.Combine(resolvedDirectory, $"{destination}.png"));
                    }
                    if (captureTelemetryVariant || destination is "telemetry" or "telemetry-empty" or "telemetry-disabled")
                    {
                        snapshotMainWindow.VerifyLocalizationSnapshotTelemetry();
                    }
                    if (captureBatteryReport)
                    {
                        snapshotMainWindow.VerifyLocalizationSnapshotBatteryHistory(destination);
                    }
                    if (destination is "whats-new" or "stop-razer-software")
                    {
                        var xamlRoot = ((FrameworkElement)snapshotMainWindow.Content).XamlRoot;
                        XamlContentDialog dialog = destination == "whats-new"
                            ? snapshotMainWindow.CreateWhatsNewDialog()
                            : snapshotMainWindow.CreateRazerSoftwareStopConfirmation(
                                xamlRoot,
                                "• Razer Chroma SDK Service\n• Razer Gaming Services Updater\n• RazerAppEngine.exe\n• razerwdl.exe");
                        var opened = new TaskCompletionSource(
                            TaskCreationOptions.RunContinuationsAsynchronously);
                        dialog.XamlRoot = xamlRoot;
                        dialog.Opened += (_, _) => opened.TrySetResult();
                        Task shown = dialog.ShowAsync().AsTask();
                        try
                        {
                            await opened.Task.WaitAsync(TimeSpan.FromSeconds(10));
                            await WaitForSnapshotLayoutAsync();
                            if (destination == "whats-new")
                            {
                                await SaveSnapshotAsync(
                                    dialog, Path.Combine(resolvedDirectory, "main-whats-new.png"));
                            }
                            else
                            {
                                await SaveSnapshotAsync(
                                    dialog, Path.Combine(resolvedDirectory, "main-stop-razer-software.png"));
                            }
                        }
                        finally
                        {
                            dialog.Hide();
                            await shown;
                        }
                    }
                    else
                    {
                        if (captureFanStop)
                        {
                            var stop = FindPerformanceSmokeDescendant<FrameworkElement>(snapshotMainWindow.Content, "FanStopCell")
                                ?? throw new InvalidOperationException("The Stop settings group was not realized.");
                            ExpandFanStopSnapshotSections(snapshotMainWindow, stop);
                            await WaitForSnapshotLayoutAsync();
                            stop.StartBringIntoView();
                            await WaitForSnapshotLayoutAsync();
                            await SaveSnapshotAsync(stop, Path.Combine(resolvedDirectory, "fan-stop.png"));
                        }
                        else
                        {
                            if (snapshotMainWindow.ReapplyLocalizationSnapshotScroll() is FrameworkElement scrollTarget)
                            {
                                await WaitForSnapshotLayoutAsync();
                                MainWindow.VerifyLocalizationSnapshotScroll(scrollTarget);
                            }
                            await SaveSnapshotAsync(
                                snapshotMainWindow.Content,
                                Path.Combine(resolvedDirectory, $"main-{destination}.png"));
                        }
                        if (destination is "profiles-wide" or "profiles-narrow")
                        {
                            await snapshotMainWindow.VerifyProfileNavigationAsync(destination == "profiles-narrow");
                        }
                        if (captureGlobalSearch)
                        {
                            FrameworkElement results = snapshotMainWindow.GetGlobalSearchSnapshotResults()
                                ?? throw new InvalidOperationException(
                                    "The global search results popup was not available for capture.");
                            string resultsName = compactGlobalSearch
                                ? "global-search-results-compact.png"
                                : "global-search-results.png";
                            await SaveSnapshotAsync(results, Path.Combine(resolvedDirectory, resultsName));
                            await snapshotMainWindow.VerifyGlobalSearchSnapshotNavigationAsync(compactGlobalSearch);
                        }
                    }
                }
                finally
                {
                    if (captureTelemetrySource)
                    {
                        await snapshotMainWindow.CleanupLocalizationSnapshotTelemetrySourceAsync();
                    }
                }
            }

            if (string.IsNullOrWhiteSpace(requestedPage)
                || string.Equals(
                    requestedPage,
                    "tray-dashboard",
                    StringComparison.Ordinal))
            {
                snapshotDashboardWindow = new TrayDashboardWindow(
                    snapshotMainWindow.ViewModel,
                    WindowNative.GetWindowHandle(snapshotMainWindow.HostWindow),
                    _ => { });
                TrayDashboardPreference defaults = TrayDashboardPreferenceDefaults.Preference;
                snapshotDashboardWindow.ApplyPreferences(defaults with
                {
                    Controls = defaults.Controls!
                        .Select(control => control with { IsVisible = true })
                        .ToArray(),
                    StatusItems = defaults.StatusItems!
                        .Select(status => status with { IsVisible = true })
                        .ToArray(),
                    Sliders = defaults.Sliders!
                        .Select(slider => slider with { IsVisible = true })
                        .ToArray(),
                });
                if (snapshotDashboardWindow.Content is FrameworkElement dashboardRoot)
                {
                    dashboardRoot.RequestedTheme = ElementTheme.Light;
                }
                snapshotDashboardWindow.AppWindow.Resize(
                    new Windows.Graphics.SizeInt32(430, 760));
                ShowNoninteractiveSnapshotWindow(snapshotDashboardWindow);
                await WaitForSnapshotLayoutAsync();
                await SaveSnapshotAsync(
                    snapshotDashboardWindow.Content,
                    Path.Combine(resolvedDirectory, "tray-dashboard.png"));
            }

            await File.WriteAllTextAsync(
                reportPath,
                pseudoLocalizationRequested
                    ? "completed qps-ploc"
                    : $"completed {localizationLanguage ?? "en-US"}");
            Environment.Exit(0);
        }
        catch (Exception exception)
        {
            if (reportPath is not null)
            {
                try
                {
                    await File.WriteAllTextAsync(reportPath, exception.ToString());
                }
                catch (Exception reportException)
                {
                    Trace.TraceError(
                        "OpenBlade localization snapshot report failed: {0}",
                        reportException);
                }
            }
            else
            {
                Trace.TraceError(
                    "OpenBlade localization snapshot setup failed: {0}",
                    exception);
            }
            Environment.Exit(1);
        }
        finally
        {
            snapshotDashboardWindow?.Dispose();
            snapshotMainWindow?.Close();
        }
    }

    internal static bool HasDesktopShell => GetShellWindow() != 0;

    [System.Runtime.InteropServices.DllImport("user32.dll")]
    private static extern nint GetShellWindow();

    private static void ShowNoninteractiveSnapshotWindow(MainWindow window) =>
        ShowNoninteractiveSnapshotWindow(window.HostWindow);

    private static void ShowNoninteractiveSnapshotWindow(TrayDashboardWindow window) =>
        ShowNoninteractiveSnapshotWindow(window.HostWindow);

    private static void ShowNoninteractiveSnapshotWindow(Window window)
    {
        PrepareNoninteractiveSnapshotWindow(window);
        // Legacy private-desktop snapshots initialize x:Bind through activation.
        // Offscreen resource probes initialize bindings without activating.
        window.Activate();
        if (WindowsPopupPositioner.GetForegroundWindowHandle() == WindowNative.GetWindowHandle(window))
        {
            throw new InvalidOperationException("A snapshot window unexpectedly took foreground.");
        }
    }

    private static void PrepareNoninteractiveSnapshotWindow(MainWindow window) =>
        PrepareNoninteractiveSnapshotWindow(window.HostWindow);

    private static void PrepareNoninteractiveSnapshotWindow(Window window)
    {
        ((UIElement)window.Content).IsHitTestVisible = false;
#if OPENBLADE_DEVELOPER_HARNESS
        // Private test desktops have no Explorer shell; WinUI returns E_NOTIMPL
        // for switcher registration there. Rendering and layout still run.
        if (App.HasDesktopShell)
#endif
        {
            window.AppWindow.IsShownInSwitchers = false;
        }
        LocalizationSnapshotWindowInput.Apply(WindowNative.GetWindowHandle(window));
    }

    private static async Task WaitForSnapshotLayoutAsync()
    {
        // Let the built-in navigation transition finish before capturing geometry.
        await Task.Delay(1500);
        await Task.Yield();
    }

    private static void AssertPseudoResourcesLoaded()
    {
        const string visibleResourceKey = "MainWindow_ButtonCheckNow.Content";
        string visibleText = LocalizedResources.Get(
            visibleResourceKey,
            "Check now");
        string accessibleName = LocalizedResources.Get(
            "MainWindow_ButtonCheckNow.[using:Microsoft.UI.Xaml.Automation]AutomationProperties.Name",
            "Check GitHub for OpenBlade updates");
        string? resolvedLanguage = LocalizedResources.GetResolvedLanguage(
            visibleResourceKey);
        if (!visibleText.StartsWith("[!!", StringComparison.Ordinal)
            || !accessibleName.StartsWith("[!!", StringComparison.Ordinal)
            || !string.Equals(
                resolvedLanguage,
                "qps-ploc",
                StringComparison.OrdinalIgnoreCase))
        {
            throw new InvalidOperationException(
                "The qps-ploc resource context did not load known visible and accessibility resources. "
                    + $"Visible='{visibleText}', accessible='{accessibleName}', "
                    + $"override='{ApplicationLanguages.PrimaryLanguageOverride}', "
                    + $"candidate='{resolvedLanguage ?? "<none>"}'.");
        }
    }

    private static void AssertRequestedResourcesLoaded(string language)
    {
        const string visibleResourceKey = "MainWindow_ButtonCheckNow.Content";
        string visibleText = LocalizedResources.Get(visibleResourceKey, "Check now");
        string accessibleName = LocalizedResources.Get(
            "MainWindow_ButtonCheckNow.[using:Microsoft.UI.Xaml.Automation]AutomationProperties.Name",
            "Check GitHub for OpenBlade updates");
        string? resolvedLanguage = LocalizedResources.GetResolvedLanguage(
            visibleResourceKey);
        bool supported = string.Equals(language, "zh-CN", StringComparison.OrdinalIgnoreCase)
            || string.Equals(language, "ru-RU", StringComparison.OrdinalIgnoreCase);
        if (supported)
        {
            if (string.Equals(visibleText, "Check now", StringComparison.Ordinal)
                || string.Equals(
                    accessibleName,
                    "Check GitHub for OpenBlade updates",
                    StringComparison.Ordinal)
                || !string.Equals(
                    resolvedLanguage,
                    language,
                    StringComparison.OrdinalIgnoreCase))
            {
                throw new InvalidOperationException(
                    $"The supported '{language}' resource context did not load known visible "
                        + "and accessibility resources. "
                        + $"Visible='{visibleText}', accessible='{accessibleName}', "
                        + $"override='{ApplicationLanguages.PrimaryLanguageOverride}', "
                        + $"candidate='{resolvedLanguage ?? "<none>"}'.");
            }
        }
        else if (!string.Equals(visibleText, "Check now", StringComparison.Ordinal)
            || !string.Equals(
                accessibleName,
                "Check GitHub for OpenBlade updates",
                StringComparison.Ordinal))
        {
            throw new InvalidOperationException(
                $"Unsupported localization language '{language}' did not fall back to en-US.");
        }
    }

    private static void AssertLocalizedXamlApplied(MainWindow mainWindow)
    {
        string expectedContent = LocalizedResources.Get(
            "MainWindow_ButtonCheckNow.Content",
            "Check now");
        string expectedAccessibleName = LocalizedResources.Get(
            "MainWindow_ButtonCheckNow.[using:Microsoft.UI.Xaml.Automation]AutomationProperties.Name",
            "Check GitHub for OpenBlade updates");
        if (!mainWindow.HasLocalizedCheckNowButton(expectedContent, expectedAccessibleName))
        {
            throw new InvalidOperationException(
                "Compiled XAML resources did not apply the resolved visible and accessibility text. "
                    + $"Expected content='{expectedContent}', accessible='{expectedAccessibleName}'. "
                    + "The named Settings-page button retained a different value.");
        }
    }

    private static async Task SaveFlyoutSnapshotAsync(
        MainWindow window,
        Microsoft.UI.Xaml.Controls.Flyout flyout,
        string path)
    {
        if (window.Content is not XamlGrid root || flyout.Content is not UIElement content)
        {
            throw new InvalidOperationException("The flyout snapshot requires a window root and content.");
        }

        // RenderTargetBitmap cannot capture Popup-hosted visuals. Render the
        // existing localized content with WinUI's real FlyoutPresenter in the
        // disconnected window tree instead; do not duplicate its text or styles.
        var presenter = new Microsoft.UI.Xaml.Controls.FlyoutPresenter
        {
            Style = flyout.FlyoutPresenterStyle ?? (Style)Current.Resources["DefaultFlyoutPresenterStyle"],
            HorizontalAlignment = Microsoft.UI.Xaml.HorizontalAlignment.Center,
            VerticalAlignment = VerticalAlignment.Center,
        };
        XamlGrid.SetRowSpan(presenter, Math.Max(1, root.RowDefinitions.Count));
        flyout.Content = null;
        try
        {
            presenter.Content = content;
            root.Children.Add(presenter);
            await WaitForSnapshotLayoutAsync();
            root.UpdateLayout();
            presenter.ApplyTemplate();
            presenter.UpdateLayout();
            // FlyoutPresenter itself is not a RenderTargetBitmap target. Its
            // applied template root contains the real surface, padding and text.
            await SaveSnapshotAsync(
                VisualTreeHelper.GetChild(presenter, 0), path, requireOpaqueSurface: true);
        }
        finally
        {
            root.Children.Remove(presenter);
            presenter.Content = null;
            flyout.Content = content;
        }
    }

    private static async Task SaveSnapshotAsync(
        object? content, string path, bool requireOpaqueSurface = false)
    {
        if (content is not UIElement element)
        {
            throw new InvalidOperationException(
                "The localization snapshot window has no renderable content.");
        }

        LocalizationSnapshotFrame stableFrame =
            await CaptureCanonicalSnapshotFrameAsync(element);
        var stabilization = Stopwatch.StartNew();
        while (true)
        {
            await Task.Delay(100);
            LocalizationSnapshotFrame candidate =
                await CaptureCanonicalSnapshotFrameAsync(element);
            if (stableFrame.Width == candidate.Width
                && stableFrame.Height == candidate.Height
                && stableFrame.Pixels.AsSpan().SequenceEqual(candidate.Pixels))
            {
                stableFrame = candidate;
                break;
            }

            if (stabilization.Elapsed >= TimeSpan.FromSeconds(10))
            {
                var stabilizationException = new InvalidOperationException(
                    "The localization snapshot did not produce two consecutive "
                        + "canonical frames within 10 seconds.");
                bool retained = LocalizationSnapshotFailureEvidence.TryWrite(
                    Environment.GetEnvironmentVariable(
                        LocalizationSnapshotFailureEvidence.DirectoryEnvironmentVariable),
                    "tray",
                    Path.GetFileNameWithoutExtension(path),
                    stableFrame.Width,
                    stableFrame.Height,
                    stableFrame.Pixels,
                    candidate.Width,
                    candidate.Height,
                    candidate.Pixels);
                if (!retained)
                {
                    Trace.TraceWarning(
                        "OpenBlade localization snapshot failure evidence could not be retained.");
                }
                throw stabilizationException;
            }

            stableFrame = candidate;
        }

        LocalizationSnapshotPixelCanonicalizer.RequireVisibleDetail(
            stableFrame.Pixels, requireOpaqueSurface);

        using var stream = new InMemoryRandomAccessStream();
        BitmapEncoder encoder = await BitmapEncoder.CreateAsync(
            BitmapEncoder.PngEncoderId,
            stream);
        encoder.SetPixelData(
            BitmapPixelFormat.Bgra8,
            BitmapAlphaMode.Premultiplied,
            checked((uint)stableFrame.Width),
            checked((uint)stableFrame.Height),
            96,
            96,
            stableFrame.Pixels);
        await encoder.FlushAsync();

        stream.Seek(0);
        using var reader = new DataReader(stream.GetInputStreamAt(0));
        await reader.LoadAsync(checked((uint)stream.Size));
        byte[] encoded = new byte[checked((int)stream.Size)];
        reader.ReadBytes(encoded);
        await File.WriteAllBytesAsync(path, encoded);
    }

    private static void SetSnapshotScrollIndicatorsToRest(DependencyObject element)
    {
        if (element is Microsoft.UI.Xaml.Controls.ScrollViewer viewer
            && viewer.IsLoaded && viewer.ActualWidth > 0 && viewer.ActualHeight > 0)
        {
            // Two equal frames can precede the native indicator's delayed fade.
            // Enter the shipped template's rest state directly for every capture;
            // scrolling, offsets and page visibility settings remain unchanged.
            if (!VisualStateManager.GoToState(viewer, "NoIndicator", useTransitions: false))
            {
                throw new InvalidOperationException(
                    "A realized snapshot ScrollViewer has no NoIndicator visual state.");
            }
        }

        if (element is Microsoft.UI.Xaml.Controls.Primitives.ScrollBar scrollBar
            && scrollBar.IsLoaded && scrollBar.ActualWidth > 0 && scrollBar.ActualHeight > 0)
        {
            // The viewer's NoIndicator state changes IndicatorMode, but the
            // child scrollbar still runs its own delayed rest-state storyboard.
            // Complete that native storyboard instead of changing layout or opacity.
            CompleteSnapshotScrollBarRestState(scrollBar);
        }

        int childCount = VisualTreeHelper.GetChildrenCount(element);
        for (int index = 0; index < childCount; index++)
        {
            SetSnapshotScrollIndicatorsToRest(VisualTreeHelper.GetChild(element, index));
        }
    }

    private static void CompleteSnapshotScrollBarRestState(
        Microsoft.UI.Xaml.Controls.Primitives.ScrollBar scrollBar)
    {
        if (!VisualStateManager.GoToState(scrollBar, "Collapsed", useTransitions: false)
            || !VisualStateManager.GoToState(scrollBar, "NoIndicator", useTransitions: false))
        {
            throw new InvalidOperationException(
                "A realized snapshot ScrollBar has no native rest states.");
        }

        bool indicatorStateCompleted = false;
        int childCount = VisualTreeHelper.GetChildrenCount(scrollBar);
        for (int index = 0; index < childCount; index++)
        {
            if (VisualTreeHelper.GetChild(scrollBar, index) is not FrameworkElement root)
            {
                continue;
            }

            foreach (VisualStateGroup group in VisualStateManager.GetVisualStateGroups(root))
            {
                if (group.Name is not ("ScrollingIndicatorStates" or "ConsciousStates"))
                {
                    continue;
                }

                string expectedState = group.Name == "ScrollingIndicatorStates"
                    ? "NoIndicator"
                    : "Collapsed";
                if (group.CurrentState?.Name != expectedState)
                {
                    throw new InvalidOperationException(
                        "A snapshot ScrollBar did not enter its native rest state.");
                }

                group.CurrentState.Storyboard?.SkipToFill();
                indicatorStateCompleted |= group.Name == "ScrollingIndicatorStates";
            }
        }

        if (!indicatorStateCompleted)
        {
            throw new InvalidOperationException(
                "A realized snapshot ScrollBar has no indicator-state storyboard root.");
        }
    }

    private static async Task<LocalizationSnapshotFrame>
        CaptureCanonicalSnapshotFrameAsync(UIElement element)
    {
        SetSnapshotScrollIndicatorsToRest(element);
        var bitmap = new RenderTargetBitmap();
        await bitmap.RenderAsync(element);
        if (bitmap.PixelWidth <= 0 || bitmap.PixelHeight <= 0)
        {
            throw new InvalidOperationException(
                "The localization snapshot window produced an empty image.");
        }

        Windows.Storage.Streams.IBuffer pixels = await bitmap.GetPixelsAsync();
        using var pixelReader = DataReader.FromBuffer(pixels);
        byte[] pixelBytes = new byte[checked((int)pixels.Length)];
        pixelReader.ReadBytes(pixelBytes);
        LocalizationSnapshotPixelCanonicalizer.Canonicalize(
            pixelBytes,
            bitmap.PixelWidth,
            bitmap.PixelHeight);
        return new LocalizationSnapshotFrame(
            bitmap.PixelWidth,
            bitmap.PixelHeight,
            pixelBytes);
    }

    private readonly record struct LocalizationSnapshotFrame(
        int Width,
        int Height,
        byte[] Pixels);

    private static async Task RunPerformanceRowLayoutSmokeAsync(
        string smokeReportPath,
        bool captureSnapshots = false)
    {
        try
        {
            File.WriteAllText(smokeReportPath, "construct laptop performance rows");
            MainWindow smokeWindow = MainWindow.CreateLocalizationSnapshot();
            FrameworkElement root = smokeWindow.Content as FrameworkElement
                ?? throw new InvalidOperationException("The main window root was not created.");
            var loaded = new TaskCompletionSource<bool>(
                TaskCreationOptions.RunContinuationsAsynchronously);
            root.Loaded += (_, _) => loaded.TrySetResult(true);
            smokeWindow.AppWindow.Resize(new Windows.Graphics.SizeInt32(1400, 900));
            if (captureSnapshots)
            {
                ShowNoninteractiveSnapshotWindow(smokeWindow);
            }
            else
            {
                smokeWindow.Activate();
            }
            await loaded.Task.WaitAsync(TimeSpan.FromSeconds(10));
            smokeWindow.SelectLocalizationSnapshotPage("laptop");
            await WaitForSnapshotLayoutAsync();

            (XamlBorder performanceRow, XamlStackPanel performanceText,
                ResponsiveChoiceSelector performanceSelector) =
                FindPerformanceSmokeRow(root, "DashboardPerformanceSelector", 2);
            (XamlBorder fanRow, XamlStackPanel fanText,
                ResponsiveChoiceSelector fanSelector) =
                FindPerformanceSmokeRow(root, "DashboardFanModeSelector", 1);
            LaptopPerformanceOption[] performanceOptions =
            [
                new(PerformancePreset.Balanced, "Balanced"),
                new(PerformancePreset.Silent, "Silent"),
                new(PerformancePreset.Custom, "Custom"),
            ];
            FanModeOption[] fanOptions =
            [
                new(FanMode.Automatic, "Automatic"),
                new(FanMode.ManualCurve, "Manual curve"),
                new(FanMode.Maximum, "Maximum"),
            ];
            // Programmatic authoritative selection does not raise the user command event.
            performanceSelector.ItemsSource = performanceOptions;
            performanceSelector.SelectedItem = performanceOptions[0];
            fanSelector.ItemsSource = fanOptions;
            fanSelector.SelectedItem = fanOptions[0];
            XamlTextBlock performanceTitle = performanceText.Children
                .OfType<XamlTextBlock>().First();
            XamlTextBlock hyperBoostDescription = performanceText.Children
                .OfType<XamlTextBlock>().Skip(1).First();
            XamlTextBlock fanTitle = fanText.Children.OfType<XamlTextBlock>().Single();
            XamlStackPanel laptopCardsHost = root.FindName("LaptopCardsHost")
                as XamlStackPanel
                ?? throw new InvalidOperationException(
                    "The rendered MainWindow did not contain the Laptop cards host.");
            Thickness compactPadding = (Thickness)root.Resources[
                "DashboardSingleLineRowPadding"];
            Thickness wrappedPadding = (Thickness)root.Resources[
                "DashboardWrappedTitleRowPadding"];
            double borderHeightDifference = Math.Abs(
                performanceRow.BorderThickness.Top + performanceRow.BorderThickness.Bottom
                    - fanRow.BorderThickness.Top - fanRow.BorderThickness.Bottom);
            double rowHeightTolerance = borderHeightDifference
                + 1 / (root.XamlRoot?.RasterizationScale ?? 1);
            string DescribeRows() => FormattableString.Invariant(
                $"host={laptopCardsHost.ActualWidth:F1}, performance={performanceRow.ActualHeight:F1}/{performanceRow.Padding}, fan={fanRow.ActualHeight:F1}/{fanRow.Padding}, titles={performanceTitle.ActualHeight:F1}/{fanTitle.ActualHeight:F1}, description={hyperBoostDescription.Visibility}/{hyperBoostDescription.ActualHeight:F1}");

            if (captureSnapshots)
            {
                var snapshotBackground = new SolidColorBrush(Microsoft.UI.Colors.White);
                performanceRow.Background = snapshotBackground;
                fanRow.Background = snapshotBackground;
            }

            AnimatedVisibility.SetIsVisible(performanceRow, true);
            AnimatedVisibility.SetIsVisible(fanRow, true);
            AnimatedVisibility.SetIsVisible(hyperBoostDescription, false);
            await WaitForSnapshotLayoutAsync();

            File.WriteAllText(smokeReportPath, "verify wide single-line row parity");
            RequireResponsiveSelector(
                performanceRow.Padding.Equals(compactPadding)
                    && fanRow.Padding.Equals(compactPadding)
                    && Math.Abs(performanceRow.ActualHeight - fanRow.ActualHeight) <= rowHeightTolerance,
                "The wide single-line performance row did not match the fan row: "
                    + DescribeRows());
            if (captureSnapshots)
            {
                await SaveSnapshotAsync(performanceRow, smokeReportPath + ".compact.png");
                await SaveSnapshotAsync(fanRow, smokeReportPath + ".fans.png");
            }

            File.WriteAllText(smokeReportPath, "show HyperBoost supporting copy");
            AnimatedVisibility.SetIsVisible(hyperBoostDescription, true);
            await WaitForSnapshotLayoutAsync();
            RequireResponsiveSelector(
                hyperBoostDescription.Visibility == Visibility.Visible
                    && performanceRow.Padding.Equals(wrappedPadding)
                    && performanceRow.ActualHeight > fanRow.ActualHeight + 1,
                "The HyperBoost description did not expand the performance row: "
                    + DescribeRows());
            if (captureSnapshots)
            {
                await SaveSnapshotAsync(performanceRow, smokeReportPath + ".description.png");
            }

            File.WriteAllText(smokeReportPath, "hide HyperBoost supporting copy");
            AnimatedVisibility.SetIsVisible(hyperBoostDescription, false);
            await WaitForSnapshotLayoutAsync();
            RequireResponsiveSelector(
                hyperBoostDescription.Visibility == Visibility.Collapsed
                    && performanceRow.Padding.Equals(compactPadding)
                    && Math.Abs(performanceRow.ActualHeight - fanRow.ActualHeight) <= rowHeightTolerance,
                "The performance row did not return to its compact height: "
                    + DescribeRows());

            File.WriteAllText(smokeReportPath, "constrain laptop cards");
            laptopCardsHost.Width = 310;
            laptopCardsHost.HorizontalAlignment = Microsoft.UI.Xaml.HorizontalAlignment.Left;
            await WaitForSnapshotLayoutAsync();
            RequireResponsiveSelector(
                performanceTitle.ActualHeight > fanTitle.ActualHeight + 1
                    && performanceRow.Padding.Equals(wrappedPadding)
                    && fanRow.Padding.Equals(compactPadding),
                "The constrained performance title did not use wrapped-row padding: "
                    + DescribeRows());
            if (captureSnapshots)
            {
                await SaveSnapshotAsync(performanceRow, smokeReportPath + ".wrapped.png");
            }

            File.WriteAllText(smokeReportPath, "verify HyperBoost warning and recovery");
            laptopCardsHost.Width = 450;
            await VerifyHyperBoostWarningLayoutAsync(
                smokeWindow, root, smokeReportPath, captureSnapshots);
            await VerifyGpuAppCleanupVisibilityAsync(
                smokeWindow, root, smokeReportPath, captureSnapshots);

            smokeWindow.Close();
            File.WriteAllText(smokeReportPath, "completed");
            Environment.Exit(0);
        }
        catch (Exception exception)
        {
            File.WriteAllText(smokeReportPath, exception.ToString());
            Environment.Exit(1);
        }
    }

    private static async Task VerifyGpuAppCleanupVisibilityAsync(
        MainWindow window,
        FrameworkElement root,
        string reportPath,
        bool captureSnapshots)
    {
        XamlBorder card = FindGpuAppCleanupCard(root)
            ?? throw new InvalidOperationException("The NVIDIA app card was not rendered.");
        XamlStackPanel host = FindPerformanceSmokeAncestor<XamlStackPanel>(card)
            ?? throw new InvalidOperationException("The NVIDIA app card host was not rendered.");
        if (captureSnapshots)
        {
            host.Background = new SolidColorBrush(Microsoft.UI.Colors.White);
        }
        SessionGpuApp app = new(101, 1001, "snapshot.exe", 0, true, null);
        SessionGpuResponse scan = new(
            SessionGpuIpc.ProtocolVersion,
            Guid.NewGuid(),
            SessionGpuOperationStatus.Succeeded,
            null,
            (SessionGpuApp[])[app],
            []);
        var coordinator = new GpuAppCleanupCoordinator(
            _ => Task.FromResult(scan),
            (_, _, _) => throw new InvalidOperationException("Snapshot must not close apps."),
            window.ViewModel.SetGpuAppCleanupVisibleAsync);

        await coordinator.ObserveAsync(CancellationToken.None);
        await WaitForSnapshotLayoutAsync();
        RequireResponsiveSelector(
            window.ViewModel.IsGpuAppCleanupVisible
                && AnimatedVisibility.GetIsVisible(card)
                && card.Visibility == Visibility.Visible
                && card.ActualHeight > 0,
            "An idle NVIDIA context holder did not show the bound card.");
        double visibleHostHeight = host.ActualHeight;
        if (captureSnapshots)
        {
            await SaveSnapshotAsync(host, reportPath + ".gpu-idle-holder.png");
        }

        scan = scan with { Apps = [] };
        await coordinator.ObserveAsync(CancellationToken.None);
        await WaitForSnapshotLayoutAsync();
        RequireResponsiveSelector(
            !window.ViewModel.IsGpuAppCleanupVisible
                && !AnimatedVisibility.GetIsVisible(card)
                && card.Visibility == Visibility.Collapsed
                && host.ActualHeight < visibleHostHeight - 1,
            "A successful empty NVIDIA scan did not collapse the bound card and its layout space.");
        if (captureSnapshots)
        {
            await SaveSnapshotAsync(host, reportPath + ".gpu-empty.png");
        }

        scan = scan with { Apps = (SessionGpuApp[])[app] };
        await coordinator.ObserveAsync(CancellationToken.None);
        await WaitForSnapshotLayoutAsync();
        RequireResponsiveSelector(
            card.Visibility == Visibility.Visible,
            "The NVIDIA app card did not return when an idle context holder returned.");
        scan = scan with { Apps = [] };
        await coordinator.ObserveAsync(CancellationToken.None);
        await WaitForSnapshotLayoutAsync();
        RequireResponsiveSelector(
            card.Visibility == Visibility.Collapsed,
            "A successful empty NVIDIA scan did not collapse the card.");
    }

    private static void ApplyControlAvailabilitySnapshotState(MainWindow window)
    {
        string? state = Environment.GetEnvironmentVariable(
            "OPENBLADE_CONTROL_AVAILABILITY_SNAPSHOT_STATE");
        if (string.IsNullOrEmpty(state))
        {
            return;
        }
        if (state is "fan-stop-off" or "fan-stop-on" or "fan-stop-paused" or "fan-stop-unsupported")
        {
            ApplyBatterySaverFanStopSnapshotState(window, state);
            return;
        }
        if (state is "direct-fan-stop-off" or "direct-fan-stop-on" or "direct-fan-stop-gated"
            or "direct-fan-stop-recovery" or "direct-fan-stop-unsupported"
            or "direct-fan-stop-starting" or "direct-fan-stop-returning" or "direct-fan-stop-guardian-unavailable"
            or "direct-fan-stop-settings" or "direct-fan-stop-settings-warning" or "direct-fan-stop-settings-paused" or "direct-fan-stop-settings-invalid")
        {
            ApplyDirectFanStopSnapshotState(window, state);
            return;
        }
        if (state is "source-reviewed-presets" or "source-reviewed-base" or "source-reviewed-unclassified")
        {
            ApplySourceReviewedPresetsSnapshotState(window, legacyBase: state != "source-reviewed-presets",
                unclassified: state == "source-reviewed-unclassified");
            return;
        }
        if (state is "experimental-custom" or "experimental-custom-usbc" or "custom-unknown-levels"
            or "hyperboost-usbc" or "hyperboost-usbc-blocked")
        {
            ApplyExperimentalCustomSnapshotState(window,
                usbC: state is not ("experimental-custom" or "custom-unknown-levels"),
                hyperBoostActive: state == "hyperboost-usbc",
                controllerBlocked: state == "hyperboost-usbc-blocked",
                unknownLevels: state == "custom-unknown-levels");
            return;
        }
        if (state == "blade18-paused")
        {
            ApplyExperimentalBatterySnapshotState(window, off: false, paused: true);
            return;
        }
        if (state is "blade18-battery" or "blade18-battery-off")
        {
            ApplyExperimentalBatterySnapshotState(window, state == "blade18-battery-off");
            return;
        }
        if (state == "rz0529-lighting")
        {
            ApplyRz0301IndependentLightingSnapshotState(window, populated: true, paused: false,
                hybrid: true, fullEffect: true, rz090529: true);
            return;
        }
        if (state is "rz0301-hybrid-lighting-unknown" or "rz0301-hybrid-lighting-static")
        {
            ApplyRz0301IndependentLightingSnapshotState(window, populated: true, paused: false,
                hybrid: true, fullEffect: state == "rz0301-hybrid-lighting-static");
            return;
        }
        if (state is "rz0301-lighting-unknown" or "rz0301-lighting-populated" or "rz0301-lighting-paused")
        {
            ApplyRz0301IndependentLightingSnapshotState(window,
                populated: state != "rz0301-lighting-unknown", paused: state == "rz0301-lighting-paused");
            return;
        }
        if (state is "blade18-breathing" or "blade18-wave")
        {
            ApplyExperimentalLightingSnapshotState(window, state == "blade18-wave");
            return;
        }
        if (state is not ("read-failure" or "controls-off" or "set-aside" or "set-aside-hyperboost" or "set-aside-fans-unread" or "takeover-refused" or "takeover-unavailable" or "controller-blocked" or "battery" or "unsupported"
            or "direct-manual" or "battery-drift" or "keyboard" or "labs-lighting"
            or "one-shot-unavailable" or "one-shot-checking" or "one-shot-confirmed" or "blade18-function-row"
            or "display-modes" or "display-modes-gpu-only" or "display-modes-unknown"))
        {
            throw new InvalidOperationException("Unknown control availability snapshot state.");
        }

        // Snapshot windows never start the service client. These states exercise
        // the real UI with synthetic observations and perform no device access.
        bool oneShot = state.StartsWith("one-shot-", StringComparison.Ordinal);
        bool oneShotConfirmed = state == "one-shot-confirmed";
        bool hostFunctionRow = state == "blade18-function-row";
        bool keyboard = state == "keyboard" || oneShot || hostFunctionRow;
        bool directManual = state == "direct-manual";
        bool driftedBattery = state == "battery-drift";
        bool fullPower = directManual || driftedBattery || keyboard;
        bool displayModes = state.StartsWith("display-modes", StringComparison.Ordinal);
        bool displayModesKnown = displayModes && state != "display-modes-unknown";
        bool unsupported = state == "unsupported";
        bool controllerBlocked = state == "controller-blocked";
        bool controlsOff = state == "controls-off";
        // A managed Service that waits for the user after damaged data was set aside.
        bool setAside = state.StartsWith("set-aside", StringComparison.Ordinal);
        // What a managed Service that did not take over the laptop publishes.
        bool takeoverRefused = state is "takeover-refused" or "takeover-unavailable";
        bool blocked = state == "read-failure" || controllerBlocked || unsupported || takeoverRefused;
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        if (hostFunctionRow)
        {
            profiles = profiles with
            {
                PluggedIn = profiles.PluggedIn with
                {
                    LaptopBehavior = new(null, FunctionKeyPrimaryMode.MultimediaKeys, null),
                },
            };
        }
        ServiceStatusSnapshot status = new(
            1, !unsupported && !controllerBlocked && !takeoverRefused, blocked || controlsOff || setAside,
            controllerBlocked ? (string[])["RazerAppEngine", "razerwdl"] : [],
            null, [], "Control availability snapshot",
            unsupported || controllerBlocked
                ? DeviceCapabilities.Unavailable()
                : DeviceCapabilities.SafeTargetDefaults() with
                {
                    OneShotLaptopControls = hostFunctionRow ? [] : oneShot
                        ? new HashSet<OneShotLaptopControl>
                        {
                            OneShotLaptopControl.StartupAnimation,
                            OneShotLaptopControl.FunctionKeyPrimary,
                            OneShotLaptopControl.GamingMode,
                        }
                        : keyboard
                            ? new HashSet<OneShotLaptopControl>
                            {
                                OneShotLaptopControl.FunctionKeyPrimary,
                                OneShotLaptopControl.GamingMode,
                            }
                            : new HashSet<OneShotLaptopControl>(),
                    HostManagedLaptopControls = hostFunctionRow
                        ? new HashSet<OneShotLaptopControl> { OneShotLaptopControl.FunctionKeyPrimary } : [],
                    SupportedLightingRefreshRates = state == "labs-lighting"
                        ? new HashSet<LightingRefreshRate> { LightingRefreshRate.ThirtyHz, LightingRefreshRate.SixtyHz }
                        : new HashSet<LightingRefreshRate>(),
                    SupportsDirectManualFanTransitions = directManual,
                    ChargeLimits = driftedBattery
                        ? new HashSet<int> { 70, 80 }
                        : directManual || setAside ? new HashSet<int> { 80 } : new HashSet<int>(),
                    SupportsBatteryProtectionOff = driftedBattery,
                    LocalDimming = controlsOff ? new LocalDimmingCapabilities(DeviceFeatureAccess.ReadOnly, SupportsClear: true) : null,
                    GpuModeAccess = displayModes ? DeviceFeatureAccess.ReadOnly : null,
                    NativePanelModeAccess = displayModes && state != "display-modes-gpu-only"
                        ? DeviceFeatureAccess.ReadOnly : null,
                },
            blocked || state == "set-aside-fans-unread" ? null : new ConfirmedDeviceState(
                fullPower ? PerformancePreset.Balanced : PerformancePreset.BatterySaver,
                state == "set-aside" ? FanMode.Fixed : FanMode.Automatic,
                driftedBattery ? new ConfirmedBatteryState(true, 70, false) : null,
                null)
            {
                HyperBoostActive = state == "set-aside-hyperboost",
                LocalDimmingActive = controlsOff ? true : null,
            },
            profiles,
            new DesiredDeviceState(
                new ResolvedSetting<PerformancePreset>(
                    fullPower ? PerformancePreset.Balanced : PerformancePreset.BatterySaver,
                    SettingValueSource.PowerProfile),
                new ResolvedSetting<FanMode>(FanMode.Automatic, SettingValueSource.PowerProfile),
                new ResolvedSetting<LightingSettings>(profiles.Battery.Lighting, SettingValueSource.PowerProfile),
                new DesiredBatteryState(profiles.BatteryPolicy, true, false)),
            takeoverRefused ? PowerSource.ExternalUnknown : fullPower ? PowerSource.PluggedIn : PowerSource.Battery,
            null, null, null, null, false)
        {
            UnsupportedLaptop = unsupported,
            IsExperimentalDevice = hostFunctionRow,
            ExperimentalSupportSource = hostFunctionRow ? "SynapseSourceBacked" : null,
            ObservationReason = state == "one-shot-checking"
                ? DeviceObservationReason.RefreshingControls : DeviceObservationReason.None,
            LiveReadings = state == "set-aside" ? new LiveReadings(null, 3200, 3100) : null,
            ControlsOffReason = controlsOff ? ControlsOffReason.FansNotReturned
                : setAside ? ControlsOffReason.RecordsSetAside
                : state == "takeover-unavailable" ? ControlsOffReason.TakeoverRecordsUnavailable
                : takeoverRefused ? ControlsOffReason.TakeoverRefused : ControlsOffReason.None,
            StartupAnimationEnabled = oneShotConfirmed ? true : null,
            FunctionKeyPrimary = keyboard && !hostFunctionRow && (!oneShot || oneShotConfirmed)
                ? FunctionKeyPrimaryMode.FunctionKeys : null,
            GamingModeEnabled = keyboard && (!oneShot || oneShotConfirmed) ? false : null,
            KeyboardDriverModeActive = keyboard && !hostFunctionRow ? true : null,
            GpuMode = !displayModesKnown ? null
                : state == "display-modes-gpu-only"
                    ? new GpuModeReadout(FirmwareGpuMode.DedicatedGpuOnly, ChangesInNvidiaControlPanel: false)
                    : new GpuModeReadout(FirmwareGpuMode.AdvancedOptimus, ChangesInNvidiaControlPanel: true),
            NativePanelMode = displayModesKnown && state != "display-modes-gpu-only"
                ? new NativePanelModeReadout(3840, 2400, 120) : null,
        };
        System.Reflection.MethodInfo applyStatus = typeof(MainViewModel).GetMethod(
            "ApplyStatus",
            System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Status presentation hook was not found.");
        applyStatus.Invoke(window.ViewModel, [status, false]);
        if (driftedBattery && !window.ViewModel.CanChangeBatteryProtection)
        {
            throw new InvalidOperationException(
                "Protection Off was unavailable for the admitted current battery limit.");
        }
        if (directManual)
        {
            window.ViewModel.PluggedInPerformanceEditor = PerformancePreset.Performance;
            window.ViewModel.PluggedInFanModeEditor = FanMode.Fixed;
            if (!window.ViewModel.SaveProfilesCommand.CanExecute(null))
            {
                throw new InvalidOperationException(
                    "The direct AC performance/manual-fan profile draft was not saveable.");
            }
        }
        System.Reflection.FieldInfo changingCards = typeof(MainWindow).GetField(
            "changingDashboardCards",
            System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Dashboard preference guard was not found.");
        changingCards.SetValue(window, true);
        try
        {
            window.DashboardCards.Add(new DashboardCardOption(
                driftedBattery ? DashboardCardKind.Battery : DashboardCardKind.Fans,
                driftedBattery ? "Battery" : "Fans", string.Empty, true));
        }
        finally
        {
            changingCards.SetValue(window, false);
        }
        System.Reflection.MethodInfo refreshCards = typeof(MainWindow).GetMethod(
            "RefreshDashboardCards",
            System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Dashboard presentation hook was not found.");
        refreshCards.Invoke(window, null);
    }

    private static void ApplySourceReviewedPresetsSnapshotState(MainWindow window, bool legacyBase = false,
        bool unclassified = false)
    {
        // Disconnected RZ09-0529 / 711 or RZ09-0300 / 582 fixture. Match the
        // reviewed production capability set; this never connects to the service.
        CustomPerformanceLevel[] levels =
            [CustomPerformanceLevel.Low, CustomPerformanceLevel.Medium, CustomPerformanceLevel.High];
        var combinations = new HashSet<CustomPerformanceCombination>();
        foreach (CustomPerformanceLevel cpu in levels)
        {
            foreach (CustomPerformanceLevel gpu in levels)
            {
                combinations.Add(new(cpu, gpu));
            }
        }
        var capabilities = new DeviceCapabilities(
            legacyBase ? new HashSet<PerformancePreset>
            { PerformancePreset.Balanced, PerformancePreset.Gaming, PerformancePreset.Creator }
            : new HashSet<PerformancePreset>
            {
                PerformancePreset.Balanced, PerformancePreset.Silent, PerformancePreset.Turbo,
                PerformancePreset.MaximumPower, PerformancePreset.Custom,
                PerformancePreset.BatteryBalanced, PerformancePreset.BatterySaver,
            },
            legacyBase ? new HashSet<FanMode> { FanMode.Automatic, FanMode.Fixed, FanMode.ManualCurve }
                : new HashSet<FanMode> { FanMode.Automatic },
            new HashSet<LightingEffect>(),
            legacyBase ? new HashSet<int>() : Enumerable.Range(10, 7).Select(value => value * 5).Append(100).ToHashSet(),
            SupportsBatteryProtectionOff: !legacyBase,
            SupportsTemporaryFullCharge: false)
        {
            CustomPerformance = legacyBase ? null : new(combinations) { SupportsMaximumFans = false },
            FanSpeedRange = legacyBase ? new FanSpeedRange(3500, 5500, 100) : null,
            FanSpeedRangesByPerformancePreset = legacyBase
                ? new Dictionary<PerformancePreset, FanSpeedRange>
                {
                    [PerformancePreset.Balanced] = new(3500, 5500, 100),
                    [PerformancePreset.Gaming] = new(3900, 5500, 100),
                    [PerformancePreset.Creator] = new(3900, 5500, 100),
                } : new Dictionary<PerformancePreset, FanSpeedRange>(),
            ReportsPerformanceWithManualFans = legacyBase,
            SupportsOrdinaryThermalControlOnUnclassifiedExternalPower = unclassified,
            SupportsBreathingColorSelection = false,
            SupportsWaveDirectionSelection = false,
        };
        PerformancePreset selected = legacyBase ? PerformancePreset.Creator : PerformancePreset.MaximumPower;
        PerformancePreset[] expected = legacyBase
            ? [PerformancePreset.Balanced, PerformancePreset.Gaming, PerformancePreset.Creator]
            : [PerformancePreset.Balanced, PerformancePreset.Silent, PerformancePreset.Turbo,
                PerformancePreset.MaximumPower, PerformancePreset.Custom,
                PerformancePreset.BatteryBalanced, PerformancePreset.BatterySaver];
        FanControlSettings fanControl = legacyBase
            ? new(FanMode.ManualCurve, 5500, new ManualFanCurve(
                (FanCurvePoint[])[new(40, 3900), new(50, 3900), new(60, 4200), new(70, 4600), new(80, 5000), new(90, 5500)],
                (FanCurvePoint[])[new(40, 3900), new(50, 3900), new(60, 4300), new(70, 4700), new(80, 5100), new(90, 5500)],
                true))
            : FanControlSettings.Default;
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        profiles = profiles with
        {
            PluggedIn = profiles.PluggedIn with
            {
                Performance = selected,
                Fans = fanControl.Mode,
                FanControl = legacyBase ? fanControl : profiles.PluggedIn.FanControl,
            },
            WindowsPowerModes = profiles.WindowsPowerModes with
            {
                Turbo = WindowsPowerMode.BestPerformance,
                MaximumPower = WindowsPowerMode.Balanced,
                Gaming = WindowsPowerMode.BestPerformance,
                Creator = WindowsPowerMode.Balanced,
            },
        };
        var status = new ServiceStatusSnapshot(
            1, true, false, [], null, [],
            legacyBase ? "Source-reviewed RZ09-0300 preset preview" : "Source-reviewed RZ09-0529 preset preview", capabilities,
            new ConfirmedDeviceState(selected, legacyBase ? FanMode.Fixed : FanMode.Automatic,
                legacyBase ? null : new ConfirmedBatteryState(true, 80, null), null), profiles,
            new DesiredDeviceState(
                new ResolvedSetting<PerformancePreset>(selected, unclassified
                    ? SettingValueSource.ConfirmedFirmwareState : SettingValueSource.PowerProfile),
                new ResolvedSetting<FanMode>(fanControl.Mode, unclassified
                    ? SettingValueSource.TemporaryOverride : SettingValueSource.PowerProfile),
                new ResolvedSetting<LightingSettings>(profiles.PluggedIn.Lighting, unclassified
                    ? SettingValueSource.ConfirmedFirmwareState : SettingValueSource.PowerProfile),
                new DesiredBatteryState(profiles.BatteryPolicy, true, false))
            { FanControl = legacyBase ? fanControl : null },
            unclassified ? PowerSource.ExternalUnknown : PowerSource.PluggedIn,
            LiveReadings: null,
            PerformanceOverride: null,
            FanOverride: unclassified
                ? new ManualOverride<FanMode>(fanControl.Mode, OverrideLifetime.UntilPowerSourceChange) : null,
            LightingOverride: null,
            FullChargeOverride: false)
        {
            ExternalPowerPresent = unclassified,
            FanControlOverride = unclassified ? fanControl : null,
            IsExperimentalDevice = true,
            AllowExperimentalFeatures = true,
            ExperimentalSupportSource = legacyBase ? "SynapseSourceBacked:RZ09-0300:582" : "SynapseSourceBacked:RZ09-0529:711",
        };
        System.Reflection.MethodInfo applyStatus = typeof(MainViewModel).GetMethod(
            "ApplyStatus", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Status presentation hook was not found.");
        applyStatus.Invoke(window.ViewModel, [status, false]);
        if (!window.ViewModel.AvailablePluggedInPerformanceOptions.Select(option => option.Value).SequenceEqual(
                expected))
        {
            throw new InvalidOperationException("The source-reviewed preset preview is incomplete.");
        }
        if (legacyBase && (window.ViewModel.SelectedFanMode != FanMode.ManualCurve
            || window.ViewModel.FixedFanSpeedMinimumRpm != 3900
            || window.ViewModel.FixedFanSpeedMaximumRpm != 5500
            || window.ViewModel.CpuFanCurveEditorPoints[^1].SpeedRpm != 5500
            || window.ViewModel.GpuFanCurveEditorPoints[^1].SpeedRpm != 5500))
        {
            throw new InvalidOperationException("The source-reviewed Creator curve preview lost its reviewed 5500-RPM intent.");
        }
    }

    private static void ApplyExperimentalCustomSnapshotState(
        MainWindow window,
        bool usbC = false,
        bool hyperBoostActive = false,
        bool controllerBlocked = false,
        bool unknownLevels = false)
    {
        // Disconnected preview only: no service connection or hardware operations.
        var custom = new CustomPerformanceSettings(CustomPerformanceLevel.Boost, CustomPerformanceLevel.High)
        { MaximumFans = true };
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        PowerSource source = usbC ? PowerSource.UsbC : PowerSource.PluggedIn;
        PowerProfile profile = (usbC ? profiles.UsbC : profiles.PluggedIn) with
        {
            Performance = PerformancePreset.Custom,
            CustomPerformance = custom,
        };
        profiles = usbC ? profiles with { UsbC = profile } : profiles with { PluggedIn = profile };
        var combinations = new HashSet<CustomPerformanceCombination>();
        foreach (CustomPerformanceLevel cpu in Enum.GetValues<CustomPerformanceLevel>())
        {
            foreach (CustomPerformanceLevel gpu in new[]
                { CustomPerformanceLevel.Low, CustomPerformanceLevel.Medium, CustomPerformanceLevel.High })
            {
                combinations.Add(new(cpu, gpu));
            }
        }
        DeviceCapabilities capabilities = DeviceCapabilities.Unavailable() with
        {
            PerformancePresets = new HashSet<PerformancePreset>
                { PerformancePreset.Balanced, PerformancePreset.Silent, PerformancePreset.Performance, PerformancePreset.Custom },
            CustomPerformance = new(combinations) { SupportsMaximumFans = true },
            FanModes = new HashSet<FanMode> { FanMode.Automatic },
            HyperBoostAccess = usbC ? DeviceFeatureAccess.ReadWrite : null,
            HyperBoostWithoutCoolingPadAccess = usbC ? DeviceFeatureAccess.ReadWrite : null,
            HyperBoostBaseModes = usbC ? new HyperBoostBaseModeCapabilities(
                DeviceFeatureAccess.ReadWrite,
                DeviceFeatureAccess.ReadWrite,
                DeviceFeatureAccess.ReadWrite) : null,
        };
        var status = new ServiceStatusSnapshot(
            1, true, false, controllerBlocked ? (string[])["RazerAppEngine"] : [], null, [],
            "Experimental Custom preview", capabilities,
            new ConfirmedDeviceState(PerformancePreset.Custom, FanMode.Automatic, null, null)
            { CustomPerformance = unknownLevels ? null : custom, HyperBoostActive = hyperBoostActive }, profiles,
            new DesiredDeviceState(
                new ResolvedSetting<PerformancePreset>(PerformancePreset.Custom, SettingValueSource.PowerProfile),
                new ResolvedSetting<FanMode>(FanMode.Automatic, SettingValueSource.PowerProfile),
                new ResolvedSetting<LightingSettings>(profile.Lighting, SettingValueSource.PowerProfile),
                new DesiredBatteryState(profiles.BatteryPolicy, false, false))
            { CustomPerformance = custom },
            source, null, null, null, null, false)
        {
            IsExperimentalDevice = true,
            AllowExperimentalFeatures = true,
            ExperimentalSupportSource = "UpstreamDerived",
            PadlessHyperBoostEligibility = PadlessHyperBoostEligibilityState.CoolingPadAbsent,
        };
        System.Reflection.MethodInfo applyStatus = typeof(MainViewModel).GetMethod(
            "ApplyStatus", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Status presentation hook was not found.");
        applyStatus.Invoke(window.ViewModel, [status, false]);
        if (!window.ViewModel.IsCustomMaximumFansVisible)
        {
            throw new InvalidOperationException("The experimental Maximum Fans preview is unavailable.");
        }
        if (usbC && (window.ViewModel.ActivePowerSource != PowerSource.UsbC
                || window.ViewModel.HyperBoostActive != hyperBoostActive
                || controllerBlocked != window.ViewModel.HasHyperBoostUnavailableReason
                || controllerBlocked == window.ViewModel.CanToggleHyperBoost))
        {
            throw new InvalidOperationException("The disconnected USB-C performance preview is incomplete.");
        }
        System.Reflection.FieldInfo changingCards = typeof(MainWindow).GetField(
            "changingDashboardCards", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Dashboard preference guard was not found.");
        changingCards.SetValue(window, true);
        try
        {
            window.DashboardCards.Add(new DashboardCardOption(
                DashboardCardKind.PowerMode, "Power mode", string.Empty, true));
        }
        finally
        {
            changingCards.SetValue(window, false);
        }
        typeof(MainWindow).GetMethod(
            "RefreshDashboardCards", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!
            .Invoke(window, null);
    }

    private static void ApplyDirectFanStopSnapshotState(MainWindow window, string state)
    {
        // Disconnected synthetic status only; this never acquires a hardware backend.
        bool starting = state == "direct-fan-stop-starting";
        bool returning = state == "direct-fan-stop-returning";
        bool owned = state is "direct-fan-stop-on" or "direct-fan-stop-recovery" || starting || returning;
        bool gated = state is "direct-fan-stop-gated" or "direct-fan-stop-unsupported" or "direct-fan-stop-guardian-unavailable";
        bool recovery = state == "direct-fan-stop-recovery";
        bool settingsPreview = state.StartsWith("direct-fan-stop-settings", StringComparison.Ordinal);
        bool warning = state == "direct-fan-stop-settings-warning";
        bool paused = state == "direct-fan-stop-settings-paused";
        var settings = FanStopSettings.Default with
        {
            EndMode = settingsPreview ? FanStopEndMode.Custom : FanStopEndMode.Auto,
            CpuLimitCelsius = warning ? 61 : 55,
            GpuLimitCelsius = warning ? 61 : 55,
            SecondsAboveLimit = warning ? 11 : 5,
            AutomaticEnabled = settingsPreview,
        };
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        var normal = new FanControlSettings(FanMode.Fixed, 3000, ManualFanCurve.Default);
        var status = new ServiceStatusSnapshot(
            1, true, recovery, [], null, [], "Fan stop preview",
            DeviceCapabilities.SafeTargetDefaults() with
            {
                HasFanStopTrialEvidence = state != "direct-fan-stop-unsupported",
                SupportsFanStop = !gated,
            },
            new ConfirmedDeviceState(PerformancePreset.Balanced, owned ? FanMode.Stop : FanMode.Fixed, null, null),
            profiles,
            new DesiredDeviceState(new(PerformancePreset.Balanced, SettingValueSource.PowerProfile),
                new(FanMode.Fixed, SettingValueSource.PowerProfile),
                new(profiles.Battery.Lighting, SettingValueSource.PowerProfile),
                new DesiredBatteryState(profiles.BatteryPolicy, false, false)),
            PowerSource.UsbC, null, null, null, null, false)
        {
            FanStopStatus = new(owned && !returning ? FanStopMode.Stop : FanStopMode.Automatic,
                starting ? FanStopState.Starting : returning ? FanStopState.ReturningToAutomatic : recovery ? FanStopState.RecoveryRequired : owned ? FanStopState.Stopped : gated ? FanStopState.Unavailable : FanStopState.Inactive,
                state == "direct-fan-stop-unsupported" ? FanStopUnavailableReason.UnsupportedDevice
                    : state == "direct-fan-stop-guardian-unavailable" ? FanStopUnavailableReason.GuardianUnavailable
                    : gated ? FanStopUnavailableReason.RecoveryNotValidated : FanStopUnavailableReason.None,
                CanStop: !gated && !owned, CanReturnToAutomatic: owned && !recovery,
                NormalFanControl: owned ? normal : null)
            {
                Settings = settings,
                AutomationState = paused ? FanStopAutomationState.Paused : settingsPreview ? FanStopAutomationState.Waiting : FanStopAutomationState.Disabled,
                AutomationPauseReason = paused ? FanStopAutomationPauseReason.ManualAuto : FanStopAutomationPauseReason.None,
            },
        };
        typeof(MainViewModel).GetMethod("ApplyStatus", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!
            .Invoke(window.ViewModel, [status, false]);
        // Dashboard pinning is independent of hardware state. Keep the tested
        // controls visible even when the current user's dashboard is empty.
        var changingCards = typeof(MainWindow).GetField("changingDashboardCards",
            System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!;
        changingCards.SetValue(window, true);
        try
        {
            window.DashboardCards.Add(new DashboardCardOption(
                DashboardCardKind.Fans, "Fans", string.Empty, true));
        }
        finally { changingCards.SetValue(window, false); }
        typeof(MainWindow).GetMethod("RefreshDashboardCards",
            System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!.Invoke(window, null);
    }

    private static void ExpandFanStopSnapshotSections(MainWindow window, FrameworkElement stop)
    {
        string? state = Environment.GetEnvironmentVariable("OPENBLADE_CONTROL_AVAILABILITY_SNAPSHOT_STATE");
        if (state?.StartsWith("direct-fan-stop-settings", StringComparison.Ordinal) == true)
        {
            var endExpander = FindPerformanceSmokeDescendant<Microsoft.UI.Xaml.Controls.Expander>(stop, "FanStopEndExpander")!;
            var automaticExpander = FindPerformanceSmokeDescendant<Microsoft.UI.Xaml.Controls.Expander>(stop, "AutomaticFanStopExpander")!;
            endExpander.IsExpanded = true;
            automaticExpander.IsExpanded = true;
            double savedCpuLimit = window.ViewModel.FanStopCpuLimit;
            endExpander.IsExpanded = false;
            if (!automaticExpander.IsExpanded || window.ViewModel.FanStopCpuLimit != savedCpuLimit
                || !window.ViewModel.AutomaticFanStopEnabled)
            {
                throw new InvalidOperationException("Stop sections did not fold independently while preserving settings.");
            }
            endExpander.IsExpanded = true;
            if (state == "direct-fan-stop-settings-invalid")
            {
                window.ViewModel.AutomaticFanStopCpuLimit = 55;
                window.ViewModel.AutomaticFanStopGpuLimit = 55;
            }
        }
    }

    private static void ApplyBatterySaverFanStopSnapshotState(MainWindow window, string state)
    {
        // Synthetic status in a disconnected snapshot window; no service or hardware access.
        bool requested = state is "fan-stop-on" or "fan-stop-paused";
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        FanControlSettings normal = FanControlSettings.Default;
        var status = new ServiceStatusSnapshot(
            1, true, false, [], null, [], "Fan stop preview",
            DeviceCapabilities.SafeTargetDefaults() with { SupportsBatterySaverFanStop = state != "fan-stop-unsupported" },
            new ConfirmedDeviceState(PerformancePreset.BatterySaver, requested ? FanMode.Stop : FanMode.Automatic, null, null),
            profiles,
            new DesiredDeviceState(
                new ResolvedSetting<PerformancePreset>(PerformancePreset.BatterySaver, SettingValueSource.PowerProfile),
                new ResolvedSetting<FanMode>(FanMode.Automatic, SettingValueSource.PowerProfile),
                new ResolvedSetting<LightingSettings>(profiles.Battery.Lighting, SettingValueSource.PowerProfile),
                new DesiredBatteryState(profiles.BatteryPolicy, false, false)),
            PowerSource.Battery, null, null, null, null, false)
        {
            BatterySaverFanStopStatus = new(requested, requested, state == "fan-stop-paused", normal),
        };
        System.Reflection.MethodInfo applyStatus = typeof(MainViewModel).GetMethod(
            "ApplyStatus", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Status presentation hook was not found.");
        applyStatus.Invoke(window.ViewModel, [status, false]);
    }
    private static void ApplyExperimentalBatterySnapshotState(MainWindow window, bool off, bool paused = false)
    {
        // Disconnected, synthetic observations: no service or hardware access.
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults() with { BatteryPolicy = BatteryPolicy.Create(73) };
        DeviceCapabilities capabilities = DeviceCapabilities.Unavailable() with
        {
            ChargeLimits = Enumerable.Range(50, 51).ToHashSet(),
            SupportsBatteryProtectionOff = true,
        };
        var status = new ServiceStatusSnapshot(
            1, true, paused, [], null, [], "Experimental Blade 18 battery preview",
            paused ? DeviceCapabilities.Unavailable() : capabilities,
            new ConfirmedDeviceState(PerformancePreset.Balanced, FanMode.Automatic,
                new ConfirmedBatteryState(!off, off ? null : 73, false), null), profiles,
            new DesiredDeviceState(
                new ResolvedSetting<PerformancePreset>(PerformancePreset.Balanced, SettingValueSource.PowerProfile),
                new ResolvedSetting<FanMode>(FanMode.Automatic, SettingValueSource.PowerProfile),
                new ResolvedSetting<LightingSettings>(profiles.PluggedIn.Lighting, SettingValueSource.PowerProfile),
                new DesiredBatteryState(profiles.BatteryPolicy, !off, false)),
            PowerSource.ExternalUnknown, null, null, null, null, false)
        {
            IsExperimentalDevice = true,
            AllowExperimentalFeatures = true,
            ExperimentalWritesPaused = paused,
            ExperimentalSupportSource = "UpstreamDerived",
        };
        System.Reflection.MethodInfo applyStatus = typeof(MainViewModel).GetMethod(
            "ApplyStatus", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Status presentation hook was not found.");
        applyStatus.Invoke(window.ViewModel, [status, false]);
    }

    private static void ApplyRz0301IndependentLightingSnapshotState(
        MainWindow window, bool populated, bool paused, bool hybrid = false, bool fullEffect = false, bool rz090529 = false)
    {
        // Synthetic observations only. Snapshot windows never start the service
        // client or native integration, and this fixture cannot access hardware.
        IndependentLightingSettings? controls = populated ? new(65, LogoLightingMode.Static) : null;
        if (rz090529)
        {
            controls = new(65, LogoLightingMode.Static, true, false);
        }
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        LightingSettings lighting = fullEffect
            ? LightingSettingsFactory.Static(new RgbColor(40, 170, 240), 65) with
            {
                ControlsKeyboardEffect = true,
                LogoMode = LogoLightingMode.Static,
            }
            : profiles.PluggedIn.Lighting with { IndependentControls = hybrid ? null : controls };
        profiles = profiles with { PluggedIn = profiles.PluggedIn with { Lighting = lighting } };
        DeviceCapabilities capabilities = DeviceCapabilities.Unavailable() with
        {
            PerformancePresets = new HashSet<PerformancePreset> { PerformancePreset.Balanced },
            FanModes = new HashSet<FanMode> { FanMode.Automatic },
            LightingEffects = hybrid
                ? new HashSet<LightingEffect> { LightingEffect.Off, LightingEffect.Static, LightingEffect.Spectrum, LightingEffect.Breathing, LightingEffect.Wave }
                : new HashSet<LightingEffect>(),
            SupportedBreathingColorModes = new HashSet<BreathingColorMode> { BreathingColorMode.Single, BreathingColorMode.Dual, BreathingColorMode.Random },
            SupportsWaveDirectionSelection = hybrid,
            SupportsKeyboardBrightness = true,
            SupportsIndependentLightingControls = true,
            LogoLightingModes = new HashSet<LogoLightingMode>
                { LogoLightingMode.Off, LogoLightingMode.Static, LogoLightingMode.Breathing },
        };
        if (rz090529)
        {
            capabilities = capabilities with
            {
                LightingEffects = Enum.GetValues<LightingEffect>().Where(effect => effect != LightingEffect.Sequence).ToHashSet(),
                SupportsVaporChamberLighting = true,
                SupportsTouchpadStatusIndicator = true,
                ObservedLightingZones = new HashSet<ObservedLightingZone> { ObservedLightingZone.Touchpad, ObservedLightingZone.UnderGlass },
            };
        }
        ServiceStatusSnapshot status = new(
            1, true, paused, [], null, [], rz090529
                ? "Source-reviewed RZ09-0529 lighting preview" : "Source-reviewed RZ09-0301 independent lighting preview",
            capabilities,
            new ConfirmedDeviceState(PerformancePreset.Balanced, FanMode.Automatic, null, null)
            { IndependentLighting = controls, Lighting = fullEffect ? lighting with { ControlsKeyboardEffect = false } : null, LogoLighting = controls?.LogoMode }, profiles,
            new DesiredDeviceState(
                new ResolvedSetting<PerformancePreset>(PerformancePreset.Balanced, SettingValueSource.PowerProfile),
                new ResolvedSetting<FanMode>(FanMode.Automatic, SettingValueSource.PowerProfile),
                new ResolvedSetting<LightingSettings>(lighting, SettingValueSource.PowerProfile),
                new DesiredBatteryState(profiles.BatteryPolicy, false, false)),
            PowerSource.PluggedIn, null, null, null, null, false)
        {
            IsExperimentalDevice = true,
            AllowExperimentalFeatures = true,
            ExperimentalSupportSource = rz090529
                ? "SynapseSourceBacked:RZ09-0529:711" : "SynapseSourceBacked:RZ09-0301:581",
            ExperimentalWritesPaused = paused,
        };
        System.Reflection.MethodInfo applyStatus = typeof(MainViewModel).GetMethod(
            "ApplyStatus", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Status presentation hook was not found.");
        if (paused)
        {
            applyStatus.Invoke(window.ViewModel, [status with
            {
                WritesBlocked = false, ExperimentalWritesPaused = false,
            }, false]);
            status = status with
            {
                Revision = 2,
                Capabilities = capabilities with
                {
                    SupportsKeyboardBrightness = false,
                    LogoLightingModes = new HashSet<LogoLightingMode>(),
                },
            };
        }
        applyStatus.Invoke(window.ViewModel, [status, false]);
        if (window.ViewModel.LightingBrightnessValueText != (populated ? "65" : "—")
            || window.ViewModel.SelectedLogoLightingModeOption?.Mode != controls?.LogoMode
            || window.ViewModel.IsKeyboardEffectSelectionVisible != hybrid
            || window.ViewModel.UsesIndependentLightingControls == fullEffect
            || window.ViewModel.LightingShowsPrimaryColor != fullEffect
            || window.ViewModel.IsKeyboardEffectUnconfirmed == fullEffect
            || window.ViewModel.IsLightingApplyPending || window.ViewModel.CanControlLighting == paused)
        {
            throw new InvalidOperationException("The independent lighting preview state is incomplete.");
        }
    }

    private static void ApplyExperimentalLightingSnapshotState(MainWindow window, bool wave)
    {
        // Synthetic, disconnected status exercises the source-backed pickers without opening hardware.
        LightingSettings lighting = (wave
            ? LightingSettingsFactory.Wave(LightingDirection.Rightward, 77)
            : LightingSettingsFactory.BreathingRandom(77)) with
        { LogoMode = LogoLightingMode.Static };
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        profiles = profiles with { PluggedIn = profiles.PluggedIn with { Lighting = lighting } };
        DeviceCapabilities capabilities = DeviceCapabilities.Unavailable() with
        {
            PerformancePresets = new HashSet<PerformancePreset> { PerformancePreset.Balanced, PerformancePreset.Silent, PerformancePreset.Performance },
            LightingEffects = new HashSet<LightingEffect> { LightingEffect.Off, LightingEffect.Spectrum, LightingEffect.Breathing, LightingEffect.Wave },
            SupportsKeyboardBrightness = true,
            LogoLightingModes = new HashSet<LogoLightingMode>(Enum.GetValues<LogoLightingMode>()),
            SupportsBreathingColorSelection = true,
            SupportedBreathingColorModes = new HashSet<BreathingColorMode>(Enum.GetValues<BreathingColorMode>()),
            SupportsWaveDirectionSelection = true,
            HostManagedLaptopControls = new HashSet<OneShotLaptopControl> { OneShotLaptopControl.GamingMode },
        };
        ServiceStatusSnapshot status = new(
            1, true, false, [], null, [], "Experimental Blade 18 lighting preview",
            capabilities,
            new ConfirmedDeviceState(PerformancePreset.Balanced, FanMode.Automatic, null, lighting)
            { LogoLighting = LogoLightingMode.Static },
            profiles,
            new DesiredDeviceState(
                new ResolvedSetting<PerformancePreset>(PerformancePreset.Balanced, SettingValueSource.PowerProfile),
                new ResolvedSetting<FanMode>(FanMode.Automatic, SettingValueSource.PowerProfile),
                new ResolvedSetting<LightingSettings>(lighting, SettingValueSource.PowerProfile),
                new DesiredBatteryState(profiles.BatteryPolicy, true, false)),
            PowerSource.ExternalUnknown, null, null, null, null, false)
        {
            IsExperimentalDevice = true,
            AllowExperimentalFeatures = true,
            ExperimentalSupportSource = "UpstreamDerived",
        };
        System.Reflection.MethodInfo applyStatus = typeof(MainViewModel).GetMethod(
            "ApplyStatus",
            System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Status presentation hook was not found.");
        applyStatus.Invoke(window.ViewModel, [status, false]);
        window.ViewModel.LightingEffectEditor = lighting.Effect;
    }

    private static XamlBorder? FindGpuAppCleanupCard(DependencyObject root)
    {
        int childCount = VisualTreeHelper.GetChildrenCount(root);
        for (int index = 0; index < childCount; index++)
        {
            DependencyObject child = VisualTreeHelper.GetChild(root, index);
            if (child is XamlTextBlock { Text: "Apps using the NVIDIA GPU" } title)
            {
                return FindPerformanceSmokeAncestor<XamlBorder>(title);
            }

            if (FindGpuAppCleanupCard(child) is XamlBorder card)
            {
                return card;
            }
        }

        return null;
    }

    private static async Task VerifyHyperBoostWarningLayoutAsync(
        MainWindow window,
        FrameworkElement root,
        string reportPath,
        bool captureSnapshots)
    {
        // Snapshot windows never start their service client. Feed the real
        // presentation path with synthetic status, without any device access.
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        ServiceStatusSnapshot status = new(
            1, true, false,
            (string[])["Razer Chroma SDK Service", "RazerAppEngine", "Razer Gaming Services Updater", "razerwdl"],
            null, [], "Ready",
            DeviceCapabilities.SafeTargetDefaults() with
            {
                HyperBoostAccess = DeviceFeatureAccess.ReadWrite,
                HyperBoostWithoutCoolingPadAccess = DeviceFeatureAccess.ReadWrite,
            },
            new ConfirmedDeviceState(PerformancePreset.Balanced, FanMode.Automatic, null, null)
            {
                HyperBoostActive = false,
            },
            profiles,
            new DesiredDeviceState(
                new ResolvedSetting<PerformancePreset>(PerformancePreset.Balanced, SettingValueSource.PowerProfile),
                new ResolvedSetting<FanMode>(FanMode.Automatic, SettingValueSource.PowerProfile),
                new ResolvedSetting<LightingSettings>(profiles.PluggedIn.Lighting, SettingValueSource.PowerProfile),
                new DesiredBatteryState(profiles.BatteryPolicy, true, false)),
            PowerSource.PluggedIn, null, null, null, null, false)
        {
            PadlessHyperBoostEligibility = PadlessHyperBoostEligibilityState.CoolingPadAbsent,
        };
        System.Reflection.MethodInfo applyStatus = typeof(MainViewModel).GetMethod(
            "ApplyStatus",
            System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Status presentation hook was not found.");
        applyStatus.Invoke(window.ViewModel, [status, false]);
        await WaitForSnapshotLayoutAsync();
        Microsoft.UI.Xaml.Controls.InfoBar warning =
            FindPerformanceSmokeDescendant<Microsoft.UI.Xaml.Controls.InfoBar>(
                root, "HyperBoostUnavailableInfoBar")
            ?? throw new InvalidOperationException("The HyperBoost warning was not rendered.");
        RequireResponsiveSelector(
            warning.IsOpen && warning.ActualHeight > 0
                && warning.Message.Contains("RazerAppEngine", StringComparison.Ordinal)
                && !warning.Message.Contains("Razer Chroma SDK Service", StringComparison.Ordinal)
                && !warning.Message.Contains("Razer Gaming Services Updater", StringComparison.Ordinal)
                && !warning.Message.Contains("razerwdl", StringComparison.Ordinal),
            "The HyperBoost warning did not show the thermal blockers.");
        if (captureSnapshots)
        {
            await SaveSnapshotAsync(root, reportPath + ".hyperboost-main.png");
        }

        var popup = new TrayDashboardWindow(
            window.ViewModel,
            WindowNative.GetWindowHandle(window.HostWindow),
            _ => { });
        double scale = root.XamlRoot?.RasterizationScale ?? 1;
        popup.AppWindow.Resize(new Windows.Graphics.SizeInt32(
            (int)(360 * scale),
            (int)(TrayDashboardLayoutPolicy.CalculatePreferredHeight() * scale)));
        if (captureSnapshots)
        {
            ShowNoninteractiveSnapshotWindow(popup);
        }
        else
        {
            popup.Activate();
        }
        System.Reflection.MethodInfo showDetail = typeof(TrayDashboardWindow).GetMethod(
            "ShowDetail",
            System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)
            ?? throw new InvalidOperationException("Performance detail hook was not found.");
        showDetail.Invoke(popup, [TrayDashboardControlKind.Performance, "Performance"]);
        await WaitForSnapshotLayoutAsync();
        FrameworkElement popupRoot = (FrameworkElement)popup.Content;
        Microsoft.UI.Xaml.Controls.InfoBar popupWarning =
            FindPerformanceSmokeDescendant<Microsoft.UI.Xaml.Controls.InfoBar>(
                popupRoot, "TrayHyperBoostUnavailableInfoBar")
            ?? throw new InvalidOperationException("The tray HyperBoost warning was not rendered.");
        RequireResponsiveSelector(
            popupWarning.IsOpen && popupWarning.ActualHeight > 0
                && popupWarning.ActualWidth > 0
                && popupWarning.ActualWidth <= popupRoot.ActualWidth - 27,
            "The tray HyperBoost warning was missing or wider than its viewport.");
        if (captureSnapshots)
        {
            await SaveSnapshotAsync(popupRoot, reportPath + ".hyperboost-tray.png");
        }

        applyStatus.Invoke(window.ViewModel, [status with
        {
            Revision = 2,
            PotentialControllers = (string[])["Razer Chroma SDK Service"],
        }, false]);
        await WaitForSnapshotLayoutAsync();
        RequireResponsiveSelector(
            window.ViewModel.CanToggleHyperBoost && !warning.IsOpen && !popupWarning.IsOpen,
            "Clearing thermal blockers did not remove both HyperBoost warnings.");
        popup.Close();
    }

    private static (XamlBorder Row, XamlStackPanel Text, ResponsiveChoiceSelector Selector)
        FindPerformanceSmokeRow(
        DependencyObject root,
        string selectorName,
        int expectedTextBlocks)
    {
        ResponsiveChoiceSelector selector =
            FindPerformanceSmokeDescendant<ResponsiveChoiceSelector>(root, selectorName)
            ?? throw new InvalidOperationException($"Missing '{selectorName}'.");
        XamlGrid grid = FindPerformanceSmokeAncestor<XamlGrid>(selector)
            ?? throw new InvalidOperationException($"Missing '{selectorName}' row grid.");
        XamlBorder row = FindPerformanceSmokeAncestor<XamlBorder>(grid)
            ?? throw new InvalidOperationException($"Missing '{selectorName}' row border.");
        XamlStackPanel? text = grid.Children.OfType<XamlStackPanel>()
            .SingleOrDefault(candidate =>
                XamlGrid.GetColumn(candidate) == 0
                && candidate.Children.OfType<XamlTextBlock>().Count() == expectedTextBlocks);
        return (row, text ?? throw new InvalidOperationException(
            $"The rendered '{selectorName}' did not have its expected text stack."), selector);
    }

    private static T? FindPerformanceSmokeDescendant<T>(DependencyObject root, string name)
        where T : FrameworkElement
    {
        int childCount = VisualTreeHelper.GetChildrenCount(root);
        for (int index = 0; index < childCount; index++)
        {
            DependencyObject child = VisualTreeHelper.GetChild(root, index);
            if (child is T match
                && string.Equals(match.Name, name, StringComparison.Ordinal))
            {
                return match;
            }

            T? descendant = FindPerformanceSmokeDescendant<T>(child, name);
            if (descendant is not null)
            {
                return descendant;
            }
        }

        return null;
    }

    private static T? FindPerformanceSmokeAncestor<T>(DependencyObject child)
        where T : DependencyObject
    {
        DependencyObject current = child;
        while (VisualTreeHelper.GetParent(current) is DependencyObject parent)
        {
            if (parent is T match)
            {
                return match;
            }

            current = parent;
        }

        return null;
    }

    private static async Task RunResponsivePageHeaderSmokeAsync(string smokeReportPath)
    {
        try
        {
            File.WriteAllText(smokeReportPath, "construct responsive page header");
            var smokeWindow = new MainWindow();
            FrameworkElement root = smokeWindow.Content as FrameworkElement
                ?? throw new InvalidOperationException("The main window root was not created.");
            Style titleStyle = (Style)root.Resources["PageHeaderTitleStyle"];
            Style saveStyle = (Style)root.Resources["ProfileSaveButtonStyle"];
            Style secondaryStyle = (Style)root.Resources["PageHeaderSecondaryButtonStyle"];

            var header = new ResponsivePageHeader
            {
                HorizontalAlignment = Microsoft.UI.Xaml.HorizontalAlignment.Left,
                Width = 420,
            };
            header.RowDefinitions.Add(new XamlRowDefinition { Height = GridLength.Auto });
            header.RowDefinitions.Add(new XamlRowDefinition { Height = GridLength.Auto });
            header.ColumnDefinitions.Add(new XamlColumnDefinition
            {
                Width = new GridLength(1, GridUnitType.Star),
            });
            header.ColumnDefinitions.Add(new XamlColumnDefinition { Width = GridLength.Auto });
            header.ColumnDefinitions.Add(new XamlColumnDefinition { Width = GridLength.Auto });

            var title = new XamlTextBlock
            {
                Style = titleStyle,
                Text = "Display",
            };
            ResponsivePageHeader.SetRole(title, ResponsivePageHeaderElementRole.Title);
            header.Children.Add(title);

            var save = new XamlButton
            {
                Content = "Save these current settings to an extraordinarily long low-power profile with additional localized wording",
                Style = saveStyle,
                Visibility = Visibility.Visible,
                Width = 300,
            };
            var restore = new XamlButton
            {
                Content = "Restore this extraordinarily long localized profile configuration and discard the current settings",
                Style = secondaryStyle,
                Visibility = Visibility.Collapsed,
                Width = 300,
            };
            var actions = new XamlStackPanel
            {
                HorizontalAlignment = Microsoft.UI.Xaml.HorizontalAlignment.Right,
                Orientation = XamlOrientation.Horizontal,
                Spacing = 8,
                VerticalAlignment = Microsoft.UI.Xaml.VerticalAlignment.Center,
                Visibility = Visibility.Visible,
            };
            actions.Children.Add(save);
            actions.Children.Add(restore);
            XamlGrid.SetColumn(actions, 1);
            ResponsivePageHeader.SetRole(
                actions,
                ResponsivePageHeaderElementRole.ProfileActions);
            header.Children.Add(actions);

            var customize = new XamlButton
            {
                Content = "Customize",
                Style = secondaryStyle,
            };
            XamlGrid.SetColumn(customize, 2);
            ResponsivePageHeader.SetRole(
                customize,
                ResponsivePageHeaderElementRole.Customize);
            header.Children.Add(customize);

            var host = new XamlGrid
            {
                Padding = new Thickness(24),
            };
            host.Children.Add(header);
            smokeWindow.Content = host;
            smokeWindow.AppWindow.Resize(new Windows.Graphics.SizeInt32(1400, 600));
            var loaded = new TaskCompletionSource<bool>(
                TaskCreationOptions.RunContinuationsAsynchronously);
            header.Loaded += (_, _) => loaded.TrySetResult(true);
            smokeWindow.Activate();
            await loaded.Task.WaitAsync(TimeSpan.FromSeconds(10));

            File.WriteAllText(smokeReportPath, "verify save-only horizontal layout");
            await DrainResponsiveHeaderLayoutAsync(header);
            RequireResponsivePageHeader(
                IsHorizontalLowerRow(actions),
                "The Save-only action counted its collapsed Restore sibling.");
            RequireResponsivePageHeader(
                save.ActualHeight > 32,
                "The long Save-only action did not wrap at its 300-DIP test width.");
            RequireResponsivePageHeader(
                actions.ActualWidth <= header.ActualWidth + 0.5,
                "The Save-only lower row exceeded the header width.");
            await DrainResponsiveHeaderLayoutAsync(header);
            RequireResponsivePageHeader(
                IsHorizontalLowerRow(actions),
                "The long Save-only action changed placement after a repeated layout pass.");

            File.WriteAllText(smokeReportPath, "verify wide and narrow round trip");
            header.Width = 1300;
            await DrainResponsiveHeaderLayoutAsync(header);
            RequireResponsivePageHeader(
                IsTitleRow(actions),
                "The Save-only action did not return to the title row when it fit.");
            customize.Visibility = Visibility.Collapsed;
            await DrainResponsiveHeaderLayoutAsync(header);
            RequireResponsivePageHeader(
                IsTitleRow(actions, hasCustomizeAction: false),
                "The title-row action gap remained after Customize was hidden.");
            customize.Visibility = Visibility.Visible;
            await DrainResponsiveHeaderLayoutAsync(header);
            RequireResponsivePageHeader(
                IsTitleRow(actions),
                "The title-row action gap was not restored with Customize.");
            save.Width = double.NaN;
            header.Width = 360;
            await DrainResponsiveHeaderLayoutAsync(header);
            RequireResponsivePageHeader(
                IsVerticalLowerRow(actions, header.ActualWidth),
                "The Save-only action did not return to the vertical lower row.");

            File.WriteAllText(smokeReportPath, "verify long restore-only layout");
            save.Visibility = Visibility.Collapsed;
            restore.Visibility = Visibility.Visible;
            restore.Width = double.NaN;
            await DrainResponsiveHeaderLayoutAsync(header);
            RequireResponsivePageHeader(
                IsVerticalLowerRow(actions, header.ActualWidth),
                "A long Restore-only action did not use the vertical lower row.");
            RequireResponsivePageHeader(
                actions.ActualWidth <= header.ActualWidth + 0.5
                    && restore.ActualWidth <= header.ActualWidth + 0.5
                    && restore.ActualHeight > 32,
                "The long Restore-only action did not wrap within the header width.");
            await DrainResponsiveHeaderLayoutAsync(header);
            RequireResponsivePageHeader(
                IsVerticalLowerRow(actions, header.ActualWidth),
                "The long Restore-only action changed placement after a repeated layout pass.");

            File.WriteAllText(smokeReportPath, "verify empty transition layout");
            restore.Visibility = Visibility.Collapsed;
            await DrainResponsiveHeaderLayoutAsync(header);
            RequireResponsivePageHeader(
                IsHiddenProfileActionSlot(actions),
                "An action group with no visible Save or Restore action reserved a lower row.");

            File.WriteAllText(smokeReportPath, "verify restore-only sibling exclusion");
            header.Width = 420;
            restore.Width = 300;
            restore.Visibility = Visibility.Visible;
            await DrainResponsiveHeaderLayoutAsync(header);
            RequireResponsivePageHeader(
                IsHorizontalLowerRow(actions),
                "The Restore-only action counted its collapsed Save sibling.");

            File.WriteAllText(smokeReportPath, "verify both actions move together");
            save.Width = 300;
            save.Visibility = Visibility.Visible;
            await DrainResponsiveHeaderLayoutAsync(header);
            RequireResponsivePageHeader(
                IsVerticalLowerRow(actions, header.ActualWidth),
                "Visible Save and Restore actions did not move together to the vertical lower row.");

            File.WriteAllText(smokeReportPath, "verify complete state round trip");
            restore.Visibility = Visibility.Collapsed;
            await DrainResponsiveHeaderLayoutAsync(header);
            RequireResponsivePageHeader(
                IsHorizontalLowerRow(actions),
                "The header did not restore its original Save-only horizontal layout.");
            await DrainResponsiveHeaderLayoutAsync(header);
            RequireResponsivePageHeader(
                IsHorizontalLowerRow(actions),
                "The restored Save-only layout changed after a repeated layout pass.");

            File.WriteAllText(smokeReportPath, "verify header without customize action");
            var profilesHeader = new ResponsivePageHeader
            {
                HorizontalAlignment = Microsoft.UI.Xaml.HorizontalAlignment.Left,
                Width = 700,
            };
            profilesHeader.RowDefinitions.Add(
                new XamlRowDefinition { Height = GridLength.Auto });
            profilesHeader.RowDefinitions.Add(
                new XamlRowDefinition { Height = GridLength.Auto });
            profilesHeader.ColumnDefinitions.Add(new XamlColumnDefinition
            {
                Width = new GridLength(1, GridUnitType.Star),
            });
            profilesHeader.ColumnDefinitions.Add(
                new XamlColumnDefinition { Width = GridLength.Auto });
            profilesHeader.ColumnDefinitions.Add(
                new XamlColumnDefinition { Width = GridLength.Auto });

            var profilesTitle = new XamlTextBlock
            {
                Style = titleStyle,
                Text = "Profiles",
            };
            ResponsivePageHeader.SetRole(
                profilesTitle,
                ResponsivePageHeaderElementRole.Title);
            profilesHeader.Children.Add(profilesTitle);

            var importProfiles = new XamlButton
            {
                Content = "Import profiles",
                Style = secondaryStyle,
            };
            var exportProfiles = new XamlButton
            {
                Content = "Export profiles",
                Style = secondaryStyle,
            };
            var profilesActions = new XamlStackPanel
            {
                HorizontalAlignment = Microsoft.UI.Xaml.HorizontalAlignment.Right,
                Orientation = XamlOrientation.Horizontal,
                Spacing = 8,
                VerticalAlignment = Microsoft.UI.Xaml.VerticalAlignment.Center,
            };
            profilesActions.Children.Add(importProfiles);
            profilesActions.Children.Add(exportProfiles);
            XamlGrid.SetColumn(profilesActions, 1);
            ResponsivePageHeader.SetRole(
                profilesActions,
                ResponsivePageHeaderElementRole.ProfileActions);
            profilesHeader.Children.Add(profilesActions);

            host.Children.Clear();
            host.Children.Add(profilesHeader);
            await DrainResponsiveHeaderLayoutAsync(profilesHeader);
            RequireResponsivePageHeader(
                IsTitleRow(profilesActions, hasCustomizeAction: false),
                "The Profiles actions did not share the title row when they fit.");

            profilesHeader.Width = 320;
            await DrainResponsiveHeaderLayoutAsync(profilesHeader);
            RequireResponsivePageHeader(
                IsHorizontalLowerRow(profilesActions),
                "The Profiles actions did not move together when the title row was constrained.");

            importProfiles.Content =
                "Import an extraordinarily long localized collection of profiles from JSON";
            exportProfiles.Content =
                "Export an extraordinarily long localized collection of profiles to JSON";
            profilesHeader.Width = 360;
            await DrainResponsiveHeaderLayoutAsync(profilesHeader);
            RequireResponsivePageHeader(
                IsVerticalLowerRow(profilesActions, profilesHeader.ActualWidth),
                "Long localized Profiles actions did not stack within the header width.");
            RequireResponsivePageHeader(
                importProfiles.ActualHeight > 32
                    && exportProfiles.ActualHeight > 32
                    && profilesActions.ActualWidth <= profilesHeader.ActualWidth + 0.5,
                "Long localized Profiles actions did not wrap without clipping.");
            await DrainResponsiveHeaderLayoutAsync(profilesHeader);
            RequireResponsivePageHeader(
                IsVerticalLowerRow(profilesActions, profilesHeader.ActualWidth),
                "The localized Profiles layout changed after a repeated layout pass.");

            smokeWindow.Close();
            File.WriteAllText(smokeReportPath, "completed");
            Environment.Exit(0);
        }
        catch (Exception exception)
        {
            File.WriteAllText(smokeReportPath, exception.ToString());
            Environment.Exit(1);
        }
    }

    private static async Task DrainResponsiveHeaderLayoutAsync(
        ResponsivePageHeader header)
    {
        header.UpdateLayout();
        await DrainDispatcherAsync(header.DispatcherQueue);
        header.UpdateLayout();
        await DrainDispatcherAsync(header.DispatcherQueue);
    }

    private static bool IsTitleRow(
        XamlStackPanel actions,
        bool hasCustomizeAction = true) =>
        XamlGrid.GetRow(actions) == 0
        && XamlGrid.GetColumn(actions) == 1
        && XamlGrid.GetColumnSpan(actions) == 1
        && actions.Orientation == XamlOrientation.Horizontal
        && actions.HorizontalAlignment == Microsoft.UI.Xaml.HorizontalAlignment.Right
        && actions.Margin.Top == 0
        && actions.Margin.Right == (hasCustomizeAction
            ? PageHeaderLayoutPolicy.InterActionGroupGapDip
            : 0)
        && double.IsPositiveInfinity(actions.MaxWidth);

    private static bool IsHorizontalLowerRow(XamlStackPanel actions) =>
        XamlGrid.GetRow(actions) == 1
        && XamlGrid.GetColumn(actions) == 0
        && XamlGrid.GetColumnSpan(actions) == 3
        && actions.Orientation == XamlOrientation.Horizontal
        && actions.HorizontalAlignment == Microsoft.UI.Xaml.HorizontalAlignment.Stretch
        && actions.Margin.Top == 12
        && actions.Margin.Right == 0
        && double.IsPositiveInfinity(actions.MaxWidth);

    private static bool IsVerticalLowerRow(
        XamlStackPanel actions,
        double availableWidth) =>
        XamlGrid.GetRow(actions) == 1
        && XamlGrid.GetColumn(actions) == 0
        && XamlGrid.GetColumnSpan(actions) == 3
        && actions.Orientation == XamlOrientation.Vertical
        && actions.HorizontalAlignment == Microsoft.UI.Xaml.HorizontalAlignment.Stretch
        && actions.Margin.Top == 12
        && actions.Margin.Right == 0
        && Math.Abs(actions.MaxWidth - availableWidth) < 0.5;

    private static bool IsHiddenProfileActionSlot(XamlStackPanel actions) =>
        XamlGrid.GetRow(actions) == 0
        && XamlGrid.GetColumn(actions) == 1
        && XamlGrid.GetColumnSpan(actions) == 1
        && actions.Orientation == XamlOrientation.Horizontal
        && actions.HorizontalAlignment == Microsoft.UI.Xaml.HorizontalAlignment.Right
        && actions.Margin == new Thickness(0)
        && double.IsPositiveInfinity(actions.MaxWidth);

    private static void RequireResponsivePageHeader(bool condition, string message)
    {
        if (!condition)
        {
            throw new InvalidOperationException(message);
        }
    }

    private static async Task RunResponsiveChoiceSelectorSmokeAsync(string smokeReportPath)
    {
        try
        {
            File.WriteAllText(smokeReportPath, "construct responsive selector");
            ResponsiveChoiceSelectorSmokeOption[] originalOptions =
            [
                new("a", "A"),
                new("b", "B"),
                new("c", "C"),
            ];
            var selector = new ResponsiveChoiceSelector
            {
                DisplayMemberPath = nameof(ResponsiveChoiceSelectorSmokeOption.Label),
                ItemsSource = originalOptions,
                SelectedItem = originalOptions[1],
                PlaceholderText = "Checking",
                ExpandedMinWindowWidth = 0,
                ExpandedWidthAllowance = 0,
            };
            int publishedSelections = 0;
            selector.SelectionChanged += (_, _) => publishedSelections++;

            var loaded = new TaskCompletionSource<bool>(
                TaskCreationOptions.RunContinuationsAsynchronously);
            selector.Loaded += (_, _) => loaded.TrySetResult(true);
            var smokeWindow = new Microsoft.UI.Xaml.Window
            {
                Content = selector,
            };
            smokeWindow.AppWindow.Resize(new Windows.Graphics.SizeInt32(1200, 600));
            smokeWindow.Activate();
            await loaded.Task.WaitAsync(TimeSpan.FromSeconds(10));
            await DrainDispatcherAsync(selector.DispatcherQueue);
            await DrainDispatcherAsync(selector.DispatcherQueue);

            var compact = selector.FindName("CompactSelector")
                as Microsoft.UI.Xaml.Controls.ComboBox
                ?? throw new InvalidOperationException("Compact selector was not created.");
            var expanded = selector.FindName("ExpandedSelector")
                as Microsoft.UI.Xaml.Controls.SelectorBar
                ?? throw new InvalidOperationException("Expanded selector was not created.");
            RequireResponsiveSelector(
                ReferenceEquals(selector.SelectedItem, originalOptions[1]),
                "The initial authoritative selection was not retained.");
            RequireResponsiveSelector(
                ReferenceEquals(compact.SelectedItem, originalOptions[1]),
                "The compact selector did not receive the initial selection.");
            RequireResponsiveSelector(
                ReferenceEquals(
                    StableComboBoxSelection.GetAnchor(compact),
                    originalOptions[1]),
                "The compact selector anchor did not receive the initial selection.");
            RequireResponsiveSelector(
                ReferenceEquals(expanded.SelectedItem?.Tag, originalOptions[1]),
                "The expanded selector did not receive the initial selection.");
            RequireResponsiveSelector(
                publishedSelections == 0,
                "Initialization published a user selection.");
            RequireResponsiveSelector(
                compact.PlaceholderText == "Checking",
                "The compact selector did not receive its placeholder.");

            File.WriteAllText(smokeReportPath, "render null selection placeholder");
            selector.ExpandedMinWindowWidth = double.MaxValue;
            selector.PlaceholderText = "No profile selected";
            selector.SelectedItem = null;
            await DrainDispatcherAsync(selector.DispatcherQueue);
            await DrainDispatcherAsync(selector.DispatcherQueue);
            LocalizationSnapshotFrame placeholderFrame =
                await CaptureCanonicalSnapshotFrameAsync(selector);
            RequireResponsiveSelector(
                selector.SelectedItem is null
                    && compact.SelectedItem is null
                    && compact.SelectionBoxItem is null
                    && compact.PlaceholderText == "No profile selected"
                    && compact.Visibility == Visibility.Visible
                    && expanded.Visibility == Visibility.Collapsed
                    && placeholderFrame.Width > 0
                    && placeholderFrame.Height > 0
                    && placeholderFrame.Pixels.Length > 0
                    && publishedSelections == 0,
                "A rendered null selection did not show the compact placeholder without publishing a selection.");
            selector.PlaceholderText = "Checking";
            selector.SelectedItem = originalOptions[1];
            selector.ExpandedMinWindowWidth = 0;
            await DrainDispatcherAsync(selector.DispatcherQueue);
            await DrainDispatcherAsync(selector.DispatcherQueue);

            File.WriteAllText(smokeReportPath, "replace responsive selector options");
            ResponsiveChoiceSelectorSmokeOption[] replacementOptions =
            [
                new("a", "A"),
                new("b", "B"),
                new("c", "C"),
            ];
            selector.ItemsSource = replacementOptions;
            await DrainDispatcherAsync(selector.DispatcherQueue);
            await DrainDispatcherAsync(selector.DispatcherQueue);
            RequireResponsiveSelector(
                ReferenceEquals(selector.SelectedItem, originalOptions[1]),
                "An options refresh replaced the authoritative selection.");
            RequireResponsiveSelector(
                ReferenceEquals(
                    StableComboBoxSelection.GetAnchor(compact),
                    originalOptions[1]),
                "An options refresh replaced the authoritative anchor.");
            RequireResponsiveSelector(
                ReferenceEquals(compact.SelectedItem, replacementOptions[1])
                    && ReferenceEquals(compact.SelectionBoxItem, replacementOptions[1]),
                "The compact selector did not render the equivalent replacement option.");
            RequireResponsiveSelector(
                ReferenceEquals(expanded.SelectedItem?.Tag, replacementOptions[1]),
                "The expanded selector did not reuse the equivalent replacement option.");
            RequireResponsiveSelector(
                publishedSelections == 0,
                "An options refresh published a user selection.");

            File.WriteAllText(smokeReportPath, "remove authoritative selection from options");
            selector.ItemsSource = new[]
            {
                replacementOptions[0],
                replacementOptions[2],
            };
            await DrainDispatcherAsync(selector.DispatcherQueue);
            await DrainDispatcherAsync(selector.DispatcherQueue);
            RequireResponsiveSelector(
                ReferenceEquals(selector.SelectedItem, originalOptions[1])
                    && compact.Visibility == Visibility.Visible
                    && expanded.Visibility == Visibility.Collapsed
                    && compact.SelectedItem is null
                    && expanded.SelectedItem is null
                    && publishedSelections == 0,
                "A removed authoritative selection did not use the compact placeholder.");
            selector.ItemsSource = replacementOptions;
            await DrainDispatcherAsync(selector.DispatcherQueue);
            await DrainDispatcherAsync(selector.DispatcherQueue);
            RequireResponsiveSelector(
                compact.Visibility == Visibility.Collapsed
                    && expanded.Visibility == Visibility.Visible
                    && ReferenceEquals(expanded.SelectedItem?.Tag, replacementOptions[1])
                    && publishedSelections == 0,
                "Restoring an equivalent option did not restore the expanded selection.");

            File.WriteAllText(smokeReportPath, "defer compact null selection");
            compact.SelectedItem = null;
            await DrainDispatcherAsync(selector.DispatcherQueue);
            await DrainDispatcherAsync(selector.DispatcherQueue);
            RequireResponsiveSelector(
                ReferenceEquals(selector.SelectedItem, originalOptions[1]),
                "A deferred compact null cleared the authoritative selection.");
            RequireResponsiveSelector(
                ReferenceEquals(
                    StableComboBoxSelection.GetAnchor(compact),
                    originalOptions[1]),
                "A deferred compact null cleared the authoritative anchor.");
            RequireResponsiveSelector(
                ReferenceEquals(compact.SelectedItem, replacementOptions[1]),
                "The compact selection was not restored after a deferred null.");
            RequireResponsiveSelector(
                ReferenceEquals(expanded.SelectedItem?.Tag, replacementOptions[1]),
                "A deferred compact null cleared the expanded selection.");
            RequireResponsiveSelector(
                publishedSelections == 0,
                "A deferred compact null escaped as a user selection.");

            File.WriteAllText(smokeReportPath, "switch responsive selector power source");
            ResponsiveChoiceSelectorSmokeOption[] batteryOptions =
            [
                new("battery-saver", "Battery Saver"),
                new("battery-balanced", "Battery Balanced"),
            ];
            selector.ExpandedMinWindowWidth = 2000;
            selector.SelectedItem = null;
            selector.ItemsSource = batteryOptions;
            selector.SelectedItem = batteryOptions[0];
            await DrainDispatcherAsync(selector.DispatcherQueue);
            await DrainDispatcherAsync(selector.DispatcherQueue);
            RequireResponsiveSelector(
                ReferenceEquals(selector.SelectedItem, batteryOptions[0])
                    && ReferenceEquals(
                        StableComboBoxSelection.GetAnchor(compact),
                        batteryOptions[0])
                    && ReferenceEquals(compact.SelectedItem, batteryOptions[0])
                    && ReferenceEquals(compact.SelectionBoxItem, batteryOptions[0])
                    && ReferenceEquals(expanded.SelectedItem?.Tag, batteryOptions[0])
                    && compact.Visibility == Visibility.Visible
                    && expanded.Visibility == Visibility.Collapsed
                    && publishedSelections == 0,
                "A power-source option swap did not restore the compact selection anchor.");
            selector.ExpandedMinWindowWidth = 0;
            await DrainDispatcherAsync(selector.DispatcherQueue);
            RequireResponsiveSelector(
                compact.Visibility == Visibility.Collapsed
                    && expanded.Visibility == Visibility.Visible
                    && ReferenceEquals(expanded.SelectedItem?.Tag, batteryOptions[0])
                    && publishedSelections == 0,
                "A power-source option swap did not restore the expanded presentation.");
            selector.ItemsSource = replacementOptions;
            selector.SelectedItem = replacementOptions[1];
            await DrainDispatcherAsync(selector.DispatcherQueue);
            await DrainDispatcherAsync(selector.DispatcherQueue);

            File.WriteAllText(smokeReportPath, "clear authoritative selection");
            selector.SelectedItem = null;
            await DrainDispatcherAsync(selector.DispatcherQueue);
            RequireResponsiveSelector(
                compact.SelectedItem is null
                    && expanded.SelectedItem is null
                    && StableComboBoxSelection.GetAnchor(compact) is null,
                "An authoritative null did not clear both presentations.");
            RequireResponsiveSelector(
                compact.Visibility == Visibility.Visible
                    && expanded.Visibility == Visibility.Collapsed,
                "An authoritative null did not use the compact presentation.");

            File.WriteAllText(smokeReportPath, "synchronize responsive presentations");
            selector.SelectedItem = replacementOptions[1];
            compact.SelectedItem = replacementOptions[0];
            RequireResponsiveSelector(
                ReferenceEquals(selector.SelectedItem, replacementOptions[0])
                    && ReferenceEquals(expanded.SelectedItem?.Tag, replacementOptions[0])
                    && publishedSelections == 1,
                "A compact user selection did not synchronize once.");
            Microsoft.UI.Xaml.Controls.SelectorBarItem expandedOption =
                expanded.Items
                    .OfType<Microsoft.UI.Xaml.Controls.SelectorBarItem>()
                    .Single(item => ReferenceEquals(item.Tag, replacementOptions[2]));
            expanded.SelectedItem = expandedOption;
            RequireResponsiveSelector(
                ReferenceEquals(selector.SelectedItem, replacementOptions[2])
                    && ReferenceEquals(compact.SelectedItem, replacementOptions[2])
                    && publishedSelections == 2,
                "An expanded user selection did not synchronize once.");

            selector.ExpandedMinWindowWidth = 2000;
            RequireResponsiveSelector(
                compact.Visibility == Visibility.Visible
                    && expanded.Visibility == Visibility.Collapsed
                    && ReferenceEquals(compact.SelectedItem, replacementOptions[2]),
                "The compact presentation did not retain selection.");
            selector.ExpandedMinWindowWidth = 0;
            await DrainDispatcherAsync(selector.DispatcherQueue);
            RequireResponsiveSelector(
                compact.Visibility == Visibility.Collapsed
                    && expanded.Visibility == Visibility.Visible
                    && ReferenceEquals(expanded.SelectedItem?.Tag, replacementOptions[2]),
                "The expanded presentation did not retain selection.");

            File.WriteAllText(smokeReportPath, "switch bound responsive selector power source");
            ResponsiveChoiceSelectorSmokeOption[] acOptions =
            [
                new("balanced", "Balanced"),
                new("performance", "Performance"),
            ];
            ResponsiveChoiceSelectorSmokeOption[] boundBatteryOptions =
            [
                new("battery-saver", "Battery Saver"),
                new("battery-balanced", "Battery Balanced"),
            ];
            var boundModel = new ResponsiveChoiceSelectorSmokeModel(
                acOptions,
                acOptions[0]);
            var boundSelector = new ResponsiveChoiceSelector
            {
                DisplayMemberPath = nameof(ResponsiveChoiceSelectorSmokeOption.Label),
                ExpandedMinWindowWidth = 2000,
                ExpandedWidthAllowance = 0,
            };
            boundSelector.SetBinding(
                ResponsiveChoiceSelector.ItemsSourceProperty,
                new Microsoft.UI.Xaml.Data.Binding
                {
                    Source = boundModel,
                    Path = new PropertyPath(nameof(ResponsiveChoiceSelectorSmokeModel.Options)),
                    Mode = Microsoft.UI.Xaml.Data.BindingMode.OneWay,
                });
            boundSelector.SetBinding(
                ResponsiveChoiceSelector.SelectedItemProperty,
                new Microsoft.UI.Xaml.Data.Binding
                {
                    Source = boundModel,
                    Path = new PropertyPath(nameof(ResponsiveChoiceSelectorSmokeModel.Selected)),
                    Mode = Microsoft.UI.Xaml.Data.BindingMode.OneWay,
                });
            int boundPublishedSelections = 0;
            ResponsiveChoiceSelectorSmokeOption? boundSelectionDuringPublish = null;
            var boundOwnerCompleted = new TaskCompletionSource<bool>(
                TaskCreationOptions.RunContinuationsAsynchronously);
            boundSelector.SelectionChanged += async (_, args) =>
            {
                boundPublishedSelections++;
                boundSelectionDuringPublish = boundSelector.SelectedItem
                    as ResponsiveChoiceSelectorSmokeOption;
                await Task.Yield();
                boundModel.Select(
                    args.SelectedItem as ResponsiveChoiceSelectorSmokeOption);
                boundSelector.RestoreAuthoritativeSelection();
                boundOwnerCompleted.TrySetResult(true);
            };
            var boundLoaded = new TaskCompletionSource<bool>(
                TaskCreationOptions.RunContinuationsAsynchronously);
            boundSelector.Loaded += (_, _) => boundLoaded.TrySetResult(true);
            var boundWindow = new Microsoft.UI.Xaml.Window
            {
                Content = boundSelector,
            };
            boundWindow.AppWindow.Resize(new Windows.Graphics.SizeInt32(1200, 600));
            boundWindow.Activate();
            await boundLoaded.Task.WaitAsync(TimeSpan.FromSeconds(10));
            await DrainDispatcherAsync(boundSelector.DispatcherQueue);
            await DrainDispatcherAsync(boundSelector.DispatcherQueue);
            var boundCompact = boundSelector.FindName("CompactSelector")
                as Microsoft.UI.Xaml.Controls.ComboBox
                ?? throw new InvalidOperationException("Bound compact selector was not created.");
            var boundExpanded = boundSelector.FindName("ExpandedSelector")
                as Microsoft.UI.Xaml.Controls.SelectorBar
                ?? throw new InvalidOperationException("Bound expanded selector was not created.");
            RequireResponsiveSelector(
                boundSelector.GetBindingExpression(
                    ResponsiveChoiceSelector.SelectedItemProperty) is not null,
                "The bound selector did not establish its runtime selection binding.");
            boundCompact.SelectedItem = acOptions[1];
            await boundOwnerCompleted.Task.WaitAsync(TimeSpan.FromSeconds(10));
            await DrainDispatcherAsync(boundSelector.DispatcherQueue);
            RequireResponsiveSelector(
                ReferenceEquals(boundModel.Selected, acOptions[1])
                    && ReferenceEquals(boundSelectionDuringPublish, acOptions[0])
                    && boundSelector.GetBindingExpression(
                        ResponsiveChoiceSelector.SelectedItemProperty) is not null
                    && boundPublishedSelections == 1,
                "A bound compact user selection did not preserve its owner contract.");
            boundModel.SwitchOptions(boundBatteryOptions, boundBatteryOptions[0]);
            await DrainDispatcherAsync(boundSelector.DispatcherQueue);
            await DrainDispatcherAsync(boundSelector.DispatcherQueue);
            RequireResponsiveSelector(
                ReferenceEquals(boundSelector.SelectedItem, boundBatteryOptions[0])
                    && ReferenceEquals(
                        StableComboBoxSelection.GetAnchor(boundCompact),
                        boundBatteryOptions[0])
                    && ReferenceEquals(boundCompact.SelectedItem, boundBatteryOptions[0])
                    && ReferenceEquals(boundCompact.SelectionBoxItem, boundBatteryOptions[0])
                    && ReferenceEquals(boundExpanded.SelectedItem?.Tag, boundBatteryOptions[0])
                    && boundPublishedSelections == 1,
                "A bound power-source option swap did not restore the compact selection: "
                    + $"model={boundModel.Selected?.Key}, "
                    + $"control={(boundSelector.SelectedItem as ResponsiveChoiceSelectorSmokeOption)?.Key}, "
                    + $"anchor={(StableComboBoxSelection.GetAnchor(boundCompact) as ResponsiveChoiceSelectorSmokeOption)?.Key}, "
                    + $"compact={(boundCompact.SelectedItem as ResponsiveChoiceSelectorSmokeOption)?.Key}, "
                    + $"selectionBox={(boundCompact.SelectionBoxItem as ResponsiveChoiceSelectorSmokeOption)?.Key}, "
                    + $"expanded={(boundExpanded.SelectedItem?.Tag as ResponsiveChoiceSelectorSmokeOption)?.Key}, "
                    + $"published={boundPublishedSelections}.");
            boundSelector.ExpandedMinWindowWidth = 0;
            await DrainDispatcherAsync(boundSelector.DispatcherQueue);
            RequireResponsiveSelector(
                boundCompact.Visibility == Visibility.Collapsed
                    && boundExpanded.Visibility == Visibility.Visible
                    && ReferenceEquals(boundExpanded.SelectedItem?.Tag, boundBatteryOptions[0]),
                "A bound power-source option swap did not restore the expanded presentation.");
            boundWindow.Close();

            File.WriteAllText(smokeReportPath, "validate width-only presentation");
            selector.ItemsSource = new[] { replacementOptions[2] };
            await DrainDispatcherAsync(selector.DispatcherQueue);
            await DrainDispatcherAsync(selector.DispatcherQueue);
            RequireResponsiveSelector(
                compact.Visibility == Visibility.Collapsed
                    && expanded.Visibility == Visibility.Visible
                    && ReferenceEquals(expanded.SelectedItem?.Tag, replacementOptions[2]),
                "A fitting option list was compacted because of its item count.");

            File.WriteAllText(smokeReportPath, "validate constrained responsive host");
            ResponsiveChoiceSelectorSmokeOption[] powerModeOptions =
            [
                new("unchanged", "Leave unchanged"),
                new("efficiency", "Best power efficiency"),
                new("balanced", "Balanced"),
                new("performance", "Best performance"),
            ];
            var layoutSelector = new ResponsiveChoiceSelector
            {
                DisplayMemberPath = nameof(ResponsiveChoiceSelectorSmokeOption.Label),
                ItemsSource = powerModeOptions,
                SelectedItem = powerModeOptions[0],
                CompactMinWidth = 210,
                ExpandedMinWindowWidth = 800,
                ExpandedWidthAllowance = 260,
            };
            var supportingContent = new Microsoft.UI.Xaml.Controls.StackPanel
            {
                VerticalAlignment = VerticalAlignment.Center,
            };
            supportingContent.Children.Add(new Microsoft.UI.Xaml.Controls.TextBlock
            {
                Text = "Windows power mode",
            });
            supportingContent.Children.Add(new Microsoft.UI.Xaml.Controls.TextBlock
            {
                Text = "Keeps the current Windows setting.",
                TextWrapping = TextWrapping.Wrap,
            });
            var layoutHost = new Microsoft.UI.Xaml.Controls.Grid
            {
                Width = 1400,
                ColumnSpacing = 20,
                HorizontalAlignment = Microsoft.UI.Xaml.HorizontalAlignment.Left,
            };
            layoutHost.ColumnDefinitions.Add(new Microsoft.UI.Xaml.Controls.ColumnDefinition
            {
                Width = new GridLength(1, GridUnitType.Star),
            });
            layoutHost.ColumnDefinitions.Add(new Microsoft.UI.Xaml.Controls.ColumnDefinition
            {
                Width = GridLength.Auto,
            });
            Microsoft.UI.Xaml.Controls.Grid.SetColumn(layoutSelector, 1);
            layoutHost.Children.Add(supportingContent);
            layoutHost.Children.Add(layoutSelector);

            var layoutLoaded = new TaskCompletionSource<bool>(
                TaskCreationOptions.RunContinuationsAsynchronously);
            layoutSelector.Loaded += (_, _) => layoutLoaded.TrySetResult(true);
            var layoutWindow = new Microsoft.UI.Xaml.Window
            {
                Content = layoutHost,
            };
            layoutWindow.AppWindow.Resize(new Windows.Graphics.SizeInt32(1800, 600));
            layoutWindow.Activate();
            await layoutLoaded.Task.WaitAsync(TimeSpan.FromSeconds(10));

            var layoutCompact = layoutSelector.FindName("CompactSelector")
                as Microsoft.UI.Xaml.Controls.ComboBox
                ?? throw new InvalidOperationException("Layout compact selector was not created.");
            var layoutExpanded = layoutSelector.FindName("ExpandedSelector")
                as Microsoft.UI.Xaml.Controls.SelectorBar
                ?? throw new InvalidOperationException("Layout expanded selector was not created.");
            string DescribeLayout() => FormattableString.Invariant(
                $"windowPixels={layoutWindow.AppWindow.Size.Width}x{layoutWindow.AppWindow.Size.Height}, {layoutSelector.CaptureLayoutSnapshot()}, hostActual={layoutHost.ActualWidth:F1}, supporting={supportingContent.ActualWidth:F1}, authoritative={(layoutSelector.SelectedItem as ResponsiveChoiceSelectorSmokeOption)?.Key ?? "<null>"}, compactSelection={(layoutCompact.SelectedItem as ResponsiveChoiceSelectorSmokeOption)?.Key ?? "<null>"}, expandedSelection={(layoutExpanded.SelectedItem?.Tag as ResponsiveChoiceSelectorSmokeOption)?.Key ?? "<null>"}");
            double rasterizationScale = layoutSelector.XamlRoot?.RasterizationScale ?? 1;
            ResponsiveChoiceSelectorLayoutSnapshot wideLayout =
                await WaitForResponsiveSelectorLayoutAsync(
                    layoutHost,
                    layoutSelector,
                    () => layoutWindow.AppWindow.Resize(new Windows.Graphics.SizeInt32(
                        (int)Math.Ceiling(1400 * rasterizationScale),
                        (int)Math.Ceiling(600 * rasterizationScale))),
                    layout => layout.ExpandedVisible && layout.ExpandedWidth > 0,
                    "A wide settings row did not use the expanded presentation",
                    DescribeLayout);
            RequireResponsiveSelector(
                layoutCompact.Visibility == Visibility.Collapsed
                    && layoutExpanded.Visibility == Visibility.Visible,
                $"A wide settings row did not use the expanded presentation: {DescribeLayout()}.");
            double expandedWidth = wideLayout.ExpandedWidth;
            RequireResponsiveSelector(
                double.IsFinite(expandedWidth) && expandedWidth > 0,
                $"The expanded presentation did not report a usable width: {DescribeLayout()}.");

            const double minimumSupportingWidth = 240;
            double constrainedHostWidth = wideLayout.MinimumHostWidth - 1;
            ResponsiveChoiceSelectorLayoutSnapshot constrainedLayout =
                await WaitForResponsiveSelectorLayoutAsync(
                    layoutHost,
                    layoutSelector,
                    () => layoutHost.Width = constrainedHostWidth,
                    layout => layout.CompactVisible
                        && supportingContent.ActualWidth >= minimumSupportingWidth,
                    "A constrained settings row did not use the compact presentation",
                    DescribeLayout);
            RequireResponsiveSelector(
                layoutCompact.Visibility == Visibility.Visible
                    && layoutExpanded.Visibility == Visibility.Collapsed,
                $"A constrained settings row did not use the compact presentation: "
                    + $"{DescribeLayout()}.");
            RequireResponsiveSelector(
                supportingContent.ActualWidth >= minimumSupportingWidth,
                $"The compact presentation did not preserve supporting content width: "
                    + $"{DescribeLayout()}.");

            File.WriteAllText(smokeReportPath, "restore expanded responsive host");
            double restoredHostWidth = constrainedLayout.MinimumHostWidth + 2;
            await WaitForResponsiveSelectorLayoutAsync(
                layoutHost,
                layoutSelector,
                () => layoutHost.Width = restoredHostWidth,
                layout => layout.ExpandedVisible
                    && layout.AvailableWidth >= layout.MinimumHostWidth
                    && supportingContent.ActualWidth >= minimumSupportingWidth,
                "A widened settings row did not safely restore the expanded presentation",
                DescribeLayout);
            RequireResponsiveSelector(
                layoutCompact.Visibility == Visibility.Collapsed
                    && layoutExpanded.Visibility == Visibility.Visible
                    && supportingContent.ActualWidth >= minimumSupportingWidth,
                $"A widened settings row did not safely restore the expanded presentation: "
                    + $"{DescribeLayout()}.");

            await WaitForResponsiveSelectorLayoutAsync(
                layoutHost,
                layoutSelector,
                () => layoutHost.Width = constrainedHostWidth,
                layout => layout.CompactVisible
                    && ReferenceEquals(layoutCompact.SelectedItem, powerModeOptions[0]),
                "A second constrained layout did not preserve compact selection",
                DescribeLayout);
            RequireResponsiveSelector(
                layoutCompact.Visibility == Visibility.Visible
                    && layoutExpanded.Visibility == Visibility.Collapsed
                    && ReferenceEquals(layoutCompact.SelectedItem, powerModeOptions[0]),
                $"A second constrained layout did not preserve compact selection: "
                    + $"{DescribeLayout()}.");

            File.WriteAllText(smokeReportPath, $"completed: {DescribeLayout()}");
            layoutWindow.Close();
            smokeWindow.Close();
            Environment.Exit(0);
        }
        catch (Exception exception)
        {
            File.WriteAllText(smokeReportPath, exception.ToString());
            Environment.Exit(1);
        }
    }

    private static Task DrainDispatcherAsync(DispatcherQueue dispatcherQueue)
    {
        var drained = new TaskCompletionSource<bool>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        if (!dispatcherQueue.TryEnqueue(
                DispatcherQueuePriority.Low,
                () => drained.TrySetResult(true)))
        {
            throw new InvalidOperationException("The responsive selector dispatcher is unavailable.");
        }
        return drained.Task;
    }

    private static async Task<ResponsiveChoiceSelectorLayoutSnapshot>
        WaitForResponsiveSelectorLayoutAsync(
            Microsoft.UI.Xaml.FrameworkElement layoutRoot,
            ResponsiveChoiceSelector selector,
            Action changeLayout,
            Func<ResponsiveChoiceSelectorLayoutSnapshot, bool> isComplete,
            string expectation,
            Func<string> describeLayout)
    {
        var completed = new TaskCompletionSource<ResponsiveChoiceSelectorLayoutSnapshot>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        ResponsiveChoiceSelectorLayoutSnapshot latest = selector.CaptureLayoutSnapshot();

        void ObserveLayout()
        {
            latest = selector.CaptureLayoutSnapshot();
            if (isComplete(latest))
            {
                completed.TrySetResult(latest);
            }
        }

        void OnLayoutUpdated(object? sender, object args) => ObserveLayout();

        layoutRoot.LayoutUpdated += OnLayoutUpdated;
        try
        {
            changeLayout();
            layoutRoot.UpdateLayout();
            ObserveLayout();
            return await completed.Task.WaitAsync(TimeSpan.FromSeconds(10));
        }
        catch (TimeoutException exception)
        {
            throw new InvalidOperationException(
                $"{expectation} after observable layout completion: "
                    + $"{describeLayout()}, latest={latest}.",
                exception);
        }
        finally
        {
            layoutRoot.LayoutUpdated -= OnLayoutUpdated;
        }
    }

    private static void RequireResponsiveSelector(bool condition, string message)
    {
        if (!condition)
        {
            throw new InvalidOperationException(message);
        }
    }

    private sealed record ResponsiveChoiceSelectorSmokeOption(string Key, string Label);

    private sealed record LiveLocalizationSmokeCase(
        UiLanguagePreference Preference,
        string ExpectedHeading,
        string ExpectedDescription,
        string ExpectedSystemChoice,
        string ExpectedOpenMenuItem,
        string ExpectedBatteryProfile,
        string ExpectedWindowsPowerModeDescription,
        string ExpectedDefaultAction,
        string ExpectedKeyboardShortcutAction,
        string ExpectedActionAccessibleName);

    private sealed class ResponsiveChoiceSelectorSmokeModel(
        IReadOnlyList<ResponsiveChoiceSelectorSmokeOption> options,
        ResponsiveChoiceSelectorSmokeOption? selected)
        : System.ComponentModel.INotifyPropertyChanged
    {
        public event System.ComponentModel.PropertyChangedEventHandler? PropertyChanged;

        public IReadOnlyList<ResponsiveChoiceSelectorSmokeOption> Options { get; private set; } =
            options;

        public ResponsiveChoiceSelectorSmokeOption? Selected { get; private set; } = selected;

        public void Select(ResponsiveChoiceSelectorSmokeOption? option)
        {
            Selected = option;
            PropertyChanged?.Invoke(
                this,
                new System.ComponentModel.PropertyChangedEventArgs(nameof(Selected)));
        }

        public void SwitchOptions(
            IReadOnlyList<ResponsiveChoiceSelectorSmokeOption> replacement,
            ResponsiveChoiceSelectorSmokeOption selectedOption)
        {
            Select(null);
            Options = replacement;
            PropertyChanged?.Invoke(
                this,
                new System.ComponentModel.PropertyChangedEventArgs(nameof(Options)));
            Select(selectedOption);
        }
    }
}
#else
public partial class App
{
    // The shipped Tray has no developer harness; every launch is a product launch.
    private bool TryRunDeveloperHarness(string[] commandLineArguments) => false;
}
#endif
