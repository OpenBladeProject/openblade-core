using System.Collections.ObjectModel;
using System.Collections.Specialized;
using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using Microsoft.UI.Dispatching;
using Microsoft.UI.Windowing;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Animation;
using Microsoft.Windows.Storage.Pickers;
using OpenBlade.Contracts;
using OpenBlade.Platform;
using OpenBlade.Session;
using Windows.Graphics;
using Windows.UI.ViewManagement;
using WinRT.Interop;

namespace OpenBlade.Tray;

public sealed partial class MainWindow : Microsoft.UI.Xaml.Controls.UserControl, IAsyncDisposable, INotifyPropertyChanged
{
    private const double InitialWidthDip = 840;
    private const double InitialHeightDip = 720;
    private const double MinimumWidthDip = 800;
    private const double MinimumHeightDip = 600;
    private const double DashboardStackThresholdDip = 600;
    private const double ProfilesStackThresholdDip = 900;
    private static readonly TimeSpan ChargeLimitCommitDelay = TimeSpan.FromMilliseconds(400);
    private static readonly TimeSpan LightingCommitDelay = TimeSpan.FromMilliseconds(500);
    private static readonly TimeSpan GpuClockOffsetCommitDelay = TimeSpan.FromMilliseconds(500);
    private static readonly TimeSpan DisplayRefreshInterval = TimeSpan.FromSeconds(2);

    private readonly DispatcherQueue dispatcherQueue;
    private readonly SemaphoreSlim contentDialogGate = new(1, 1);
    private bool hostAttached;
    private bool ownsHost;
    private readonly AccentColorManager accentColorManager;
    private readonly UISettings dashboardTextSettings = new();
    private readonly SingleLineTextMeasurementCache dashboardTitleHeightCache = new();
    private readonly UiPreferenceStore preferenceStore;
    private readonly UiPreferenceSaveQueue preferenceSaveQueue;
    private readonly VisibleObservationLoop visibleObservationLoop;
    private readonly VisibleObservationLoop trayObservationLoop;
    private readonly VisibleObservationLoop gpuAppObservationLoop;
    private readonly VisibleObservationLoop discreteGpuBlockObservationLoop;
    private readonly WindowsProcessorEfficiencyPolicy processorPolicy;
    private readonly bool localizationSnapshotMode;
    private readonly UiLanguagePreference? initialLanguageOverride;
    private readonly UpdateCheckInterval? initialUpdateCheckConsentOverride;
    private readonly WindowNotificationCoordinator notificationCoordinator;
    private readonly SessionDisplaySettingsAdapter displaySettingsAdapter;
    private readonly GpuAppCleanupCoordinator gpuAppCleanupCoordinator;
    private readonly DispatcherQueueTimer chargeLimitCommitTimer;
    private readonly DispatcherQueueTimer lightingCommitTimer;
    private readonly DispatcherQueueTimer gpuClockOffsetCommitTimer;
    private readonly DispatcherQueueTimer displayRefreshTimer;
    private readonly CoalescingCommitState<ChargeLimitCommitRequest> chargeLimitCommits = new();
    private readonly CoalescingCommitState<LightingCommitRequest> lightingCommits = new();
    private readonly CoalescingCommitState<GpuClockOffsetSettings> gpuClockOffsetCommits = new();
    private readonly object initializationSync = new();
    private Task? initializationTask;
    private Task? displayRefreshTask;
    private bool initialPlacementAttempted;
    private bool changingPerformanceSelection;
    private bool changingWindowsPowerModeSelection;
    private ResponsiveChoiceSelector? windowsPowerModeSelector;
    private bool changingCustomPerformanceSelection;
    private bool changingGpuClockTuning;
    private bool changingFanSelection;
    private bool changingBatteryProtection;
    private bool changingGamingMode;
    private bool changingGamingModeKeyPolicy;
    private bool changingStartupAnimation;
    private bool changingFunctionKeySelection;
    private bool changingExternalLightingPolicy;
    private bool changingThermalControlPolicy;
    private bool changingLightingRefreshRate;
    private bool changingFirmwareCompatibilityOverride;
    private bool changingWindowsDynamicLighting;
    private bool changingDashboardCards;
    private bool trayDashboardCustomizationActive;
    private bool changingPageSections;
    private bool changingPrimaryNavigationItems;
    private bool changingPrimaryNavigationOrder;
    private bool changingSpecialKeyBindings;
    private bool changingAccentColor;
    private bool changingNotificationPreferences;
    private bool troubleshootingHeaderPointerPressed;
    private bool dashboardCardsReady;
    private bool fanControlCommitInProgress;
    private bool chargeLimitPointerInteraction;
    private bool? dashboardIsStacked;
    private bool? profilesUseCompactLayout;
    private bool windowVisible;
    private bool trayDashboardVisible;
    private int trayDashboardLiveReadingSensors =
        (int)TrayDashboardPreferenceDefaults.ResolveLiveReadingSensors(
            TrayDashboardPreferenceDefaults.Preference);
    private int openDisplayPickerCount;
    private int updateCheckingStarted;
    private int disposed;
    private WindowsWindowCloseHandler? closeHandler;
    private ContentDialog? dashboardCustomizerDialog;
    private Action? dashboardCustomizerRefresh;
    private Action? dashboardCustomizerApply;
    private readonly Dictionary<DashboardCardKind, FrameworkElement> dashboardCardPresentations = [];
    private readonly Dictionary<int, Microsoft.UI.Xaml.Controls.Button> keyboardKeyColorButtons = [];
    private readonly Dictionary<CustomizablePageKind, ObservableCollection<PageSectionOption>>
        pageSections = [];
    private readonly Dictionary<CustomizablePageKind, Microsoft.UI.Xaml.Controls.Panel>
        pageSectionHosts = [];
    private readonly Dictionary<PageSectionKind, FrameworkElement> pageSectionPresentations = [];
    private AppAccentColorMode accentColorMode = AppAccentColorMode.RazerGreen;
    private string customAccentColor = AppAccentColorPreferenceDefaults.RazerGreenHex;
    private NotificationPreferences notificationPreferences = NotificationPreferences.Default;
    private bool keyboardKeyColorGridInitialized;
    private TrayDashboardPreference trayDashboardPreference =
        TrayDashboardPreferenceDefaults.Preference;
    private readonly TrayDashboardPreferenceEditor trayDashboardEditor = new();
    private readonly LiveReorderBehavior liveReorder = new();

    public event PropertyChangedEventHandler? PropertyChanged;

    internal event Action<UiLanguagePreference>? LanguagePreferenceChanged;

    public MainWindow()
        : this(
            WindowsProcessorEfficiencyPolicy.Discover(),
            new WindowsStartupRegistration(),
            showNotification: null)
    {
    }

    internal MainWindow(
        WindowsProcessorEfficiencyPolicy processorPolicy,
        IStartupRegistration startupRegistration,
        Func<TrayNotification, bool>? showNotification = null,
        bool localizationSnapshotMode = false,
        UiLanguagePreference? initialLanguageOverride = null,
        UiPreferenceStore? preferenceStore = null,
        UpdateCheckInterval? initialUpdateCheckConsentOverride = null,
        ITouchpadController? touchpadController = null,
        bool suppressWhatsNew = false,
        IServiceClient? snapshotServiceClient = null,
        Window? hostWindow = null)
    {
        if (snapshotServiceClient is not null && !localizationSnapshotMode)
        {
            throw new ArgumentException("A snapshot service client requires disconnected snapshot mode.", nameof(snapshotServiceClient));
        }
        HostWindow = hostWindow ?? new Window();
        // Keep one projection for all operations on this native shell.
        AppWindow = HostWindow.AppWindow;
        ContentHost = WindowContentHost.GetOrCreate(HostWindow);
        initialPlacementAttempted = hostWindow is not null;
        this.localizationSnapshotMode = localizationSnapshotMode;
        this.suppressWhatsNew = suppressWhatsNew || localizationSnapshotMode;
        TouchpadViewModel = new(touchpadController ?? new WindowsTouchpadController());
        if (localizationSnapshotMode && touchpadController is not null)
        {
            TouchpadViewModel.Refresh();
        }
        this.initialLanguageOverride = initialLanguageOverride;
        this.initialUpdateCheckConsentOverride = initialUpdateCheckConsentOverride;
        this.processorPolicy = processorPolicy
            ?? throw new ArgumentNullException(nameof(processorPolicy));
        ArgumentNullException.ThrowIfNull(startupRegistration);
        notificationCoordinator = new WindowNotificationCoordinator(
            showNotification ?? (_ => false));
        dispatcherQueue = DispatcherQueue.GetForCurrentThread()
            ?? throw new InvalidOperationException("The tray must start on a dispatcher thread.");
        dispatcherQueue.EnsureSystemDispatcherQueue();
        IServiceClient serviceClient = snapshotServiceClient ?? new ServiceClient();
        IThxAudioAdapter thxAudioAdapter = CreateThxAudioAdapter(localizationSnapshotMode);
        string uiVersion = ReadPresentedProductVersion(localizationSnapshotMode);
        whatsNewRelease = WhatsNewRelease.Load(uiVersion);
        ViewModel = new MainViewModel(
            serviceClient,
            new WinUiDispatcher(dispatcherQueue),
            new DiagnosticArchiveSaver(
                new WinUiDiagnosticArchiveDestination(AppWindow.Id),
                new ThxAudioDiagnosticProvider(thxAudioAdapter)),
            startupRegistration,
            uiVersion: uiVersion,
            sessionAgentVersion: InstalledComponentVersion.ReadSibling(
                "OpenBlade.SessionAgent.exe"),
            installedServiceVersion: InstalledComponentVersion.ReadSibling(
                "OpenBlade.Service.exe"),
            externalUriLauncher: new WinUiExternalUriLauncher());
        UpdateViewModel = new UpdateCheckViewModel(
            new GitHubReleaseUpdateClient(),
            uiVersion,
            // An elevated tray (for example, left by a bundle run as administrator)
            // would start the installer without a UAC prompt and pass elevation on
            // to the relaunched tray. Keep the release link only in that case.
            installer: Environment.IsPrivilegedProcess ? null : new GitHubAppUpdateInstaller());
        UpdateViewModel.PreferencesChanged += OnUpdatePreferencesChanged;
        UpdateViewModel.UpdateAvailable += OnAppUpdateAvailable;
        FirmwareUpdateViewModel = new FirmwareUpdateAssistantViewModel(
            new RazerFirmwareUpdateClient());
        FirmwareUpdateViewModel.PreferencesChanged +=
            OnFirmwareUpdatePreferencesChanged;
        FirmwareUpdateViewModel.UpdateAvailable += OnFirmwareUpdateAvailable;
        displaySettingsAdapter = new SessionDisplaySettingsAdapter();
        var gpuAppAdapter = new SessionGpuAppAdapter();
        gpuAppCleanupCoordinator = new GpuAppCleanupCoordinator(
            gpuAppAdapter.QueryAsync,
            gpuAppAdapter.CloseAsync,
            ViewModel.SetGpuAppCleanupVisibleAsync);
        ThxViewModel = CreateThxAudioViewModel(thxAudioAdapter, localizationSnapshotMode);
        DisplayViewModel = new DisplaySettingsViewModel(displaySettingsAdapter);
        DisplayViewModel.UserSettingsChanged += OnDisplayUserSettingsChanged;
        ViewModel.SavedDisplayProfileRestoreRequested += OnSavedDisplayProfileRestoreRequested;
        visibleObservationLoop = new VisibleObservationLoop(ObserveVisibleSurfacesAsync,
            errorHandler: exception => DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "ObserveVisibleSurfaces",
                exception),
            observationIntervalProvider: () =>
                ViewModel.RequiresTelemetryObservation
                    ? ViewModel.TelemetryExpectedSampleInterval
                    : ViewModel.LiveReadingsObservationInterval);
        trayObservationLoop = new VisibleObservationLoop(ViewModel.ObserveTrayStateAsync,
            errorHandler: exception => DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "ObserveTrayState",
                exception),
            observationIntervalProvider: () => Timeout.InfiniteTimeSpan);
        gpuAppObservationLoop = new VisibleObservationLoop(
            ObserveGpuAppActivityAsync,
            errorHandler: exception => DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "ObserveGpuAppActivity",
                exception),
            observationIntervalProvider: () => GpuAppObservationPolicy.GetInterval(
                ViewModel.IsGpuAppCleanupVisible));
        discreteGpuBlockObservationLoop = new VisibleObservationLoop(
            ViewModel.DiscreteGpuBlock.RefreshAsync,
            errorHandler: exception => DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "ObserveDiscreteGpuBlock",
                exception),
            observationIntervalProvider: () => DiscreteGpuBlockObservationInterval);
        displayRefreshTimer = dispatcherQueue.CreateTimer();
        displayRefreshTimer.Interval = DisplayRefreshInterval;
        displayRefreshTimer.IsRepeating = true;
        displayRefreshTimer.Tick += OnDisplayRefreshTimerTick;
        InitializeComponent();
        ViewModel.CoolingPad.PropertyChanged += OnCoolingPadPropertyChanged;
        InitializeProfileSettingRows();
        InitializeKeyboardBackendSelectors();
        InitializeApplicationProfilePages();
        BatteryHistoryViewModel.PropertyChanged += OnBatteryHistoryPropertyChanged;
        RefreshBatteryHistoryPresentation();
        DashboardCards.CollectionChanged += OnDashboardCardsCollectionChanged;
        trayDashboardEditor.EditAccepted += OnTrayDashboardEditorEditAccepted;
        trayDashboardEditor.AvailabilityChanged += UpdateTrayDashboardEditorAvailability;
        PrimaryNavigationItems.CollectionChanged += OnPrimaryNavigationItemsCollectionChanged;
        accentColorManager = new AccentColorManager(Root, dispatcherQueue);
        accentColorManager.ColorChanged += OnAccentColorChanged;
        chargeLimitCommitTimer = dispatcherQueue.CreateTimer();
        chargeLimitCommitTimer.Interval = ChargeLimitCommitDelay;
        chargeLimitCommitTimer.IsRepeating = false;
        chargeLimitCommitTimer.Tick += OnChargeLimitCommitTimerTick;
        thxNormalizationCommitTimer = dispatcherQueue.CreateTimer();
        thxVoiceClarityCommitTimer = dispatcherQueue.CreateTimer();
        foreach (DispatcherQueueTimer timer in new[] { thxNormalizationCommitTimer, thxVoiceClarityCommitTimer })
        {
            timer.Interval = ThxEnhancementCommitDelay;
            timer.IsRepeating = false;
            timer.Tick += OnThxEnhancementCommitTimerTick;
        }
        lightingCommitTimer = dispatcherQueue.CreateTimer();
        lightingCommitTimer.Interval = LightingCommitDelay;
        lightingCommitTimer.IsRepeating = false;
        lightingCommitTimer.Tick += OnLightingCommitTimerTick;
        gpuClockOffsetCommitTimer = dispatcherQueue.CreateTimer();
        gpuClockOffsetCommitTimer.Interval = GpuClockOffsetCommitDelay;
        gpuClockOffsetCommitTimer.IsRepeating = false;
        gpuClockOffsetCommitTimer.Tick += OnGpuClockOffsetCommitTimerTick;
        if (localizationSnapshotMode)
        {
            Root.RequestedTheme = ElementTheme.Light;
            if (string.Equals(Environment.GetEnvironmentVariable("OPENBLADE_LOCALIZATION_DARK_THEME"),
                    "1", StringComparison.Ordinal))
            {
                Root.RequestedTheme = ElementTheme.Dark;
            }
            var snapshotTitleForeground = new SolidColorBrush(
                Root.RequestedTheme == ElementTheme.Dark
                    ? Microsoft.UI.Colors.White : Microsoft.UI.Colors.Black);
            AppTitleBar.Foreground = snapshotTitleForeground;
            AppTitleBar.Resources["TitleBarDeactivatedForegroundBrush"] =
                snapshotTitleForeground;
        }
        if (localizationSnapshotMode)
        {
            LaptopPageContent.Transitions.Clear();
            ThxAudioPageContent.Transitions.Clear();
            Root.Background = new SolidColorBrush(
                Root.ActualTheme == ElementTheme.Dark
                    ? Microsoft.UI.Colors.Black
                    : Microsoft.UI.Colors.White);
        }
        Root.DataContext = ViewModel;
        Root.ActualThemeChanged += OnRootActualThemeChanged;
        Root.Loaded += OnRootLoaded;
        Root.SizeChanged += OnRootSizeChanged;

        this.preferenceStore = preferenceStore ?? UiPreferenceStore.CreateDefault();
        preferenceSaveQueue = new UiPreferenceSaveQueue(
            this.preferenceStore.SaveAsync,
            exception => DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "SavePreferences",
                exception));
        TelemetryPlot.PreferencesChanged += (_, _) =>
        {
            if (!localizationSnapshotMode)
            {
                QueuePreferenceSave();
            }
        };
        TelemetryPlot.VisibleRangeChanged += (_, _) => RefreshTelemetryEvents();
        if (hostWindow is null)
        {
            // The icon belongs to the native shell, not its localized content.
            if (OpenBladeIconAssets.ApplicationIconPath is { } applicationIconPath)
            {
                AppWindow.SetIcon(applicationIconPath);
            }
            AttachToHost();
        }
    }

    internal Window HostWindow { get; }
    internal WindowContentHost ContentHost { get; }
    public AppWindow AppWindow { get; }
    public string Title => HostWindow.Title;
    public bool ExtendsContentIntoTitleBar
    {
        get => HostWindow.ExtendsContentIntoTitleBar;
        set => HostWindow.ExtendsContentIntoTitleBar = value;
    }
    public void SetTitleBar(UIElement? titleBar) => HostWindow.SetTitleBar(titleBar);
    public event Windows.Foundation.TypedEventHandler<object, WindowEventArgs> Closed
    {
        add => HostWindow.Closed += value;
        remove => HostWindow.Closed -= value;
    }

    public void Activate()
    {
        if (hostAttached && Volatile.Read(ref disposed) == 0)
        {
            HostWindow.Activate();
        }
    }
    public void Close()
    {
        if (ownsHost && (ContentHost.ActiveView is null || ReferenceEquals(ContentHost.ActiveView, this)))
        {
            HostWindow.Close();
        }
    }

    // Construct replacement views detached. Only the committed view owns native
    // callbacks and chrome; retiring a view must never close its successor's HWND.
    internal void AttachToHost()
    {
        ObjectDisposedException.ThrowIf(Volatile.Read(ref disposed) != 0, this);
        if (hostAttached)
        {
            return;
        }
        if (ContentHost.ActiveView is not null && !ReferenceEquals(ContentHost.ActiveView, this))
        {
            throw new InvalidOperationException("The main window already has attached content.");
        }
        ownsHost = true;
        hostAttached = true;
        ContentHost.Attach(this);
        OnHostContentAttached();
        HostWindow.Title = "OpenBlade";
        HostWindow.ExtendsContentIntoTitleBar = true;
        HostWindow.SetTitleBar(AppTitleBar);
        ContentHost.AttachBackdrop(HostWindow, Root);
        ContentHost.ConfigureSizeConstraints(HostWindow, AppWindow, MinimumWidthDip, MinimumHeightDip);
        closeHandler = new WindowsWindowCloseHandler(HostWindow, TryHideOnClose);
        ApplyCaptionTheme();
    }

    partial void OnHostContentAttached();

    internal void DetachFromHost()
    {
        ownsHost = false;
        if (!hostAttached)
        {
            return;
        }
        hostAttached = false;
        DisposeComponentSafely("global search detachment", CloseGlobalSearch);
        DisposeComponentSafely("window closing handler", DetachCloseHandler);
        DisposeComponentSafely("Mica theme source detachment", () => ContentHost.DetachBackdrop(Root));
        DisposeComponentSafely("content detachment", () =>
        {
            if (ReferenceEquals(ContentHost.ActiveView, this))
            {
                DisposeComponentSafely("title bar detachment", () => HostWindow.SetTitleBar(null));
                ContentHost.Detach(this);
            }
        });
    }

    public MainViewModel ViewModel { get; }

    public TouchpadViewModel TouchpadViewModel { get; }

    public ThxAudioViewModel ThxViewModel { get; }

    public Visibility ThxAudioNavigationVisibility => localizationSnapshotMode
        || RazerBladeModelCatalog.Find(ViewModel.DetectedFirmware?.ModelNumber)?.ModelNumber
            is "RZ09-0581" or "RZ09-0528" or "RZ09-0530"
                or "RZ09-0482" or "RZ09-0483" or "RZ09-0484"
        ? Visibility.Visible : Visibility.Collapsed;

    public DisplaySettingsViewModel DisplayViewModel { get; }

    public UpdateCheckViewModel UpdateViewModel { get; }

    public FirmwareUpdateAssistantViewModel FirmwareUpdateViewModel { get; }

    private static ThxAudioViewModel CreateThxAudioViewModel(IThxAudioAdapter adapter, bool snapshotMode)
    {
#if OPENBLADE_DEVELOPER_HARNESS
        if (snapshotMode)
        {
            return new ThxAudioViewModel(adapter, async token =>
            {
                string? result = Environment.GetEnvironmentVariable("OPENBLADE_LOCALIZATION_THX_DOWNLOAD_STATE");
                if (result == "downloading")
                {
                    await Task.Delay(Timeout.InfiniteTimeSpan, token);
                }
                if (result == "downloaded")
                {
                    return "disconnected-preview";
                }
                throw new IOException("The downloaded THX component could not be verified.");
            }, () => false, async token =>
            {
                string? result = Environment.GetEnvironmentVariable("OPENBLADE_LOCALIZATION_THX_INSTALL_STATE");
                if (result == "installing")
                {
                    await Task.Delay(Timeout.InfiniteTimeSpan, token);
                }
                return Enum.TryParse(result, out ThxAudioProvisioningResult outcome)
                    ? outcome : ThxAudioProvisioningResult.Failed;
            }, () => Environment.GetEnvironmentVariable("OPENBLADE_LOCALIZATION_THX_INSTALL_STATE") is not null);
        }
#endif
        var installer = new ThxAudioInstallLauncher();
        return new ThxAudioViewModel(adapter, installStack: installer.RequestAsync,
            canInstallStack: ThxAudioInstallLauncher.IsSupportedHost);
    }

    private static IThxAudioAdapter CreateThxAudioAdapter(bool snapshotMode)
    {
#if OPENBLADE_DEVELOPER_HARNESS
        if (snapshotMode)
        {
            return new LocalizationSnapshotThxAudioAdapter(usesRznb11: string.Equals(
                Environment.GetEnvironmentVariable("OPENBLADE_LOCALIZATION_THX_STACK"),
                "rznb11", StringComparison.Ordinal), systemEffectsDisabled: string.Equals(
                Environment.GetEnvironmentVariable("OPENBLADE_LOCALIZATION_THX_EFFECTS_DISABLED"),
                "1", StringComparison.Ordinal), detectionError:
                Environment.GetEnvironmentVariable("OPENBLADE_LOCALIZATION_THX_ERROR"), usesLegacy: string.Equals(
                    Environment.GetEnvironmentVariable("OPENBLADE_LOCALIZATION_THX_STACK"), "legacy", StringComparison.Ordinal));
        }
#endif
        return new SessionThxAudioAdapter();
    }

#if OPENBLADE_DEVELOPER_HARNESS
    internal async Task ShowLocalizationSnapshotThxAudioAsync(string destination)
    {
        if (!localizationSnapshotMode)
        {
            throw new InvalidOperationException("THX sample data requires disconnected snapshot mode.");
        }
        ThxViewModel.ApplyPreference(true);
        ThxViewModel.SelectEndpoint(destination == "thx-audio-headphones"
            ? ThxAudioEndpoint.Headphones : ThxAudioEndpoint.Speakers);
        ThxAudioEnhancements.IsExpanded = false;
        ThxAudioApplications.IsExpanded = false;
        await ThxViewModel.RefreshAsync();
        string? downloadState = Environment.GetEnvironmentVariable("OPENBLADE_LOCALIZATION_THX_DOWNLOAD_STATE");
        if (downloadState == "downloading")
        {
            _ = ThxViewModel.DownloadComponentAsync();
            await Task.Delay(100);
            ThxAudioProgress.UpdateLayout();
            PauseSnapshotStoryboards(ThxAudioProgress);
        }
        else if (downloadState is "downloaded" or "failed")
        {
            await ThxViewModel.DownloadComponentAsync();
        }
        string? installState = Environment.GetEnvironmentVariable("OPENBLADE_LOCALIZATION_THX_INSTALL_STATE");
        if (installState == "installing")
        {
            _ = ThxViewModel.InstallStackAsync();
            await Task.Delay(100);
            ThxAudioProgress.UpdateLayout();
            PauseSnapshotStoryboards(ThxAudioProgress);
        }
        else if (installState is not null && installState != "available")
        {
            await ThxViewModel.InstallStackAsync();
        }
        FrameworkElement target = ThxAudioSection;
        if (destination == "thx-audio-enhancements")
        {
            ThxAudioEnhancements.IsExpanded = true;
            target = ThxAudioEnhancements;
        }
        else if (destination == "thx-audio-applications")
        {
            ThxAudioApplications.IsExpanded = true;
            target = ThxAudioApplications;
            if (!string.Equals(Environment.GetEnvironmentVariable("OPENBLADE_LOCALIZATION_THX_EMPTY_RULES"),
                "1", StringComparison.Ordinal))
            {
                ThxViewModel.ApplicationExecutable = "game.exe";
                ThxViewModel.ApplicationOutput = ThxViewModel.ApplicationOutputs.FirstOrDefault(
                    option => option.Output == ThxApplicationAudioOutput.Immersive);
                ThxViewModel.AddApplicationRule();
            }
        }
        if (target != ThxAudioSection)
        {
            target.StartBringIntoView(new BringIntoViewOptions
            {
                AnimationDesired = false,
                VerticalAlignmentRatio = 0,
            });
        }
    }

    private static void PauseSnapshotStoryboards(DependencyObject element)
    {
        // Render the real indeterminate template at a fixed frame. A moving
        // progress bar cannot satisfy the harness's canonical-frame check.
        if (element is FrameworkElement framework)
        {
            foreach (VisualStateGroup group in VisualStateManager.GetVisualStateGroups(framework))
            {
                group.CurrentState?.Storyboard?.Pause();
            }
        }
        for (int index = 0; index < Microsoft.UI.Xaml.Media.VisualTreeHelper.GetChildrenCount(element); index++)
        {
            PauseSnapshotStoryboards(Microsoft.UI.Xaml.Media.VisualTreeHelper.GetChild(element, index));
        }
    }
#endif

    internal static MainWindow CreateLocalizationSnapshot(
        IServiceClient? serviceClient = null,
        UiPreferenceStore? preferenceStore = null,
        Window? hostWindow = null,
        UiLanguagePreference? initialLanguageOverride = null) => new(
        WindowsProcessorEfficiencyPolicy.Discover(),
        new WindowsStartupRegistration(),
        showNotification: null,
        localizationSnapshotMode: true,
        preferenceStore: preferenceStore,
        touchpadController: new SnapshotTouchpadController(),
        snapshotServiceClient: serviceClient,
        hostWindow: hostWindow,
        initialLanguageOverride: initialLanguageOverride);

    private sealed class SnapshotTouchpadController : ITouchpadController
    {
        public bool? ReadEnabled() => Environment.GetEnvironmentVariable(
            "OPENBLADE_TOUCHPAD_SNAPSHOT_STATE") switch
        {
            "off" => false,
            "unavailable" => null,
            _ => true,
        };

        public void Toggle() => throw new InvalidOperationException(
            "Touchpad snapshots must not send input.");
    }

    private static string ReadPresentedProductVersion(bool localizationSnapshotMode)
    {
        string version = OpenBladeProductVersion.Read(typeof(MainWindow).Assembly);
        if (!localizationSnapshotMode)
        {
            return version;
        }

        int metadataSeparator = version.IndexOf('+', StringComparison.Ordinal);
        return metadataSeparator < 0 ? version : version[..metadataSeparator];
    }

    internal string LocalizedAppLanguageHeading => AppLanguageHeading.Text;

    internal string LocalizedAppLanguageDescription => AppLanguageDescription.Text;

    public bool StartMinimized { get; private set; }

    public bool PerformanceNotificationsEnabled
    {
        get => notificationPreferences.PerformanceChangesEnabled;
        set => SetNotificationPreference(NotificationCategory.PerformanceChanges, value);
    }

    public bool ProfileAndPowerSourceNotificationsEnabled
    {
        get => notificationPreferences.ProfileAndPowerSourceChangesEnabled;
        set => SetNotificationPreference(
            NotificationCategory.ProfileAndPowerSourceChanges,
            value);
    }

    public bool ExternalPowerDischargeNotificationsEnabled
    {
        get => notificationPreferences.ExternalPowerDischargeEnabled;
        set => SetNotificationPreference(NotificationCategory.ExternalPowerDischarge, value);
    }

    public bool AppUpdateNotificationsEnabled
    {
        get => notificationPreferences.AppUpdatesEnabled;
        set => SetNotificationPreference(NotificationCategory.AppUpdates, value);
    }

    public bool FirmwareUpdateNotificationsEnabled
    {
        get => notificationPreferences.FirmwareUpdatesEnabled;
        set => SetNotificationPreference(NotificationCategory.FirmwareUpdates, value);
    }

    public bool ControllerAdvisoryNotificationsEnabled
    {
        get => notificationPreferences.ControllerAdvisoriesEnabled;
        set => SetNotificationPreference(NotificationCategory.ControllerAdvisories, value);
    }

    public bool OperationFailureNotificationsEnabled
    {
        get => notificationPreferences.OperationFailuresEnabled;
        set => SetNotificationPreference(NotificationCategory.OperationFailures, value);
    }

    public bool IsNotificationEnabled(NotificationCategory category) =>
        notificationPreferences.IsEnabled(category);

    public ObservableCollection<DashboardCardOption> DashboardCards { get; } = [];

    public TrayDashboardPreference TrayDashboardPreference => trayDashboardPreference;

    public ObservableCollection<TrayDashboardControlOption> TrayDashboardEditorControls
        => trayDashboardEditor.Controls;

    public ObservableCollection<TrayDashboardSliderOption> TrayDashboardEditorSliders
        => trayDashboardEditor.Sliders;

    public ObservableCollection<TrayDashboardStatusItemOption> TrayDashboardEditorStatusItems
        => trayDashboardEditor.StatusItems;

    public event Action<TrayDashboardPreference>? TrayDashboardPreferenceChanged;

    public event Action<bool>? TrayDashboardEditSessionChanged;

    public ObservableCollection<PrimaryNavigationItemOption> PrimaryNavigationItems { get; } = [];

    public ObservableCollection<SpecialKeyBindingViewModel> SpecialKeyBindings { get; } = [];

    public IReadOnlyList<AppAccentColorOption> AccentColorOptions { get; } =
    (AppAccentColorOption[])[
        new(AppAccentColorMode.RazerGreen, LocalizedResources.Get("MainWindow_Accent_OpenBladeGreen", "OpenBlade green")),
        new(AppAccentColorMode.Windows, LocalizedResources.Get("MainWindow_Accent_Windows", "Windows accent")),
        new(AppAccentColorMode.Custom, LocalizedResources.Get("MainWindow_Accent_Custom", "Custom")),
    ];

    public AppAccentColorOption SelectedAccentColorOption
    {
        get => AccentColorOptions.Single(option => option.Mode == accentColorMode);
        set
        {
            if (value is null || value.Mode == accentColorMode)
            {
                return;
            }

            accentColorMode = value.Mode;
            OnPropertyChanged(nameof(SelectedAccentColorOption));
            OnPropertyChanged(nameof(CustomAccentColorVisibility));
            ApplyAccentColorAndQueueSave();
        }
    }

    public string AccentColorSummary => accentColorMode switch
    {
        AppAccentColorMode.RazerGreen => LocalizedResources.Get("MainWindow_Accent_OpenBladeGreenSummary", "OpenBlade green (#47E10C)"),
        AppAccentColorMode.Windows => LocalizedResources.Get("MainWindow_Accent_Windows", "Windows accent"),
        AppAccentColorMode.Custom => LocalizedResources.Format("MainWindow_Accent_CustomSummary", "Custom ({0})", customAccentColor),
        _ => LocalizedResources.Get("MainWindow_Accent_OpenBladeGreenSummary", "OpenBlade green (#47E10C)"),
    };

    public Microsoft.UI.Xaml.Media.Brush AccentColorPreviewBrush =>
        new Microsoft.UI.Xaml.Media.SolidColorBrush(accentColorManager.CurrentColor);

    public bool IsWindowVisible => windowVisible;

    public Visibility CustomAccentColorVisibility => accentColorMode == AppAccentColorMode.Custom
        ? Visibility.Visible
        : Visibility.Collapsed;

    public PerformancePreset PerformancePreset { get; } =
        OpenBlade.Contracts.PerformancePreset.Performance;

    public Task InitializeAsync()
    {
        lock (initializationSync)
        {
            ObjectDisposedException.ThrowIf(Volatile.Read(ref disposed) != 0, this);
            return initializationTask ??= InitializeCoreAsync();
        }
    }

    public void ShowAndActivate()
    {
        if (!hostAttached || Volatile.Read(ref disposed) != 0)
        {
            return;
        }
        Volatile.Write(ref windowVisible, true);
        ApplyProcessorVisibilityPolicy();
        UpdateDashboardTelemetryPresentationState();
        trayObservationLoop.Stop();
        UpdateActiveObservationLoop();
        UpdateGpuAppObservationState();
        UpdateDisplayRefreshState();
        AppWindow.Show(true);
        TryPromptToStopRazerSoftware();
    }

    public void StartHiddenObservation()
    {
        Volatile.Write(ref windowVisible, false);
        ApplyProcessorVisibilityPolicy();
        UpdateDashboardTelemetryPresentationState();
        UpdateActiveObservationLoop();
        trayObservationLoop.Stop();
        gpuAppObservationLoop.Stop();
        discreteGpuBlockObservationLoop.Stop();
        displayRefreshTimer.Stop();
    }

    internal void ShowLanguageSettings()
    {
        MainNavigation.SelectedItem = SettingsNavigationItem;
        dispatcherQueue.TryEnqueue(
            DispatcherQueuePriority.Low,
            () => SettingsAppearanceSection.StartBringIntoView(
                new BringIntoViewOptions
                {
                    AnimationDesired = false,
                    VerticalAlignmentRatio = 0,
                }));
    }

    private void OnOpenLabsLightingControl(object sender, RoutedEventArgs args)
    {
        if (!ViewModel.ShowLightingEffectLabControls
            || sender is not Microsoft.UI.Xaml.Controls.Button { Tag: string targetName })
        {
            return;
        }

        // Opening a guide explicitly requests its section, even when hidden in Customize.
        if (pageSections.TryGetValue(CustomizablePageKind.Lighting, out var sections))
        {
            sections.Single(section => section.Kind == PageSectionKind.LightingKeyboard).IsVisible = true;
        }

        OpenGlobalSearchResult(new GlobalSearchResult(
            LocalizedResources.Get("MainWindow_TextBlockKeyboard2.Text", "Keyboard"),
            string.Empty, LightingNavigationItem, LightingPage, LightingCard, targetName));
    }

    public void NavigateToNotificationDestination(
        TrayNotificationDestination destination)
    {
        FrameworkElement? target = null;
        switch (destination)
        {
            case TrayNotificationDestination.Laptop:
                MainNavigation.SelectedItem = LaptopNavigationItem;
                break;
            case TrayNotificationDestination.Updates:
                MainNavigation.SelectedItem = SettingsNavigationItem;
                target = SettingsUpdatesSection;
                break;
            case TrayNotificationDestination.Firmware:
                MainNavigation.SelectedItem = AboutNavigationItem;
                target = OfficialFirmwareUpdatesCard;
                break;
            case TrayNotificationDestination.Troubleshooting:
                MainNavigation.SelectedItem = AboutNavigationItem;
                TroubleshootingExpander.IsExpanded = true;
                target = TroubleshootingExpander;
                break;
            default:
                MainNavigation.SelectedItem = HomeNavigationItem;
                break;
        }

        if (target is not null)
        {
            dispatcherQueue.TryEnqueue(
                DispatcherQueuePriority.Low,
                () => target.StartBringIntoView(new BringIntoViewOptions
                {
                    AnimationDesired = true,
                    VerticalAlignmentRatio = 0,
                }));
        }
    }

    public async Task StartUpdateCheckingAsync()
    {
        ObjectDisposedException.ThrowIf(Volatile.Read(ref disposed) != 0, this);
        if (Interlocked.Exchange(ref updateCheckingStarted, 1) != 0)
        {
            return;
        }

        try
        {
            if (!localizationSnapshotMode)
            {
                if (NeedsWhatsNew || UpdateViewModel.NeedsConsentPrompt)
                {
                    await rootLoaded.Task.WaitAsync(featureLifetime.Token);
                }
                await ShowWhatsNewIfNeededAsync();
            }
            await ShowUpdateCheckConsentIfNeededAsync();
            UpdateViewModel.StartAutomaticCheck();
        }
        catch (Exception exception)
        {
            Interlocked.Exchange(ref updateCheckingStarted, 0);
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "InitializeUpdateChecking",
                exception);
        }
    }

    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0)
        {
            return;
        }

        // Hide before the first await, while the cancel-to-hide handler is
        // still attached. A retired window must not remain interactive during
        // slow cleanup, or close its HWND before native chrome is released.
        Volatile.Write(ref windowVisible, false);
        bool releaseHost = ownsHost;
        try
        {
            if (releaseHost)
            {
                AppWindow.Hide();
            }
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException("OpenBlade.Tray.MainWindow", "HideForDisposal", exception);
        }
        try { await DisposeOwnedResourcesAsync(); }
        finally
        {
            if (ownsHost && ReferenceEquals(ContentHost.ActiveView, this))
            {
                DisposeComponentSafely("window size constraints", ContentHost.DisposeSizeConstraints);
                DisposeComponentSafely("Mica backdrop", ContentHost.DisposeBackdrop);
                WindowTitleBarLifetime.Release(HostWindow, usesXamlTitleBar: true);
                DetachFromHost();
                ownsHost = true;
            }
        }
    }

    private async ValueTask DisposeOwnedResourcesAsync()
    {
        DisposeComponentSafely("global search retirement", ReleaseGlobalSearch);
        WindowXamlBindingLifetime.Release(this, Bindings, Bindings.StopTracking);

        DisposeComponentSafely("GPU app cleanup cancellation", gpuAppCleanupCoordinator.Cancel);
        DisposeComponentSafely("application discovery cancellation", CancelApplicationDiscovery);
        DisposeComponentSafely("feature cancellation", featureLifetime.Cancel);
        BatteryHistoryViewModel.PropertyChanged -= OnBatteryHistoryPropertyChanged;

        Task? activeInitialization;
        lock (initializationSync)
        {
            activeInitialization = initializationTask;
        }

        if (activeInitialization is not null)
        {
            await DisposeComponentSafelyAsync("window initialization", () => new ValueTask(activeInitialization));
        }

        ViewModel.PropertyChanged -= OnViewModelPropertyChanged;
        ViewModel.PropertyChanged -= OnProfilePresentationChanged;
        ViewModel.CoolingPad.PropertyChanged -= OnCoolingPadPropertyChanged;
        UpdateViewModel.PreferencesChanged -= OnUpdatePreferencesChanged;
        UpdateViewModel.UpdateAvailable -= OnAppUpdateAvailable;
        FirmwareUpdateViewModel.PreferencesChanged -=
            OnFirmwareUpdatePreferencesChanged;
        FirmwareUpdateViewModel.UpdateAvailable -= OnFirmwareUpdateAvailable;
        DashboardCards.CollectionChanged -= OnDashboardCardsCollectionChanged;
        trayDashboardEditor.EditAccepted -= OnTrayDashboardEditorEditAccepted;
        trayDashboardEditor.AvailabilityChanged -= UpdateTrayDashboardEditorAvailability;
        DisposeComponentSafely("dashboard editor", trayDashboardEditor.Dispose);
        cardReorderDisposed = true;
        DisposeComponentSafely("live card reorder", liveReorder.Dispose);
        PrimaryNavigationItems.CollectionChanged -= OnPrimaryNavigationItemsCollectionChanged;
        foreach (DashboardCardOption option in DashboardCards)
        {
            option.PropertyChanged -= OnDashboardCardOptionChanged;
        }
        foreach (ObservableCollection<PageSectionOption> sections in pageSections.Values)
        {
            sections.CollectionChanged -= OnPageSectionsCollectionChanged;
            foreach (PageSectionOption section in sections)
            {
                section.PropertyChanged -= OnPageSectionOptionChanged;
            }
        }
        foreach (SpecialKeyBindingViewModel binding in SpecialKeyBindings)
        {
            binding.PropertyChanged -= OnSpecialKeyBindingChanged;
        }
        DisplayViewModel.UserSettingsChanged -= OnDisplayUserSettingsChanged;
        ViewModel.SavedDisplayProfileRestoreRequested -= OnSavedDisplayProfileRestoreRequested;
        DisposeComponentSafely("window closing handler", DetachCloseHandler);
        Root.ActualThemeChanged -= OnRootActualThemeChanged;
        Root.Loaded -= OnRootLoaded;
        Root.SizeChanged -= OnRootSizeChanged;
        chargeLimitCommitTimer.Stop();
        chargeLimitCommitTimer.Tick -= OnChargeLimitCommitTimerTick;
        DisposeComponentSafely("charge-limit commits", chargeLimitCommits.Dispose);
        DisposeComponentSafely("THX enhancement commits", DisposeThxEnhancementCommits);
        lightingCommitTimer.Stop();
        lightingCommitTimer.Tick -= OnLightingCommitTimerTick;
        DisposeComponentSafely("lighting commits", lightingCommits.Dispose);
        gpuClockOffsetCommitTimer.Stop();
        gpuClockOffsetCommitTimer.Tick -= OnGpuClockOffsetCommitTimerTick;
        DisposeComponentSafely("GPU clock-offset commits", gpuClockOffsetCommits.Dispose);
        displayRefreshTimer.Stop();
        displayRefreshTimer.Tick -= OnDisplayRefreshTimerTick;
        accentColorManager.ColorChanged -= OnAccentColorChanged;
        DisposeComponentSafely("accent colors", accentColorManager.Dispose);
        await DisposeComponentSafelyAsync(
            "visible observation loop",
            visibleObservationLoop.DisposeAsync);
        await DisposeComponentSafelyAsync(
            "on-demand tray observation loop",
            trayObservationLoop.DisposeAsync);
        await DisposeComponentSafelyAsync(
            "GPU app observation loop",
            gpuAppObservationLoop.DisposeAsync);
        await DisposeComponentSafelyAsync(
            "NVIDIA GPU block observation loop",
            discreteGpuBlockObservationLoop.DisposeAsync);
        await DisposeComponentSafelyAsync(
            "update checker",
            UpdateViewModel.DisposeAsync);
        await DisposeComponentSafelyAsync(
            "firmware update assistant",
            FirmwareUpdateViewModel.DisposeAsync);
        await DisposeComponentSafelyAsync(
            "preference save queue",
            preferenceSaveQueue.DisposeAsync);
        await DisposeComponentSafelyAsync(
            "THX audio view model",
            ThxViewModel.DisposeAsync);
        await DisposeComponentSafelyAsync(
            "display view model",
            DisplayViewModel.DisposeAsync);
        await DisposeComponentSafelyAsync("battery history view model", BatteryHistoryViewModel.DisposeAsync);
        await DisposeComponentSafelyAsync(
            "main view model",
            ViewModel.DisposeAsync);
        DisposeComponentSafely("feature lifetime", featureLifetime.Dispose);
    }

    private static void DisposeComponentSafely(string component, Action dispose)
    {
        try { dispose(); }
        catch (Exception exception)
        {
            // Cancellation callbacks and native disposers can throw. Preserve
            // the failure while letting independent window resources retire.
            DiagnosticTrace.TraceException("OpenBlade.Tray.MainWindow", "DisposeComponent", exception, component);
        }
    }

    private static async ValueTask DisposeComponentSafelyAsync(
        string component,
        Func<ValueTask> dispose)
    {
        try
        {
            await dispose();
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "DisposeComponent",
                exception,
                component);
        }
    }

    private async Task InitializeCoreAsync()
    {
        ThemePreference initialTheme = ThemePreference.FollowWindows;
        UiLanguagePreference initialLanguage = UiLanguagePreference.FollowSystem;
        bool initialThxAudioIntegrationEnabled = false;
        LiveReadingsCadence liveReadingsRefreshCadence =
            LiveReadingsCadence.EveryTwoSeconds;
        TrayHoverLabelMode trayHoverLabelMode =
            TrayHoverLabelMode.ProfileAndPowerFlow;
        IReadOnlyList<LiveReadingItemKind> dashboardTelemetryItems =
            TelemetryPreferenceDefaults.DashboardItems;
        IReadOnlyList<TrayHoverLabelItemPreference> trayHoverLabelItems =
            TelemetryPreferenceDefaults.TrayHoverItems;
        IReadOnlyList<DashboardCardPreference> dashboardCards =
            DashboardCardPreferenceDefaults.Cards;
        IReadOnlyList<PrimaryNavigationItemKind> primaryNavigationItems =
            PrimaryNavigationPreferenceDefaults.Items;
        IReadOnlyList<SpecialKeyBindingPreference> specialKeyBindings =
            SpecialKeyBindingDefaults.Bindings;
        IReadOnlyList<PageLayoutPreference> pageLayouts =
            PageLayoutPreferenceDefaults.Layouts;
        TrayDashboardPreference initialTrayDashboard =
            TrayDashboardPreferenceDefaults.Preference;
        AppAccentColorMode initialAccentColorMode = AppAccentColorMode.RazerGreen;
        string initialCustomAccentColor = AppAccentColorPreferenceDefaults.RazerGreenHex;
        UpdateChannel initialUpdateChannel = UpdateChannel.Stable;
        UpdateCheckInterval initialUpdateCheckInterval = UpdateCheckInterval.Daily;
        bool initialUpdateCheckPromptShown = false;
        DateTimeOffset? initialLastSuccessfulUpdateCheckAt = null;
        DateTimeOffset? initialUpdateCheckRetryAfter = null;
        string? initialUpdateCheckEntityTag = null;
        string? initialLastKnownReleaseTag = null;
        string? initialLastKnownReleaseUrl = null;
        UpdateCheckInterval initialFirmwareUpdateCheckInterval =
            UpdateCheckInterval.ManualOnly;
        DateTimeOffset? initialLastSuccessfulFirmwareUpdateCheckAt = null;
        DateTimeOffset? initialFirmwareUpdateCheckRetryAfter = null;
        string? initialLastKnownFirmwareModelNumber = null;
        string? initialLastKnownPublishedBiosVersion = null;
        string? initialLastKnownPublishedEcVersion = null;
        string? initialLastKnownPublishedMcuVersion = null;
        string? initialLastKnownPublishedVbiosVersion = null;
        string? initialLastKnownPublishedVbiosGpuName = null;
        string? initialLastKnownPublishedThunderboltVersion = null;
        string? initialLastKnownPublishedTouchpadVersion = null;
        RazerPublishedFirmwareVersionStatus? initialLastKnownPublishedBiosStatus = null;
        RazerPublishedFirmwareVersionStatus? initialLastKnownPublishedEcStatus = null;
        RazerPublishedFirmwareVersionStatus? initialLastKnownPublishedMcuStatus = null;
        RazerPublishedFirmwareVersionStatus? initialLastKnownPublishedVbiosStatus = null;
        RazerPublishedFirmwareVersionStatus?
            initialLastKnownPublishedThunderboltStatus = null;
        RazerPublishedFirmwareVersionStatus? initialLastKnownPublishedTouchpadStatus = null;
        NotificationPreferences initialNotifications = NotificationPreferences.Default;
        string? initialLastNotifiedReleaseTag = null;
        string? initialLastNotifiedFirmwareSignature = null;
        try
        {
            UiPreferences preferences = await preferenceStore.LoadAsync();
            await ViewModel.SetTelemetryEnabledAsync(preferences.TelemetryEnabled);
            TelemetryPlot.ApplyPreferences(preferences.EffectiveTelemetryChartMetrics);
            ThemeSelectionPolicy.Resolve(preferences.Theme);
            initialTheme = preferences.Theme;
            initialLanguage = initialLanguageOverride ?? preferences.EffectiveLanguage;
            initialThxAudioIntegrationEnabled = preferences.ThxAudioIntegrationEnabled;
            liveReadingsRefreshCadence = preferences.EffectiveLiveReadingsCadence;
            trayHoverLabelMode = preferences.TrayHoverLabelMode;
            dashboardTelemetryItems = preferences.EffectiveDashboardTelemetryItems;
            trayHoverLabelItems = preferences.EffectiveTrayHoverLabelItems;
            dashboardCards = preferences.EffectiveDashboardCards;
            primaryNavigationItems = preferences.EffectivePrimaryNavigationItems;
            specialKeyBindings = preferences.EffectiveSpecialKeyBindings;
            pageLayouts = preferences.EffectivePageLayouts;
            RestoreCardOrders(preferences.CardOrders);
            try
            {
                initialTrayDashboard = preferences.EffectiveTrayDashboard;
            }
            catch (InvalidDataException exception)
            {
                Trace.TraceWarning(
                    "OpenBlade tray dashboard preferences require a newer version; using dashboard defaults without overwriting the stored preference: {0}",
                    exception.Message);
            }
            initialAccentColorMode = preferences.EffectiveAccentColorMode;
            initialCustomAccentColor = preferences.EffectiveCustomAccentColor;
            StartMinimized = preferences.StartMinimized;
            snapTapEnabled = preferences.SnapTapEnabled;
            snapTapBackend = preferences.EffectiveSnapTapBackend;
            functionRowBackend = preferences.EffectiveFunctionRowBackend;
            initialUpdateChannel = preferences.EffectiveUpdateChannel;
            initialUpdateCheckInterval = preferences.EffectiveUpdateCheckInterval;
            initialUpdateCheckPromptShown = preferences.UpdateCheckPromptShown;
            initialLastSuccessfulUpdateCheckAt =
                preferences.LastSuccessfulUpdateCheckAt;
            initialUpdateCheckRetryAfter = preferences.UpdateCheckRetryAfter;
            initialUpdateCheckEntityTag = preferences.UpdateCheckEntityTag;
            initialLastKnownReleaseTag = preferences.LastKnownReleaseTag;
            initialLastKnownReleaseUrl = preferences.LastKnownReleaseUrl;
            initialFirmwareUpdateCheckInterval =
                preferences.EffectiveFirmwareUpdateCheckInterval;
            initialLastSuccessfulFirmwareUpdateCheckAt =
                preferences.LastSuccessfulFirmwareUpdateCheckAt;
            initialFirmwareUpdateCheckRetryAfter =
                preferences.FirmwareUpdateCheckRetryAfter;
            initialLastKnownFirmwareModelNumber =
                preferences.LastKnownFirmwareModelNumber;
            initialLastKnownPublishedBiosVersion =
                preferences.LastKnownPublishedBiosVersion;
            initialLastKnownPublishedEcVersion =
                preferences.LastKnownPublishedEcVersion;
            initialLastKnownPublishedMcuVersion =
                preferences.LastKnownPublishedMcuVersion;
            initialLastKnownPublishedVbiosVersion =
                preferences.LastKnownPublishedVbiosVersion;
            initialLastKnownPublishedVbiosGpuName =
                preferences.LastKnownPublishedVbiosGpuName;
            initialLastKnownPublishedThunderboltVersion =
                preferences.LastKnownPublishedThunderboltVersion;
            initialLastKnownPublishedTouchpadVersion =
                preferences.LastKnownPublishedTouchpadVersion;
            initialLastKnownPublishedBiosStatus =
                preferences.LastKnownPublishedBiosStatus;
            initialLastKnownPublishedEcStatus =
                preferences.LastKnownPublishedEcStatus;
            initialLastKnownPublishedMcuStatus =
                preferences.LastKnownPublishedMcuStatus;
            initialLastKnownPublishedVbiosStatus =
                preferences.LastKnownPublishedVbiosStatus;
            initialLastKnownPublishedThunderboltStatus =
                preferences.LastKnownPublishedThunderboltStatus;
            initialLastKnownPublishedTouchpadStatus =
                preferences.LastKnownPublishedTouchpadStatus;
            initialNotifications = preferences.EffectiveNotifications;
            initialLastNotifiedReleaseTag = preferences.LastNotifiedReleaseTag;
            initialLastNotifiedFirmwareSignature =
                preferences.LastNotifiedFirmwareSignature;
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "InitializePreferences",
                exception);
        }

        await LoadWhatsNewStateAsync();

        if (initialUpdateCheckConsentOverride is { } consentOverride)
        {
            initialUpdateCheckInterval = consentOverride;
            initialUpdateCheckPromptShown = true;
            initialLastSuccessfulUpdateCheckAt = null;
            initialUpdateCheckRetryAfter = null;
        }

        if (Volatile.Read(ref disposed) != 0)
        {
            return;
        }

        ViewModel.Theme = initialTheme;
        ViewModel.LanguagePreference = initialLanguage;
        ThxViewModel.ApplyPreference(initialThxAudioIntegrationEnabled);
        ViewModel.LiveReadingsRefreshCadence = liveReadingsRefreshCadence;
        ViewModel.TrayHoverLabelMode = trayHoverLabelMode;
        ViewModel.ApplyTelemetryPreferences(dashboardTelemetryItems, trayHoverLabelItems);
        ApplyDashboardPreferences(dashboardCards);
        ApplyTrayDashboardPreference(initialTrayDashboard, queueSave: false);
        ApplyPageLayoutPreferences(pageLayouts);
        ApplyPrimaryNavigationPreferences(primaryNavigationItems);
        ApplySpecialKeyBindingPreferences(specialKeyBindings);
        changingAccentColor = true;
        accentColorMode = initialAccentColorMode;
        customAccentColor = initialCustomAccentColor;
        accentColorManager.Apply(accentColorMode, customAccentColor);
        changingAccentColor = false;
        NotifyAccentColorPropertiesChanged();
        StartMinimizedToggle.IsOn = StartMinimized;
        InitializeKeyboardBackendSelectors();
        SnapTapToggle.IsOn = snapTapEnabled;
        RefreshSnapTapStatus();
        ApplyNotificationPreferences(initialNotifications);
        notificationCoordinator.RestoreDeliveredUpdates(
            initialLastNotifiedReleaseTag,
            initialLastNotifiedFirmwareSignature);
        UpdateViewModel.ApplyPreferences(
            initialUpdateChannel,
            initialUpdateCheckInterval,
            initialUpdateCheckPromptShown,
            initialLastSuccessfulUpdateCheckAt,
            initialUpdateCheckRetryAfter,
            initialUpdateCheckEntityTag,
            initialLastKnownReleaseTag,
            initialLastKnownReleaseUrl);
        FirmwareUpdateViewModel.ApplyPreferences(
            initialFirmwareUpdateCheckInterval,
            initialLastSuccessfulFirmwareUpdateCheckAt,
            initialFirmwareUpdateCheckRetryAfter,
            initialLastKnownFirmwareModelNumber,
            initialLastKnownPublishedBiosVersion,
            initialLastKnownPublishedEcVersion,
            initialLastKnownPublishedMcuVersion,
            initialLastKnownPublishedBiosStatus,
            initialLastKnownPublishedEcStatus,
            initialLastKnownPublishedMcuStatus,
            initialLastKnownPublishedVbiosVersion,
            initialLastKnownPublishedVbiosGpuName,
            initialLastKnownPublishedVbiosStatus,
            initialLastKnownPublishedThunderboltVersion,
            initialLastKnownPublishedThunderboltStatus,
            initialLastKnownPublishedTouchpadVersion,
            initialLastKnownPublishedTouchpadStatus);
        try
        {
            ApplyTheme(ViewModel.Theme);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "ApplyInitialTheme",
                exception);
            ViewModel.Theme = ThemePreference.FollowWindows;
            try
            {
                ApplyTheme(ViewModel.Theme);
            }
            catch (Exception fallbackException)
            {
                DiagnosticTrace.TraceException(
                    "OpenBlade.Tray.MainWindow",
                    "ApplyFallbackTheme",
                    fallbackException);
            }
        }

        if (Volatile.Read(ref disposed) != 0)
        {
            return;
        }

        ViewModel.PropertyChanged += OnViewModelPropertyChanged;
        PlaceInitialWindow();
        try
        {
            await ViewModel.StartAsync();
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "InitializeStatusWatch",
                exception);
        }

        FirmwareUpdateViewModel.UpdateInstalledFirmware(ViewModel.DetectedFirmware);
        FirmwareUpdateViewModel.StartAutomaticCheck();

        if (ViewModel.HasAppliedServiceState && !notificationCoordinator.ObservationReady)
        {
            PrimeNotificationObservation();
        }

        DisplayViewModel.ActivePowerSource = ViewModel.ProfilePowerSource;
        DisplayViewModel.ExternalPowerPresent = ViewModel.CanControlHardware && ViewModel.ExternalPowerPresent;
        ThxViewModel.LoadProfile(ViewModel.ProfilePowerSource, ViewModel.ActiveSavedThxAudioProfile);
        ThxViewModel.ProfilePersistenceAvailable = ViewModel.CanSaveThxAudioProfile;
        DisplayViewModel.ActiveProfileSettings = ViewModel.ActiveSavedDisplayProfile;
        DisplayViewModel.HasPendingProfileChange = ViewModel.HasDisplayProfileDraft;
        DisplayViewModel.ProfilePersistenceAvailable = ViewModel.CanControlHardware
            && ViewModel.ProfilePowerSource is PowerSource.PluggedIn or PowerSource.Battery or PowerSource.UsbC;
        _ = RefreshDisplaySettingsAsync();
    }

    private void OnViewModelPropertyChanged(object? sender, PropertyChangedEventArgs args)
    {
        if (Volatile.Read(ref disposed) != 0)
        {
            return;
        }

        if (args.PropertyName == nameof(MainViewModel.CanOfferRazerControllerStop))
        {
            TryPromptToStopRazerSoftware();
        }

        if (args.PropertyName == nameof(MainViewModel.HasAppliedServiceState)
            && ViewModel.HasAppliedServiceState
            && !notificationCoordinator.ObservationReady)
        {
            PrimeNotificationObservation();
        }

        if (args.PropertyName is nameof(MainViewModel.ApplicationProfiles)
            or nameof(MainViewModel.ActiveApplicationProfileName))
        {
            RefreshApplicationProfiles();
        }

        if (args.PropertyName == nameof(MainViewModel.TelemetryHistorySnapshot))
        {
            RefreshTelemetryChartPresentation();
        }
        if (args.PropertyName == nameof(MainViewModel.LatestTelemetryFreshness))
        {
            RefreshTelemetrySourcePresentation();
        }
        if (args.PropertyName == nameof(MainViewModel.TelemetryEnabled) && telemetryToggleInProgress)
        {
            // Persist the accepted switch state before CSV finalization awaits.
            // Initialization uses the same property without saving partial preferences.
            QueuePreferenceSave();
        }
        if (args.PropertyName == nameof(MainViewModel.TelemetryEnabled))
        {
            RefreshTelemetryPresentation();
        }
        if (args.PropertyName is nameof(MainViewModel.IsTelemetryRecording)
            or nameof(MainViewModel.TelemetryReplaySession)
            or nameof(MainViewModel.TelemetryErrorMessage))
        {
            RefreshTelemetryCommandPresentation();
        }
        if (args.PropertyName is nameof(MainViewModel.RequiresTelemetryObservation)
            or nameof(MainViewModel.RequiresExternalPowerDischargeObservation))
        {
            UpdateActiveObservationLoop();
        }

        if (args.PropertyName == nameof(MainViewModel.SelectedWindowsPowerModeOption))
        {
            if (dispatcherQueue.HasThreadAccess)
            {
                SynchronizeWindowsPowerModeSelection();
            }
            else
            {
                dispatcherQueue.TryEnqueue(SynchronizeWindowsPowerModeSelection);
            }
        }

        if (args.PropertyName == nameof(MainViewModel.Theme))
        {
            ThemePreference selectedTheme = ViewModel.Theme;
            if (dispatcherQueue.HasThreadAccess)
            {
                ApplyThemeAndQueueSave(selectedTheme);
                return;
            }

            dispatcherQueue.TryEnqueue(() => ApplyThemeAndQueueSave(selectedTheme));
            return;
        }

        if (args.PropertyName == nameof(MainViewModel.LanguagePreference))
        {
            QueuePreferenceSave();
            LanguagePreferenceChanged?.Invoke(ViewModel.LanguagePreference);
            return;
        }

        if (args.PropertyName is nameof(MainViewModel.ControlPowerSource) or nameof(MainViewModel.ExternalPowerPresent)
            or nameof(MainViewModel.ProfilePowerSource) or nameof(MainViewModel.CanControlHardware))
        {
            DisplayViewModel.ActivePowerSource = ViewModel.ProfilePowerSource;
            DisplayViewModel.ExternalPowerPresent = ViewModel.CanControlHardware && ViewModel.ExternalPowerPresent;
        }

        if (args.PropertyName is nameof(MainViewModel.ProfilePowerSource) or nameof(MainViewModel.ActiveSavedThxAudioProfile))
        {
            ThxViewModel.LoadProfile(ViewModel.ProfilePowerSource, ViewModel.ActiveSavedThxAudioProfile);
        }

        if (args.PropertyName == nameof(MainViewModel.CanSaveThxAudioProfile))
        {
            ThxViewModel.ProfilePersistenceAvailable = ViewModel.CanSaveThxAudioProfile;
        }

        if (args.PropertyName == nameof(MainViewModel.DetectedFirmware))
        {
            OnPropertyChanged(nameof(ThxAudioNavigationVisibility));
            FirmwareUpdateViewModel.UpdateInstalledFirmware(ViewModel.DetectedFirmware);
            FirmwareUpdateViewModel.StartAutomaticCheck();
        }

        if (args.PropertyName is nameof(MainViewModel.ProfilePowerSource)
            or nameof(MainViewModel.ActiveSavedDisplayProfile))
        {
            DisplayViewModel.ActiveProfileSettings = ViewModel.ActiveSavedDisplayProfile;
        }

        if (args.PropertyName == nameof(MainViewModel.HasDisplayProfileDraft))
        {
            DisplayViewModel.HasPendingProfileChange = ViewModel.HasDisplayProfileDraft;
        }

        if (args.PropertyName is nameof(MainViewModel.CanControlHardware) or nameof(MainViewModel.ProfilePowerSource))
        {
            DisplayViewModel.ProfilePersistenceAvailable = ViewModel.CanControlHardware
                && ViewModel.ProfilePowerSource is PowerSource.PluggedIn or PowerSource.Battery or PowerSource.UsbC;
        }

        if (args.PropertyName == nameof(MainViewModel.IsSpecialKeyBindingsEditable))
        {
            if (dispatcherQueue.HasThreadAccess)
            {
                RefreshSpecialKeyBindingAccess();
            }
            else
            {
                dispatcherQueue.TryEnqueue(RefreshSpecialKeyBindingAccess);
            }
        }

        if (args.PropertyName == nameof(MainViewModel.CanEditGpuClockTuning)
            && !ViewModel.CanEditGpuClockTuning)
        {
            gpuClockOffsetCommits.ClearPending();
            gpuClockOffsetCommitTimer.Stop();
        }

        if (args.PropertyName == nameof(MainViewModel.HasAttention)
            && !ViewModel.HasAttention)
        {
            if (dispatcherQueue.HasThreadAccess)
            {
                AttentionFlyout.Hide();
            }
            else
            {
                dispatcherQueue.TryEnqueue(AttentionFlyout.Hide);
            }
        }

        if (args.PropertyName == nameof(
                MainViewModel.ShouldForceWindowVisibleForThermalDisclosure)
            && ViewModel.ShouldForceWindowVisibleForThermalDisclosure)
        {
            void RevealThermalPolicyDisclosure()
            {
                ShowAndActivate();
                MainNavigation.SelectedItem = SettingsNavigationItem;
                ThermalPolicyUpgradeDisclosureInfoBar.StartBringIntoView(
                    new BringIntoViewOptions
                    {
                        AnimationDesired = false,
                        VerticalAlignmentRatio = 0,
                    });
            }

            if (dispatcherQueue.HasThreadAccess)
            {
                RevealThermalPolicyDisclosure();
            }
            else
            {
                dispatcherQueue.TryEnqueue(RevealThermalPolicyDisclosure);
            }
        }

        if (args.PropertyName is nameof(MainViewModel.LiveReadingsRefreshCadence)
            or nameof(MainViewModel.TrayHoverLabelMode)
            or nameof(MainViewModel.EnabledDashboardTelemetryItems)
            or nameof(MainViewModel.TrayHoverLabelPreferences))
        {
            QueuePreferenceSave();
            if (args.PropertyName is nameof(MainViewModel.LiveReadingsRefreshCadence)
                or nameof(MainViewModel.EnabledDashboardTelemetryItems)
                or nameof(MainViewModel.TrayHoverLabelPreferences))
            {
                WakeActiveObservationLoop();
            }
        }

        if (args.PropertyName == nameof(MainViewModel.SupportsRz090529KeyColorEditor))
        {
            RefreshKeyboardKeyColorsGrid();
        }

        if (args.PropertyName is nameof(MainViewModel.LightingDraft)
            or nameof(MainViewModel.IsLightingApplyPending)
            or nameof(MainViewModel.LightingPowerPolicyDraft)
            or nameof(MainViewModel.HasUnsavedLightingPowerPolicy)
            or nameof(MainViewModel.CanControlLighting))
        {
            if (args.PropertyName is nameof(MainViewModel.LightingDraft)
                or nameof(MainViewModel.CanControlLighting))
            {
                RefreshKeyboardKeyColorsGrid();
            }
            ScheduleLightingCommit();
        }

        if ((args.PropertyName == nameof(MainViewModel.IsLightingVisible)
                && !ViewModel.IsLightingVisible
                && LightingPage.Visibility == Visibility.Visible)
            || (args.PropertyName == nameof(MainViewModel.DetectedFirmware)
                && ThxAudioNavigationVisibility == Visibility.Collapsed
                && ThxAudioPage.Visibility == Visibility.Visible))
        {
            void ReturnToDashboard() => MainNavigation.SelectedItem = HomeNavigationItem;
            if (dispatcherQueue.HasThreadAccess)
            {
                ReturnToDashboard();
            }
            else
            {
                dispatcherQueue.TryEnqueue(ReturnToDashboard);
            }
        }

        ObserveNotificationState(args.PropertyName);
    }

    private void ApplyThemeAndQueueSave(ThemePreference selectedTheme)
    {
        if (Volatile.Read(ref disposed) != 0)
        {
            return;
        }

        try
        {
            ApplyTheme(selectedTheme);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "ApplyRuntimeTheme",
                exception);
            return;
        }

        QueuePreferenceSave();
    }

    private void ApplyTheme(ThemePreference selectedTheme)
    {
        ThemeManager.Apply(Root, selectedTheme);
        ApplyCaptionTheme();
    }

    private void OnRootActualThemeChanged(FrameworkElement sender, object args)
    {
        if (Volatile.Read(ref disposed) == 0)
        {
            ApplyCaptionTheme();
        }
    }

    private void ApplyCaptionTheme()
    {
        if (!hostAttached || !AppWindowTitleBar.IsCustomizationSupported())
        {
            return;
        }

        AppWindow.TitleBar.PreferredTheme =
            // Native captions must follow the rendered XAML/Mica theme, including
            // Follow Windows, rather than independently resolving the app mode.
            Root.ActualTheme switch
            {
                ElementTheme.Default => TitleBarTheme.UseDefaultAppMode,
                ElementTheme.Light => TitleBarTheme.Light,
                ElementTheme.Dark => TitleBarTheme.Dark,
                _ => throw new InvalidOperationException("Unexpected resolved window theme."),
            };
    }

    private void ApplyAccentColorAndQueueSave()
    {
        if (Volatile.Read(ref disposed) != 0)
        {
            return;
        }

        accentColorManager.Apply(accentColorMode, customAccentColor);
        NotifyAccentColorPropertiesChanged();
        if (!changingAccentColor)
        {
            QueuePreferenceSave();
        }
    }

    private void OnAccentColorChanged(object? sender, EventArgs args) =>
        NotifyAccentColorPropertiesChanged();

    private void NotifyAccentColorPropertiesChanged()
    {
        OnPropertyChanged(nameof(AccentColorSummary));
        OnPropertyChanged(nameof(AccentColorPreviewBrush));
        OnPropertyChanged(nameof(CustomAccentColorVisibility));
    }

    private void OnPropertyChanged(string propertyName) =>
        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(propertyName));

    private void QueuePreferenceSave()
    {
        try
        {
            preferenceSaveQueue.Enqueue(new UiPreferences(
                Theme: ViewModel.Theme,
                LiveReadingsEnabled: ViewModel.LiveReadingsEnabled,
                TrayHoverLabelMode: ViewModel.TrayHoverLabelMode,
                LiveReadingsRefreshCadence: ViewModel.LiveReadingsRefreshCadence,
                StartMinimized: StartMinimized,
                DashboardTelemetryItems: ViewModel.EnabledDashboardTelemetryItems,
                TrayHoverLabelItems: ViewModel.TrayHoverLabelPreferences,
                DashboardCards: DashboardCards
                    .Select(option => new DashboardCardPreference(
                        option.Kind,
                        option.IsPinned))
                    .ToArray(),
                PrimaryNavigationItems: PrimaryNavigationItems
                    .Select(option => option.Kind)
                    .ToArray(),
                AccentColorMode: accentColorMode,
                CustomAccentColor: customAccentColor,
                SpecialKeyBindings: SpecialKeyBindings
                    .Select(binding => binding.ToPreference())
                    .ToArray(),
                CardOrders: SnapshotCardOrders(),
                PageLayouts: pageSections
                    .OrderBy(pair => pair.Key)
                    .Select(pair => new PageLayoutPreference(
                        pair.Key,
                        pair.Value
                            .Select(section => new PageSectionPreference(
                                section.Kind,
                                section.IsVisible))
                            .ToArray()))
                    .ToArray(),
                UpdateChannel: UpdateViewModel.Channel,
                UpdateCheckInterval: UpdateViewModel.Interval,
                UpdateCheckPromptShown: !UpdateViewModel.NeedsConsentPrompt,
                LastSuccessfulUpdateCheckAt: UpdateViewModel.LastSuccessfulCheckAt,
                UpdateCheckRetryAfter: UpdateViewModel.RetryAfter,
                UpdateCheckEntityTag: UpdateViewModel.EntityTag,
                LastKnownReleaseTag: UpdateViewModel.CachedReleaseTag,
                LastKnownReleaseUrl: UpdateViewModel.CachedReleaseUrl,
                FirmwareUpdateCheckInterval: FirmwareUpdateViewModel.Interval,
                LastSuccessfulFirmwareUpdateCheckAt:
                    FirmwareUpdateViewModel.LastSuccessfulCheckAt,
                FirmwareUpdateCheckRetryAfter: FirmwareUpdateViewModel.RetryAfter,
                LastKnownFirmwareModelNumber: FirmwareUpdateViewModel.CachedModelNumber,
                LastKnownPublishedBiosVersion: FirmwareUpdateViewModel.CachedBiosVersion,
                LastKnownPublishedEcVersion: FirmwareUpdateViewModel.CachedEcVersion,
                LastKnownPublishedMcuVersion: FirmwareUpdateViewModel.CachedMcuVersion,
                LastKnownPublishedVbiosVersion: FirmwareUpdateViewModel.CachedVbiosVersion,
                LastKnownPublishedVbiosGpuName: FirmwareUpdateViewModel.CachedVbiosGpuName,
                LastKnownPublishedThunderboltVersion:
                    FirmwareUpdateViewModel.CachedThunderboltVersion,
                LastKnownPublishedTouchpadVersion:
                    FirmwareUpdateViewModel.CachedTouchpadVersion,
                LastKnownPublishedBiosStatus: FirmwareUpdateViewModel.CachedBiosStatus,
                LastKnownPublishedEcStatus: FirmwareUpdateViewModel.CachedEcStatus,
                LastKnownPublishedMcuStatus: FirmwareUpdateViewModel.CachedMcuStatus,
                LastKnownPublishedVbiosStatus: FirmwareUpdateViewModel.CachedVbiosStatus,
                LastKnownPublishedThunderboltStatus:
                    FirmwareUpdateViewModel.CachedThunderboltStatus,
                LastKnownPublishedTouchpadStatus:
                    FirmwareUpdateViewModel.CachedTouchpadStatus,
                Notifications: notificationPreferences,
                LastNotifiedReleaseTag: notificationCoordinator.LastNotifiedReleaseTag,
                LastNotifiedFirmwareSignature: notificationCoordinator.LastNotifiedFirmwareSignature,
                TrayDashboard: trayDashboardPreference,
                Language: ViewModel.LanguagePreference,
                SnapTapEnabled: snapTapEnabled,
                SnapTapBackend: snapTapBackend,
                FunctionRowBackend: functionRowBackend,
                ThxAudioIntegrationEnabled: ThxViewModel.IsEnabled,
                TelemetryChartMetrics: TelemetryPlot.MetricPreferences,
                TelemetryEnabled: ViewModel.TelemetryEnabled));
        }
        catch (ObjectDisposedException)
        {
            // Shutdown won the race; no preference work remains valid.
        }
        catch (InvalidOperationException exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "QueuePreferenceSave",
                exception);
        }
    }

    private void PlaceInitialWindow()
    {
        if (initialPlacementAttempted)
        {
            return;
        }

        initialPlacementAttempted = true;
        try
        {
            nint hwnd = WindowNative.GetWindowHandle(HostWindow);
            uint nativeDpi = GetDpiForWindow(hwnd);
            if (nativeDpi == 0)
            {
                throw new InvalidOperationException("Windows returned zero DPI for the tray window.");
            }

            int dpi = checked((int)nativeDpi);
            DisplayArea displayArea = DisplayArea.GetFromWindowId(
                AppWindow.Id,
                DisplayAreaFallback.Primary);
            RectInt32 workArea = displayArea.WorkArea;
            PixelRect placement = WindowPlacementPolicy.Center(
                InitialWidthDip,
                InitialHeightDip,
                dpi,
                new PixelRect(
                    workArea.X,
                    workArea.Y,
                    workArea.Width,
                    workArea.Height));
            var rect = new RectInt32(
                placement.X,
                placement.Y,
                placement.Width,
                placement.Height);
            AppWindow.MoveAndResize(rect, displayArea);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "PlaceInitialWindow",
                exception);
        }
    }

    private void DetachCloseHandler()
    {
        WindowsWindowCloseHandler? previous = closeHandler;
        closeHandler = null;
        previous?.Dispose();
    }

    private bool TryHideOnClose()
    {
        bool exitRequested = Microsoft.UI.Xaml.Application.Current is App app && app.ExitRequested;
        if (WindowLifecyclePolicy.Decide(exitRequested) == WindowCloseDecision.Hide)
        {
            EndTrayDashboardCustomization(showSettingsOverview: true);
            StartHiddenObservation();
            AppWindow.Hide();
            return true;
        }
        return false;
    }

    private async void OnStartAtSignInToggled(object sender, RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => HandleStartAtSignInToggledAsync(sender),
            nameof(OnStartAtSignInToggled));

    private async Task HandleStartAtSignInToggledAsync(object sender)
    {
        if (sender is not ToggleSwitch toggle
            || Volatile.Read(ref disposed) != 0
            || toggle.IsOn == ViewModel.StartAtSignIn)
        {
            return;
        }

        bool requested = toggle.IsOn;
        if (ViewModel.SetStartAtSignInCommand is not AsyncRelayCommand command
            || !command.CanExecute(requested))
        {
            toggle.IsOn = ViewModel.StartAtSignIn;
            return;
        }

        toggle.IsEnabled = false;
        try
        {
            await command.ExecuteAsync(requested);
        }
        finally
        {
            toggle.IsOn = ViewModel.StartAtSignIn;
            toggle.IsEnabled = true;
        }
    }

    private void OnStartMinimizedToggled(object sender, RoutedEventArgs args)
    {
        if (sender is not ToggleSwitch toggle
            || Volatile.Read(ref disposed) != 0
            || toggle.IsOn == StartMinimized)
        {
            return;
        }

        StartMinimized = toggle.IsOn;
        QueuePreferenceSave();
    }

    private void OnUpdatePreferencesChanged(object? sender, EventArgs args) =>
        QueuePreferenceSave();

    private void OnFirmwareUpdatePreferencesChanged(object? sender, EventArgs args) =>
        QueuePreferenceSave();

    private void OnAppUpdateAvailable(
        object? sender,
        AppUpdateAvailableEventArgs args)
    {
        if (notificationCoordinator.OnAppUpdateAvailable(args, notificationPreferences))
        {
            QueuePreferenceSave();
        }
    }

    private void OnFirmwareUpdateAvailable(
        object? sender,
        FirmwareUpdateAvailableEventArgs args)
    {
        if (notificationCoordinator.OnFirmwareUpdateAvailable(args, notificationPreferences))
        {
            QueuePreferenceSave();
        }
    }

    private void ApplyNotificationPreferences(NotificationPreferences preferences)
    {
        changingNotificationPreferences = true;
        try
        {
            notificationPreferences = preferences;
            NotifyNotificationPreferencePropertiesChanged();
        }
        finally
        {
            changingNotificationPreferences = false;
        }
    }

    private void SetNotificationPreference(
        NotificationCategory category,
        bool enabled)
    {
        NotificationPreferences updated = notificationPreferences.WithEnabled(
            category,
            enabled);
        if (updated == notificationPreferences)
        {
            return;
        }

        notificationPreferences = updated;
        NotifyNotificationPreferencePropertiesChanged();
        if (!changingNotificationPreferences)
        {
            QueuePreferenceSave();
        }
    }

    private void NotifyNotificationPreferencePropertiesChanged()
    {
        OnPropertyChanged(nameof(PerformanceNotificationsEnabled));
        OnPropertyChanged(nameof(ProfileAndPowerSourceNotificationsEnabled));
        OnPropertyChanged(nameof(ExternalPowerDischargeNotificationsEnabled));
        OnPropertyChanged(nameof(AppUpdateNotificationsEnabled));
        OnPropertyChanged(nameof(FirmwareUpdateNotificationsEnabled));
        OnPropertyChanged(nameof(ControllerAdvisoryNotificationsEnabled));
        OnPropertyChanged(nameof(OperationFailureNotificationsEnabled));
    }

    private WindowNotificationObservation CaptureNotificationObservation() => new(
        ViewModel.ActivePowerSource,
        ViewModel.HasControllerAdvisory ? ViewModel.ControllerAdvisoryText : string.Empty,
        ViewModel.TroubleshootingRecentErrorStatus,
        ViewModel.ExternalPowerDischargeEpisode);

    private void PrimeNotificationObservation() =>
        notificationCoordinator.Prime(CaptureNotificationObservation());

    private void ObserveNotificationState(string? propertyName)
    {
        if (notificationCoordinator.ObservationReady
            && propertyName is nameof(MainViewModel.ActivePowerSource)
                or nameof(MainViewModel.ExternalPowerDischargeEpisode)
                or nameof(MainViewModel.ControllerAdvisoryText)
                or nameof(MainViewModel.TroubleshootingRecentErrorStatus))
        {
            notificationCoordinator.Observe(
                propertyName,
                CaptureNotificationObservation(),
                notificationPreferences);
        }
    }

    private async Task ShowUpdateCheckConsentIfNeededAsync()
    {
        if (!UpdateViewModel.NeedsConsentPrompt || Volatile.Read(ref disposed) != 0)
        {
            return;
        }

        var dialog = new ContentDialog
        {
            XamlRoot = Root.XamlRoot,
            Title = LocalizedResources.Get(
                "MainWindow_UpdateConsent_Title",
                "Check for OpenBlade updates?"),
            Content = LocalizedResources.Get(
                "MainWindow_UpdateConsent_Content",
                "OpenBlade can check GitHub for a new release once per day when the tray starts. The check sends no hardware state, profiles, settings, or diagnostics. You can change this later in Settings."),
            PrimaryButtonText = LocalizedResources.Get(
                "MainWindow_UpdateConsent_PrimaryButton",
                "Use daily checks"),
            CloseButtonText = LocalizedResources.Get(
                "MainWindow_UpdateConsent_CloseButton",
                "Manual only"),
            DefaultButton = ContentDialogButton.Primary,
        };

        ContentDialogResult? result = await ShowContentDialogAsync(dialog);
        if (result is null)
        {
            return;
        }

        UpdateViewModel.RecordConsent(result == ContentDialogResult.Primary
            ? UpdateCheckInterval.Daily
            : UpdateCheckInterval.ManualOnly);
    }

    private async void OnExternalLightingOverridePolicyToggled(
        object sender,
        RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => HandleExternalLightingOverridePolicyToggledAsync(sender),
            nameof(OnExternalLightingOverridePolicyToggled));

    private async Task HandleExternalLightingOverridePolicyToggledAsync(object sender)
    {
        if (changingExternalLightingPolicy
            || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle
            || toggle.IsOn == ViewModel.AlwaysOverrideExternalLightingChanges)
        {
            return;
        }

        changingExternalLightingPolicy = true;
        toggle.IsEnabled = false;
        try
        {
            await ViewModel.SetExternalLightingOverridePolicyAsync(
                toggle.IsOn,
                CancellationToken.None);
        }
        finally
        {
            toggle.IsOn = ViewModel.AlwaysOverrideExternalLightingChanges;
            toggle.IsEnabled = true;
            changingExternalLightingPolicy = false;
        }
    }

    private async void OnThermalControlPolicyChanged(
        object sender,
        ResponsiveChoiceSelectionChangedEventArgs args) =>
        await RunHandlerAsync(
            () => HandleThermalControlPolicyChangedAsync(sender),
            nameof(OnThermalControlPolicyChanged));

    private async Task HandleThermalControlPolicyChangedAsync(object sender)
    {
        if (changingThermalControlPolicy
            || Volatile.Read(ref disposed) != 0
            || sender is not ResponsiveChoiceSelector selector
            || selector.SelectedItem is not ThermalControlPolicyOption requested
            || requested.Policy == ViewModel.SelectedThermalControlPolicyOption.Policy)
        {
            return;
        }

        if (ViewModel.SetThermalControlPolicyCommand is not AsyncRelayCommand command
            || !command.CanExecute(requested))
        {
            selector.SelectedItem = ViewModel.SelectedThermalControlPolicyOption;
            return;
        }

        changingThermalControlPolicy = true;
        selector.IsEnabled = false;
        try
        {
            await command.ExecuteAsync(requested);
        }
        finally
        {
            selector.SelectedItem = ViewModel.SelectedThermalControlPolicyOption;
            selector.IsEnabled = ViewModel.CanChangeThermalControlPolicy;
            changingThermalControlPolicy = false;
        }
    }

    private async void OnLightingRefreshRateToggled(
        object sender,
        RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => HandleLightingRefreshRateToggledAsync(sender),
            nameof(OnLightingRefreshRateToggled));

    private async Task HandleLightingRefreshRateToggledAsync(object sender)
    {
        if (changingLightingRefreshRate
            || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle
            || !ViewModel.CanSetLightingRefreshRate
            || toggle.IsOn == ViewModel.IsSixtyHzLightingEnabled)
        {
            return;
        }

        changingLightingRefreshRate = true;
        toggle.IsEnabled = false;
        try
        {
            await ViewModel.SetLightingRefreshRateAsync(
                toggle.IsOn
                    ? LightingRefreshRate.SixtyHz
                    : LightingRefreshRate.ThirtyHz,
                CancellationToken.None);
        }
        finally
        {
            toggle.IsOn = ViewModel.IsSixtyHzLightingEnabled;
            toggle.IsEnabled = ViewModel.CanSetLightingRefreshRate;
            changingLightingRefreshRate = false;
        }
    }

    private async void OnFirmwareCompatibilityOverrideToggled(
        object sender,
        RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => HandleFirmwareCompatibilityOverrideToggledAsync(sender),
            nameof(OnFirmwareCompatibilityOverrideToggled));

    private async Task HandleFirmwareCompatibilityOverrideToggledAsync(object sender)
    {
        if (changingFirmwareCompatibilityOverride
            || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle
            || toggle.IsOn == ViewModel.AllowUntestedFirmware)
        {
            return;
        }

        changingFirmwareCompatibilityOverride = true;
        toggle.IsEnabled = false;
        try
        {
            await ViewModel.SetFirmwareCompatibilityOverrideAsync(
                toggle.IsOn,
                CancellationToken.None);
        }
        finally
        {
            toggle.IsOn = ViewModel.AllowUntestedFirmware;
            toggle.IsEnabled = true;
            changingFirmwareCompatibilityOverride = false;
        }
    }

    private async void OnReapplyChangedSettingsClick(
        object sender,
        RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => ViewModel.ReapplyChangedSettingsAsync(CancellationToken.None),
            nameof(OnReapplyChangedSettingsClick));

    private async void OnCheckCurrentStateClick(
        object sender,
        RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => ViewModel.CheckCurrentStateAsync(CancellationToken.None),
            nameof(OnCheckCurrentStateClick));

    private async void OnRecoverHyperBoostRestoreClick(
        object sender,
        RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => ViewModel.RecoverHyperBoostRestoreAsync(CancellationToken.None),
            nameof(OnRecoverHyperBoostRestoreClick));

    private async void OnWindowsDynamicLightingToggled(
        object sender,
        RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => HandleWindowsDynamicLightingToggledAsync(sender),
            nameof(OnWindowsDynamicLightingToggled));

    private async Task HandleWindowsDynamicLightingToggledAsync(object sender)
    {
        if (changingWindowsDynamicLighting
            || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle
            || toggle.IsOn == ViewModel.UseWindowsDynamicLighting)
        {
            return;
        }

        changingWindowsDynamicLighting = true;
        toggle.IsEnabled = false;
        try
        {
            await ViewModel.SetKeyboardLightingControlModeAsync(
                toggle.IsOn
                    ? KeyboardLightingControlMode.WindowsDynamicLighting
                    : KeyboardLightingControlMode.OpenBlade,
                CancellationToken.None);
        }
        finally
        {
            toggle.IsOn = ViewModel.UseWindowsDynamicLighting;
            toggle.IsEnabled = true;
            changingWindowsDynamicLighting = false;
        }
    }

    private async void OnGamingModeToggled(object sender, RoutedEventArgs args)
    {
        if (changingGamingMode
            || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle
            || toggle.IsOn == ViewModel.GamingModeToggleIsOn)
        {
            return;
        }

        changingGamingMode = true;
        try
        {
            await ApplyLaptopBehaviorToggleAsync(
                toggle,
                toggle.IsOn
                    ? ViewModel.GamingModeOnAction
                    : ViewModel.GamingModeOffAction,
                () => ViewModel.GamingModeToggleIsOn,
                "Gaming Mode");
        }
        finally
        {
            changingGamingMode = false;
        }
    }

    private async void OnStartupAnimationToggled(object sender, RoutedEventArgs args)
    {
        if (changingStartupAnimation
            || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle
            || toggle.IsOn == ViewModel.StartupAnimationToggleIsOn)
        {
            return;
        }

        changingStartupAnimation = true;
        try
        {
            await ApplyLaptopBehaviorToggleAsync(
                toggle,
                toggle.IsOn
                    ? ViewModel.StartupAnimationOnAction
                    : ViewModel.StartupAnimationOffAction,
                () => ViewModel.StartupAnimationToggleIsOn,
                "startup animation");
        }
        finally
        {
            changingStartupAnimation = false;
        }
    }

    private async Task ApplyLaptopBehaviorToggleAsync(
        ToggleSwitch toggle,
        ApplyOneShotLaptopControl action,
        Func<bool> currentState,
        string label)
    {
        if (ViewModel.ApplyOneShotLaptopControlCommand is not AsyncRelayCommand command
            || !command.CanExecute(action))
        {
            toggle.IsOn = currentState();
            return;
        }

        try
        {
            await command.ExecuteAsync(action);
            await ViewModel.ObserveStateAsync(CancellationToken.None);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "ApplyToggleChange",
                exception,
                label);
        }
        finally
        {
            toggle.IsOn = currentState();
        }
    }

    private async void OnDashboardPerformanceChanged(
        object sender,
        ResponsiveChoiceSelectionChangedEventArgs args)
    {
        if (changingPerformanceSelection
            || Volatile.Read(ref disposed) != 0
            || sender is not ResponsiveChoiceSelector selector
            || args.SelectedItem is not LaptopPerformanceOption selected
            || selected == ViewModel.SelectedLaptopPerformanceOption)
        {
            return;
        }

        changingPerformanceSelection = true;
        if (!ViewModel.CanSelectLaptopPerformance)
        {
            selector.RestoreAuthoritativeSelection();
            changingPerformanceSelection = false;
            return;
        }

        try
        {
            await ViewModel.SetLaptopPerformanceOptionAsync(
                selected,
                CancellationToken.None);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "SelectPerformanceMode",
                exception);
        }
        finally
        {
            selector.RestoreAuthoritativeSelection();
            changingPerformanceSelection = false;
        }
    }

    private void OnWindowsPowerModeChanged(
        object sender,
        ResponsiveChoiceSelectionChangedEventArgs args)
    {
        if (changingWindowsPowerModeSelection
            || Volatile.Read(ref disposed) != 0
            || sender is not ResponsiveChoiceSelector selector
            || args.SelectedItem is not WindowsPowerModeOption selected
            || selected == ViewModel.SelectedWindowsPowerModeOption)
        {
            return;
        }

        windowsPowerModeSelector = selector;
        changingWindowsPowerModeSelection = true;
        try
        {
            ViewModel.StageWindowsPowerMode(selected.Value);
            selector.RestoreAuthoritativeSelection();
        }
        finally
        {
            changingWindowsPowerModeSelection = false;
        }
    }

    private void OnWindowsPowerModeSelectorLoaded(object sender, RoutedEventArgs args)
    {
        if (sender is ResponsiveChoiceSelector selector)
        {
            windowsPowerModeSelector = selector;
            SynchronizeWindowsPowerModeSelection();
        }
    }

    private void SynchronizeWindowsPowerModeSelection()
    {
        if (Volatile.Read(ref disposed) == 0
            && windowsPowerModeSelector is { } selector)
        {
            selector.RestoreAuthoritativeSelection();
        }
    }

    private async void OnFunctionKeyPrimaryChanged(
        object sender,
        ResponsiveChoiceSelectionChangedEventArgs args)
    {
        if (changingFunctionKeySelection
            || Volatile.Read(ref disposed) != 0
            || sender is not ResponsiveChoiceSelector selector
            || args.SelectedItem is not FunctionKeyPrimaryOption selected
            || selected.Value == ViewModel.FunctionKeyPrimary)
        {
            return;
        }

        changingFunctionKeySelection = true;
        if (ViewModel.ApplyOneShotLaptopControlCommand is not AsyncRelayCommand command
            || !command.CanExecute(selected.Action))
        {
            selector.SelectedItem = ViewModel.SelectedFunctionKeyPrimaryOption;
            changingFunctionKeySelection = false;
            return;
        }

        try
        {
            await command.ExecuteAsync(selected.Action);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "SelectFunctionKeyBehavior",
                exception);
        }
        finally
        {
            selector.SelectedItem = ViewModel.SelectedFunctionKeyPrimaryOption;
            changingFunctionKeySelection = false;
        }
    }

    private async void OnDashboardCustomCpuChanged(
        object sender,
        ResponsiveChoiceSelectionChangedEventArgs args)
    {
        if (changingCustomPerformanceSelection
            || Volatile.Read(ref disposed) != 0
            || sender is not ResponsiveChoiceSelector selector
            || args.SelectedItem is not CustomPerformanceLevel selected
            || selected == ViewModel.ShownCustomCpuLevel)
        {
            return;
        }

        await ApplyCustomPerformanceChangeAsync(
            new CustomPerformanceSettings(selected, ViewModel.SelectedCustomGpuLevel)
            { MaximumFans = ViewModel.SelectedCustomMaximumFans },
            selector);
    }

    private async void OnDashboardCustomGpuChanged(
        object sender,
        ResponsiveChoiceSelectionChangedEventArgs args)
    {
        if (changingCustomPerformanceSelection
            || Volatile.Read(ref disposed) != 0
            || sender is not ResponsiveChoiceSelector selector
            || args.SelectedItem is not CustomPerformanceLevel selected
            || selected == ViewModel.ShownCustomGpuLevel)
        {
            return;
        }

        await ApplyCustomPerformanceChangeAsync(
            new CustomPerformanceSettings(ViewModel.SelectedCustomCpuLevel, selected)
            { MaximumFans = ViewModel.SelectedCustomMaximumFans },
            selector);
    }

    private async void OnCustomMaximumFansToggled(object sender, RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => HandleCustomMaximumFansToggledAsync(sender),
            nameof(OnCustomMaximumFansToggled));

    private async Task HandleCustomMaximumFansToggledAsync(object sender)
    {
        if (changingCustomPerformanceSelection
            || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle
            || toggle.IsOn == ViewModel.SelectedCustomMaximumFans)
        {
            return;
        }
        changingCustomPerformanceSelection = true;
        try
        {
            if (ViewModel.IsCustomMaximumFansVisible && ViewModel.CanEditPerformance)
            {
                await ViewModel.SetCustomMaximumFansAsync(toggle.IsOn, CancellationToken.None);
            }
        }
        finally
        {
            toggle.IsOn = ViewModel.SelectedCustomMaximumFans;
            changingCustomPerformanceSelection = false;
        }
    }

    private async void OnGpuClockTuningToggled(object sender, RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => HandleGpuClockTuningToggledAsync(sender),
            nameof(OnGpuClockTuningToggled));

    private async void OnCloseGpuAppsClick(object sender, RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => HandleCloseGpuAppsAsync(sender),
            nameof(OnCloseGpuAppsClick));

    private async Task HandleCloseGpuAppsAsync(object sender)
    {
        if (Volatile.Read(ref disposed) != 0
            || sender is not Microsoft.UI.Xaml.Controls.Button button)
        {
            return;
        }

        bool started = false;
        try
        {
            _ = await gpuAppCleanupCoordinator.RunAsync(
                ShowGpuAppSelectionDialogAsync,
                ShowGpuAppForceConfirmationAsync,
                PresentGpuAppCleanupOutcomeAsync,
                started: () =>
                {
                    started = true;
                    button.SetValue(
                        Microsoft.UI.Xaml.Controls.Control.IsEnabledProperty,
                        false);
                    gpuAppObservationLoop.Stop();
                });
        }
        finally
        {
            if (started && Volatile.Read(ref disposed) == 0)
            {
                button.SetValue(Microsoft.UI.Xaml.Controls.Control.IsEnabledProperty, true);
                UpdateGpuAppObservationState();
            }
        }
    }

    private async Task ObserveGpuAppActivityAsync(CancellationToken cancellationToken)
    {
        await gpuAppCleanupCoordinator.ObserveAsync(cancellationToken).ConfigureAwait(false);
    }

    private async Task<IReadOnlyList<SessionGpuApp>> ShowGpuAppSelectionDialogAsync(
        IReadOnlyList<SessionGpuApp> eligible,
        IReadOnlyList<SessionGpuApp> blocked,
        CancellationToken cancellationToken)
    {
        SessionGpuApp[] snapshot = eligible.ToArray();
        var choices = new List<(
            SessionGpuApp App,
            Microsoft.UI.Xaml.Controls.CheckBox CheckBox)>(snapshot.Length);
        var content = new StackPanel
        {
            Spacing = 8,
            MaxWidth = 560,
        };
        content.Children.Add(new TextBlock
        {
            Text = LocalizedResources.Get(
                "MainWindow_GpuApps_CloseConfirmationIntro",
                "OpenBlade will ask these apps to close. Save your work first.\n\n"),
            TextWrapping = TextWrapping.Wrap,
        });
        var confirmation = new ContentDialog
        {
            XamlRoot = Root.XamlRoot,
            Title = LocalizedResources.Get(
                "MainWindow_GpuApps_CloseConfirmationTitle",
                "Close apps using the NVIDIA GPU?"),
            PrimaryButtonText = LocalizedResources.Get("MainWindow_GpuApps_CloseButton", "Close apps"),
            CloseButtonText = LocalizedResources.Get("Common_Cancel", "Cancel"),
            DefaultButton = ContentDialogButton.Close,
            IsPrimaryButtonEnabled = false,
        };

        void UpdateSelectionState(object sender, RoutedEventArgs args) =>
            confirmation.IsPrimaryButtonEnabled = choices.Any(
                choice => choice.CheckBox.IsChecked == true);

        foreach (SessionGpuApp app in snapshot)
        {
            var checkBox = new Microsoft.UI.Xaml.Controls.CheckBox
            {
                Content = LocalizedResources.Format(
                    "MainWindow_GpuApps_AppItem",
                    "- {0} (PID {1})",
                    app.Name,
                    app.ProcessId),
                IsChecked = false,
            };
            checkBox.Checked += UpdateSelectionState;
            checkBox.Unchecked += UpdateSelectionState;
            choices.Add((app, checkBox));
            content.Children.Add(checkBox);
        }

        if (blocked.Count > 0)
        {
            content.Children.Add(CreateGpuAppsDialogContent(
                FormatProtectedGpuApps(blocked)));
        }

        confirmation.Content = new ScrollViewer
        {
            Content = content,
            MaxHeight = 480,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
        };
        ContentDialogResult? result = await ShowContentDialogAsync(confirmation);
        cancellationToken.ThrowIfCancellationRequested();
        return result == ContentDialogResult.Primary
            ? choices
                .Where(choice => choice.CheckBox.IsChecked == true)
                .Select(choice => choice.App)
                .ToArray()
            : [];
    }

    private async Task<bool> ShowGpuAppForceConfirmationAsync(
        SessionGpuApp app,
        CancellationToken cancellationToken)
    {
        var confirmation = new ContentDialog
        {
            XamlRoot = Root.XamlRoot,
            Title = LocalizedResources.Get(
                "MainWindow_GpuApps_ForceConfirmationTitle",
                "Force close remaining apps?"),
            Content = CreateGpuAppsDialogContent(
                LocalizedResources.Get(
                    "MainWindow_GpuApps_ForceConfirmationIntro",
                    "These apps did not close. Force closing can discard unsaved work.\n\n")
                + FormatGpuApps((SessionGpuApp[])[app], includeBlockReason: false)),
            PrimaryButtonText = LocalizedResources.Get(
                "MainWindow_GpuApps_ForceButton",
                "Force close"),
            CloseButtonText = LocalizedResources.Get(
                "MainWindow_GpuApps_KeepRunningButton",
                "Keep running"),
            DefaultButton = ContentDialogButton.Close,
        };
        ContentDialogResult? result = await ShowContentDialogAsync(confirmation);
        cancellationToken.ThrowIfCancellationRequested();
        return result == ContentDialogResult.Primary;
    }

    private Task PresentGpuAppCleanupOutcomeAsync(GpuAppCleanupOutcome outcome) =>
        outcome.Kind switch
        {
            GpuAppCleanupOutcomeKind.CountersUnavailable => ShowGpuAppsMessageAsync(
                LocalizedResources.Get(
                    "MainWindow_GpuApps_UnavailableTitle",
                    "GPU activity unavailable"),
                LocalizedResources.Get(
                    "MainWindow_GpuApps_CountersUnavailable",
                    "Windows GPU activity counters are unavailable.")),
            GpuAppCleanupOutcomeKind.PartialList => ShowGpuAppsMessageAsync(
                LocalizedResources.Get(
                    "MainWindow_GpuApps_ListTruncatedTitle",
                    "Too many GPU apps to verify"),
                LocalizedResources.Format(
                    "MainWindow_GpuApps_ListTruncatedWarning",
                    "More than {0} apps are using the NVIDIA GPU. Close apps manually, then scan again.",
                    SessionGpuIpc.MaximumApps)),
            GpuAppCleanupOutcomeKind.NothingToClose => ShowGpuAppsMessageAsync(
                LocalizedResources.Get(
                    "MainWindow_GpuApps_NoneToCloseTitle",
                    "No GPU apps to close"),
                outcome.BlockedApps.Count == 0
                    ? LocalizedResources.Get(
                        "MainWindow_GpuApps_NoneUsingGpu",
                        "No current-user apps are holding an NVIDIA GPU engine.")
                    : FormatProtectedGpuApps(outcome.BlockedApps)),
            GpuAppCleanupOutcomeKind.GracefulCloseRequestFailed =>
                ShowGpuAppsMessageAsync(
                    LocalizedResources.Get(
                        "MainWindow_GpuApps_UnavailableTitle",
                        "GPU activity unavailable"),
                    LocalizedResources.Get(
                        "MainWindow_GpuApps_CloseRequestFailed",
                        "The Session Agent could not ask the selected apps to close.")),
            GpuAppCleanupOutcomeKind.GracefulVerificationUnavailable =>
                ShowGpuAppsMessageAsync(
                    LocalizedResources.Get(
                        "MainWindow_GpuApps_UnavailableTitle",
                        "GPU activity unavailable"),
                    LocalizedResources.Get(
                        "MainWindow_GpuApps_AfterCloseUnavailable",
                        "GPU activity could not be checked after closing apps.")),
            GpuAppCleanupOutcomeKind.GracefullyClosed =>
                PresentGracefullyClosedOutcomeAsync(outcome),
            GpuAppCleanupOutcomeKind.ForceVerificationUnavailable =>
                ShowGpuAppsMessageAsync(
                    LocalizedResources.Get(
                        "MainWindow_GpuApps_UnavailableTitle",
                        "GPU activity unavailable"),
                    LocalizedResources.Get(
                        "MainWindow_GpuApps_AfterForceUnavailable",
                        "GPU activity could not be checked after force closing apps.")),
            GpuAppCleanupOutcomeKind.ForceCompleted =>
                PresentForceCompletedOutcomeAsync(outcome),
            GpuAppCleanupOutcomeKind.SessionAgentFailure => ShowGpuAppsMessageAsync(
                LocalizedResources.Get(
                    "MainWindow_GpuApps_UnavailableTitle",
                    "GPU activity unavailable"),
                LocalizedResources.Get(
                    "MainWindow_GpuApps_SessionAgentFailure",
                    "The Session Agent could not complete the GPU app operation.")),
            _ => Task.CompletedTask,
        };

    private Task PresentGracefullyClosedOutcomeAsync(GpuAppCleanupOutcome outcome) =>
        outcome.OtherApps.Count == 0
            ? ShowGpuAppsMessageAsync(
                LocalizedResources.Get(
                    "MainWindow_GpuApps_ClosedTitle",
                    "GPU apps closed"),
                LocalizedResources.Get(
                    "MainWindow_GpuApps_ClosedBody",
                    "The selected apps released their NVIDIA GPU engines. The GPU may take a moment to return to sleep."))
            : ShowGpuAppsMessageAsync(
                LocalizedResources.Get(
                    "MainWindow_GpuApps_StillRunningTitle",
                    "GPU apps still running"),
                FormatRemainingGpuApps(outcome.OtherApps));

    private async Task PresentForceCompletedOutcomeAsync(GpuAppCleanupOutcome outcome)
    {
        string finalMessage = outcome.Survivors.Count > 0
            ? LocalizedResources.Get(
                "MainWindow_GpuApps_SurvivorsHeading",
                "Some apps could not be closed:\n\n")
                + FormatGpuApps(outcome.Survivors, includeBlockReason: false)
            : outcome.OtherApps.Count > 0
                ? FormatRemainingGpuApps(outcome.OtherApps)
                : LocalizedResources.Get(
                    "MainWindow_GpuApps_ForceClosedBody",
                    "The selected apps were force closed. The GPU may take a moment to return to sleep.");
        if (outcome.FailureProcessIds.Count > 0)
        {
            string[] failures = outcome.FailureProcessIds
                .Select(processId => LocalizedResources.Format(
                    "MainWindow_GpuApps_FailureItem",
                    "- PID {0}: OpenBlade could not close this app.",
                    processId))
                .ToArray();
            finalMessage += LocalizedResources.Format(
                "MainWindow_GpuApps_FailuresHeading",
                "\n\nReported failures:\n{0}",
                string.Join(Environment.NewLine, failures));
        }

        if (outcome.Survivors.Count > 0 && outcome.OtherApps.Count > 0)
        {
            finalMessage += "\n\n" + FormatRemainingGpuApps(outcome.OtherApps);
        }

        await ShowGpuAppsMessageAsync(
            outcome.Survivors.Count == 0 && outcome.OtherApps.Count == 0
                ? LocalizedResources.Get(
                    "MainWindow_GpuApps_ForceClosedTitle",
                    "GPU apps force closed")
                : LocalizedResources.Get(
                    "MainWindow_GpuApps_StillRunningTitle",
                    "GPU apps still running"),
            finalMessage);
    }

    private async Task ShowGpuAppsMessageAsync(string title, string message)
    {
        var dialog = new ContentDialog
        {
            XamlRoot = Root.XamlRoot,
            Title = title,
            Content = CreateGpuAppsDialogContent(message),
            CloseButtonText = LocalizedResources.Get("Common_Close", "Close"),
            DefaultButton = ContentDialogButton.Close,
        };
        _ = await ShowContentDialogAsync(dialog);
    }

    private static TextBlock CreateGpuAppsDialogContent(string message) => new()
    {
        Text = message,
        TextWrapping = TextWrapping.Wrap,
        IsTextSelectionEnabled = true,
        MaxWidth = 560,
    };

    private static string FormatGpuApps(
        IEnumerable<SessionGpuApp> apps,
        bool includeBlockReason) => string.Join(
            Environment.NewLine,
            apps.Select(app => includeBlockReason
                ? LocalizedResources.Format(
                    "MainWindow_GpuApps_AppItemWithReason",
                    "- {0} (PID {1}): {2}",
                    app.Name,
                    app.ProcessId,
                    LocalizedResources.Get(
                        "MainWindow_GpuApps_NotCloseableReason",
                        "OpenBlade cannot safely close this app."))
                : LocalizedResources.Format(
                    "MainWindow_GpuApps_AppItem",
                    "- {0} (PID {1})",
                    app.Name,
                    app.ProcessId)));

    private static string FormatRemainingGpuApps(IEnumerable<SessionGpuApp> apps)
    {
        SessionGpuApp[] snapshot = apps.ToArray();
        string[] sections =
        [
            snapshot.Any(app => app.CanClose)
                ? FormatOtherGpuApps(snapshot.Where(app => app.CanClose))
                : string.Empty,
            snapshot.Any(app => !app.CanClose)
                ? FormatProtectedGpuApps(snapshot.Where(app => !app.CanClose))
                : string.Empty,
        ];
        return string.Join(
            "\n\n",
            sections.Where(section => !string.IsNullOrWhiteSpace(section)));
    }

    private static string FormatOtherGpuApps(IEnumerable<SessionGpuApp> apps) =>
        LocalizedResources.Get(
            "MainWindow_GpuApps_OtherAppsHeading",
            "Other apps are still using the NVIDIA GPU, so it may remain awake:\n\n")
        + FormatGpuApps(apps, includeBlockReason: false);

    private static string FormatProtectedGpuApps(IEnumerable<SessionGpuApp> apps) =>
        LocalizedResources.Get(
            "MainWindow_GpuApps_NotCloseableHeading",
            "OpenBlade cannot safely close these apps:\n\n")
        + FormatGpuApps(apps, includeBlockReason: true);

    private async Task HandleGpuClockTuningToggledAsync(object sender)
    {
        if (changingGpuClockTuning
            || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle
            || toggle.IsOn == ViewModel.IsGpuClockTuningEnabled)
        {
            return;
        }

        changingGpuClockTuning = true;
        try
        {
            await ViewModel.SetGpuClockTuningEnabledAsync(
                toggle.IsOn,
                CancellationToken.None);
        }
        finally
        {
            toggle.IsOn = ViewModel.IsGpuClockTuningEnabled;
            changingGpuClockTuning = false;
        }
    }

    private async void OnBlockWindowsKeyInGamingModeToggled(
        object sender,
        RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => HandleBlockWindowsKeyInGamingModeToggledAsync(sender),
            nameof(OnBlockWindowsKeyInGamingModeToggled));

    private async Task HandleBlockWindowsKeyInGamingModeToggledAsync(object sender)
    {
        if (changingGamingModeKeyPolicy
            || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle
            || toggle.IsOn == ViewModel.BlockWindowsKeyInGamingMode)
        {
            return;
        }

        changingGamingModeKeyPolicy = true;
        try
        {
            await ViewModel.SetGamingModeKeyPolicyAsync(
                toggle.IsOn,
                ViewModel.BlockAltTabInGamingMode,
                CancellationToken.None);
        }
        finally
        {
            toggle.IsOn = ViewModel.BlockWindowsKeyInGamingMode;
            changingGamingModeKeyPolicy = false;
        }
    }

    private async void OnBlockAltTabInGamingModeToggled(
        object sender,
        RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => HandleBlockAltTabInGamingModeToggledAsync(sender),
            nameof(OnBlockAltTabInGamingModeToggled));

    private async Task HandleBlockAltTabInGamingModeToggledAsync(object sender)
    {
        if (changingGamingModeKeyPolicy
            || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle
            || toggle.IsOn == ViewModel.BlockAltTabInGamingMode)
        {
            return;
        }

        changingGamingModeKeyPolicy = true;
        try
        {
            await ViewModel.SetGamingModeKeyPolicyAsync(
                ViewModel.BlockWindowsKeyInGamingMode,
                toggle.IsOn,
                CancellationToken.None);
        }
        finally
        {
            toggle.IsOn = ViewModel.BlockAltTabInGamingMode;
            changingGamingModeKeyPolicy = false;
        }
    }

    private void OnGpuCoreClockOffsetChanged(
        object sender,
        RangeBaseValueChangedEventArgs args)
    {
        gpuClockOffsetCommits.TryPeekPending(out GpuClockOffsetSettings? pending);
        ScheduleGpuClockOffsetCommit(
            coreMegahertz: checked((int)Math.Round(args.NewValue)),
            memoryMegahertz: pending?.MemoryMegahertz
                ?? ViewModel.GpuMemoryClockOffsetMegahertz);
    }

    private void OnGpuMemoryClockOffsetChanged(
        object sender,
        RangeBaseValueChangedEventArgs args)
    {
        gpuClockOffsetCommits.TryPeekPending(out GpuClockOffsetSettings? pending);
        ScheduleGpuClockOffsetCommit(
            coreMegahertz: pending?.CoreMegahertz
                ?? ViewModel.GpuCoreClockOffsetMegahertz,
            memoryMegahertz: checked((int)Math.Round(args.NewValue)));
    }

    private void ScheduleGpuClockOffsetCommit(
        int coreMegahertz,
        int memoryMegahertz)
    {
        if (Volatile.Read(ref disposed) != 0)
        {
            return;
        }

        var requested = new GpuClockOffsetSettings(
            coreMegahertz,
            memoryMegahertz);
        if (!GpuClockOffsetCommitPolicy.CanCommit(
                ViewModel.CanEditGpuClockTuning,
                ViewModel.GpuClockOffsetCapabilities,
                requested))
        {
            gpuClockOffsetCommits.ClearPending();
            gpuClockOffsetCommitTimer.Stop();
            return;
        }

        if (requested == ViewModel.CurrentGpuClockOffsets)
        {
            gpuClockOffsetCommits.ClearPending();
            gpuClockOffsetCommitTimer.Stop();
            return;
        }

        gpuClockOffsetCommits.Schedule(requested);
        gpuClockOffsetCommitTimer.Stop();
        gpuClockOffsetCommitTimer.Start();
    }

    private async void OnGpuClockOffsetCommitTimerTick(
        DispatcherQueueTimer sender,
        object args)
    {
        sender.Stop();
        CoalescingCommitBeginStatus status =
            gpuClockOffsetCommits.TryBegin(out GpuClockOffsetSettings? requested);
        if (status == CoalescingCommitBeginStatus.InProgress)
        {
            sender.Start();
            return;
        }
        if (status != CoalescingCommitBeginStatus.Started
            || requested is null)
        {
            return;
        }

        try
        {
            if (GpuClockOffsetCommitPolicy.CanCommit(
                    ViewModel.CanEditGpuClockTuning,
                    ViewModel.GpuClockOffsetCapabilities,
                    requested))
            {
                await ViewModel.SetGpuClockOffsetsAsync(
                    requested,
                    CancellationToken.None);
            }
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "SetGpuClockOffsets",
                exception);
        }
        finally
        {
            if (gpuClockOffsetCommits.Complete())
            {
                sender.Start();
            }
        }
    }

    private async Task ApplyCustomPerformanceChangeAsync(
        CustomPerformanceSettings requested,
        ResponsiveChoiceSelector selector)
    {
        changingCustomPerformanceSelection = true;
        try
        {
            if (ViewModel.SetCustomPerformanceCommand is AsyncRelayCommand command
                && command.CanExecute(requested))
            {
                await command.ExecuteAsync(requested);
            }
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "SelectCustomPerformance",
                exception);
        }
        finally
        {
            selector.RestoreAuthoritativeSelection();
            changingCustomPerformanceSelection = false;
        }
    }

    private async void OnDashboardFanModeSelectionChanged(
        object sender,
        ResponsiveChoiceSelectionChangedEventArgs args)
    {
        if (changingFanSelection
            || Volatile.Read(ref disposed) != 0
            || sender is not ResponsiveChoiceSelector selector
            || args.SelectedItem is not FanModeOption selected
            || selected.Value == ViewModel.SelectedFanMode)
        {
            return;
        }

        changingFanSelection = true;
        if (ViewModel.SetFanModeCommand is not AsyncRelayCommand command
            || !command.CanExecute(selected.Value))
        {
            selector.RestoreAuthoritativeSelection();
            changingFanSelection = false;
            return;
        }

        try
        {
            await command.ExecuteAsync(selected.Value);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "SelectFanMode",
                exception);
        }
        finally
        {
            selector.RestoreAuthoritativeSelection();
            changingFanSelection = false;
        }
    }

    private async void OnFixedFanSpeedCommit(
        object sender,
        Microsoft.UI.Xaml.Input.PointerRoutedEventArgs args)
    {
        if (sender is Slider slider)
        {
            ViewModel.FixedFanSpeedRpm = IntegerEditorValue.ToInt32(slider.Value);
            await CommitFanControlAsync();
        }
    }

    private async void OnFixedFanSpeedKeyUp(
        object sender,
        Microsoft.UI.Xaml.Input.KeyRoutedEventArgs args)
    {
        if (sender is Slider slider
            && args.Key is Windows.System.VirtualKey.Left
                or Windows.System.VirtualKey.Right
                or Windows.System.VirtualKey.Up
                or Windows.System.VirtualKey.Down
                or Windows.System.VirtualKey.PageUp
                or Windows.System.VirtualKey.PageDown
                or Windows.System.VirtualKey.Home
                or Windows.System.VirtualKey.End)
        {
            ViewModel.FixedFanSpeedRpm = IntegerEditorValue.ToInt32(slider.Value);
            await CommitFanControlAsync();
        }
    }

    private async void OnFanCurvePointCommit(
        object sender,
        Microsoft.UI.Xaml.Input.PointerRoutedEventArgs args)
    {
        if (sender is Slider { Tag: FanCurveEditorPoint point } slider)
        {
            await CommitFanCurvePointAsync(point, IntegerEditorValue.ToInt32(slider.Value));
        }
    }

    // Laptop and cooling-pad curves share one point template; route each commit to its owner.
    private async Task CommitFanCurvePointAsync(FanCurveEditorPoint point, int speedRpm)
    {
        if (ViewModel.CoolingPad.OwnsCurvePoint(point))
        {
            ViewModel.CoolingPad.UpdateCurvePoint(point, speedRpm);
            return;
        }

        ViewModel.UpdateFanCurvePoint(point, speedRpm);
        await CommitFanControlAsync();
    }

    private async void OnFanCurvePointKeyUp(
        object sender,
        Microsoft.UI.Xaml.Input.KeyRoutedEventArgs args)
    {
        if (sender is Slider { Tag: FanCurveEditorPoint point } slider
            && args.Key is Windows.System.VirtualKey.Left
                or Windows.System.VirtualKey.Right
                or Windows.System.VirtualKey.PageUp
                or Windows.System.VirtualKey.PageDown
                or Windows.System.VirtualKey.Home
                or Windows.System.VirtualKey.End)
        {
            await CommitFanCurvePointAsync(point, IntegerEditorValue.ToInt32(slider.Value));
        }
    }

    private bool changingBatterySaverFanStop;

    private bool changingFanStop;

    private async void OnFanStopToggled(object sender, RoutedEventArgs args)
    {
        if (changingFanStop || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle || toggle.IsOn == ViewModel.FanStopRequested)
        {
            return;
        }
        changingFanStop = true;
        bool requested = toggle.IsOn;
        toggle.IsOn = ViewModel.FanStopRequested;
        try
        {
            await ViewModel.SetFanStopAsync(requested, CancellationToken.None);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException("OpenBlade.Tray.MainWindow", "SetFanStop", exception);
        }
        finally
        {
            toggle.IsOn = ViewModel.FanStopRequested;
            changingFanStop = false;
        }
    }

    private async void OnBatterySaverFanStopToggled(object sender, RoutedEventArgs args)
    {
        if (changingBatterySaverFanStop || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle || toggle.IsOn == ViewModel.BatterySaverFanStopRequested)
        {
            return;
        }
        changingBatterySaverFanStop = true;
        try
        {
            await ViewModel.SetBatterySaverFanStopAsync(toggle.IsOn, CancellationToken.None);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException("OpenBlade.Tray.MainWindow", "SetBatterySaverFanStop", exception);
        }
        finally
        {
            toggle.IsOn = ViewModel.BatterySaverFanStopRequested;
            changingBatterySaverFanStop = false;
        }
    }
    private async void OnManualFanCurveSettingChanged(object sender, RoutedEventArgs args)
    {
        if (Volatile.Read(ref disposed) != 0 || sender is not ToggleSwitch toggle)
        {
            return;
        }

        try
        {
            await ViewModel.SetUseHigherFanTemperatureAsync(toggle.IsOn);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "SelectFanCurveSensor",
                exception);
        }
        finally
        {
            toggle.IsOn = ViewModel.UseHigherFanTemperature;
        }
    }

    private async Task CommitFanControlAsync()
    {
        if (fanControlCommitInProgress
            || Volatile.Read(ref disposed) != 0
            || ViewModel.SetFanControlCommand is not AsyncRelayCommand command)
        {
            return;
        }

        FanControlSettings settings;
        try
        {
            settings = ViewModel.CurrentFanControlSettings;
        }
        catch (ArgumentException exception)
        {
            Trace.TraceWarning("OpenBlade rejected an invalid fan curve: {0}", exception.Message);
            return;
        }

        if (!command.CanExecute(settings))
        {
            return;
        }

        fanControlCommitInProgress = true;
        try
        {
            await command.ExecuteAsync(settings);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "SetFanControl",
                exception);
        }
        finally
        {
            fanControlCommitInProgress = false;
        }
    }

    private void ScheduleLightingCommit()
    {
        var request = new LightingCommitRequest(
            ViewModel.IsLightingApplyPending
                ? ViewModel.LightingDraft
                : null,
            ViewModel.HasUnsavedLightingPowerPolicy
                ? ViewModel.LightingPowerPolicyDraft
                : null)
        {
            EditorGeneration = ViewModel.LightingCommitGeneration,
        };
        if (Volatile.Read(ref disposed) != 0 || !request.HasWork)
        {
            lightingCommits.ClearPending();
            lightingCommitTimer.Stop();
            return;
        }

        lightingCommits.Schedule(request);
        lightingCommitTimer.Stop();
        lightingCommitTimer.Start();
    }

    private async void OnLightingCommitTimerTick(
        DispatcherQueueTimer sender,
        object args)
    {
        sender.Stop();
        if (Volatile.Read(ref disposed) != 0
            || !ViewModel.CanControlLighting)
        {
            return;
        }
        CoalescingCommitBeginStatus status =
            lightingCommits.TryBegin(out LightingCommitRequest? request);
        if (status == CoalescingCommitBeginStatus.InProgress)
        {
            sender.Start();
            return;
        }
        if (status != CoalescingCommitBeginStatus.Started
            || request is null)
        {
            return;
        }

        try
        {
            if (request.Lighting is { } draft
                && ViewModel.SetLightingCommand is AsyncRelayCommand lightingCommand)
            {
                if (ViewModel.IsLightingCommitCurrent(request) && lightingCommand.CanExecute(draft))
                {
                    await lightingCommand.ExecuteAsync(draft);
                }
            }

            if (request.PowerPolicy is { } policy
                && ViewModel.SaveLightingPowerPolicyCommand is AsyncRelayCommand policyCommand)
            {
                if (policyCommand.CanExecute(policy))
                {
                    await policyCommand.ExecuteAsync(policy);
                }
            }
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "ApplyAutomaticLighting",
                exception);
        }
        finally
        {
            bool hasQueuedCommit = lightingCommits.Complete();
            if (Volatile.Read(ref disposed) == 0 && ViewModel.CanControlLighting)
            {
                if (hasQueuedCommit)
                {
                    sender.Start();
                }
                else if (ViewModel.IsLightingApplyPending
                    || ViewModel.HasUnsavedLightingPowerPolicy)
                {
                    ScheduleLightingCommit();
                }
            }
        }
    }

    private void OnDashboardChargeLimitPointerPressed(
        object sender,
        Microsoft.UI.Xaml.Input.PointerRoutedEventArgs args)
    {
        if (Volatile.Read(ref disposed) == 0)
        {
            chargeLimitPointerInteraction = true;
        }
    }

    private void OnDashboardChargeLimitPointerCaptureLost(
        object sender,
        Microsoft.UI.Xaml.Input.PointerRoutedEventArgs args)
    {
        if (!chargeLimitPointerInteraction)
        {
            return;
        }

        chargeLimitPointerInteraction = false;
        if (sender is Slider slider)
        {
            ScheduleChargeLimitCommit(slider.Value);
        }
    }

    private void OnDashboardChargeLimitKeyUp(
        object sender,
        Microsoft.UI.Xaml.Input.KeyRoutedEventArgs args)
    {
        if (sender is Slider slider
            && args.Key is Windows.System.VirtualKey.Left
                or Windows.System.VirtualKey.Right
                or Windows.System.VirtualKey.Up
                or Windows.System.VirtualKey.Down
                or Windows.System.VirtualKey.PageUp
                or Windows.System.VirtualKey.PageDown
                or Windows.System.VirtualKey.Home
                or Windows.System.VirtualKey.End)
        {
            ScheduleChargeLimitCommit(slider.Value);
        }
    }

    private void ScheduleChargeLimitCommit(double sliderValue)
    {
        if (Volatile.Read(ref disposed) != 0)
        {
            return;
        }

        int value;
        try
        {
            value = IntegerEditorValue.ToInt32(sliderValue);
        }
        catch (ArgumentOutOfRangeException)
        {
            return;
        }

        ViewModel.ChargeLimitPercent = value;
        chargeLimitCommits.Schedule(new ChargeLimitCommitRequest(
            value,
            ViewModel.ChargeLimitEditorRevision));
        chargeLimitCommitTimer.Stop();
        chargeLimitCommitTimer.Start();
    }

    private async void OnChargeLimitCommitTimerTick(
        DispatcherQueueTimer sender,
        object args)
    {
        sender.Stop();
        if (Volatile.Read(ref disposed) != 0)
        {
            return;
        }
        CoalescingCommitBeginStatus status =
            chargeLimitCommits.TryBegin(out ChargeLimitCommitRequest commit);
        if (status == CoalescingCommitBeginStatus.InProgress)
        {
            sender.Start();
            return;
        }
        if (status != CoalescingCommitBeginStatus.Started)
        {
            return;
        }

        try
        {
            if (ViewModel.SetChargeLimitCommand is AsyncRelayCommand command
                && command.CanExecute(commit.Value))
            {
                await command.ExecuteAsync(commit);
            }
            else
            {
                ViewModel.RevertUnappliedChargeLimitEdit(
                    commit.Value,
                    commit.EditorRevision);
            }
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "SetChargeLimit",
                exception);
            ViewModel.RevertUnappliedChargeLimitEdit(
                commit.Value,
                commit.EditorRevision);
        }
        finally
        {
            if (chargeLimitCommits.Complete()
                && Volatile.Read(ref disposed) == 0)
            {
                sender.Stop();
                sender.Start();
            }
        }
    }


    private async void OnBatteryProtectionToggled(object sender, RoutedEventArgs args)
    {
        if (changingBatteryProtection
            || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle
            || toggle.IsOn == ViewModel.BatteryProtectionEnabled)
        {
            return;
        }

        if (ViewModel.ToggleBatteryProtectionCommand is not AsyncRelayCommand command
            || !command.CanExecute(null))
        {
            SynchronizeBatteryProtectionToggle(toggle);
            return;
        }

        changingBatteryProtection = true;
        try
        {
            await command.ExecuteAsync(null);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "SetBatteryProtection",
                exception);
        }
        finally
        {
            SynchronizeBatteryProtectionToggle(toggle);
            changingBatteryProtection = false;
        }
    }

    private void SynchronizeBatteryProtectionToggle(ToggleSwitch toggle)
    {
        bool previouslyChanging = changingBatteryProtection;
        changingBatteryProtection = true;
        toggle.IsOn = ViewModel.BatteryProtectionEnabled;
        changingBatteryProtection = previouslyChanging;
    }

    private void OnNavigationSelectionChanged(
        NavigationView sender,
        NavigationViewSelectionChangedEventArgs args)
    {
        if (changingPrimaryNavigationOrder)
        {
            return;
        }

        string destination = (args.SelectedItemContainer as NavigationViewItem)?.Tag as string
            ?? "home";
        ClearGlobalSearchArrival();
        ApplyNavigationDestination(destination);
    }

    private void OnTroubleshootingHeaderPointerEntered(
        object sender,
        Microsoft.UI.Xaml.Input.PointerRoutedEventArgs args) =>
        UpdateTroubleshootingHeaderPointerState(args);

    private void OnTroubleshootingHeaderPointerMoved(
        object sender,
        Microsoft.UI.Xaml.Input.PointerRoutedEventArgs args) =>
        UpdateTroubleshootingHeaderPointerState(args);

    private void OnTroubleshootingHeaderPointerExited(
        object sender,
        Microsoft.UI.Xaml.Input.PointerRoutedEventArgs args)
    {
        troubleshootingHeaderPointerPressed = false;
        SetTroubleshootingHeaderPointerVisual(hovered: false, pressed: false);
    }

    private void OnTroubleshootingHeaderPointerPressed(
        object sender,
        Microsoft.UI.Xaml.Input.PointerRoutedEventArgs args)
    {
        troubleshootingHeaderPointerPressed = IsPointerOverTroubleshootingHeader(args);
        UpdateTroubleshootingHeaderPointerState(args);
    }

    private void OnTroubleshootingHeaderPointerReleased(
        object sender,
        Microsoft.UI.Xaml.Input.PointerRoutedEventArgs args)
    {
        troubleshootingHeaderPointerPressed = false;
        UpdateTroubleshootingHeaderPointerState(args);
    }

    private void OnTroubleshootingHeaderPointerCanceled(
        object sender,
        Microsoft.UI.Xaml.Input.PointerRoutedEventArgs args)
    {
        troubleshootingHeaderPointerPressed = false;
        SetTroubleshootingHeaderPointerVisual(hovered: false, pressed: false);
    }

    private void UpdateTroubleshootingHeaderPointerState(
        Microsoft.UI.Xaml.Input.PointerRoutedEventArgs args)
    {
        bool hovered = IsPointerOverTroubleshootingHeader(args);
        SetTroubleshootingHeaderPointerVisual(
            hovered,
            pressed: hovered && troubleshootingHeaderPointerPressed);
    }

    private bool IsPointerOverTroubleshootingHeader(
        Microsoft.UI.Xaml.Input.PointerRoutedEventArgs args)
    {
        double pointerY = args
            .GetCurrentPoint(TroubleshootingExpander)
            .Position
            .Y;
        return pointerY >= 0
            && pointerY <= TroubleshootingHeaderSurface.ActualHeight;
    }

    private void SetTroubleshootingHeaderPointerVisual(
        bool hovered,
        bool pressed)
    {
        TroubleshootingHeaderHoverBackground.Opacity = hovered && !pressed ? 1 : 0;
        TroubleshootingHeaderPressedBackground.Opacity = pressed ? 1 : 0;
    }

    private void ApplySpecialKeyBindingPreferences(
        IReadOnlyList<SpecialKeyBindingPreference> preferences)
    {
        changingSpecialKeyBindings = true;
        try
        {
            foreach (SpecialKeyBindingViewModel existing in SpecialKeyBindings)
            {
                existing.PropertyChanged -= OnSpecialKeyBindingChanged;
            }
            SpecialKeyBindings.Clear();
            foreach (SpecialKeyBindingPreference preference in
                     SpecialKeyBindingDefaults.Normalize(preferences))
            {
                var binding = new SpecialKeyBindingViewModel(
                    preference,
                    ViewModel.IsSpecialKeyBindingSlotEditable(preference.Slot));
                binding.PropertyChanged += OnSpecialKeyBindingChanged;
                SpecialKeyBindings.Add(binding);
            }
        }
        finally
        {
            changingSpecialKeyBindings = false;
        }
    }

    private void OnSpecialKeyActionSelectionChanged(
        object sender,
        SelectionChangedEventArgs args)
    {
        if (changingSpecialKeyBindings
            || sender is not Microsoft.UI.Xaml.Controls.ComboBox
            {
                SelectedItem: SpecialKeyActionOption selectedAction,
            } comboBox
            || comboBox.Tag is not SpecialKeySlot slot)
        {
            return;
        }

        SpecialKeyBindingViewModel? binding = SpecialKeyBindings
            .FirstOrDefault(candidate => candidate.Slot == slot);
        if (binding is not null && binding.SelectedAction != selectedAction)
        {
            binding.SelectedAction = selectedAction;
        }
    }

    private void RefreshSpecialKeyBindingAccess()
    {
        foreach (SpecialKeyBindingViewModel binding in SpecialKeyBindings)
        {
            binding.SetEditable(
                ViewModel.IsSpecialKeyBindingSlotEditable(binding.Slot));
        }
    }

    private void OnSpecialKeyBindingChanged(
        object? sender,
        PropertyChangedEventArgs args)
    {
        if (!changingSpecialKeyBindings)
        {
            QueuePreferenceSave();
        }
    }

    private void ApplyNavigationDestination(string destination)
    {
        if (destination == "cooling-pad" && !ViewModel.CoolingPad.IsVisible)
        {
            destination = "home";
            MainNavigation.SelectedItem = HomeNavigationItem;
        }
        ResetApplicationSubpageNavigation();
        if (trayDashboardCustomizationActive && destination != "settings")
        {
            EndTrayDashboardCustomization(showSettingsOverview: false);
        }

        HomePage.Visibility = destination == "home"
            ? Visibility.Visible
            : Visibility.Collapsed;
        ProfilesPage.Visibility = destination == "profiles"
            ? Visibility.Visible
            : Visibility.Collapsed;
        TelemetryPage.Visibility = destination == "telemetry" ? Visibility.Visible : Visibility.Collapsed;
        ViewModel.SetTelemetryPresentationActive(ViewModel.TelemetryEnabled && !localizationSnapshotMode && windowVisible && destination == "telemetry");
        if (destination == "telemetry")
        {
            RefreshTelemetryPresentation();
        }
        CoolingPadPage.Visibility = destination == "cooling-pad" && ViewModel.CoolingPad.IsVisible
            ? Visibility.Visible
            : Visibility.Collapsed;
        LaptopPage.Visibility = destination == "laptop"
            ? Visibility.Visible
            : Visibility.Collapsed;
        ThxAudioPage.Visibility = destination == "thx-audio"
            && ThxAudioNavigationVisibility == Visibility.Visible
            ? Visibility.Visible
            : Visibility.Collapsed;
        LightingPage.Visibility = destination == "lighting"
            && (localizationSnapshotMode || ViewModel.IsLightingVisible)
            ? Visibility.Visible
            : Visibility.Collapsed;
        DisplayPage.Visibility = destination == "display"
            ? Visibility.Visible
            : Visibility.Collapsed;
        LabsPage.Visibility = destination == "labs" ? Visibility.Visible : Visibility.Collapsed;
        SettingsPage.Visibility = destination == "settings"
            && !trayDashboardCustomizationActive
            ? Visibility.Visible
            : Visibility.Collapsed;
        TrayDashboardCustomizationPage.Visibility = destination == "settings"
            && trayDashboardCustomizationActive
            ? Visibility.Visible
            : Visibility.Collapsed;
        AboutPage.Visibility = destination == "about"
            ? Visibility.Visible
            : Visibility.Collapsed;
        UpdateDashboardTelemetryPresentationState();
        UpdateGpuAppObservationState();
        if (destination == "profiles")
        {
            ViewModel.SelectActiveProfileComparison();
            RefreshApplicationProfiles();
            dispatcherQueue.TryEnqueue(
                DispatcherQueuePriority.Low,
                () => UpdateProfilesLayout());
        }
        else if (destination == "lighting")
        {
            dispatcherQueue.TryEnqueue(
                DispatcherQueuePriority.Low,
                () =>
                {
                    LightingCard.UpdateLayout();
                    TryRegisterLightingPageSections();
                });
        }
        else if (destination == "home")
        {
            dispatcherQueue.TryEnqueue(
                DispatcherQueuePriority.Low,
                () =>
                {
                    RefreshDashboardCards();
                    UpdateDashboardLayout();
                });
        }
        else if (destination == "display" && !localizationSnapshotMode)
        {
            _ = RefreshDisplaySettingsAsync();
        }
        else if (destination == "thx-audio" && !localizationSnapshotMode)
        {
            _ = RunHandlerAsync(
                ThxViewModel.ConnectIfNeededAsync,
                nameof(ApplyNavigationDestination));
        }

        UpdateDisplayRefreshState();
    }

    internal void SelectLocalizationSnapshotPage(string destination)
    {
        NavigationViewItem selected = destination switch
        {
            "home" => HomeNavigationItem,
            "profiles" => ProfilesNavigationItem,
            "telemetry" => TelemetryNavigationItem,
            "laptop" => LaptopNavigationItem,
            "cooling-pad" => CoolingPadNavigationItem,
            "thx-audio" => ThxAudioNavigationItem,
            "lighting" => LightingNavigationItem,
            "display" => DisplayNavigationItem,
            "labs" => LabsNavigationItem,
            "settings" => SettingsNavigationItem,
            "about" => AboutNavigationItem,
            _ => throw new ArgumentOutOfRangeException(nameof(destination)),
        };
        MainNavigation.SelectedItem = selected;
        ClearGlobalSearchArrival();
        ApplyNavigationDestination(destination);
    }

    internal void ShowLocalizationSnapshotOneShotControls()
    {
#if OPENBLADE_DEVELOPER_HARNESS
        SetLocalizationSnapshotKeyboardBackends();
        BringLocalizationSnapshotSectionIntoView(KeyboardSection);
#else
        KeyboardSection.StartBringIntoView(new BringIntoViewOptions
        {
            AnimationDesired = false,
            VerticalAlignmentRatio = 0,
        });
#endif
    }

    internal void ShowLocalizationSnapshotSettingsAppearance()
    {
        SettingsAppearanceSection.StartBringIntoView();
    }

    internal bool HasLocalizedCheckNowButton(
        string expectedContent,
        string expectedAccessibleName) =>
        string.Equals(CheckNowButton.Content as string, expectedContent, StringComparison.Ordinal)
        && string.Equals(
            AutomationProperties.GetName(CheckNowButton),
            expectedAccessibleName,
            StringComparison.Ordinal);

    private void UpdateGpuAppObservationState()
    {
        UpdateDiscreteGpuBlockObservationState();
        if (GpuAppObservationPolicy.ShouldObserve(
            windowVisible,
            LaptopPage.Visibility == Visibility.Visible,
            HomePage.Visibility == Visibility.Visible,
            IsDashboardCardPinned(DashboardCardKind.PowerMode)))
        {
            gpuAppObservationLoop.StartOrWake();
        }
        else
        {
            gpuAppObservationLoop.Stop();
        }
    }

    private async void OnDisplayRefreshTimerTick(
        DispatcherQueueTimer sender,
        object args)
    {
        if (Volatile.Read(ref disposed) == 0 && LaptopPage.Visibility == Visibility.Visible)
        {
            RefreshSnapTapStatus();
            if (!localizationSnapshotMode)
            {
                TouchpadViewModel.Refresh();
            }
        }
        if (Volatile.Read(ref disposed) != 0
            || (DisplayPage.Visibility != Visibility.Visible
                && !(HomePage.Visibility == Visibility.Visible
                    && IsDashboardCardPinned(DashboardCardKind.Display)))
            || IsDisplayRefreshInProgress
            || DisplayViewModel.IsBusy
            || openDisplayPickerCount > 0)
        {
            return;
        }

        await RefreshDisplaySettingsAsync();
    }

    private bool IsDashboardCardPinned(DashboardCardKind kind) =>
        DashboardCards.Any(option => option.Kind == kind && option.IsPinned);

    private void UpdateDisplayRefreshState()
    {
        if (windowVisible && LaptopPage.Visibility == Visibility.Visible)
        {
            RefreshSnapTapStatus();
            if (!localizationSnapshotMode)
            {
                TouchpadViewModel.Refresh();
            }
        }
        bool shouldRefresh = windowVisible
            && (DisplayPage.Visibility == Visibility.Visible
                || LaptopPage.Visibility == Visibility.Visible
                || (HomePage.Visibility == Visibility.Visible
                    && IsDashboardCardPinned(DashboardCardKind.Display)));
        if (shouldRefresh)
        {
            displayRefreshTimer.Start();
        }
        else
        {
            displayRefreshTimer.Stop();
        }
    }

    private void WakeActiveObservationLoop()
    {
        if (windowVisible || trayDashboardVisible || ViewModel.RequiresTelemetryObservation
            || ViewModel.RequiresExternalPowerDischargeObservation)
        {
            visibleObservationLoop.StartOrWake();
        }
    }

    private async Task ObserveVisibleSurfacesAsync(CancellationToken cancellationToken)
    {
        bool dashboardVisible = Volatile.Read(ref trayDashboardVisible);
        TelemetrySample? sampleBeforeObservation = ViewModel.LatestTelemetrySample;
        TelemetrySessionDocument? replayBeforeObservation = ViewModel.TelemetryReplaySession;
        try
        {
            if (!Volatile.Read(ref windowVisible) && !dashboardVisible
                && !ViewModel.RequiresTelemetryObservation)
            {
                await ViewModel.ObserveExternalPowerDischargeAsync(cancellationToken).ConfigureAwait(false);
            }
            else
            {
                await (dashboardVisible
                    ? ViewModel.ObserveTrayDashboardStateAsync(
                        includeMainDashboardReadings: Volatile.Read(ref windowVisible),
                        dashboardLiveReadings: (LiveReadingSensors)Volatile.Read(
                            ref trayDashboardLiveReadingSensors), cancellationToken)
                    : ViewModel.ObserveStateAsync(cancellationToken)).ConfigureAwait(false);
            }
        }
        finally
        {
            dispatcherQueue.TryEnqueue(() => CompleteTelemetryObservationPresentation(
                sampleBeforeObservation,
                replayBeforeObservation));
        }
    }

    private void UpdateActiveObservationLoop()
    {
        if (windowVisible || trayDashboardVisible || ViewModel.RequiresTelemetryObservation
            || ViewModel.RequiresExternalPowerDischargeObservation)
        {
            visibleObservationLoop.StartOrWake();
        }
        else
        {
            visibleObservationLoop.Stop();
        }
    }

    private void ApplyProcessorVisibilityPolicy()
    {
        if (windowVisible || trayDashboardVisible)
        {
            _ = processorPolicy.TryAllowAllProcessorsForCurrentThread();
            _ = processorPolicy.TrySetProcessEcoQos(enabled: false);
        }
        else
        {
            _ = processorPolicy.TryPreferEfficientProcessorsForCurrentThread();
            _ = processorPolicy.TrySetProcessEcoQos(enabled: true);
        }
    }

    public void SetTrayDashboardVisible(bool visible)
    {
        if (trayDashboardVisible == visible)
        {
            return;
        }

        Volatile.Write(ref trayDashboardVisible, visible);
        ViewModel.SetTrayDashboardTelemetryPresentationActive(visible);
        ApplyProcessorVisibilityPolicy();
        UpdateDashboardTelemetryPresentationState();
        if (visible)
        {
            trayObservationLoop.Stop();
        }
        UpdateActiveObservationLoop();
    }

    private void UpdateDashboardTelemetryPresentationState()
    {
        ViewModel.SetDashboardTelemetryPresentationActive(
            windowVisible && HomePage.Visibility == Visibility.Visible);
        bool telemetryActive = ViewModel.TelemetryEnabled && !localizationSnapshotMode
            && windowVisible
            && TelemetryPage.Visibility == Visibility.Visible;
        ViewModel.SetTelemetryPresentationActive(telemetryActive);
        // The cooling-pad page reads its status only while someone can see it.
        ViewModel.CoolingPad.IsPageVisible = !localizationSnapshotMode && windowVisible
            && CoolingPadPage.Visibility == Visibility.Visible;
        if (!telemetryActive)
        {
            telemetryPresentationDirty = true;
        }
        else if (telemetryPresentationDirty)
        {
            RefreshTelemetryPresentation();
        }
    }

    public void RequestTrayTelemetryRefresh()
    {
        if (windowVisible
            || ViewModel.RequiresTelemetryObservation
            || !ViewModel.HasEnabledTrayHoverLiveReadings)
        {
            return;
        }

        trayObservationLoop.StartOrWake();
    }

    private async void OnThxIntegrationToggled(object sender, RoutedEventArgs args)
    {
        if (sender is not ToggleSwitch toggle || toggle.IsOn == ThxViewModel.IsEnabled
            || !ThxViewModel.CanToggleIntegration)
        {
            return;
        }
        await RunHandlerAsync(() => ThxViewModel.SetEnabledAsync(toggle.IsOn), nameof(OnThxIntegrationToggled));
        toggle.IsOn = ThxViewModel.IsEnabled;
        QueuePreferenceSave();
    }

    private async void OnThxReadSettings(object sender, RoutedEventArgs args) =>
        await RunHandlerAsync(ThxViewModel.RefreshAsync, nameof(OnThxReadSettings));

    private async void OnThxInstallStack(object sender, RoutedEventArgs args) =>
        await RunHandlerAsync(ThxViewModel.InstallStackAsync, nameof(OnThxInstallStack));

    private async void OnThxDownloadComponent(object sender, RoutedEventArgs args) =>
        await RunHandlerAsync(ThxViewModel.DownloadComponentAsync, nameof(OnThxDownloadComponent));

    private async void OnThxEndpointChanged(object sender, ResponsiveChoiceSelectionChangedEventArgs args)
    {
        if (sender is ResponsiveChoiceSelector selector && args.SelectedItem is ThxAudioEndpointOption option)
        {
            bool endpointChanged = ThxViewModel.Endpoint != option.Endpoint;
            ThxViewModel.SelectEndpoint(option.Endpoint);
            selector.SelectedItem = ThxViewModel.SelectedEndpoint;
            if (endpointChanged)
            {
                await RunHandlerAsync(
                    ThxViewModel.ConnectIfNeededAsync,
                    nameof(OnThxEndpointChanged));
            }
        }
    }

    private async void OnThxSpatialToggled(object sender, RoutedEventArgs args)
    {
        if (sender is not ToggleSwitch toggle || !ThxViewModel.CanEdit
            || toggle.IsOn == ThxViewModel.SpatialEnabled)
        {
            return;
        }
        await RunHandlerAsync(() => ThxViewModel.SetSpatialAsync(toggle.IsOn), nameof(OnThxSpatialToggled));
        toggle.IsOn = ThxViewModel.SpatialEnabled;
    }

    private async void OnThxEqualizerToggled(object sender, RoutedEventArgs args)
    {
        if (sender is not ToggleSwitch toggle || !ThxViewModel.CanEdit
            || toggle.IsOn == ThxViewModel.EqualizerEnabled)
        {
            return;
        }
        await RunHandlerAsync(() => ThxViewModel.SetEqualizerAsync(toggle.IsOn), nameof(OnThxEqualizerToggled));
        toggle.IsOn = ThxViewModel.EqualizerEnabled;
    }

    private async void OnThxPresetChanged(object sender, ResponsiveChoiceSelectionChangedEventArgs args)
    {
        if (sender is not ResponsiveChoiceSelector selector || !ThxViewModel.CanEdit
            || args.SelectedItem is not ThxAudioPreset preset
            || preset.Id == ThxViewModel.SelectedPreset?.Id)
        {
            return;
        }
        await RunHandlerAsync(() => ThxViewModel.SelectPresetAsync(preset), nameof(OnThxPresetChanged));
        selector.SelectedItem = ThxViewModel.SelectedPreset;
    }

    private async void OnThxApplyEqualizer(object sender, RoutedEventArgs args) =>
        await RunHandlerAsync(ThxViewModel.ApplyEqualizerAsync, nameof(OnThxApplyEqualizer));

    private void OnThxDiscardEqualizer(object sender, RoutedEventArgs args) => ThxViewModel.DiscardEqualizerChanges();

    private void OnThxResetEqualizer(object sender, RoutedEventArgs args) => ThxViewModel.ResetEqualizerToFactory();

    private void OnThxFlattenEqualizer(object sender, RoutedEventArgs args) => ThxViewModel.FlattenEqualizer();

    private async void OnThxNormalizationToggled(object sender, RoutedEventArgs args)
    {
        if (sender is ToggleSwitch toggle && ThxViewModel.CanEditSoundNormalization
            && toggle.IsOn != ThxViewModel.SoundNormalizationEnabled)
        {
            await RunHandlerAsync(() => ThxViewModel.SetSoundNormalizationAsync(toggle.IsOn), nameof(OnThxNormalizationToggled));
            toggle.IsOn = ThxViewModel.SoundNormalizationEnabled;
        }
    }

    private async void OnThxVoiceClarityToggled(object sender, RoutedEventArgs args)
    {
        if (sender is ToggleSwitch toggle && ThxViewModel.CanEditVoiceClarity
            && toggle.IsOn != ThxViewModel.VoiceClarityEnabled)
        {
            await RunHandlerAsync(() => ThxViewModel.SetVoiceClarityAsync(toggle.IsOn), nameof(OnThxVoiceClarityToggled));
            toggle.IsOn = ThxViewModel.VoiceClarityEnabled;
        }
    }

    private async void OnThxCaptureAudioProfile(object sender, RoutedEventArgs args) =>
        await RunHandlerAsync(ThxViewModel.CaptureAudioProfileAsync, nameof(OnThxCaptureAudioProfile));

    private async void OnThxSaveAudioProfile(object sender, RoutedEventArgs args)
    {
        if (ViewModel.CanSaveThxAudioProfile && ThxViewModel.CanSaveAudioProfile
            && ThxViewModel.CreateProfileDraft() is { } settings)
        {
            PowerSource source = ViewModel.ProfilePowerSource;
            await RunHandlerAsync(async () =>
            {
                _ = await ViewModel.SaveThxAudioProfileAsync(settings, source, CancellationToken.None);
            }, nameof(OnThxSaveAudioProfile));
        }
    }

    private void OnThxAddApplicationRule(object sender, RoutedEventArgs args) => ThxViewModel.AddApplicationRule();

    private void OnThxRemoveApplicationRule(object sender, RoutedEventArgs args)
    {
        if (sender is Microsoft.UI.Xaml.Controls.Button { Tag: ThxApplicationRuleOption rule })
        {
            ThxViewModel.RemoveApplicationRule(rule);
        }
    }

    private void OnThxApplicationOutputChanged(object sender, ResponsiveChoiceSelectionChangedEventArgs args)
    {
        if (args.SelectedItem is ThxApplicationOutputOption output)
        {
            ThxViewModel.ApplicationOutput = output;
        }
    }

    private async void OnDisplayRefreshRateChanged(
        object sender,
        ResponsiveChoiceSelectionChangedEventArgs args)
    {
        if (sender is not ResponsiveChoiceSelector selector
            || args.SelectedItem is not DisplayRefreshRateOption option
            || string.Equals(
                option.Key,
                DisplayViewModel.SelectedRefreshRate?.Key,
                StringComparison.Ordinal))
        {
            return;
        }

        await RunHandlerAsync(
            () => DisplayViewModel.SelectRefreshRateAsync(option),
            nameof(OnDisplayRefreshRateChanged));
        selector.SelectedItem = DisplayViewModel.SelectedRefreshRate;
    }

    private void OnDisplayPickerOpened(object sender, object args) =>
        openDisplayPickerCount++;

    private void OnDisplayPickerClosed(object sender, object args) =>
        openDisplayPickerCount = Math.Max(0, openDisplayPickerCount - 1);

    private async void OnDisplayHdrToggled(object sender, RoutedEventArgs args)
    {
        if (sender is not ToggleSwitch toggle
            || toggle.IsOn == DisplayViewModel.IsHdrEnabled)
        {
            return;
        }

        bool requested = toggle.IsOn;
        await RunHandlerAsync(
            () => DisplayViewModel.SetHdrEnabledAsync(requested),
            nameof(OnDisplayHdrToggled));
        toggle.IsOn = DisplayViewModel.IsHdrEnabled;
    }

    private async void OnDisplayColorProfileChanged(
        object sender,
        ResponsiveChoiceSelectionChangedEventArgs args)
    {
        if (sender is not ResponsiveChoiceSelector selector
            || args.SelectedItem is not DisplayColorProfileOption option)
        {
            return;
        }

        if (string.Equals(
                option.Key,
                DisplayViewModel.SelectedColorProfile?.Key,
                StringComparison.Ordinal))
        {
            return;
        }

        await RunHandlerAsync(
            () => DisplayViewModel.SelectColorProfileAsync(option),
            nameof(OnDisplayColorProfileChanged));
        selector.SelectedItem = DisplayViewModel.SelectedColorProfile;
    }

    private async void OnTouchpadToggled(object sender, RoutedEventArgs args)
    {
        if (localizationSnapshotMode || Volatile.Read(ref disposed) != 0
            || sender is not ToggleSwitch toggle || !TouchpadViewModel.CanEdit
            || toggle.IsOn == TouchpadViewModel.IsOn)
        {
            return;
        }
        await RunHandlerAsync(
            () => TouchpadViewModel.SetEnabledAsync(toggle.IsOn), nameof(OnTouchpadToggled));
        toggle.IsOn = TouchpadViewModel.IsOn;
    }

    private Task RefreshDisplaySettingsAsync()
    {
        if (displayRefreshTask is { IsCompleted: false } activeRefresh)
        {
            return activeRefresh;
        }

        displayRefreshTask = RunHandlerAsync(
            () => DisplayViewModel.RefreshAsync(),
            "display refresh");
        return displayRefreshTask;
    }

    private bool IsDisplayRefreshInProgress =>
        displayRefreshTask is { IsCompleted: false };

    private async Task RefreshDisplaySettingsBeforeCaptureAsync()
    {
        Task? refreshAtRequest = displayRefreshTask;
        if (refreshAtRequest is { IsCompleted: false })
        {
            await refreshAtRequest;
        }

        await RefreshDisplaySettingsAsync();
    }

    private void OnDisplayUserSettingsChanged(
        object? sender,
        DisplayProfileSettingsChangedEventArgs args) =>
        ViewModel.RecordDisplayProfileChange(
            args.PowerSource,
            args.Settings,
            args.PreviousSettings);

    private async void OnSaveCurrentDisplaySettingsToProfile(
        object sender,
        RoutedEventArgs args) =>
        await RunHandlerAsync(
            HandleSaveCurrentDisplaySettingsToProfileAsync,
            nameof(OnSaveCurrentDisplaySettingsToProfile));

    private async Task HandleSaveCurrentDisplaySettingsToProfileAsync()
    {
        PowerSource sourceAtStart = ViewModel.ProfilePowerSource;
        if (sourceAtStart is not (PowerSource.PluggedIn
            or PowerSource.Battery
            or PowerSource.UsbC))
        {
            return;
        }

        await RefreshDisplaySettingsBeforeCaptureAsync();
        if (sourceAtStart != ViewModel.ProfilePowerSource
            || !DisplayViewModel.CanCaptureCurrentSettings)
        {
            return;
        }

        ViewModel.RecordDisplayProfileChange(
            sourceAtStart,
            DisplayViewModel.CurrentProfileSettings);
        if (ViewModel.SaveDisplayProfileDraftCommand is AsyncRelayCommand command
            && command.CanExecute(null))
        {
            await command.ExecuteAsync(null);
        }
    }

    private async void OnUseDisplayProfileSettings(
        object sender,
        RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => ViewModel.UseActiveDisplayProfileSettingsAsync(),
            nameof(OnUseDisplayProfileSettings));

    private async Task RunHandlerAsync(Func<Task> operation, string label)
    {
        try
        {
            await operation();
        }
        catch (OperationCanceledException) when (Volatile.Read(ref disposed) != 0)
        {
        }
        catch (ObjectDisposedException) when (Volatile.Read(ref disposed) != 0)
        {
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "RunUiOperation",
                exception,
                label);
        }
    }

    private Task<bool> OnSavedDisplayProfileRestoreRequested(
        PowerSource expectedPowerSource,
        DisplayProfileSettings settings,
        CancellationToken token) =>
        DisplayViewModel.ApplyProfileAsync(
            expectedPowerSource,
            settings,
            token);

    private void OnProfileStateBadgeClick(object sender, RoutedEventArgs args)
    {
        MainNavigation.SelectedItem = AboutNavigationItem;
        TroubleshootingExpander.IsExpanded = true;
        dispatcherQueue.TryEnqueue(
            DispatcherQueuePriority.Low,
            () =>
            {
                TroubleshootingExpander.Focus(FocusState.Programmatic);
                TroubleshootingExpander.StartBringIntoView(
                    new BringIntoViewOptions
                    {
                        AnimationDesired = true,
                        VerticalAlignmentRatio = 0,
                    });
            });
    }

    private async void OnTestedPlatformWarningClick(
        object sender,
        RoutedEventArgs args) =>
        await RunHandlerAsync(
            ShowTestedPlatformWarningAsync,
            nameof(OnTestedPlatformWarningClick));

    private async Task ShowTestedPlatformWarningAsync()
    {
        if (!ViewModel.HasIncompatibleFirmware)
        {
            NavigateToAboutTestedPlatformWarning();
            return;
        }

        var content = new StackPanel
        {
            MaxWidth = 440,
            Spacing = 12,
        };
        content.Children.Add(new TextBlock
        {
            Text = ViewModel.DashboardTestedPlatformWarningMessage,
            TextWrapping = TextWrapping.Wrap,
        });

        Microsoft.UI.Xaml.Controls.CheckBox? runAnyway = null;
        if (ViewModel.HasIncompatibleFirmware)
        {
            content.Children.Add(new TextBlock
            {
                Text = LocalizedResources.Get(
                    "MainWindow_FirmwareOverride_Warning",
                    "Forcing control may send commands to firmware they were not validated against. Exact laptop and USB identity checks remain required."),
                TextWrapping = TextWrapping.Wrap,
                Style = (Style)Root.Resources["SecondaryTextStyle"],
            });
            runAnyway = new Microsoft.UI.Xaml.Controls.CheckBox
            {
                Content = LocalizedResources.Get(
                    "MainWindow_FirmwareOverride_CheckBox",
                    "Ignore this firmware mismatch and run anyway"),
                IsChecked = ViewModel.AllowUntestedFirmware,
            };
            content.Children.Add(runAnyway);
        }

        var dialog = new ContentDialog
        {
            XamlRoot = Root.XamlRoot,
            Title = ViewModel.PlatformCompatibilityWarningTitle,
            Content = content,
            PrimaryButtonText = runAnyway is null
                ? string.Empty
                : LocalizedResources.Get("Common_Save", "Save"),
            CloseButtonText = LocalizedResources.Get("Common_Close", "Close"),
            DefaultButton = ContentDialogButton.Close,
        };
        if (await ShowContentDialogAsync(dialog) != ContentDialogResult.Primary
            || runAnyway?.IsChecked is not bool enabled
            || enabled == ViewModel.AllowUntestedFirmware)
        {
            return;
        }

        await ViewModel.SetFirmwareCompatibilityOverrideAsync(
            enabled,
            CancellationToken.None);
    }

    private void NavigateToAboutTestedPlatformWarning()
    {
        MainNavigation.SelectedItem = AboutNavigationItem;
        dispatcherQueue.TryEnqueue(
            DispatcherQueuePriority.Low,
            () =>
            {
                AboutTestedPlatformWarning.StartBringIntoView(
                    new BringIntoViewOptions
                    {
                        AnimationDesired = true,
                        VerticalAlignmentRatio = 0,
                    });
            });
    }

    private async void OnStopRazerServices(object sender, RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => HandleStopRazerServicesAsync(prompted: false),
            nameof(OnStopRazerServices));

    private bool controllerStopPromptRequested;

    private bool CanPromptToStopRazerSoftware => !localizationSnapshotMode
        && IsWindowVisible
        && Volatile.Read(ref disposed) == 0
        && ViewModel.CanOfferRazerControllerStop;

    private void TryPromptToStopRazerSoftware()
    {
        if (controllerStopPromptRequested || !CanPromptToStopRazerSoftware
            || !StopRazerServicesButton.IsEnabled)
        {
            return;
        }

        controllerStopPromptRequested = dispatcherQueue.TryEnqueue(async () =>
            await RunHandlerAsync(
                () => HandleStopRazerServicesAsync(prompted: true),
                nameof(TryPromptToStopRazerSoftware)));
    }

    private async Task HandleStopRazerServicesAsync(bool prompted)
    {
        if (!StopRazerServicesButton.IsEnabled)
        {
            return;
        }

        if (prompted && !CanPromptToStopRazerSoftware)
        {
            controllerStopPromptRequested = false;
            return;
        }

        controllerStopPromptRequested = true;
        IReadOnlyList<RazerControllerProcess> processes = [];
        SetStopRazerServicesProgress(
            isBusy: true,
            busyLabel: LocalizedResources.Get("MainWindow_StopRazer_Checking", "Checking…"));
        try
        {
            if (prompted)
            {
                await rootLoaded.Task.WaitAsync(featureLifetime.Token);
            }

            RazerServiceInventory before = await RazerServiceStopOperation.ObserveAsync(
                CancellationToken.None);
            if (!before.Complete)
            {
                throw new InvalidOperationException(before.Error);
            }

            IReadOnlyList<RazerServiceSnapshot> candidates =
                RazerServiceStopOperation.ActiveServices(before);
            IReadOnlyList<string> controllers = ViewModel.ReportedRazerControllers;
            processes = await Task.Run(() => RazerControllerProcessStopOperation.Observe(controllers));
            if (prompted && !CanPromptToStopRazerSoftware)
            {
                controllerStopPromptRequested = false;
                return;
            }

            if (candidates.Count == 0 && processes.Count == 0)
            {
                await ShowMessageDialogAsync(
                    LocalizedResources.Get(
                        "MainWindow_StopRazer_NoTargetsTitle",
                        "No Razer software found that OpenBlade can stop"),
                    LocalizedResources.Get(
                        "MainWindow_StopRazer_NoTargetsBody",
                        "If Razer software is still running, close it and select Check current state."));
                return;
            }

            string targets = string.Join(Environment.NewLine, candidates.Select(service => service.DisplayName)
                .Concat(processes.Select(process => process.Name))
                .Distinct(StringComparer.OrdinalIgnoreCase)
                .Select(name => $"• {name}"));
            if (Volatile.Read(ref disposed) != 0 || Root.XamlRoot is not { } xamlRoot)
            {
                return;
            }

            ContentDialog confirmation = CreateRazerSoftwareStopConfirmation(xamlRoot, targets);
            ContentDialogResult? answer = await ShowContentDialogAsync(
                confirmation, prompted ? () => CanPromptToStopRazerSoftware : null);
            if (prompted && answer is null)
            {
                controllerStopPromptRequested = false;
            }

            if (answer != ContentDialogResult.Primary
                || (prompted && !CanPromptToStopRazerSoftware)
                || Volatile.Read(ref disposed) != 0)
            {
                return;
            }

            SetStopRazerServicesProgress(
                isBusy: true,
                busyLabel: LocalizedResources.Get("MainWindow_StopRazer_Stopping", "Stopping…"));

            if (Microsoft.UI.Xaml.Application.Current is not App app)
            {
                throw new InvalidOperationException("The OpenBlade application is unavailable.");
            }

            ElevatedServiceControlOutcome outcome = candidates.Count == 0
                ? ElevatedServiceControlOutcome.Completed
                : await app.StopRazerServicesAsync();
            if (outcome == ElevatedServiceControlOutcome.Canceled)
            {
                await ShowMessageDialogAsync(
                    LocalizedResources.Get("MainWindow_StopRazer_CanceledTitle", "Razer service stop canceled"),
                    LocalizedResources.Get(
                        "MainWindow_StopRazer_CanceledBody",
                        "Windows did not grant administrator permission."));
                return;
            }

            if (Volatile.Read(ref disposed) != 0)
            {
                return;
            }

            IReadOnlyList<string> unconfirmed = await Task.Run(() => RazerControllerProcessStopOperation.Stop(processes));
            RazerServiceInventory after = await RazerServiceStopOperation.ObserveAsync(
                CancellationToken.None);
            if (Volatile.Read(ref disposed) != 0)
            {
                return;
            }

            bool stateRead = false;
            try
            {
                stateRead = await ViewModel.CheckCurrentStateAsync(featureLifetime.Token);
            }
            catch (Exception exception) when (!featureLifetime.IsCancellationRequested)
            {
                DiagnosticTrace.TraceException(
                    "OpenBlade.Tray.MainWindow", "CheckAfterStoppingRazerSoftware", exception);
            }

            bool refreshed = stateRead && !ViewModel.HasControllerDetectionWarning;
            IReadOnlyList<string> runningControllers = stateRead ? ViewModel.ReportedRazerControllers : [];
            if (processes.Count == 0 && refreshed && runningControllers.Count == 0)
            {
                await ShowRazerServiceStopResultAsync(candidates, after, outcome);
                return;
            }

            IReadOnlyList<string> remaining = RazerServiceStopOperation.UnconfirmedSoftware(
                after, unconfirmed, runningControllers);
            var details = new List<string>();
            if (remaining.Count > 0)
            {
                details.Add(string.Join(Environment.NewLine, remaining.Select(name => $"• {name}")));
            }
            if (!after.Complete)
            {
                details.Add(LocalizedResources.Format(
                    "MainWindow_StopRazer_UnconfirmedBody",
                    "OpenBlade couldn’t check which Razer services are still running. {0}",
                    after.Error));
            }
            if (!refreshed)
            {
                details.Add(LocalizedResources.Get(
                    "MainWindow_StopRazer_RecheckUnavailable",
                    "OpenBlade couldn’t check laptop access. Select Check current state to try again."));
            }

            await ShowMessageDialogAsync(
                after.Complete && refreshed && remaining.Count == 0
                    ? LocalizedResources.Get("MainWindow_StopRazer_SoftwareStoppedTitle", "Razer software stopped")
                    : LocalizedResources.Get("MainWindow_StopRazer_SoftwareRemainingTitle", "Razer software may still be running"),
                string.Join(Environment.NewLine + Environment.NewLine, details));
        }
        catch (OperationCanceledException) when (featureLifetime.IsCancellationRequested) { }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "StopRazerServices",
                exception);
            await ShowMessageDialogAsync(
                LocalizedResources.Get(
                    "MainWindow_StopRazer_FailedTitle",
                    "OpenBlade could not stop Razer services"),
                LocalizedResources.Format("Common_ErrorWithDetails", "{0}", exception.Message));
        }
        finally
        {
            foreach (RazerControllerProcess process in processes)
            {
                process.Instance.Dispose();
            }

            if (Volatile.Read(ref disposed) == 0)
            {
                SetStopRazerServicesProgress(isBusy: false, busyLabel: null);
            }
        }
    }

    internal ContentDialog CreateRazerSoftwareStopConfirmation(XamlRoot xamlRoot, string targets)
    {
        var message = new TextBlock
        {
            TextWrapping = TextWrapping.Wrap,
            Text = LocalizedResources.Format(
                "MainWindow_StopRazer_SoftwareConfirmBody",
                "Razer software may be blocking laptop controls. Detected software:\n\n{0}\n\nOpenBlade will recheck and stop running Razer controller services and end the listed processes. Windows may ask for administrator permission. Ending processes can discard unsaved changes. Some Razer features may be unavailable until the software restarts.",
                targets),
        };
        AppTypography.Apply(message, AppTypography.Body);
        return new ContentDialog
        {
            XamlRoot = xamlRoot,
            Title = LocalizedResources.Get("MainWindow_StopRazer_SoftwareConfirmTitle", "Stop Razer software?"),
            Content = new ScrollViewer { Content = message },
            PrimaryButtonText = LocalizedResources.Get("MainWindow_StopRazer_SoftwareStopButton", "Stop Razer software"),
            CloseButtonText = LocalizedResources.Get("MainWindow_StopRazer_KeepRunning", "Keep running"),
            DefaultButton = ContentDialogButton.Primary,
            PrimaryButtonStyle = (Style)Root.Resources["DestructiveButtonStyle"],
        };
    }

    private async Task ShowRazerServiceStopResultAsync(
        IReadOnlyList<RazerServiceSnapshot> candidates,
        RazerServiceInventory after,
        ElevatedServiceControlOutcome helperOutcome)
    {
        if (!after.Complete)
        {
            await ShowMessageDialogAsync(
                LocalizedResources.Get(
                    "MainWindow_StopRazer_UnconfirmedTitle",
                    "Razer service status is unconfirmed"),
                LocalizedResources.Format(
                    "MainWindow_StopRazer_UnconfirmedBody",
                    "OpenBlade couldn’t check which Razer services are still running. {0}",
                    after.Error));
            return;
        }

        RazerServiceStopReadback readback = RazerServiceStopOperation.EvaluateReadback(
            candidates,
            after);
        IReadOnlyList<RazerServiceSnapshot> remaining = readback.RemainingActive;
        IReadOnlyList<string> stopped = readback.StoppedOrRemoved;

        if (remaining.Count == 0)
        {
            string note = helperOutcome == ElevatedServiceControlOutcome.Indeterminate
                ? LocalizedResources.Get(
                    "MainWindow_StopRazer_IndeterminateNote",
                    "\n\nThe helper result was indeterminate, but fresh readback confirms the services are stopped or no longer installed.")
                : string.Empty;
            await ShowMessageDialogAsync(
                LocalizedResources.Get("MainWindow_StopRazer_SucceededTitle", "Razer services stopped"),
                string.Join(Environment.NewLine, stopped.Select(service => $"• {service}"))
                    + note);
            return;
        }

        string content = stopped.Count == 0
            ? string.Empty
            : LocalizedResources.Get(
                "MainWindow_StopRazer_StoppedHeading",
                "Stopped or no longer installed:\n")
                + string.Join(Environment.NewLine, stopped.Select(service => $"• {service}"))
                + "\n\n";
        content += LocalizedResources.Get(
                "MainWindow_StopRazer_RemainingHeading",
                "Still active or pending:\n")
            + string.Join(
                Environment.NewLine,
                remaining.Select(service => $"• {service.DisplayName}"))
            + LocalizedResources.Get(
                "MainWindow_StopRazer_NoRetryNote",
                "\n\nOpenBlade did not retry any stop request.");
        await ShowMessageDialogAsync(
            LocalizedResources.Get(
                "MainWindow_StopRazer_PartialTitle",
                "Some Razer services could not be confirmed stopped"),
            content);
    }

    private async Task<ContentDialogResult?> ShowContentDialogAsync(ContentDialog dialog, Func<bool>? canShow = null)
    {
        ArgumentNullException.ThrowIfNull(dialog);
        if (Volatile.Read(ref disposed) != 0)
        {
            return null;
        }

        await contentDialogGate.WaitAsync();
        try
        {
            if (Volatile.Read(ref disposed) != 0 || Root.XamlRoot is not { } xamlRoot || canShow?.Invoke() == false)
            {
                return null;
            }

            dialog.XamlRoot = xamlRoot;
            ContentDialogResult result = await dialog.ShowAsync();
            return Volatile.Read(ref disposed) == 0 && Root.XamlRoot is not null
                ? result
                : null;
        }
        catch (Exception exception)
            when (Volatile.Read(ref disposed) != 0 || Root.XamlRoot is null)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "CloseDialogDuringTeardown",
                exception);
            return null;
        }
        finally
        {
            contentDialogGate.Release();
        }
    }

    private async Task ShowMessageDialogAsync(string title, string content)
    {
        if (Volatile.Read(ref disposed) != 0 || Root.XamlRoot is not { } xamlRoot)
        {
            return;
        }

        try
        {
            var dialog = new ContentDialog
            {
                XamlRoot = xamlRoot,
                Title = title,
                Content = content,
                CloseButtonText = LocalizedResources.Get("Common_Close", "Close"),
                DefaultButton = ContentDialogButton.Close,
            };
            await ShowContentDialogAsync(dialog);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "ShowDialog",
                exception);
        }
    }

    private void SetStopRazerServicesProgress(bool isBusy, string? busyLabel)
    {
        StopRazerServicesButton.IsEnabled = !isBusy;
        StopRazerServicesProgressRing.IsActive = isBusy;
        StopRazerServicesProgressRing.Visibility = isBusy
            ? Visibility.Visible
            : Visibility.Collapsed;
        StopRazerServicesIcon.Visibility = isBusy
            ? Visibility.Collapsed
            : Visibility.Visible;
        StopRazerServicesButtonLabel.Text = isBusy
            ? busyLabel ?? LocalizedResources.Get("Common_Working", "Working…")
            : LocalizedResources.Get("MainWindow_StopRazer_SoftwareStopButton", "Stop Razer software");
        AutomationProperties.SetName(
            StopRazerServicesButton,
            isBusy
                ? busyLabel ?? LocalizedResources.Get(
                    "MainWindow_StopRazer_WorkingAutomationName",
                    "Working with Razer services")
                : LocalizedResources.Get(
                    "MainWindow_StopRazer_SoftwareStopButton",
                    "Stop Razer software"));
    }

    private async void OnShutdownOpenBlade(object sender, RoutedEventArgs args)
    {
        var confirmation = new ContentDialog
        {
            XamlRoot = Root.XamlRoot,
            Title = LocalizedResources.Get("MainWindow_Shutdown_Title", "Shut down OpenBlade?"),
            Content = LocalizedResources.Get(
                "MainWindow_Shutdown_Content",
                "This stops the app, display helper, and hardware service. Reopen OpenBlade and use Start service in troubleshooting to turn it back on."),
            PrimaryButtonText = LocalizedResources.Get("MainWindow_Shutdown_PrimaryButton", "Shut down"),
            CloseButtonText = LocalizedResources.Get("Common_Cancel", "Cancel"),
            DefaultButton = ContentDialogButton.Close,
            PrimaryButtonStyle = (Style)Root.Resources["DestructiveButtonStyle"],
        };
        if (await ShowContentDialogAsync(confirmation) != ContentDialogResult.Primary)
        {
            return;
        }

        try
        {
            if (Microsoft.UI.Xaml.Application.Current is App app)
            {
                await app.ShutdownOpenBladeAsync();
            }
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "ShutdownOpenBlade",
                exception);
            await ShowMessageDialogAsync(
                LocalizedResources.Get("MainWindow_Shutdown_FailedTitle", "OpenBlade could not shut down"),
                LocalizedResources.Format("Common_ErrorWithDetails", "{0}", exception.Message));
        }
    }

    private async void OnStartOpenBlade(object sender, RoutedEventArgs args)
    {
        if (!ViewModel.IsServiceUnavailable || !StartOpenBladeButton.IsEnabled)
        {
            return;
        }

        SetStartOpenBladeProgress(isStarting: true);
        try
        {
            if (Microsoft.UI.Xaml.Application.Current is App app)
            {
                StartOpenBladeResult result = await app.StartOpenBladeAsync();
                if (result == StartOpenBladeResult.AlreadyRunning)
                {
                    SetStartOpenBladeProgress(isStarting: false);
                    await ShowMessageDialogAsync(
                        LocalizedResources.Get(
                            "MainWindow_Start_AlreadyRunningTitle",
                            "OpenBlade service is already running"),
                        LocalizedResources.Get(
                            "MainWindow_Start_AlreadyRunningBody",
                            "The tray will reconnect automatically. This can take a few seconds."));
                }
            }
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "StartOpenBlade",
                exception);
            await ShowMessageDialogAsync(
                LocalizedResources.Get("MainWindow_Start_FailedTitle", "OpenBlade could not start"),
                LocalizedResources.Format("Common_ErrorWithDetails", "{0}", exception.Message));
        }
        finally
        {
            if (Volatile.Read(ref disposed) == 0)
            {
                SetStartOpenBladeProgress(isStarting: false);
            }
        }
    }

    private void SetStartOpenBladeProgress(bool isStarting)
    {
        StartOpenBladeButton.IsEnabled = !isStarting;
        AutomationProperties.SetName(
            StartOpenBladeButton,
            isStarting
                ? LocalizedResources.Get("MainWindow_Start_Starting", "Starting service")
                : LocalizedResources.Get("MainWindow_Start_Button", "Start service"));
        StartOpenBladeProgressRing.IsActive = isStarting;
        StartOpenBladeProgressRing.Visibility = isStarting
            ? Visibility.Visible
            : Visibility.Collapsed;
        StartOpenBladeButtonLabel.Opacity = isStarting ? 0 : 1;
    }

    private async void OnExportProfiles(object sender, RoutedEventArgs args)
    {
        try
        {
            var picker = new FileSavePicker(AppWindow.Id)
            {
                SuggestedFileName = $"OpenBlade-profiles-{DateTime.Now:yyyy-MM-dd}",
                DefaultFileExtension = ".json",
                ShowOverwritePrompt = true,
                Title = LocalizedResources.Get("MainWindow_ProfileExport_Title", "Export OpenBlade profiles"),
            };
            picker.FileTypeChoices.Add(
                LocalizedResources.Get("MainWindow_ProfilePicker_JsonFiles", "JSON files"),
                [".json"]);

            PickFileResult? result = await picker.PickSaveFileAsync();
            if (result is null)
            {
                return;
            }

            string applicationVersion = OpenBladeProductVersion.Read(
                typeof(MainWindow).Assembly);
            string json = ProfileExportSerializer.Serialize(
                ViewModel.Profiles,
                applicationVersion,
                DateTimeOffset.UtcNow);
            await File.WriteAllTextAsync(result.Path, json);
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "ExportProfiles",
                exception);
            await ShowMessageDialogAsync(
                LocalizedResources.Get("MainWindow_ProfileExport_FailedTitle", "Profiles could not be exported"),
                LocalizedResources.Get(
                    "MainWindow_ProfileExport_FailedBody",
                    "OpenBlade could not save the selected JSON file."));
        }
    }

    private void ApplyDashboardPreferences(
        IReadOnlyList<DashboardCardPreference> preferences)
    {
        changingDashboardCards = true;
        try
        {
            foreach (DashboardCardOption option in DashboardCards)
            {
                option.PropertyChanged -= OnDashboardCardOptionChanged;
            }

            DashboardCards.Clear();
            foreach (DashboardCardOption option in
                     DashboardCardPreferenceDefaults.CreateOptions(preferences))
            {
                option.PropertyChanged += OnDashboardCardOptionChanged;
                DashboardCards.Add(option);
            }
        }
        finally
        {
            changingDashboardCards = false;
        }

        RefreshDashboardCards();
        UpdateDisplayRefreshState();
        UpdateGpuAppObservationState();
    }

    private void OnDashboardCardOptionChanged(
        object? sender,
        PropertyChangedEventArgs args)
    {
        if (changingDashboardCards || args.PropertyName != nameof(DashboardCardOption.IsPinned))
        {
            return;
        }

        RefreshDashboardCards();
        UpdateDisplayRefreshState();
        UpdateGpuAppObservationState();
        QueuePreferenceSave();
    }

    private void OnDashboardCardsCollectionChanged(
        object? sender,
        NotifyCollectionChangedEventArgs args)
    {
        if (changingDashboardCards)
        {
            return;
        }

        RefreshDashboardCards();
        UpdateDisplayRefreshState();
        UpdateGpuAppObservationState();
        QueuePreferenceSave();
    }

    private async void OnCustomizeDashboard(object sender, RoutedEventArgs args) =>
        await RunHandlerAsync(
            HandleCustomizeDashboardAsync,
            nameof(OnCustomizeDashboard));

    private async Task HandleCustomizeDashboardAsync()
    {
        if (dashboardCustomizerDialog is not null)
        {
            dashboardCustomizerRefresh?.Invoke();
            if (await ShowContentDialogAsync(dashboardCustomizerDialog) is null)
            {
                return;
            }

            ApplyDashboardCustomizerChanges();
            return;
        }

        var editorCards = new ObservableCollection<DashboardCardOption>();
        void LoadEditorFromDashboard()
        {
            editorCards.Clear();
            foreach (DashboardCardOption option in DashboardCards)
            {
                editorCards.Add(new DashboardCardOption(
                    option.Kind,
                    option.Label,
                    option.Description,
                    option.IsPinned));
            }

        }

        void ApplyEditorToDashboard()
        {
            changingDashboardCards = true;
            try
            {
                ApplyCustomizedOrder(
                    DashboardCards,
                    editorCards,
                    option => option.Kind,
                    (current, edited) => current.IsPinned = edited.IsPinned);
            }
            finally
            {
                changingDashboardCards = false;
            }

            UpdateDisplayRefreshState();
            UpdateGpuAppObservationState();
            QueuePreferenceSave();
            RefreshDashboardCards();
        }

        LoadEditorFromDashboard();
        dashboardCustomizerRefresh = LoadEditorFromDashboard;
        dashboardCustomizerApply = ApplyEditorToDashboard;

        ContentDialog dialog = CreateCustomizationDialog(
            LocalizedResources.Get("MainWindow_CustomizeDashboard_Title", "Customize Dashboard"),
            LocalizedResources.Get("MainWindow_CustomizeDashboard_AutomationName", "Dashboard cards"),
            LocalizedResources.Get(
                "MainWindow_CustomizeDashboard_Instructions",
                "Check cards to show. Drag them into the order you want."),
            editorCards,
            "DashboardCardOptionTemplate");
        dashboardCustomizerDialog = dialog;
        if (await ShowContentDialogAsync(dialog) is null)
        {
            return;
        }

        ApplyDashboardCustomizerChanges();
    }

    private void ApplyDashboardCustomizerChanges() =>
        dashboardCustomizerApply?.Invoke();

    private void OnCustomizeTrayDashboard(object sender, RoutedEventArgs args)
    {
        if (trayDashboardCustomizationActive)
        {
            return;
        }

        trayDashboardCustomizationActive = true;
        LoadTrayDashboardEditor(trayDashboardPreference);
        SettingsPage.Visibility = Visibility.Collapsed;
        TrayDashboardCustomizationPage.Visibility = Visibility.Visible;
        TrayDashboardCustomizationPage.ChangeView(null, 0, null, disableAnimation: true);
        TrayDashboardEditSessionChanged?.Invoke(true);
    }

    private void OnExitTrayDashboardCustomization(object sender, RoutedEventArgs args) =>
        EndTrayDashboardCustomization(showSettingsOverview: true);

    private void EndTrayDashboardCustomization(bool showSettingsOverview)
    {
        if (!trayDashboardCustomizationActive)
        {
            return;
        }

        trayDashboardCustomizationActive = false;
        TrayDashboardCustomizationPage.Visibility = Visibility.Collapsed;
        if (showSettingsOverview)
        {
            SettingsPage.Visibility = Visibility.Visible;
        }

        TrayDashboardEditSessionChanged?.Invoke(false);
    }

    private void LoadTrayDashboardEditor(TrayDashboardPreference preference) =>
        trayDashboardEditor.Load(preference);

    private void OnAddTrayDashboardControl(object sender, RoutedEventArgs args)
    {
        var flyout = new MenuFlyout();
        foreach (TrayDashboardControlOption option in trayDashboardEditor.AvailableControls)
        {
            var item = new MenuFlyoutItem
            {
                Text = option.Label,
                Tag = option,
            };
            item.Click += OnTrayDashboardControlAddItemClicked;
            flyout.Items.Add(item);
        }

        flyout.ShowAt((FrameworkElement)sender);
    }

    private void OnTrayDashboardControlAddItemClicked(
        object sender,
        RoutedEventArgs args)
    {
        if (sender is FrameworkElement { Tag: TrayDashboardControlOption option })
        {
            trayDashboardEditor.AddControl(option);
        }
    }

    private void OnRemoveTrayDashboardControl(object sender, RoutedEventArgs args)
    {
        if (sender is FrameworkElement { DataContext: TrayDashboardControlOption option })
        {
            trayDashboardEditor.RemoveControl(option);
        }
    }

    private void OnAddTrayDashboardSlider(object sender, RoutedEventArgs args)
    {
        var flyout = new MenuFlyout();
        foreach (TrayDashboardSliderOption option in trayDashboardEditor.AvailableSliders)
        {
            var item = new MenuFlyoutItem
            {
                Text = option.Label,
                Tag = option,
            };
            item.Click += OnTrayDashboardSliderAddItemClicked;
            flyout.Items.Add(item);
        }

        flyout.ShowAt((FrameworkElement)sender);
    }

    private void OnTrayDashboardSliderAddItemClicked(
        object sender,
        RoutedEventArgs args)
    {
        if (sender is FrameworkElement { Tag: TrayDashboardSliderOption option })
        {
            trayDashboardEditor.AddSlider(option);
        }
    }

    private void OnRemoveTrayDashboardSlider(object sender, RoutedEventArgs args)
    {
        if (sender is FrameworkElement { DataContext: TrayDashboardSliderOption option })
        {
            trayDashboardEditor.RemoveSlider(option);
        }
    }

    private void OnResetTrayDashboard(object sender, RoutedEventArgs args) =>
        trayDashboardEditor.Reset();

    private void OnTrayDashboardEditorEditAccepted(TrayDashboardPreference preference) =>
        ApplyTrayDashboardPreference(preference, queueSave: true);

    private void UpdateTrayDashboardEditorAvailability()
    {
        AddTrayDashboardControlButton.IsEnabled = trayDashboardEditor.CanAddControl;
        AddTrayDashboardSliderButton.IsEnabled = trayDashboardEditor.CanAddSlider;
        TrayDashboardSliderCountText.Text =
            LocalizedResources.Format(
                "MainWindow_TrayDashboard_Count",
                "{0} of {1}",
                TrayDashboardEditorSliders.Count,
                TrayDashboardPreferenceDefaults.MaximumVisibleSliders);
        TrayDashboardStatusCountText.Text =
            LocalizedResources.Format(
                "MainWindow_TrayDashboard_Count",
                "{0} of {1}",
                trayDashboardEditor.VisibleStatusItemCount,
                TrayDashboardPreferenceDefaults.MaximumVisibleStatusItems);
    }

    private void ApplyTrayDashboardPreference(
        TrayDashboardPreference preference,
        bool queueSave)
    {
        trayDashboardPreference = TrayDashboardPreferenceDefaults.Normalize(preference);
        int previousSensors = Volatile.Read(ref trayDashboardLiveReadingSensors);
        int sensors = (int)TrayDashboardPreferenceDefaults.ResolveLiveReadingSensors(
            trayDashboardPreference);
        Volatile.Write(ref trayDashboardLiveReadingSensors, sensors);
        TrayDashboardPreferenceChanged?.Invoke(trayDashboardPreference);
        if (trayDashboardVisible && sensors != previousSensors)
        {
            visibleObservationLoop.StartOrWake();
        }
        if (queueSave)
        {
            QueuePreferenceSave();
        }
    }

    private void ApplyPageLayoutPreferences(
        IReadOnlyList<PageLayoutPreference> preferences)
    {
        changingPageSections = true;
        try
        {
            foreach (ObservableCollection<PageSectionOption> sections in pageSections.Values)
            {
                sections.CollectionChanged -= OnPageSectionsCollectionChanged;
                foreach (PageSectionOption section in sections)
                {
                    section.PropertyChanged -= OnPageSectionOptionChanged;
                }
            }

            pageSections.Clear();
            foreach (PageLayoutPreference layout in
                     PageLayoutPreferenceDefaults.Normalize(preferences))
            {
                var sections = new ObservableCollection<PageSectionOption>(
                    PageLayoutPreferenceDefaults.CreateOptions(
                        layout.Page,
                        layout.Sections));
                sections.CollectionChanged += OnPageSectionsCollectionChanged;
                foreach (PageSectionOption section in sections)
                {
                    section.PropertyChanged += OnPageSectionOptionChanged;
                }

                pageSections.Add(layout.Page, sections);
            }
        }
        finally
        {
            changingPageSections = false;
        }

        RefreshAllPageSections();
    }

    private void OnPageSectionOptionChanged(
        object? sender,
        PropertyChangedEventArgs args)
    {
        if (changingPageSections
            || args.PropertyName != nameof(PageSectionOption.IsVisible)
            || sender is not PageSectionOption option)
        {
            return;
        }

        CustomizablePageKind page = pageSections
            .First(pair => pair.Value.Contains(option))
            .Key;
        RefreshPageSections(page);
        QueuePreferenceSave();
    }

    private void OnPageSectionsCollectionChanged(
        object? sender,
        NotifyCollectionChangedEventArgs args)
    {
        if (changingPageSections
            || sender is not ObservableCollection<PageSectionOption> sections)
        {
            return;
        }

        CustomizablePageKind page = pageSections
            .First(pair => ReferenceEquals(pair.Value, sections))
            .Key;
        RefreshPageSections(page);
        QueuePreferenceSave();
    }

    private async void OnCustomizePageSections(object sender, RoutedEventArgs args) =>
        await RunHandlerAsync(
            () => HandleCustomizePageSectionsAsync(sender),
            nameof(OnCustomizePageSections));

    private async Task HandleCustomizePageSectionsAsync(object sender)
    {
        if (sender is not FrameworkElement element
            || element.Tag is not string pageName
            || !Enum.TryParse(pageName, ignoreCase: false, out CustomizablePageKind page)
            || (page == CustomizablePageKind.Lighting
                && !TryRegisterLightingPageSections())
            || !pageSections.TryGetValue(
                page,
                out ObservableCollection<PageSectionOption>? currentSections))
        {
            return;
        }

        var editorSections = new ObservableCollection<PageSectionOption>(
            currentSections.Select(section => new PageSectionOption(
                section.Kind,
                section.Label,
                section.Description,
                section.IsVisible)));
        ContentDialog dialog = CreateCustomizationDialog(
            LocalizedResources.Format(
                "MainWindow_CustomizePage_Title",
                "Customize {0}",
                GetCustomizablePageLabel(page)),
            LocalizedResources.Format(
                "MainWindow_CustomizePage_AutomationName",
                "{0} page sections",
                GetCustomizablePageLabel(page)),
            LocalizedResources.Get(
                "MainWindow_CustomizePage_Instructions",
                "Check sections to show. Drag them into the order you want."),
            editorSections,
            "PageSectionOptionTemplate");
        if (await ShowContentDialogAsync(dialog) is null)
        {
            return;
        }

        changingPageSections = true;
        try
        {
            ApplyCustomizedOrder(
                currentSections,
                editorSections,
                section => section.Kind,
                (current, edited) => current.IsVisible = edited.IsVisible);
        }
        finally
        {
            changingPageSections = false;
        }

        RefreshPageSections(page);
        QueuePreferenceSave();
    }

    private ContentDialog CreateCustomizationDialog<T>(
        string title,
        string automationName,
        string instructions,
        ObservableCollection<T> items,
        string itemTemplateKey,
        FrameworkElement? additionalContent = null,
        double maxListHeight = 480)
    {
        var reorderList = new Microsoft.UI.Xaml.Controls.ListView
        {
            ItemsSource = items,
            SelectionMode = ListViewSelectionMode.None,
            CanDragItems = true,
            CanReorderItems = true,
            ReorderMode = ListViewReorderMode.Enabled,
            AllowDrop = true,
            MaxHeight = maxListHeight,
            HorizontalAlignment = Microsoft.UI.Xaml.HorizontalAlignment.Stretch,
            HorizontalContentAlignment = Microsoft.UI.Xaml.HorizontalAlignment.Stretch,
            ItemTemplate = (DataTemplate)Root.Resources[itemTemplateKey],
            ItemContainerStyle = (Style)Root.Resources["DashboardReorderListItemStyle"],
        };
        AutomationProperties.SetName(reorderList, automationName);

        var content = new StackPanel { Width = 600, Spacing = 10 };
        content.Children.Add(new TextBlock
        {
            Text = instructions,
            Style = (Style)Root.Resources["SecondaryTextStyle"],
            TextWrapping = TextWrapping.Wrap,
        });
        content.Children.Add(reorderList);
        if (additionalContent is not null)
        {
            content.Children.Add(additionalContent);
        }

        return new ContentDialog
        {
            MinWidth = 640,
            XamlRoot = Root.XamlRoot,
            Title = title,
            Content = content,
            CloseButtonText = LocalizedResources.Get("Common_Done", "Done"),
            DefaultButton = ContentDialogButton.Close,
        };
    }

    private static void ApplyCustomizedOrder<TOption, TKey>(
        ObservableCollection<TOption> currentItems,
        IReadOnlyList<TOption> editedItems,
        Func<TOption, TKey> keySelector,
        Action<TOption, TOption> applyState)
        where TKey : notnull
    {
        for (int targetIndex = 0; targetIndex < editedItems.Count; targetIndex++)
        {
            TOption edited = editedItems[targetIndex];
            TKey key = keySelector(edited);
            int currentIndex = currentItems
                .Select((item, index) => (item, index))
                .First(pair => EqualityComparer<TKey>.Default.Equals(
                    keySelector(pair.item),
                    key))
                .index;
            if (currentIndex != targetIndex)
            {
                currentItems.Move(currentIndex, targetIndex);
            }

            applyState(currentItems[targetIndex], edited);
        }
    }

    private static string GetCustomizablePageLabel(CustomizablePageKind page) =>
        page switch
        {
            CustomizablePageKind.Profiles => LocalizedResources.Get("Navigation_Profiles", "Profiles"),
            CustomizablePageKind.Display => LocalizedResources.Get("Navigation_Display", "Display"),
            CustomizablePageKind.Laptop => LocalizedResources.Get("Navigation_Laptop", "Laptop"),
            CustomizablePageKind.Lighting => LocalizedResources.Get("Navigation_Lighting", "Lighting"),
            CustomizablePageKind.Settings => LocalizedResources.Get("Navigation_Settings", "Settings"),
            CustomizablePageKind.About => LocalizedResources.Get("Navigation_About", "About"),
            _ => throw new ArgumentOutOfRangeException(nameof(page), page, null),
        };

    private void RefreshAllPageSections()
    {
        foreach (CustomizablePageKind page in pageSections.Keys)
        {
            RefreshPageSections(page);
        }
    }

    private void RefreshPageSections(CustomizablePageKind page)
    {
        if (!pageSectionHosts.TryGetValue(
                page,
                out Microsoft.UI.Xaml.Controls.Panel? host)
            || !pageSections.TryGetValue(
                page,
                out ObservableCollection<PageSectionOption>? sections))
        {
            return;
        }

        FrameworkElement[] desiredSections = sections
            .Where(section => section.IsVisible)
            .Select(section => pageSectionPresentations[section.Kind])
            .ToArray();
        foreach (PageSectionOption option in sections)
        {
            FrameworkElement presentation = pageSectionPresentations[option.Kind];
            RegisterCardGroups(presentation, $"Page.{option.Kind}");
            liveReorder.Register(presentation, sections, option,
                origin => CanStartSectionReorder(origin, presentation));
        }
        var desiredSet = desiredSections.ToHashSet();

        foreach (FrameworkElement child in host.Children
                     .OfType<FrameworkElement>()
                     .Where(child => !desiredSet.Contains(child))
                     .ToArray())
        {
            host.Children.Remove(child);
        }

        foreach (FrameworkElement section in desiredSections)
        {
            if (section.Parent is Microsoft.UI.Xaml.Controls.Panel currentParent
                && !ReferenceEquals(currentParent, host))
            {
                currentParent.Children.Remove(section);
            }

            if (!host.Children.Contains(section))
            {
                host.Children.Add(section);
            }
        }

        for (int targetIndex = 0; targetIndex < desiredSections.Length; targetIndex++)
        {
            FrameworkElement section = desiredSections[targetIndex];
            int currentIndex = host.Children.IndexOf(section);
            if (currentIndex >= 0 && currentIndex != targetIndex)
            {
                host.Children.Move(
                    checked((uint)currentIndex),
                    checked((uint)targetIndex));
            }
        }
    }

    private void ApplyPrimaryNavigationPreferences(
        IReadOnlyList<PrimaryNavigationItemKind> preferences)
    {
        changingPrimaryNavigationItems = true;
        try
        {
            PrimaryNavigationItems.Clear();
            foreach (PrimaryNavigationItemKind kind in
                     PrimaryNavigationPreferenceDefaults.Normalize(preferences))
            {
                PrimaryNavigationItems.Add(new PrimaryNavigationItemOption(
                    kind,
                    GetPrimaryNavigationLabel(kind)));
            }
        }
        finally
        {
            changingPrimaryNavigationItems = false;
        }

        ApplyPrimaryNavigationOrder();
    }

    private void ApplyPrimaryNavigationOrder()
    {
        NavigationViewItem? selectedItem = MainNavigation.SelectedItem as NavigationViewItem;
        string destination = selectedItem?.Tag as string ?? "home";
        changingPrimaryNavigationOrder = true;
        try
        {
            for (int targetIndex = 0; targetIndex < PrimaryNavigationItems.Count; targetIndex++)
            {
                NavigationViewItem item = GetPrimaryNavigationItem(
                    PrimaryNavigationItems[targetIndex].Kind);
                liveReorder.Register(item, PrimaryNavigationItems, PrimaryNavigationItems[targetIndex]);
                int menuTargetIndex = targetIndex + 1;
                int currentIndex = MainNavigation.MenuItems.IndexOf(item);
                if (currentIndex < 0 || currentIndex == menuTargetIndex)
                {
                    continue;
                }

                MainNavigation.MenuItems.RemoveAt(currentIndex);
                MainNavigation.MenuItems.Insert(menuTargetIndex, item);
            }

            if (selectedItem is not null)
            {
                MainNavigation.SelectedItem = selectedItem;
            }
        }
        finally
        {
            changingPrimaryNavigationOrder = false;
        }

        ClearGlobalSearchArrival();
        ApplyNavigationDestination(destination);
    }

    private NavigationViewItem GetPrimaryNavigationItem(PrimaryNavigationItemKind kind) =>
        kind switch
        {
            PrimaryNavigationItemKind.Profiles => ProfilesNavigationItem,
            PrimaryNavigationItemKind.Telemetry => TelemetryNavigationItem,
            PrimaryNavigationItemKind.Laptop => LaptopNavigationItem,
            PrimaryNavigationItemKind.CoolingPad => CoolingPadNavigationItem,
            PrimaryNavigationItemKind.ThxAudio => ThxAudioNavigationItem,
            PrimaryNavigationItemKind.Lighting => LightingNavigationItem,
            PrimaryNavigationItemKind.Display => DisplayNavigationItem,
            PrimaryNavigationItemKind.Settings => SettingsNavigationItem,
            PrimaryNavigationItemKind.Labs => LabsNavigationItem,
            _ => throw new ArgumentOutOfRangeException(nameof(kind)),
        };

    private static string GetPrimaryNavigationLabel(PrimaryNavigationItemKind kind) =>
        kind switch
        {
            PrimaryNavigationItemKind.Profiles => LocalizedResources.Get("Navigation_Profiles", "Profiles"),
            PrimaryNavigationItemKind.Telemetry => LocalizedResources.Get("Navigation_Telemetry", "Telemetry"),
            PrimaryNavigationItemKind.Laptop => LocalizedResources.Get("Navigation_Laptop", "Laptop"),
            PrimaryNavigationItemKind.CoolingPad => LocalizedResources.Get("MainWindow_CoolingPadNavigationItemText.Content", "Cooling pad"),
            PrimaryNavigationItemKind.ThxAudio => LocalizedResources.Get("Navigation_ThxAudio", "THX Audio"),
            PrimaryNavigationItemKind.Lighting => LocalizedResources.Get("Navigation_Lighting", "Lighting"),
            PrimaryNavigationItemKind.Display => LocalizedResources.Get("Navigation_Display", "Display"),
            PrimaryNavigationItemKind.Settings => LocalizedResources.Get("Navigation_Settings", "Settings"),
            PrimaryNavigationItemKind.Labs => LocalizedResources.Get("MainWindow_LabsNavigationItem.Content", "Labs"),
            _ => throw new ArgumentOutOfRangeException(nameof(kind)),
        };

    private void OnPrimaryNavigationItemsCollectionChanged(
        object? sender,
        NotifyCollectionChangedEventArgs args)
    {
        if (changingPrimaryNavigationItems)
        {
            return;
        }

        ApplyPrimaryNavigationOrder();
        QueuePreferenceSave();
    }

    private void OnResetNavigationOrder(object sender, RoutedEventArgs args)
    {
        ApplyPrimaryNavigationPreferences(PrimaryNavigationPreferenceDefaults.Items);
        QueuePreferenceSave();
    }

    private async void OnChooseCustomAccentColor(object sender, RoutedEventArgs args) =>
        await RunHandlerAsync(
            HandleChooseCustomAccentColorAsync,
            nameof(OnChooseCustomAccentColor));

    private async Task HandleChooseCustomAccentColorAsync()
    {
        var picker = new ColorPicker
        {
            Color = AccentColorManager.ParseHexColor(customAccentColor),
            IsAlphaEnabled = false,
            IsAlphaSliderVisible = false,
            IsAlphaTextInputVisible = false,
            IsColorChannelTextInputVisible = true,
            IsHexInputVisible = true,
        };
        var dialog = new ContentDialog
        {
            XamlRoot = Root.XamlRoot,
            Title = LocalizedResources.Get("MainWindow_AccentPicker_Title", "Choose an accent color"),
            Content = picker,
            PrimaryButtonText = LocalizedResources.Get("MainWindow_AccentPicker_PrimaryButton", "Use color"),
            CloseButtonText = LocalizedResources.Get("Common_Cancel", "Cancel"),
            DefaultButton = ContentDialogButton.Primary,
        };
        if (await ShowContentDialogAsync(dialog) != ContentDialogResult.Primary)
        {
            return;
        }

        accentColorMode = AppAccentColorMode.Custom;
        customAccentColor = AccentColorManager.ToHexColor(picker.Color);
        OnPropertyChanged(nameof(SelectedAccentColorOption));
        ApplyAccentColorAndQueueSave();
    }

    private void RefreshDashboardCards()
    {
        if (!dashboardCardsReady)
        {
            return;
        }

        FrameworkElement[] desiredCards = DashboardCards
            .Where(option => option.IsPinned)
            .Select(GetOrCreateDashboardCard)
            .ToArray();
        foreach (DashboardCardOption option in DashboardCards.Where(option => option.IsPinned))
        {
            FrameworkElement presentation = GetOrCreateDashboardCard(option);
            RegisterCardGroups(presentation, $"Dashboard.{option.Kind}");
            liveReorder.Register(presentation, DashboardCards, option,
                origin => CanStartSectionReorder(origin, presentation));
        }
        var desiredSet = desiredCards.ToHashSet();

        foreach (FrameworkElement child in DashboardCardHost.Children
                     .OfType<FrameworkElement>()
                     .Where(child => !desiredSet.Contains(child))
                     .ToArray())
        {
            DashboardCardHost.Children.Remove(child);
        }

        foreach (FrameworkElement card in desiredCards)
        {
            if (!DashboardCardHost.Children.Contains(card))
            {
                DashboardCardHost.Children.Add(card);
            }
        }

        for (int targetIndex = 0; targetIndex < desiredCards.Length; targetIndex++)
        {
            FrameworkElement card = desiredCards[targetIndex];
            int currentIndex = DashboardCardHost.Children.IndexOf(card);
            if (currentIndex >= 0 && currentIndex != targetIndex)
            {
                DashboardCardHost.Children.Move(
                    checked((uint)currentIndex),
                    checked((uint)targetIndex));
            }
        }

        DashboardCardHost.RowDefinitions.Clear();
        for (int row = 0; row < desiredCards.Length; row++)
        {
            DashboardCardHost.RowDefinitions.Add(new RowDefinition
            {
                Height = GridLength.Auto,
            });
            Grid.SetRow(desiredCards[row], row);
        }

        DashboardEmptyState.Visibility = DashboardCards.Any(option => option.IsPinned)
            ? Visibility.Collapsed
            : Visibility.Visible;
    }

    private FrameworkElement GetOrCreateDashboardCard(DashboardCardOption option)
    {
        if (dashboardCardPresentations.TryGetValue(option.Kind, out FrameworkElement? card))
        {
            return card;
        }

        card = option.Kind == DashboardCardKind.DeviceStatus
            ? DeviceStatusCard
            : CreateDashboardLiveCard(option);
        dashboardCardPresentations.Add(option.Kind, card);
        return card;
    }

    private FrameworkElement CreateDashboardLiveCard(DashboardCardOption option)
    {
        string templateKey = option.Kind switch
        {
            DashboardCardKind.PowerMode => "DashboardPowerModeCardTemplate",
            DashboardCardKind.Fans => "DashboardFansCardTemplate",
            DashboardCardKind.Battery => "DashboardBatteryCardTemplate",
            DashboardCardKind.KeyboardBehavior => "DashboardKeyboardBehaviorCardTemplate",
            DashboardCardKind.StartupAnimation => "DashboardStartupAnimationCardTemplate",
            DashboardCardKind.Lighting => "DashboardLightingCardTemplate",
            DashboardCardKind.Display => "DashboardDisplayCardTemplate",
            _ => throw new ArgumentOutOfRangeException(
                nameof(option),
                option.Kind,
                "The dashboard card does not have a live template."),
        };

        object content = option.Kind == DashboardCardKind.Display
            ? DisplayViewModel
            : ViewModel;

        return new ContentControl
        {
            Content = content,
            ContentTemplate = (DataTemplate)Root.Resources[templateKey],
            HorizontalContentAlignment = Microsoft.UI.Xaml.HorizontalAlignment.Stretch,
        };
    }

    private void OnRootLoaded(object sender, RoutedEventArgs args)
    {
        if (Volatile.Read(ref disposed) != 0)
        {
            return;
        }

        rootLoaded.TrySetResult();
        RegisterPageSections();
        dashboardCardPresentations[DashboardCardKind.DeviceStatus] = DeviceStatusCard;
        dashboardCardsReady = true;
        RefreshDashboardCards();
        RefreshAllPageSections();
        UpdateDisplayRefreshState();
    }

    private void RegisterPageSections()
    {
        pageSectionHosts[CustomizablePageKind.Profiles] = ProfilesSectionHost;
        pageSectionHosts[CustomizablePageKind.Display] = DisplayCardsHost;
        pageSectionHosts[CustomizablePageKind.Laptop] = LaptopCardsHost;
        pageSectionHosts[CustomizablePageKind.Settings] = SettingsSectionHost;
        pageSectionHosts[CustomizablePageKind.About] = AboutSectionHost;
        foreach (Microsoft.UI.Xaml.Controls.Panel host in pageSectionHosts.Values)
        {
            ConfigureSectionHostTransitions(host);
        }

        pageSectionPresentations[PageSectionKind.ProfilesComparison] =
            ProfilesComparisonSection;
        pageSectionPresentations[PageSectionKind.ProfilesApplications] = ApplicationProfilesSection;
        pageSectionPresentations[PageSectionKind.DisplayControls] = DisplayCard;
        pageSectionPresentations[PageSectionKind.LaptopPowerMode] = PowerModeCard;
        pageSectionPresentations[PageSectionKind.LaptopFans] = FansCard;
        pageSectionPresentations[PageSectionKind.LaptopBattery] = BatteryCard;
        pageSectionPresentations[PageSectionKind.LaptopKeyboardBehavior] =
            KeyboardSection;
        pageSectionPresentations[PageSectionKind.LaptopStartupAnimation] =
            StartupAnimationCard;
        pageSectionPresentations[PageSectionKind.LaptopShortcutKeys] =
            ShortcutKeysSection;
        pageSectionPresentations[PageSectionKind.SettingsBehavior] =
            SettingsBehaviorSection;
        pageSectionPresentations[PageSectionKind.SettingsNotifications] =
            SettingsNotificationsSection;
        pageSectionPresentations[PageSectionKind.SettingsAppearance] =
            SettingsAppearanceSection;
        pageSectionPresentations[PageSectionKind.SettingsUpdates] =
            SettingsUpdatesSection;
        pageSectionPresentations[PageSectionKind.SettingsShutdown] =
            SettingsShutdownSection;
        pageSectionPresentations[PageSectionKind.AboutOverview] =
            AboutOverviewSection;
        pageSectionPresentations[PageSectionKind.AboutVersions] =
            AboutVersionsSection;
        pageSectionPresentations[PageSectionKind.AboutDeviceInformation] =
            AboutDeviceInformationSection;
        pageSectionPresentations[PageSectionKind.AboutSupport] =
            AboutSupportSection;
        pageSectionPresentations[PageSectionKind.AboutTroubleshooting] =
            AboutTroubleshootingSection;
        TryRegisterLightingPageSections();
    }

    private bool TryRegisterLightingPageSections()
    {
        if (pageSectionHosts.ContainsKey(CustomizablePageKind.Lighting))
        {
            return true;
        }

        LightingCard.ApplyTemplate();
        StackPanel? host = FindDescendant<StackPanel>(
            LightingCard,
            "LightingSectionHost");
        StackPanel? keyboard = FindDescendant<StackPanel>(
            LightingCard,
            "LightingKeyboardSection");
        StackPanel? logo = FindDescendant<StackPanel>(
            LightingCard,
            "LightingLogoSection");
        StackPanel? powerSaving = FindDescendant<StackPanel>(
            LightingCard,
            "LightingPowerSavingSection");
        StackPanel? touchpad = FindDescendant<StackPanel>(
            LightingCard,
            "LightingTouchpadSection");
        StackPanel? underGlass = FindDescendant<StackPanel>(
            LightingCard,
            "LightingUnderGlassSection");
        StackPanel? vaporChamber = FindDescendant<StackPanel>(
            LightingCard,
            "LightingVaporChamberSection");
        StackPanel? labControls = FindDescendant<StackPanel>(LightingCard, "LightingLabControls");
        if (host is null || keyboard is null || logo is null || powerSaving is null
            || touchpad is null || underGlass is null || vaporChamber is null || labControls is null)
        {
            return false;
        }

        // The shared dashboard template keeps these actions hidden. Their profile actions live here.
        labControls.Visibility = Visibility.Visible;
        pageSectionHosts[CustomizablePageKind.Lighting] = host;
        ConfigureSectionHostTransitions(host);
        pageSectionPresentations[PageSectionKind.LightingKeyboard] = keyboard;
        pageSectionPresentations[PageSectionKind.LightingLogo] = logo;
        pageSectionPresentations[PageSectionKind.LightingPowerSaving] = powerSaving;
        pageSectionPresentations[PageSectionKind.LightingTouchpad] = touchpad;
        pageSectionPresentations[PageSectionKind.LightingUnderGlass] = underGlass;
        pageSectionPresentations[PageSectionKind.LightingVaporChamber] = vaporChamber;
        RefreshKeyboardKeyColorsGrid();
        RefreshPageSections(CustomizablePageKind.Lighting);
        return true;
    }

    private static void ConfigureSectionHostTransitions(
        Microsoft.UI.Xaml.Controls.Panel host)
    {
        host.ChildrenTransitions =
        [
            new AddDeleteThemeTransition(),
            new RepositionThemeTransition
            {
                IsStaggeringEnabled = false,
            },
        ];
    }

    private static TElement? FindDescendant<TElement>(
        DependencyObject root,
        string name)
        where TElement : FrameworkElement
    {
        int childCount = Microsoft.UI.Xaml.Media.VisualTreeHelper.GetChildrenCount(root);
        for (int index = 0; index < childCount; index++)
        {
            DependencyObject child =
                Microsoft.UI.Xaml.Media.VisualTreeHelper.GetChild(root, index);
            if (child is TElement element
                && string.Equals(element.Name, name, StringComparison.Ordinal))
            {
                return element;
            }

            TElement? descendant = FindDescendant<TElement>(child, name);
            if (descendant is not null)
            {
                return descendant;
            }
        }

        return null;
    }

    private async void OnImportProfiles(object sender, RoutedEventArgs args)
    {
        try
        {
            var picker = new FileOpenPicker(AppWindow.Id)
            {
                Title = LocalizedResources.Get("MainWindow_ProfileImport_PickerTitle", "Import OpenBlade profiles"),
            };
            picker.FileTypeFilter.Add(".json");

            PickFileResult? result = await picker.PickSingleFileAsync();
            if (result is null)
            {
                return;
            }

            ProfileSet profiles = await ProfileImportReader.ReadAsync(result.Path);
            var confirmation = new ContentDialog
            {
                XamlRoot = Root.XamlRoot,
                Title = LocalizedResources.Get("MainWindow_ProfileImport_ConfirmTitle", "Import profiles?"),
                Content = LocalizedResources.Get(
                    "MainWindow_ProfileImport_ConfirmBody",
                    "This replaces the saved AC, low-power, battery, and battery-protection profiles. Current hardware settings are not changed until you apply or switch profiles."),
                PrimaryButtonText = LocalizedResources.Get("Common_Import", "Import"),
                CloseButtonText = LocalizedResources.Get("Common_Cancel", "Cancel"),
                DefaultButton = ContentDialogButton.Primary,
            };
            if (await ShowContentDialogAsync(confirmation) != ContentDialogResult.Primary)
            {
                return;
            }

            if (!await ViewModel.ImportProfilesAsync(profiles, CancellationToken.None))
            {
                throw new InvalidOperationException(string.IsNullOrWhiteSpace(ViewModel.OperationStatusMessage)
                    ? LocalizedResources.Get(
                        "MainWindow_ProfileImport_UnavailableSettings",
                        "The imported profiles include settings that are unavailable on this laptop.")
                    : ViewModel.OperationStatusMessage);
            }
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "ImportProfiles",
                exception);
            await ShowMessageDialogAsync(
                LocalizedResources.Get("MainWindow_ProfileImport_FailedTitle", "Profiles could not be imported"),
                LocalizedResources.Format("Common_ErrorWithDetails", "{0}", exception.Message));
        }
    }

    private void EnsureKeyboardKeyColorsGridInitialized()
    {
        if (keyboardKeyColorGridInitialized
            || !rootLoaded.Task.IsCompleted
            || !ViewModel.SupportsRz090529KeyColorEditor
            || !pageSectionPresentations.TryGetValue(PageSectionKind.LightingKeyboard, out FrameworkElement? keyboardSection))
        {
            return;
        }

        Grid? keyboardGrid = FindDescendant<Grid>(keyboardSection, "KeyboardKeyColorsGridHost");
        if (keyboardGrid is null)
        {
            return;
        }

        for (int column = 0; column < Rz090529KeyboardLightingLayout.Columns; column++)
        {
            keyboardGrid.ColumnDefinitions.Add(
                new ColumnDefinition { Width = GridLength.Auto, MinWidth = 44 });
        }
        for (int row = 0; row < Rz090529KeyboardLightingLayout.Rows; row++)
        {
            keyboardGrid.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        }

        for (int slot = 0; slot < Rz090529KeyboardLightingLayout.SlotCount; slot++)
        {
            if (!Rz090529KeyboardLightingLayout.IsKeySlot(slot))
            {
                continue;
            }

            string label = KeyboardKeyColorEditor.GetKeyLabel(slot);
            var keyButton = new Microsoft.UI.Xaml.Controls.Button
            {
                Style = AppTypography.RequireStyle("AppToolbarButtonStyle"),
                MinWidth = 44,
                MinHeight = 40,
                Padding = new Thickness(1),
                Content = label,
                Tag = slot,
            };
            AutomationProperties.SetName(keyButton, label);
            ToolTipService.SetToolTip(keyButton, label);
            keyButton.Click += OnKeyboardKeyColorKeyClick;
            Grid.SetRow(keyButton, slot / Rz090529KeyboardLightingLayout.Columns);
            Grid.SetColumn(keyButton, slot % Rz090529KeyboardLightingLayout.Columns);
            keyboardGrid.Children.Add(keyButton);
            keyboardKeyColorButtons.Add(slot, keyButton);
        }

        keyboardKeyColorGridInitialized = true;
    }

    private void RefreshKeyboardKeyColorsGrid()
    {
        EnsureKeyboardKeyColorsGridInitialized();
        if (!keyboardKeyColorGridInitialized || !ViewModel.SupportsRz090529KeyColorEditor)
        {
            return;
        }

        try
        {
            var editor = KeyboardKeyColorEditor.FromDraft(ViewModel.LightingDraft);
            var colors = editor.Colors;
            foreach ((int slot, Microsoft.UI.Xaml.Controls.Button button) in keyboardKeyColorButtons)
            {
                SetKeyButtonColor(button, ToWindowsColor(colors[slot]));
            }
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "RefreshKeyboardKeyColorsGrid",
                exception);
        }
    }

    private async void OnKeyboardKeyColorKeyClick(object sender, RoutedEventArgs args)
    {
        if (sender is not Microsoft.UI.Xaml.Controls.Button { Tag: int slot }
            || !ViewModel.SupportsRz090529KeyColorEditor)
        {
            return;
        }

        try
        {
            PowerSource source = ViewModel.ProfilePowerSource;
            LightingSettings draft = ViewModel.LightingDraft;
            var editor = KeyboardKeyColorEditor.FromDraft(draft);
            string label = KeyboardKeyColorEditor.GetKeyLabel(slot);
            var colorPicker = new ColorPicker
            {
                IsAlphaEnabled = false,
                Color = ToWindowsColor(editor.Colors[slot]),
                HorizontalAlignment = Microsoft.UI.Xaml.HorizontalAlignment.Stretch,
            };
            var pickerContent = new StackPanel { Spacing = 12 };
            bool canApply = ViewModel.CanApplyRz090529KeyColors;
            if (!canApply)
            {
                var unavailableMessage = new TextBlock
                {
                    Text = ViewModel.LightingControlUnavailableMessage,
                    TextWrapping = TextWrapping.Wrap,
                };
                AppTypography.Apply(unavailableMessage, AppTypography.Body);
                pickerContent.Children.Add(unavailableMessage);
            }
            pickerContent.Children.Add(colorPicker);
            var dialog = new ContentDialog
            {
                XamlRoot = Root.XamlRoot,
                Title = LocalizedResources.Format(
                    "MainWindow_KeyColorEditor_SelectedKey",
                    "Selected key: {0}",
                    label),
                Content = pickerContent,
                IsPrimaryButtonEnabled = canApply,
                PrimaryButtonText = LocalizedResources.Get(
                    "MainWindow_KeyColorEditor_Apply",
                    "Apply colors"),
                CloseButtonText = LocalizedResources.Get("Common_Cancel", "Cancel"),
                DefaultButton = ContentDialogButton.Primary,
            };
            if (await ShowContentDialogAsync(dialog) != ContentDialogResult.Primary)
            {
                return;
            }

            if (ViewModel.ProfilePowerSource != source || ViewModel.LightingDraft != draft)
            {
                throw new InvalidOperationException(LocalizedResources.Get(
                    "MainWindow_KeyColorEditor_DraftChanged",
                    "Lighting settings changed while the picker was open. Open it again to edit the current settings."));
            }

            RgbColor color = new(colorPicker.Color.R, colorPicker.Color.G, colorPicker.Color.B);
            if (editor.Colors[slot] == color)
            {
                return;
            }

            editor.SetKeyColor(slot, color);
            var preset = new KeyboardLightingPreset(
                Name: LocalizedResources.Get("MainWindow_KeyColorEditor_PresetName", "Custom key colors"),
                Author: "OpenBlade",
                Description: null,
                Revision: 1,
                Lighting: editor.BuildLightingSettings());
            if (!ViewModel.CanApplyRz090529KeyColors || !ViewModel.TryImportKeyboardLighting(preset))
            {
                throw new InvalidOperationException(LocalizedResources.Get(
                    "MainWindow_LightingImport_ControlUnavailable",
                    "Lighting control became unavailable before the preset could be imported."));
            }
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "EditKeyboardKeyColor",
                exception);
            await ShowMessageDialogAsync(
                LocalizedResources.Get(
                    "MainWindow_KeyColorEditor_FailedTitle",
                    "Keyboard colors could not be applied"),
                LocalizedResources.Format("Common_ErrorWithDetails", "{0}", exception.Message));
        }
    }

    private static Windows.UI.Color ToWindowsColor(RgbColor color) =>
        Windows.UI.Color.FromArgb(255, color.Red, color.Green, color.Blue);

    private static void SetKeyButtonColor(Microsoft.UI.Xaml.Controls.Button button, Windows.UI.Color color)
    {
        button.Background = new SolidColorBrush(color);
        int luminance = (color.R * 299 + color.G * 587 + color.B * 114) / 1000;
        button.Foreground = new SolidColorBrush(luminance >= 140
            ? Windows.UI.Color.FromArgb(255, 0, 0, 0)
            : Windows.UI.Color.FromArgb(255, 255, 255, 255));
    }

    private async void OnImportKeyboardLighting(object sender, RoutedEventArgs args)
    {
        if (!ViewModel.CanControlLighting)
        {
            return;
        }

        try
        {
            var picker = new FileOpenPicker(AppWindow.Id)
            {
                Title = LocalizedResources.Get(
                    "MainWindow_LightingImport_PickerTitle",
                    "Import OpenBlade keyboard lighting"),
            };
            picker.FileTypeFilter.Add(".oblight");
            picker.FileTypeFilter.Add(".chroma");
            picker.FileTypeFilter.Add(".json");

            PickFileResult? result = await picker.PickSingleFileAsync();
            if (result is null)
            {
                return;
            }

            bool isChroma = string.Equals(
                Path.GetExtension(result.Path),
                ".chroma",
                StringComparison.OrdinalIgnoreCase);
            int maximumFileSize = isChroma
                ? RazerChromaFileAdapter.MaximumFileSizeBytes
                : KeyboardLightingFileSerializer.MaximumFileSizeBytes;
            byte[] content = await ReadBoundedKeyboardLightingFileAsync(
                result.Path,
                maximumFileSize);
            KeyboardLightingPreset preset = isChroma
                ? RazerChromaFileAdapter.Deserialize(
                    content,
                    Path.GetFileNameWithoutExtension(result.Path),
                    ViewModel.Capabilities.KeyboardLightingLayoutId,
                    ViewModel.Capabilities.Blade18KeyboardLayoutId,
                    ViewModel.Capabilities.Blade14KeyboardEdition)
                : KeyboardLightingFileSerializer.Deserialize(content);
            if (!ViewModel.CanImportKeyboardLighting(preset))
            {
                throw new InvalidDataException(
                    LocalizedResources.Format(
                        "MainWindow_LightingImport_EffectUnavailable",
                        "The {0} effect is unavailable on this laptop right now.",
                        preset.Lighting.Effect));
            }

            string effect = ViewModel.AvailableLightingEffectOptions
                .First(option => option.Effect == preset.Lighting.Effect)
                .Label;
            string brightness = preset.Lighting.Effect == LightingEffect.Off
                ? LocalizedResources.Get("MainWindow_LightingImport_Off", "off")
                : LocalizedResources.Format(
                    "MainWindow_LightingImport_Brightness",
                    "{0}% brightness",
                    preset.Lighting.Brightness);
            var confirmation = new ContentDialog
            {
                XamlRoot = Root.XamlRoot,
                Title = LocalizedResources.Get(
                    "MainWindow_LightingImport_ConfirmTitle",
                    "Import keyboard lighting?"),
                Content = LocalizedResources.Format(
                    "MainWindow_LightingImport_ConfirmBody",
                    "{0} uses the {1} effect at {2}. Importing applies it as an unsaved change to the active power profile.",
                    preset.Name,
                    effect,
                    brightness)
                    + (string.IsNullOrWhiteSpace(preset.ImportWarning)
                        ? string.Empty
                        : LocalizedResources.Format(
                            "MainWindow_LightingImport_Warning",
                            "\n\n{0}",
                            preset.ImportWarning)),
                PrimaryButtonText = LocalizedResources.Get(
                    "MainWindow_LightingImport_ImportApplyButton",
                    "Import and apply"),
                CloseButtonText = LocalizedResources.Get("Common_Cancel", "Cancel"),
                DefaultButton = ContentDialogButton.Primary,
            };
            if (await ShowContentDialogAsync(confirmation) != ContentDialogResult.Primary)
            {
                return;
            }

            if (!ViewModel.TryImportKeyboardLighting(preset))
            {
                throw new InvalidDataException(
                    LocalizedResources.Get(
                        "MainWindow_LightingImport_ControlUnavailable",
                        "Lighting control became unavailable before the preset could be imported."));
            }

            // The imported draft raises LightingDraft and IsLightingApplyPending.
            // The shared property-change handler schedules the same debounced
            // hardware commit used by direct Lighting-page edits.
        }
        catch (Exception exception)
        {
            DiagnosticTrace.TraceException(
                "OpenBlade.Tray.MainWindow",
                "ImportKeyboardLighting",
                exception);
            await ShowMessageDialogAsync(
                LocalizedResources.Get(
                    "MainWindow_LightingImport_FailedTitle",
                    "Keyboard lighting could not be imported"),
                LocalizedResources.Format("Common_ErrorWithDetails", "{0}", exception.Message));
        }
    }

    private static async Task<byte[]> ReadBoundedKeyboardLightingFileAsync(
        string path,
        int maximum)
    {
        ArgumentOutOfRangeException.ThrowIfNegativeOrZero(maximum);
        await using var stream = new FileStream(
            path,
            FileMode.Open,
            FileAccess.Read,
            FileShare.Read,
            bufferSize: 4096,
            useAsync: true);
        if (stream.Length > maximum)
        {
            throw new InvalidDataException(
                LocalizedResources.Format(
                    "MainWindow_LightingImport_FileTooLarge",
                    "The selected lighting file cannot exceed {0}.",
                    FormatFileSize(maximum)));
        }

        byte[] buffer = new byte[maximum + 1];
        int length = 0;
        while (length < buffer.Length)
        {
            int read = await stream.ReadAsync(buffer.AsMemory(length));
            if (read == 0)
            {
                break;
            }
            length += read;
        }

        if (length > maximum)
        {
            throw new InvalidDataException(
                LocalizedResources.Format(
                    "MainWindow_LightingImport_FileTooLarge",
                    "The selected lighting file cannot exceed {0}.",
                    FormatFileSize(maximum)));
        }
        return buffer.AsSpan(0, length).ToArray();
    }

    private static string FormatFileSize(int bytes) => bytes >= 1024 * 1024
        ? $"{bytes / (1024 * 1024)} MiB"
        : $"{bytes / 1024} KiB";

    private void OnRootSizeChanged(object sender, SizeChangedEventArgs args)
    {
        UpdateDashboardLayout(args.NewSize.Width);
        UpdateProfilesLayout(args.NewSize.Width);
    }

    private void OnDashboardSingleLineTitleSizeChanged(
        object sender,
        SizeChangedEventArgs args)
    {
        if (sender is TextBlock title)
        {
            UpdateDashboardTextRowPadding(title, args.NewSize.Height);
        }
    }

    private void OnDashboardTextStackSizeChanged(
        object sender,
        SizeChangedEventArgs args)
    {
        if (sender is StackPanel textStack
            && textStack.Children.OfType<TextBlock>().FirstOrDefault() is TextBlock title)
        {
            UpdateDashboardTextRowPadding(title, args.NewSize.Height);
        }
    }

    private void UpdateDashboardTextRowPadding(TextBlock title, double textHeight)
    {
        if (FindVisualAncestor<Border>(title) is not Border row)
        {
            return;
        }

        double singleLineHeight = dashboardTitleHeightCache.GetOrMeasure(
            dashboardTextSettings.TextScaleFactor,
            () => MeasureSingleLineTitleHeight(title));
        Thickness padding = SingleLineTextMeasurementCache.IsWrapped(
            textHeight,
            singleLineHeight)
            ? (Thickness)Root.Resources["DashboardWrappedTitleRowPadding"]
            : (Thickness)Root.Resources["DashboardSingleLineRowPadding"];
        if (!row.Padding.Equals(padding))
        {
            row.Padding = padding;
        }
    }

    private static double MeasureSingleLineTitleHeight(TextBlock title)
    {
        var singleLineProbe = new TextBlock
        {
            Text = title.Text,
            Style = title.Style,
            TextWrapping = TextWrapping.NoWrap,
            MaxLines = 1,
            IsTextScaleFactorEnabled = title.IsTextScaleFactorEnabled,
            Language = title.Language,
            FlowDirection = title.FlowDirection,
        };
        singleLineProbe.Measure(new Windows.Foundation.Size(
            double.PositiveInfinity,
            double.PositiveInfinity));
        return singleLineProbe.DesiredSize.Height;
    }

    private static T? FindVisualAncestor<T>(DependencyObject child)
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

    private void UpdateDashboardLayout(double fallbackWidth = double.NaN)
    {
        if (Volatile.Read(ref disposed) != 0)
        {
            return;
        }

        double effectiveWidth = HomePage.ActualWidth > 0
            ? HomePage.ActualWidth
            : double.IsFinite(fallbackWidth)
                ? fallbackWidth
                : Root.ActualWidth;
        bool stack = effectiveWidth < DashboardStackThresholdDip;
        if (dashboardIsStacked == stack)
        {
            return;
        }

        dashboardIsStacked = stack;
        AttentionIndicatorLabel.Visibility = stack
            ? Visibility.Collapsed
            : Visibility.Visible;
        AttentionIndicator.Padding = stack
            ? new Thickness(7, 3, 7, 3)
            : new Thickness(10, 3, 10, 3);
    }

    private void UpdateProfilesLayout(double fallbackWidth = double.NaN)
    {
        if (Volatile.Read(ref disposed) != 0
            || Root.FindName("ProfilesComparisonLayout") is not FrameworkElement comparisonLayout
            || Root.FindName("ProfilesCompactLayout") is not FrameworkElement compactLayout)
        {
            return;
        }

        double effectiveWidth = ProfilesPage.ActualWidth > 0
            ? ProfilesPage.ActualWidth
            : double.IsFinite(fallbackWidth)
                ? fallbackWidth
                : Root.ActualWidth;
        bool useCompactLayout = effectiveWidth < ProfilesStackThresholdDip;
        if (profilesUseCompactLayout == useCompactLayout)
        {
            return;
        }

        profilesUseCompactLayout = useCompactLayout;
        if (useCompactLayout)
        {
            ViewModel.SelectActiveProfileComparison();
        }
        comparisonLayout.Visibility = useCompactLayout
            ? Visibility.Collapsed
            : Visibility.Visible;
        compactLayout.Visibility = useCompactLayout
            ? Visibility.Visible
            : Visibility.Collapsed;
    }

    [DllImport("user32.dll")]
    private static extern uint GetDpiForWindow(nint hwnd);
}
