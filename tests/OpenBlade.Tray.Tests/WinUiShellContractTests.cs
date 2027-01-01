using System.Runtime.CompilerServices;
using System.Xml.Linq;

namespace OpenBlade.Tray.Tests;

public sealed class WinUiShellContractTests
{
    [Theory]
    [InlineData("LightingEffectPicker", "IsKeyboardEffectSelectionVisible")]
    [InlineData("ImportKeyboardLightingPresetCard", "ShowLightingEffectLabControls")]
    [InlineData("LightingRefreshRateCard", "ShowLightingEffectLabControls")]
    public void GlobalSearchLightingRowsShareTheirCanonicalVisibilityGate(string rowId, string predicate)
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement row = document.Descendants().Single(element => element.Name.LocalName == "Border"
            && element.Attributes().Any(attribute => attribute.Name.LocalName is "Name" or "CardReorder.CardId"
                && attribute.Value == rowId));
        Assert.Equal("{x:Bind " + predicate + ", Mode=OneWay}", row.Attribute("Visibility")?.Value);

        // Before a canonical template is realized, search cannot consult the
        // live row. Its explicit predicate must enforce the same capability gate.
        string catalog = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.GlobalSearchCatalog.cs");
        int start = catalog.IndexOf("\"" + rowId + "\"", StringComparison.Ordinal);
        Assert.True(start >= 0);
        int end = catalog.IndexOf(");", start, StringComparison.Ordinal);
        Assert.True(end > start);
        Assert.Contains("ViewModel.ShowOpenBladeKeyboardLightingControls && ViewModel." + predicate,
            catalog[start..end], StringComparison.Ordinal);
    }

    [Fact]
    public void LocalDimmingCardReusesTheSharedRowAndStaysOutsideTheDisplaySectionHost()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement card = NamedElement(document, "Border", "LocalDimmingCard");
        XElement host = NamedElement(document, "StackPanel", "DisplayCardsHost");
        XElement button = NamedElement(document, "Button", "LocalDimmingTurnOffButton");

        // The section host removes children it does not know, so the card is a sibling.
        Assert.DoesNotContain(host, card.Ancestors());
        Assert.Equal(host.Parent, card.Parent);
        Assert.Equal("{StaticResource SettingsGroupStyle}", Attribute(card, "Style"));
        Assert.Equal("{x:Bind ViewModel.ShowLocalDimmingClear, Mode=OneWay}", Attribute(card, "Visibility"));
        XElement row = Assert.Single(card.Elements(), element => element.Name.LocalName == "Border");
        Assert.Equal("{StaticResource SettingsLastRowStyle}", Attribute(row, "Style"));
        Assert.Null(Attribute(row, "Background"));
        Assert.Contains(row, button.Ancestors());
        Assert.Equal("{StaticResource AppCommandButtonStyle}", Attribute(button, "Style"));
        Assert.Equal("{x:Bind ViewModel.ClearLocalDimmingCommand}", Attribute(button, "Command"));
        // The Clear result shows on the card itself, collapsed when empty.
        XElement status = NamedElement(document, "TextBlock", "LocalDimmingStatusText");
        Assert.Contains(row, status.Ancestors());
        Assert.Equal("{x:Bind ViewModel.LocalDimmingStatusMessage, Mode=OneWay}", Attribute(status, "Text"));
        Assert.Equal("{x:Bind ViewModel.HasLocalDimmingStatusMessage, Mode=OneWay}", Attribute(status, "Visibility"));
        Assert.Equal("Wrap", Attribute(status, "TextWrapping"));
    }

    [Fact]
    public void DisplayModeRowsAreReadOnlyAndReuseTheSharedRows()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement card = NamedElement(document, "Border", "DisplayModesCard");
        XElement host = NamedElement(document, "StackPanel", "DisplayCardsHost");
        XElement gpu = NamedElement(document, "Border", "GpuModeRow");
        XElement panel = NamedElement(document, "Border", "PanelModeRow");

        // The section host removes children it does not know, so the card is a sibling.
        Assert.DoesNotContain(host, card.Ancestors());
        Assert.Equal(host.Parent, card.Parent);
        Assert.Equal("{StaticResource SettingsGroupStyle}", Attribute(card, "Style"));
        Assert.Equal("{x:Bind ViewModel.ShowDisplayModes, Mode=OneWay}", Attribute(card, "Visibility"));
        Assert.Equal("{StaticResource SettingsLastRowStyle}", Attribute(gpu, "Style"));
        Assert.Equal("{StaticResource SettingsLastNeutralSubcardStyle}", Attribute(panel, "Style"));
        Assert.Equal("{x:Bind ViewModel.ShowGpuMode, Mode=OneWay}", Attribute(gpu, "Visibility"));
        Assert.Equal("{x:Bind ViewModel.ShowNativePanelMode, Mode=OneWay}", Attribute(panel, "Visibility"));
        foreach ((XElement row, string value, string property) in new[]
            { (gpu, "GpuMode", "GpuMode"), (panel, "PanelMode", "NativePanelMode") })
        {
            Assert.Contains(card, row.Ancestors());
            Assert.Null(Attribute(row, "Background"));
            Assert.Null(Attribute(row, "Padding"));
            XElement text = NamedElement(document, "TextBlock", value + "Value");
            Assert.Contains(row, text.Ancestors());
            Assert.Equal("{StaticResource AppDataTextStyle}", Attribute(text, "Style"));
            Assert.Equal($"{{x:Bind ViewModel.Has{property}Reading, Mode=OneWay}}", Attribute(text, "Visibility"));
            // An unread value looks like the unavailable brightness on the same page.
            XElement unknown = NamedElement(document, "TextBlock", value + "UnknownValue");
            Assert.Contains(row, unknown.Ancestors());
            Assert.Equal("{StaticResource SecondaryTextStyle}", Attribute(unknown, "Style"));
            Assert.Equal($"{{x:Bind ViewModel.Is{property}Unknown, Mode=OneWay}}", Attribute(unknown, "Visibility"));
        }
        // There is no setter, so the card holds text and layout only.
        Assert.All(card.Descendants().Where(element => !element.Name.LocalName.Contains('.')),
            element => Assert.Contains(element.Name.LocalName,
                new[] { "StackPanel", "Border", "Grid", "ColumnDefinition", "TextBlock" }));
    }

    [Fact]
    public void WindowsBatteryReportLivesOutsideCollectionControlsAndKeepsDetailsOptional()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement report = NamedElement(document, "Expander", "BatteryHistorySection");
        XElement telemetry = NamedElement(document, "ScrollViewer", "TelemetryPage");
        XElement controls = NamedElement(document, "StackPanel", "TelemetryContent");
        XElement body = NamedElement(document, "StackPanel", "BatteryHistoryReportBody");
        XElement details = NamedElement(document, "Expander", "BatteryHistoryDetails");

        Assert.Contains(telemetry, report.Ancestors());
        Assert.DoesNotContain(controls, report.Ancestors());
        Assert.Equal("False", (string?)report.Attribute("IsExpanded"));
        Assert.Equal("Collapsed", (string?)body.Attribute("Visibility"));
        Assert.Contains(body, details.Ancestors());
        Assert.Equal("False", (string?)details.Attribute("IsExpanded"));
        Assert.DoesNotContain("OnPreviewLongBatteryLife", document.ToString(), StringComparison.Ordinal);
    }
    [Fact]
    public void TelemetryCaptureRoutesCoverCompactControlsAndRightEdgeInspection()
    {
        string app = ReadRepositoryFile(
            "src", "OpenBlade.Tray", "App.DeveloperHarness.cs");
        string features = ReadRepositoryFile(
            "src", "OpenBlade.Tray", "MainWindow.FeatureSnapshots.cs");
        string capture = ReadRepositoryFile(
            "build", "Capture-LocalizationSnapshots.ps1");
        string catalog = ReadRepositoryFile(
            "build", "localization", "TranslatorScreenshotMap.json");

        foreach (string route in new[] { "telemetry-disabled", "telemetry-controls-narrow", "telemetry-hover-edge", "telemetry-recording", "telemetry-replay", "telemetry-battery-report", "telemetry-battery-report-narrow", "telemetry-battery-report-details" })
        {
            if (!route.StartsWith("telemetry-battery-report", StringComparison.Ordinal))
            {
                Assert.Contains($"\"{route}\"", app, StringComparison.Ordinal);
            }
            Assert.Contains($"case \"{route}\":", features, StringComparison.Ordinal);
            Assert.Contains($"'{route}'", capture, StringComparison.Ordinal);
            Assert.Contains($"main-{route}.png", catalog, StringComparison.Ordinal);
        }

        Assert.Contains("StartsWith(\"telemetry-battery-report\", StringComparison.Ordinal)", app, StringComparison.Ordinal);
        Assert.Contains(
            "destination is \"telemetry-narrow\" or \"telemetry-controls-narrow\"",
            app,
            StringComparison.Ordinal);
        Assert.Contains(
            "destination == \"telemetry-hover-edge\" ? 1 : 0.4",
            features,
            StringComparison.Ordinal);
    }

    [Fact]
    public void CaptureSectionScrollsAreReappliedAfterLayoutAndVerified()
    {
        // Nightly run 46324155631 captured the battery report details unscrolled in a
        // fresh process: the scroll was requested before the expanded sections had layout.
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.DeveloperHarness.cs");
        string features = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.FeatureSnapshots.cs");
        string coolingPad = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.CoolingPadSnapshots.cs");
        string snapTap = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.SnapTap.cs");
        string shell = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");

        foreach (string section in new[] { "ApplicationProfilesSection", "BatteryHistorySection" })
        {
            Assert.Contains($"BringLocalizationSnapshotSectionIntoView({section});", features, StringComparison.Ordinal);
            Assert.DoesNotContain($"{section}.StartBringIntoView(", features, StringComparison.Ordinal);
        }
        Assert.Contains("BringLocalizationSnapshotSectionIntoView(CoolingPadSection);", coolingPad, StringComparison.Ordinal);
        Assert.DoesNotContain("StartBringIntoView(", coolingPad, StringComparison.Ordinal);
        Assert.Contains("BringLocalizationSnapshotSectionIntoView(KeyboardSection);", snapTap, StringComparison.Ordinal);
        Assert.Contains("BringLocalizationSnapshotSectionIntoView(KeyboardSection);", shell, StringComparison.Ordinal);

        int reapply = app.IndexOf("snapshotMainWindow.ReapplyLocalizationSnapshotScroll()", StringComparison.Ordinal);
        int verify = app.IndexOf("MainWindow.VerifyLocalizationSnapshotScroll(scrollTarget);", StringComparison.Ordinal);
        int save = app.IndexOf("$\"main-{destination}.png\"", StringComparison.Ordinal);
        Assert.True(reapply >= 0 && verify > reapply && save > verify,
            "The main capture must re-request the section scroll after layout and verify it before saving.");
        Assert.Contains("localizationSnapshotScrollTarget = null;", features, StringComparison.Ordinal);
    }

    [Fact]
    public void TelemetrySourceHeaderUsesContextualStateAndLocalizedIconCommands()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement header = NamedElement(
            document,
            "ContextualToolbar",
            "TelemetrySourceHeader");
        XElement context = NamedElement(document, "StackPanel", "TelemetrySourceContext");
        XElement commands = NamedElement(
            document,
            "ContentWrapPanel",
            "TelemetrySourceCommands");
        XElement[] buttons = commands.Elements().ToArray();

        Assert.Equal([context, commands], header.Elements().ToArray());
        Assert.Equal("Context", Attribute(context, "ContextualToolbar.Role"));
        Assert.Equal("Actions", Attribute(commands, "ContextualToolbar.Role"));
        Assert.Equal(
            "{StaticResource AppBodyTextStyle}",
            Attribute(NamedElement(document, "TextBlock", "TelemetrySourceText"), "Style"));
        Assert.Equal(
            "Collapsed",
            Attribute(NamedElement(document, "TextBlock", "TelemetryRecordingText"), "Visibility"));
        Assert.Equal(["TelemetryRecordButton", "TelemetryStopButton",
            "TelemetryLiveButton", "TelemetryOpenButton"],
            buttons.Select(button => Attribute(button, "Name")));
        Assert.Equal(["OnStartTelemetryRecording", "OnStopTelemetryRecording",
            "OnCloseTelemetryReplay", "OnOpenTelemetryReplay"],
            buttons.Select(button => Attribute(button, "Click")));
        Assert.All(buttons, button =>
        {
            Assert.Equal("Button", button.Name.LocalName);
            Assert.Equal("{StaticResource AppToolbarButtonStyle}", Attribute(button, "Style"));
            Assert.Null(Attribute(button, "ContentTemplate"));
            Assert.Null(CanonicalLocalizedXaml.Identity(button));
            Assert.Single(button.Descendants(), element => element.Name.LocalName is "SymbolIcon" or "FontIcon");
            XElement label = Assert.Single(button.Descendants(), element =>
                element.Name.LocalName == "TextBlock");
            Assert.Equal("{StaticResource AppBodyTextStyle}", Attribute(label, "Style"));
            Assert.Equal("Wrap", Attribute(label, "TextWrapping"));
        });

        string source = ReadRepositoryFile(
            "src", "OpenBlade.Tray", "MainWindow.Telemetry.cs");
        foreach (string key in new[] { "Telemetry_Record.Content", "Telemetry_Stop.Content",
            "Telemetry_Open.Content", "Telemetry_Live.Content" })
        {
            Assert.Contains($"LocalizedResources.Get(\"{key}\"", source, StringComparison.Ordinal);
        }
        Assert.Contains("ToolTipService.SetToolTip(TelemetryRecordButton, recordingOff)", source,
            StringComparison.Ordinal);
        Assert.Contains("TelemetryRecordButton.Visibility = !recording && !replay", source,
            StringComparison.Ordinal);
        Assert.Contains("TelemetryStopButton.Visibility = recording", source, StringComparison.Ordinal);
        Assert.Contains("TelemetryLiveButton.Visibility = replay", source, StringComparison.Ordinal);
        Assert.Contains("TelemetryRecordingText.Visibility = recording", source, StringComparison.Ordinal);
    }

    [Fact]
    public void ContextualToolbarMeasuresAndVerifiesItsTwoRegions()
    {
        string source = ReadRepositoryFile(
            "src", "OpenBlade.Tray", "ContextualToolbar.cs");

        Assert.Contains("ContextualToolbarElementRole.Context", source, StringComparison.Ordinal);
        Assert.Contains("ContextualToolbarElementRole.Actions", source, StringComparison.Ordinal);
        Assert.Contains(
            "context.DesiredSize.Width + 16 + actions.DesiredSize.Width > availableSize.Width",
            source,
            StringComparison.Ordinal);
        Assert.Contains("ColumnSpacing = useStackedLayout ? 0 : 16", source, StringComparison.Ordinal);
        Assert.Contains("RowSpacing = useStackedLayout ? 8 : 0", source, StringComparison.Ordinal);
        Assert.Contains("commands.VerifyLocalizationSnapshotLayout()", source, StringComparison.Ordinal);
    }

    [Fact]
    public void SnapTapPopupExplainsLaptopDriverAndKeepsCompatibilityOutOfTheRow()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement button = NamedElement(document, "Button", "SnapTapInfoButton");
        Assert.Equal("About SnapTap", Attribute(button, "AutomationProperties.Name"));
        Assert.Equal("About SnapTap", Attribute(button, "ToolTipService.ToolTip"));
        Assert.Equal("20", Attribute(button, "Width"));
        Assert.Equal("20", Attribute(button, "Height"));
        Assert.Equal("0", Attribute(button, "Padding"));
        Assert.Equal("0", Attribute(button, "MinWidth"));
        Assert.Equal("0", Attribute(button, "MinHeight"));
        XElement description = document.Descendants().Single(element => CanonicalLocalizedXaml.Identity(element) == "SnapTap_Description");
        Assert.Equal("When A and D overlap, the last pressed key wins.", Attribute(description, "Text"));
        XElement[] details = button.Descendants().Where(element => element.Name.LocalName == "TextBlock").ToArray();
        Assert.Contains(details, element => Attribute(element, "Text") == "Razer driver handles the built-in keyboard. Windows hook applies to all keyboards.");
        Assert.Contains(details, element => Attribute(element, "Text") == "Game compatibility has not been verified.");
    }

    [Fact]
    public void DiscreteGpuBlockRowClosesTheBatteryCardAndStaysHiddenUntilRead()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement row = NamedElement(document, "Border", "DiscreteGpuBlockRow");

        XElement template = row.Ancestors().First(element => element.Name.LocalName == "DataTemplate");
        Assert.Equal("DashboardBatteryCardTemplate", Attribute(template, "Key"));
        Assert.Empty(row.ElementsAfterSelf());
        Assert.Equal("{StaticResource SettingsLastExpanderRowStyle}", Attribute(row, "Style"));
        Assert.Equal("{x:Bind DiscreteGpuBlock}", Attribute(row, "DataContext"));
        Assert.Equal("Collapsed", Attribute(row, "Visibility"));
        Assert.Equal("{Binding IsVisible}", Attribute(row, "AnimatedVisibility.IsVisible"));
        XElement toggle = NamedElement(document, "ToggleSwitch", "DiscreteGpuBlockToggle");
        // The handler also sets IsOn, which would end a Binding for good.
        Assert.Equal("{x:Bind DiscreteGpuBlock.IsOn, Mode=OneWay}", Attribute(toggle, "IsOn"));
        Assert.Equal("{Binding CanEdit}", Attribute(toggle, "IsEnabled"));
        Assert.Equal("Keep apps off the NVIDIA GPU on battery", Attribute(toggle, "AutomationProperties.Name"));
        Assert.Contains(row.Descendants(), element => Attribute(element, "Text") == "{Binding StatusText}"
            && Attribute(element, "AutomationProperties.LiveSetting") == "Polite");
        // The block's own switch means nothing while the user parks the GPU instead.
        Assert.Equal("{x:Bind DiscreteGpuBlock.UsesBlock, Mode=OneWay}", Attribute(toggle, "Visibility"));
        XElement park = NamedElement(document, "StackPanel", "DiscreteGpuParkPanel");
        Assert.Contains(park.Ancestors(), element => element == row);
        Assert.Equal("{x:Bind DiscreteGpuBlock.ShowPark, Mode=OneWay}", Attribute(park, "Visibility"));
        Assert.Equal(["{Binding CanTryPark}", "{Binding CanPark}", "{Binding CanBringGpuBack}"],
            park.Descendants().Where(element => element.Name.LocalName == "Button")
                .Select(element => Attribute(element, "IsEnabled")));
        XElement picker = NamedElement(document, "ResponsiveChoiceSelector", "DiscreteGpuMethodPicker");
        Assert.Equal("{Binding CanChooseMethod}", Attribute(picker, "IsEnabled"));
    }

    [Fact]
    public void SnapTapRemainsAvailableWithoutShortcutHardwareAndAnnouncesRuntimeState()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement card = NamedElement(document, "Border", "SnapTapCard");
        XElement keyboardSection = NamedElement(document, "StackPanel", "KeyboardSection");
        XElement keyboardHeader = NamedElement(document, "TextBlock", "KeyboardHeader");
        XElement keyboardBehavior = NamedElement(document, "ContentControl", "KeyboardBehaviorCard");
        XElement row = NamedElement(document, "Border", "SnapTapRow");
        Assert.Contains(card.Ancestors(), element => element == keyboardSection);
        Assert.DoesNotContain(card.Ancestors(), element =>
            Attribute(element, "Name") == "ShortcutKeysSection");
        Assert.Equal("SnapTap_KeyboardHeader", CanonicalLocalizedXaml.Identity(keyboardHeader));
        Assert.Null(Attribute(keyboardHeader, "Visibility"));
        Assert.Equal("{StaticResource SettingsGroupStyle}", Attribute(card, "Style"));
        Assert.Equal("{StaticResource SettingsLastExpanderRowStyle}", Attribute(row, "Style"));
        XElement rows = Assert.Single(card.Elements());
        Assert.Equal("StackPanel", rows.Name.LocalName);
        Assert.Equal([keyboardBehavior, NamedElement(document, "Border", "TouchpadRow"), row], rows.Elements().ToArray());
        Assert.Equal([keyboardHeader, card], keyboardSection.Elements().ToArray());
        Assert.Equal(
            "{StaticResource KeyboardBehaviorRowsTemplate}",
            Attribute(keyboardBehavior, "ContentTemplate"));
        Assert.Equal(
            "{x:Bind ViewModel.HasKeyboardLaptopControls, Mode=OneWay}",
            Attribute(keyboardBehavior, "Visibility"));
        XElement sharedRows = document.Descendants().Single(element =>
            element.Name.LocalName == "DataTemplate"
            && Attribute(element, "Key") == "KeyboardBehaviorRowsTemplate");
        Assert.Contains(sharedRows.Descendants(), element =>
            Attribute(element, "Name") == "FunctionKeyPrimarySelector");
        Assert.Contains(sharedRows.Descendants(), element =>
            Attribute(element, "Name") == "GamingModeToggle");
        XElement toggle = NamedElement(document, "ToggleSwitch", "SnapTapToggle");
        Assert.Equal("SnapTap (A/D)", Attribute(toggle, "AutomationProperties.Name"));
        Assert.Null(Attribute(toggle, "IsOn"));
        XElement status = NamedElement(document, "TextBlock", "SnapTapStatusText");
        Assert.Equal("Polite", Attribute(status, "AutomationProperties.LiveSetting"));
        Assert.Equal("Wrap", Attribute(status, "TextWrapping"));

        XElement laptopCards = NamedElement(document, "StackPanel", "LaptopCardsHost");
        XElement[] laptopSections = laptopCards.Elements().ToArray();
        Assert.True(
            Array.IndexOf(laptopSections, keyboardSection)
            < Array.FindIndex(laptopSections, element => Attribute(element, "Name") == "StartupAnimationCard"));

        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.SnapTap.cs").ReplaceLineEndings("\n");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs")
            .ReplaceLineEndings("\n");
        Assert.Contains(
            "pageSectionPresentations[PageSectionKind.LaptopKeyboardBehavior] =\n"
                + "            KeyboardSection;",
            window,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "pageSectionPresentations[PageSectionKind.LaptopKeyboardBehavior] =\n"
                + "            KeyboardBehaviorCard;",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "localizationSnapshotMode\n"
                + "            ? new SnapTapRuntimeStatus(localizationSnapshotSnapTapState, DateTimeOffset.UnixEpoch,\n"
                + "                ExperimentalDriver: localizationSnapshotSnapTapExperimental)\n"
                + "            : SelectedBackendStatus(SnapTapStatusStore.Read(), snapTapBackend);",
            source,
            StringComparison.Ordinal);
        Assert.Contains(
            "SnapTapRuntimeState.Off when !snapTapEnabled => string.Empty,",
            source,
            StringComparison.Ordinal);
        Assert.Contains(
            "_ when snapTapEnabled => LocalizedResources.Get(\n"
                + "                    \"SnapTap_Status_Unavailable\", \"Waiting for the input helper…\"),\n"
                + "                _ => string.Empty,",
            source,
            StringComparison.Ordinal);
        Assert.Contains(
            "SnapTapStatusText.Visibility = string.IsNullOrEmpty(SnapTapStatusText.Text)",
            source,
            StringComparison.Ordinal);
        Assert.Contains("SnapTapRuntimeState.Armed or SnapTapRuntimeState.Active => string.Empty,", source, StringComparison.Ordinal);
        Assert.DoesNotContain("\"SnapTap_Status_Off\"", source, StringComparison.Ordinal);
        Assert.DoesNotContain("\"SnapTap_Status_Unknown\"", source, StringComparison.Ordinal);
        Assert.Contains("SnapTapRuntimeState.Failed => LocalizedResources.Get(", source, StringComparison.Ordinal);
    }

    [Fact]
    public void IndependentKeyboardBackendSelectorsUseSharedPresentationAndExplicitDriverSetup()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        foreach (string prefix in new[] { "SnapTap", "FunctionRow" })
        {
            XElement row = NamedElement(document, "Border", prefix + "BackendRow");
            Assert.Equal(prefix == "SnapTap"
                ? "{StaticResource SettingsLastNeutralSubcardStyle}"
                : Attribute(NamedElement(document, "Border", "ThxNormalizationCell"), "Style"),
                Attribute(row, "Style"));
            Assert.Null(Attribute(row, "CardReorder.CardId"));
            XElement expander = row.Ancestors().First(element => element.Name.LocalName == "Expander");
            Assert.Equal(prefix == "SnapTap" ? "SnapTapExpander" : "FunctionKeyBehaviorExpander", Attribute(expander, "Name"));
            Assert.Equal("False", Attribute(expander, "IsExpanded"));
            Assert.Equal("{StaticResource CardContentExpanderStyle}", Attribute(expander, "Style"));
            XElement header = Assert.Single(expander.Elements(), element => element.Name.LocalName == "Expander.Header");
            XElement headerBorder = Assert.Single(header.Elements());
            Assert.Equal("{StaticResource SettingsExpanderHeaderStyle}", Attribute(headerBorder, "Style"));
            Assert.DoesNotContain(header.Descendants(), element => element == row);
            Assert.Contains(header.Descendants(), element => Attribute(element, "Name") ==
                (prefix == "SnapTap" ? "SnapTapToggle" : "FunctionKeyPrimarySelector"));
            XElement subtitle = Assert.Single(row.Descendants(), element =>
                CanonicalLocalizedXaml.Identity(element) == "KeyboardBackend_" + prefix + "Description");
            Assert.Equal("{StaticResource SecondaryTextStyle}", Attribute(subtitle, "Style"));
            Assert.Equal("Wrap", Attribute(subtitle, "TextWrapping"));
            Assert.False(string.IsNullOrWhiteSpace(Attribute(subtitle, "Text")));
            XElement selector = NamedElement(document, "ResponsiveChoiceSelector", prefix + "BackendSelector");
            Assert.False(string.IsNullOrWhiteSpace(Attribute(selector, "AccessibleName")));
            Assert.Equal("Label", Attribute(selector, "DisplayMemberPath"));
            Assert.DoesNotContain(row.Descendants(), element => Attribute(element, "FontSize") is not null || Attribute(element, "Height") is not null);
        }
        foreach ((string key, string baseKey) in new[]
                 {
                     ("SettingsExpanderRowStyle", "SettingsRowStyle"),
                     ("SettingsLastExpanderRowStyle", "SettingsLastRowStyle"),
                 })
        {
            XElement style = document.Descendants().Single(element => Attribute(element, "Key") == key);
            Assert.Equal("{StaticResource " + baseKey + "}", Attribute(style, "BasedOn"));
            Assert.Contains(style.Elements(), setter => Attribute(setter, "Property") == "Padding"
                && Attribute(setter, "Value") == "0");
            Assert.Contains(style.Elements(), setter =>
                Attribute(setter, "Property") == "local:SettingsCardPointerVisual.IsEnabled"
                && Attribute(setter, "Value") == "False");
        }
        Assert.Equal("{StaticResource SettingsExpanderRowStyle}",
            Attribute(NamedElement(document, "Border", "FunctionKeyBehaviorRow"), "Style"));
        XElement functionRow = NamedElement(document, "Border", "FunctionRowBackendRow");
        XElement functionParent = NamedElement(document, "Border", "FunctionKeyBehaviorRow");
        Assert.Contains(functionRow.Ancestors(), element => element == functionParent);
        XElement functionTitle = functionParent.Descendants().Single(element =>
            CanonicalLocalizedXaml.Identity(element) == "MainWindow_TextBlockFunctionKeyBehavior");
        Assert.Equal("Wrap", Attribute(functionTitle, "TextWrapping"));
        Assert.Equal("{x:Bind SupportsFunctionKeyPrimary, Mode=OneWay}", Attribute(functionParent, "Visibility"));
        Assert.Equal("OnFunctionRowBackendLoaded", Attribute(functionRow, "Loaded"));
        Assert.Equal("OnFunctionRowBackendUnloaded", Attribute(functionRow, "Unloaded"));
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.KeyboardBackends.cs");
        Assert.Contains("status?.Backend == selected", source, StringComparison.Ordinal);
        Assert.Contains("functionRowBackend == KeyboardInputBackend.RazerDriver", source, StringComparison.Ordinal);
        Assert.Contains("SnapTapStatusStore.Read()", source, StringComparison.Ordinal);
        Assert.Contains("FunctionRowBackendStatusStore.Read()", source, StringComparison.Ordinal);
        Assert.DoesNotContain("ApplyLaptopControlAsync", source, StringComparison.Ordinal);
        XElement description = NamedElement(document, "TextBlock", "KeyboardBackend_FunctionRowDescription");
        Assert.Equal("Wrap", Attribute(description, "TextWrapping"));
        string descriptionSelection = source[source.IndexOf("string descriptionText =", StringComparison.Ordinal)..source.IndexOf("string statusText =", StringComparison.Ordinal)];
        Assert.Contains("HostManagedLaptopControls.Contains", descriptionSelection, StringComparison.Ordinal);
        Assert.Contains("KeyboardBackend_FunctionRowRequiresDriver", descriptionSelection, StringComparison.Ordinal);
        Assert.Contains("KeyboardBackend_FunctionRowDescription.Text", descriptionSelection, StringComparison.Ordinal);
        Assert.DoesNotContain("functionRowBackend", descriptionSelection, StringComparison.Ordinal);
        Assert.Contains("controls.Description.Text = descriptionText;", source, StringComparison.Ordinal);
        Assert.Contains("controls.Status.Text = statusText;", source, StringComparison.Ordinal);
    }

    [Fact]
    public void MissingOrUnavailableSnapTapDriverKeepsSetupDiscoverableAndRetryable()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement link = NamedElement(document, "HyperlinkButton", "SnapTapDriverLink");
        Assert.Equal("Setup guide", Attribute(link, "ToolTipService.ToolTip"));
        Assert.Equal("32", Attribute(link, "Width"));
        Assert.Equal("{StaticResource ExternalLinkButtonStyle}", Attribute(link, "Style"));
        Assert.Equal("Razer keyboard driver setup guide", Attribute(link, "AutomationProperties.Name"));
        Assert.Equal("Collapsed", Attribute(NamedElement(document, "StackPanel", "SnapTapDriverActions"), "Visibility"));
        XElement install = NamedElement(document, "Button", "SnapTapInstallDriverButton");
        Assert.Equal("Install driver", Attribute(install, "Content"));
        Assert.Equal("OnInstallSnapTapDriver", Attribute(install, "Click"));
        Assert.Equal("Horizontal", Attribute(NamedElement(document, "StackPanel", "SnapTapDriverActions"), "Orientation"));
        Assert.Equal("{StaticResource AccentButtonStyle}", Attribute(install, "Style"));
        Assert.Equal("Left", Attribute(link, "HorizontalAlignment"));
        Assert.Equal(
            "https://github.com/OpenBladeProject/blade-driver-catalog",
            Attribute(link, "NavigateUri"));
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.SnapTap.cs")
            .ReplaceLineEndings("\n");
        Assert.Contains(
            "private static bool CanOfferSnapTapDriverSetup(SnapTapRuntimeState? state) => state is\n"
                + "        SnapTapRuntimeState.DriverMissing or SnapTapRuntimeState.Unavailable;",
            source,
            StringComparison.Ordinal);
        Assert.Contains(
            "!CanInstallSelectedKeyboardDriver()",
            source,
            StringComparison.Ordinal);
        Assert.Contains(
            "snapTapEnabled && snapTapBackend == KeyboardInputBackend.RazerDriver && CanOfferSnapTapDriverSetup(status?.State)",
            source,
            StringComparison.Ordinal);
        Assert.Contains("&& snapTapDriverInstallOutcome != RazerDriverInstallOutcome.Installed", source, StringComparison.Ordinal);
        Assert.Contains(
            "RazerDriverInstallOutcome.Installed or RazerDriverInstallOutcome.RestartRequired\n"
                + "                or RazerDriverInstallOutcome.RecoveryRequired",
            source,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "RazerDriverInstallOutcome.Installed or RazerDriverInstallOutcome.Unavailable",
            source,
            StringComparison.Ordinal);
        Assert.Contains(
            "RazerDriverInstallOutcome.WindowsUpdateUnavailable => LocalizedResources.Get(\n"
                + "            \"SnapTap_Driver_WindowsUpdateUnavailable\", \"Windows Update is unavailable. Check Windows Update, then try again.\")",
            source,
            StringComparison.Ordinal);
        Assert.Contains(
            "RazerDriverInstallOutcome.WindowsUpdateRefused => LocalizedResources.Get(\n"
                + "            \"SnapTap_Driver_WindowsUpdateRefused\", \"The available driver could not be installed safely. Export diagnostics for help.\")",
            source,
            StringComparison.Ordinal);
        Assert.Contains(
            "\"runtime-unavailable\" => SnapTapRuntimeState.Unavailable",
            source,
            StringComparison.Ordinal);
        Assert.Contains("\"unavailable\" => RazerDriverInstallOutcome.Unavailable", source, StringComparison.Ordinal);
        string harness = ReadRepositoryFile("src", "OpenBlade.Tray", "App.DeveloperHarness.cs");
        Assert.Contains("\"laptop-snap-tap-runtime-unavailable\"", harness, StringComparison.Ordinal);
        Assert.Contains("\"laptop-snap-tap-driver-unavailable\"", harness, StringComparison.Ordinal);
        Assert.Contains("\"laptop-snap-tap-driver-windows-update-unavailable\"", harness, StringComparison.Ordinal);
        Assert.Contains("\"laptop-snap-tap-driver-windows-update-refused\"", harness, StringComparison.Ordinal);
        Assert.Contains(
            "\"laptop-snap-tap-driver-windows-update-refused\" => \"windows-update-refused\"",
            harness,
            StringComparison.Ordinal);
    }

    [Fact]
    public void DriverSetupHelperFlushesItsDedicatedLogBeforeProcessExit()
    {
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs")
            .ReplaceLineEndings("\n");
        int helperStart = app.IndexOf(
            "private async Task RunRazerDriverInstallHelperAsync()",
            StringComparison.Ordinal);
        int helperEnd = app.IndexOf(
            "private async Task RunElevatedServiceControlHelperAsync(",
            helperStart,
            StringComparison.Ordinal);
        Assert.True(helperStart >= 0 && helperEnd > helperStart);
        string helper = app[helperStart..helperEnd];

        int registration = helper.IndexOf("PersistentTraceLog.RegisterDefault(", StringComparison.Ordinal);
        int install = helper.IndexOf("new RazerKeyboardDriverInstaller().InstallAsync(", StringComparison.Ordinal);
        int completion = helper.IndexOf("Razer driver setup completed with outcome", StringComparison.Ordinal);
        int dispose = helper.IndexOf("logging.Dispose();", StringComparison.Ordinal);
        int exit = helper.IndexOf("Environment.Exit((int)outcome);", StringComparison.Ordinal);

        Assert.Contains("\"OpenBlade.Tray.DriverSetup\"", helper, StringComparison.Ordinal);
        Assert.True(registration >= 0 && registration < install);
        Assert.True(install < completion && completion < dispose && dispose < exit);
    }

    [Fact]
    public void SnapTapFailureSnapshotIsIsolatedAndDoesNotSavePreferences()
    {
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.SnapTap.cs")
            .ReplaceLineEndings("\n");
        int previewStart = source.IndexOf("internal void ShowLocalizationSnapshotSnapTap(", StringComparison.Ordinal);
        int previewEnd = source.IndexOf("private void OnSnapTapToggled(", previewStart, StringComparison.Ordinal);
        Assert.True(previewStart >= 0 && previewEnd > previewStart);
        string preview = source[previewStart..previewEnd];
        Assert.Contains(
            "if (localizationSnapshotMode)\n"
                + "        {\n"
                + "            localizationSnapshotSnapTapState = showDriverMissing\n"
                + "                ? SnapTapRuntimeState.DriverMissing\n"
                + "                : showFailure ? SnapTapRuntimeState.Failed\n"
                + "                : showEnabled ? SnapTapRuntimeState.Armed : SnapTapRuntimeState.Off;",
            preview,
            StringComparison.Ordinal);
        Assert.Contains(
            "snapTapEnabled = showFailure || showEnabled || showDriverMissing;\n"
                + "#if OPENBLADE_DEVELOPER_HARNESS\n"
                + "            SetLocalizationSnapshotKeyboardBackends();\n"
                + "#endif\n"
                + "            SnapTapToggle.IsOn = snapTapEnabled;\n"
                + "            RefreshSnapTapStatus();",
            preview,
            StringComparison.Ordinal);
        Assert.Contains("|| toggle.IsOn == snapTapEnabled)", source, StringComparison.Ordinal);
        Assert.DoesNotContain("QueuePreferenceSave", preview, StringComparison.Ordinal);
        Assert.DoesNotContain("SnapTapStatusStore", preview, StringComparison.Ordinal);
        Assert.Contains(
            "private SnapTapRuntimeState localizationSnapshotSnapTapState = SnapTapRuntimeState.Off;",
            source,
            StringComparison.Ordinal);

        string harness = ReadRepositoryFile("src", "OpenBlade.Tray", "App.DeveloperHarness.cs");
        Assert.Contains("\"laptop-snap-tap-failed\"", harness, StringComparison.Ordinal);
        Assert.Contains("bool captureSnapTap = captureSnapTapFailure", harness, StringComparison.Ordinal);
        Assert.Contains(
            "snapshotMainWindow.ShowLocalizationSnapshotSnapTap(captureSnapTapFailure, captureSnapTapEnabled, captureSnapTapDriverMissing, driverSetupState);",
            harness,
            StringComparison.Ordinal);
    }

    [Fact]
    public void ThxEnhancementSlidersUseSharedInlineCardStyle()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        foreach (string uid in new[] { "MainWindow_ThxAudioNormalizationLevel", "MainWindow_ThxAudioVoiceClarityLevel" })
        {
            XElement slider = LocalizedElement(document, "Slider", uid);
            Assert.Equal("{StaticResource InlineCardSliderStyle}", Attribute(slider, "Style"));
        }
    }

    [Fact]
    public void ExperimentalSupportIsAutomaticAndPausedWritesExposeOneExplicitResumeAction()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement resume = LocalizedElement(
            document,
            "Button",
            "MainWindow_ResumeExperimentalWritesButton");

        Assert.Equal(
            "{x:Bind ViewModel.ResumeExperimentalWritesCommand}",
            Attribute(resume, "Command"));
        Assert.Equal(
            "{x:Bind ViewModel.ExperimentalWritesPaused, Mode=OneWay}",
            Attribute(resume, "Visibility"));
        Assert.Equal("Resume laptop controls", Attribute(resume, "AutomationProperties.Name"));
        Assert.Contains(
            resume.Descendants(),
            element => element.Name.LocalName == "ProgressRing"
                && Attribute(element, "IsActive")
                    == "{x:Bind ViewModel.IsResumeExperimentalWritesOperationInProgress, Mode=OneWay}");
        Assert.DoesNotContain(
            document.Descendants(),
            element => CanonicalLocalizedXaml.Identity(element) is
                "MainWindow_ExperimentalControlsToggle"
                or "MainWindow_ExperimentalControlsTitle"
                or "MainWindow_ExperimentalControlsDescription");

        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        Assert.DoesNotContain("OnExperimentalFeaturesToggled", source, StringComparison.Ordinal);
        Assert.DoesNotContain("ExperimentalConsent", source, StringComparison.Ordinal);

        foreach (string culture in new[] { "en-US", "ru-RU", "zh-CN", "qps-ploc" })
        {
            XDocument resources = XDocument.Parse(ReadRepositoryFile(
                "src",
                "OpenBlade.Tray",
                "Strings",
                culture,
                "Resources.resw"));
            string[] keys = resources.Descendants("data")
                .Select(element => (string?)element.Attribute("name"))
                .OfType<string>()
                .ToArray();
            Assert.Contains(
                "MainWindow_ResumeExperimentalWritesButton.[using:Microsoft.UI.Xaml.Automation]AutomationProperties.Name",
                keys);
            Assert.Contains("MainWindow_ResumeExperimentalWritesLabel.Text", keys);
            string ResourceValue(string key) => resources.Descendants("data")
                .Single(element => (string?)element.Attribute("name") == key)
                .Element("value")!.Value;
            Assert.Equal(
                ResourceValue("MainWindow_ResumeExperimentalWritesLabel.Text"),
                ResourceValue("MainWindow_ResumeExperimentalWritesButton.[using:Microsoft.UI.Xaml.Automation]AutomationProperties.Name"));
            Assert.DoesNotContain("MainWindow_ExperimentalConsent_Title", keys);
        }
    }

    [Fact]
    public void FanTemperatureToggleKeepsProgrammaticSynchronizationOutOfCommitPath()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement toggle = Assert.Single(document.Descendants(), element =>
            element.Name.LocalName == "ToggleSwitch"
            && Attribute(element, "Toggled") == "OnManualFanCurveSettingChanged");
        Assert.Equal("{Binding UseHigherFanTemperature, Mode=OneWay}", Attribute(toggle, "IsOn"));
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        int start = source.IndexOf("private async void OnManualFanCurveSettingChanged", StringComparison.Ordinal);
        int end = source.IndexOf("private async Task CommitFanControlAsync", start, StringComparison.Ordinal);
        string handler = source[start..end];
        Assert.Contains("SetUseHigherFanTemperatureAsync(toggle.IsOn)", handler, StringComparison.Ordinal);
        Assert.DoesNotContain("await CommitFanControlAsync()", handler, StringComparison.Ordinal);
    }

    [Fact]
    public void FirmwareVersionsSectionHidesWhenEveryFirmwareRowIsHidden()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement versionsSection = NamedElement(
            document,
            "Border",
            "FirmwareVersionsSection");

        Assert.Equal(
            "{x:Bind FirmwareUpdateViewModel.ShowsFirmwareVersions, Mode=OneWay}",
            Attribute(versionsSection, "Visibility"));

        XElement footerSection = NamedElement(
            document,
            "Border",
            "FirmwareFooterSection");
        Assert.Null(Attribute(footerSection, "Visibility"));
    }

    [Fact]
    public void LocalizedPageHeadersKeepProfileActionsResponsiveAndOrdered()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        foreach ((string headerName, string actionName, string customizeUid, string visibilityBinding) in new[]
        {
            (
                "DashboardPageHeader",
                "DashboardProfileSaveActions",
                "MainWindow_ButtonCustomize",
                "{x:Bind ViewModel.HasDashboardProfileActionOpportunity, Mode=OneWay}"),
            (
                "LaptopPageHeader",
                "LaptopHeaderActions",
                "MainWindow_ButtonCustomize2",
                "{x:Bind ViewModel.HasLaptopPageProfileActionOpportunity, Mode=OneWay}"),
            (
                "LightingPageHeader",
                "LightingHeaderActions",
                "MainWindow_ButtonCustomize3",
                "{x:Bind ViewModel.HasLightingProfileActionOpportunity, Mode=OneWay}"),
            (
                "DisplayPageHeader",
                "DisplayHeaderActions",
                "MainWindow_ButtonCustomize4",
                "{x:Bind DisplayViewModel.CanSaveCurrentSettingsToProfile, Mode=OneWay}"),
        })
        {
            XElement header = NamedElement(document, "ResponsivePageHeader", headerName);
            XElement profileActions = NamedElement(document, "StackPanel", actionName);
            XElement customizeButton = LocalizedElement(document, "Button", customizeUid);

            Assert.Same(header, profileActions.Parent);
            Assert.Equal("1", Attribute(profileActions, "Grid.Column"));
            Assert.Null(Attribute(profileActions, "Grid.Row"));
            Assert.Null(Attribute(profileActions, "Grid.ColumnSpan"));
            Assert.Null(Attribute(profileActions, "Margin"));
            Assert.Equal("Right", Attribute(profileActions, "HorizontalAlignment"));
            Assert.Equal(
                "ProfileActions",
                Attribute(profileActions, "ResponsivePageHeader.Role"));
            Assert.Equal(visibilityBinding, Attribute(profileActions, "Visibility"));
            Assert.Null(Attribute(header, "RowSpacing"));
            Assert.Null(Attribute(header, "ColumnSpacing"));

            XElement[] profileButtons = profileActions.Elements()
                .Where(element => element.Name.LocalName == "Button")
                .ToArray();
            Assert.Equal(2, profileButtons.Length);
            Assert.Equal(
                "{StaticResource ProfileSaveButtonStyle}",
                Attribute(profileButtons[0], "Style"));
            Assert.Equal("Use profile settings", Attribute(profileButtons[1], "Content"));
            Assert.Equal(
                "{StaticResource PageHeaderSecondaryButtonStyle}",
                Attribute(profileButtons[1], "Style"));

            Assert.Same(header, customizeButton.Parent);
            Assert.Equal("2", Attribute(customizeButton, "Grid.Column"));
            Assert.Null(Attribute(customizeButton, "Grid.Row"));
            Assert.Equal(
                "Customize",
                Attribute(customizeButton, "ResponsivePageHeader.Role"));

            List<XElement> children = header.Elements().ToList();
            Assert.True(children.IndexOf(profileActions) < children.IndexOf(customizeButton));
        }

        XElement contentTemplate = KeyedElement(
            document,
            "DataTemplate",
            "PageHeaderButtonContentTemplate");
        XElement templateText = Assert.Single(
            contentTemplate.Elements(),
            element => element.Name.LocalName == "TextBlock");
        Assert.Equal("Wrap", Attribute(templateText, "TextWrapping"));
        foreach (string styleKey in new[]
        {
            "ProfileSaveButtonStyle",
            "PageHeaderSecondaryButtonStyle",
        })
        {
            XElement style = KeyedElement(document, "Style", styleKey);
            XElement[] setters = style.Elements()
                .Where(element => element.Name.LocalName == "Setter")
                .ToArray();
            Assert.Contains(setters, setter =>
                Attribute(setter, "Property") == "MinHeight"
                && Attribute(setter, "Value") == "32");
            Assert.Contains(setters, setter =>
                Attribute(setter, "Property") == "Padding"
                && Attribute(setter, "Value") == "14,4");
            Assert.Contains(setters, setter =>
                Attribute(setter, "Property") == "ContentTemplate"
                && Attribute(setter, "Value") ==
                    "{StaticResource PageHeaderButtonContentTemplate}");
            Assert.DoesNotContain(setters, setter =>
                Attribute(setter, "Property") == "Height");
        }

        XElement profilesHeader = NamedElement(
            document,
            "ResponsivePageHeader",
            "ProfilesPageHeader");
        XElement profilesTitle = LocalizedElement(
            document,
            "TextBlock",
            "MainWindow_TextBlockProfiles2");
        XElement profilesActions = NamedElement(document, "StackPanel", "ProfilesHeaderActions");
        Assert.Same(profilesHeader, profilesTitle.Parent);
        Assert.Equal(
            "Title",
            Attribute(profilesTitle, "ResponsivePageHeader.Role"));
        Assert.Same(profilesHeader, profilesActions.Parent);
        Assert.Equal("1", Attribute(profilesActions, "Grid.Column"));
        Assert.Null(Attribute(profilesActions, "Grid.Row"));
        Assert.Null(Attribute(profilesActions, "Grid.ColumnSpan"));
        Assert.Null(Attribute(profilesActions, "Margin"));
        Assert.Equal("Right", Attribute(profilesActions, "HorizontalAlignment"));
        Assert.Equal(
            "ProfileActions",
            Attribute(profilesActions, "ResponsivePageHeader.Role"));
        Assert.Null(Attribute(profilesHeader, "RowSpacing"));
        Assert.Null(Attribute(profilesHeader, "ColumnSpacing"));

        XElement[] profileFileActions = profilesActions.Elements()
            .Where(element => element.Name.LocalName == "Button")
            .ToArray();
        Assert.Equal(2, profileFileActions.Length);
        Assert.Equal("MainWindow_ButtonImportProfiles", CanonicalLocalizedXaml.Identity(profileFileActions[0]));
        Assert.Equal("Import profiles", Attribute(profileFileActions[0], "Content"));
        Assert.Equal("OnImportProfiles", Attribute(profileFileActions[0], "Click"));
        Assert.Equal(
            "Import saved profiles from JSON",
            Attribute(profileFileActions[0], "ToolTipService.ToolTip"));
        Assert.Equal(
            "Import profiles from JSON",
            Attribute(profileFileActions[0], "AutomationProperties.Name"));
        Assert.Equal("MainWindow_ButtonExportProfiles", CanonicalLocalizedXaml.Identity(profileFileActions[1]));
        Assert.Equal("Export profiles", Attribute(profileFileActions[1], "Content"));
        Assert.Equal("OnExportProfiles", Attribute(profileFileActions[1], "Click"));
        Assert.Equal(
            "Export saved profiles as JSON",
            Attribute(profileFileActions[1], "ToolTipService.ToolTip"));
        Assert.Equal(
            "Export profiles to JSON",
            Attribute(profileFileActions[1], "AutomationProperties.Name"));
        Assert.All(profileFileActions, button => Assert.Equal(
            "{StaticResource PageHeaderSecondaryButtonStyle}",
            Attribute(button, "Style")));

        XElement aboutCustomize = LocalizedElement(document, "Button", "MainWindow_ButtonCustomize7");
        XElement aboutNotes = LocalizedElement(document, "Button", "MainWindow_ButtonWhatsNew");
        XElement aboutActions = Assert.IsType<XElement>(aboutCustomize.Parent);
        Assert.Equal("ContentWrapPanel", aboutActions.Name.LocalName);
        Assert.Same(aboutActions, aboutNotes.Parent);
        Assert.Equal("1", Attribute(aboutActions, "Grid.Column"));
        Assert.Equal("Actions", Attribute(aboutActions, "ContextualToolbar.Role"));
        XElement aboutHeader = NamedElement(document, "ContextualToolbar", "AboutPageHeader");
        Assert.Same(aboutHeader, aboutActions.Parent);
        Assert.Equal(
            "Context",
            Attribute(LocalizedElement(document, "TextBlock", "MainWindow_TextBlockAbout"), "ContextualToolbar.Role"));
        Assert.Equal([aboutNotes, aboutCustomize], aboutActions.Elements().ToArray());
        Assert.Equal(
            "{StaticResource PageHeaderSecondaryButtonStyle}",
            Attribute(aboutNotes, "Style"));
    }

    [Fact]
    public void DashboardCustomPerformanceRowsUseNeutralSubcardBackgrounds()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string powerModeCard = SliceMethod(
            xaml,
            "<DataTemplate x:Key=\"DashboardPowerModeCardTemplate\"",
            "<DataTemplate x:Key=\"DashboardFansCardTemplate\"");

        Assert.Equal(
            6,
            CountOccurrences(
                powerModeCard,
                "Style=\"{StaticResource SettingsNeutralSubcardStyle}\""));
        Assert.Equal(
            1,
            CountOccurrences(
                powerModeCard,
                "Style=\"{StaticResource SettingsLastNeutralSubcardStyle}\""));
        Assert.DoesNotContain("SettingsEmphasizedSubcardStyle", powerModeCard, StringComparison.Ordinal);
        XElement cpuCard = XDocument.Parse(xaml).Descendants().Single(element =>
            Attribute(element, "DataContext") == "{Binding CpuTuning}");
        Assert.Equal("{StaticResource SettingsEditorSubcardStyle}", Attribute(cpuCard, "Style"));
        XElement[] cpuCommands = cpuCard.Descendants().Where(element => element.Name.LocalName == "Button").ToArray();
        Assert.All(cpuCommands, button =>
        {
            Assert.Equal("{StaticResource AppCommandButtonStyle}", Attribute(button, "Style"));
            Assert.Equal("Stretch", Attribute(button, "HorizontalAlignment"));
            Assert.Equal("Grid", button.Parent?.Name.LocalName);
        });
        Assert.Equal(3, cpuCommands[0].Parent!.Elements().Single(element => element.Name.LocalName == "Grid.ColumnDefinitions").Elements().Count());
        Assert.DoesNotContain(cpuCard.Descendants(), element => element.Name.LocalName == "CheckBox");
        Assert.DoesNotContain(cpuCard.Descendants(), element => CanonicalLocalizedXaml.Identity(element) == "MainWindow_CpuTuningTarget");
        Assert.DoesNotContain("SavedSummary", cpuCard.ToString(), StringComparison.Ordinal);
        Assert.DoesNotContain("PendingBootSummary", cpuCard.ToString(), StringComparison.Ordinal);
        Assert.DoesNotContain(cpuCard.Descendants(), element => element.Name.LocalName == "NumberBox");
        Assert.DoesNotContain(cpuCard.Descendants(), element => Attribute(element, "IsChecked")?.Contains("Manage", StringComparison.Ordinal) == true);
        XElement optimizerToggle = LocalizedElement(CanonicalLocalizedXaml.Load("MainWindow.xaml"), "ToggleSwitch", "MainWindow_CpuTuningCurveEnabled");
        Assert.Equal("{StaticResource CompactCardToggleSwitchStyle}", Attribute(optimizerToggle, "Style"));
        Assert.Equal("{Binding CurveEnabled, Mode=TwoWay}", Attribute(optimizerToggle, "IsOn"));
        XElement optimizerSlider = LocalizedElement(CanonicalLocalizedXaml.Load("MainWindow.xaml"), "Slider", "MainWindow_CpuTuningCurveValue");
        Assert.Equal("{StaticResource InlineCardSliderStyle}", Attribute(optimizerSlider, "Style"));
        Assert.Equal("-30", Attribute(optimizerSlider, "Minimum"));
        Assert.Equal("-1", Attribute(optimizerSlider, "Maximum"));
        Assert.Equal("1", Attribute(optimizerSlider, "StepFrequency"));
    }

    [Fact]
    public void HyperBoostUnavailableWarningIsAdjacentToBothPerformanceSelectors()
    {
        string mainXaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string powerModeCard = SliceMethod(
            mainXaml,
            "<DataTemplate x:Key=\"DashboardPowerModeCardTemplate\"",
            "<DataTemplate x:Key=\"DashboardFansCardTemplate\"");
        string dashboardXaml = CanonicalLocalizedXaml.Read("TrayDashboardWindow.xaml");
        string dashboardWindow = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "TrayDashboardWindow.xaml.cs");

        Assert.Contains("x:Name=\"HyperBoostUnavailableInfoBar\"", powerModeCard, StringComparison.Ordinal);
        Assert.Contains("Severity=\"Warning\"", powerModeCard, StringComparison.Ordinal);
        Assert.Contains("AutomationProperties.LiveSetting=\"Polite\"", powerModeCard, StringComparison.Ordinal);
        Assert.Contains("Title=\"{x:Bind HyperBoostUnavailableTitle, Mode=OneWay}\"", powerModeCard, StringComparison.Ordinal);
        Assert.Contains("Message=\"{x:Bind HyperBoostUnavailableReason, Mode=OneWay}\"", powerModeCard, StringComparison.Ordinal);
        Assert.Equal(
            2,
            CountOccurrences(
                powerModeCard,
                "{x:Bind HasHyperBoostUnavailableReason, Mode=OneWay}"));

        Assert.Contains("x:Name=\"PerformanceDetailHost\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"TrayHyperBoostUnavailableInfoBar\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("ViewModel.HasHyperBoostUnavailableReason", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("ViewModel.HyperBoostUnavailableReason", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains(
            "PerformanceDetailHost.Visibility = kind == TrayDashboardControlKind.Performance",
            dashboardWindow,
            StringComparison.Ordinal);
    }

    [Fact]
    public void DashboardGpuTuningDescriptionUsesDefinedSharedStyle()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string gpuTuningCard = SliceMethod(
            xaml,
            "Text=\"GPU tuning\"",
            "x:Name=\"GpuClockTuningToggle\"");

        Assert.Contains(
            "Style=\"{StaticResource SecondaryTextStyle}\"",
            gpuTuningCard,
            StringComparison.Ordinal);
        Assert.DoesNotContain("CardDescriptionStyle", xaml, StringComparison.Ordinal);
    }

    [Fact]
    public void PowerModeCardOffersConfirmedGpuAppCleanup()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string codeBehind = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "MainWindow.xaml.cs");
        string powerModeCard = SliceMethod(
            xaml,
            "<DataTemplate x:Key=\"DashboardPowerModeCardTemplate\"",
            "<DataTemplate x:Key=\"DashboardFansCardTemplate\"");

        Assert.Contains("Content=\"Close GPU apps\"", powerModeCard, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnCloseGpuAppsClick\"", powerModeCard, StringComparison.Ordinal);
        int gpuAppsLabel = powerModeCard.IndexOf(
            "Text=\"Apps using the NVIDIA GPU\"",
            StringComparison.Ordinal);
        int gpuAppsRowStart = powerModeCard.LastIndexOf(
            "<Border",
            gpuAppsLabel,
            StringComparison.Ordinal);
        int gpuAppsRowEnd = powerModeCard.IndexOf(
            "Click=\"OnCloseGpuAppsClick\"",
            gpuAppsLabel,
            StringComparison.Ordinal);
        Assert.True(gpuAppsRowStart >= 0 && gpuAppsRowEnd > gpuAppsRowStart);
        string gpuAppsRow = powerModeCard[gpuAppsRowStart..gpuAppsRowEnd];
        Assert.Contains(
            "SettingsLastNeutralSubcardStyle",
            gpuAppsRow,
            StringComparison.Ordinal);
        Assert.Contains(
            "local:AnimatedVisibility.IsVisible=\"{Binding IsGpuAppCleanupVisible}\"",
            gpuAppsRow,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "SettingsLastEmphasizedSubcardStyle",
            gpuAppsRow,
            StringComparison.Ordinal);
        Assert.Contains("Close apps using the NVIDIA GPU?", codeBehind, StringComparison.Ordinal);
        Assert.Contains("Force close remaining apps?", codeBehind, StringComparison.Ordinal);
        string handler = SliceMethod(
            codeBehind,
            "private async Task HandleCloseGpuAppsAsync",
            "private async Task ShowGpuAppsMessageAsync");
        Assert.Contains("gpuAppCleanupCoordinator.RunAsync(", handler, StringComparison.Ordinal);
        Assert.Contains("ShowGpuAppSelectionDialogAsync,", handler, StringComparison.Ordinal);
        Assert.Contains("ShowGpuAppForceConfirmationAsync,", handler, StringComparison.Ordinal);
        Assert.Contains("PresentGpuAppCleanupOutcomeAsync,", handler, StringComparison.Ordinal);
        Assert.Contains("gpuAppObservationLoop.Stop()", handler, StringComparison.Ordinal);
        Assert.Contains("IsPrimaryButtonEnabled = false", handler, StringComparison.Ordinal);
        Assert.Contains("IsChecked = false", handler, StringComparison.Ordinal);
        Assert.Contains("DefaultButton = ContentDialogButton.Close", handler, StringComparison.Ordinal);
        Assert.DoesNotContain("CancellationToken.None", handler, StringComparison.Ordinal);
        Assert.DoesNotContain("exception.Message", handler, StringComparison.Ordinal);
        Assert.DoesNotContain("result.Error", handler, StringComparison.Ordinal);

        string gpuDialogFlow = SliceMethod(
            codeBehind,
            "private async Task HandleCloseGpuAppsAsync",
            "private static TextBlock CreateGpuAppsDialogContent");
        Assert.Equal(3, CountOccurrences(gpuDialogFlow, "ShowContentDialogAsync("));
        Assert.DoesNotContain(".ShowAsync()", gpuDialogFlow, StringComparison.Ordinal);

        string formatting = SliceMethod(
            codeBehind,
            "private static string FormatGpuApps",
            "private static string FormatRemainingGpuApps");
        Assert.Contains("MainWindow_GpuApps_NotCloseableReason", formatting, StringComparison.Ordinal);
        Assert.DoesNotContain("app.BlockReason)", formatting, StringComparison.Ordinal);

        string completion = SliceMethod(
            codeBehind,
            "private static string FormatRemainingGpuApps",
            "private async Task HandleGpuClockTuningToggledAsync");
        Assert.Contains("MainWindow_GpuApps_OtherAppsHeading", completion, StringComparison.Ordinal);
        Assert.Contains("FormatProtectedGpuApps", completion, StringComparison.Ordinal);
        Assert.Contains("app.CanClose", completion, StringComparison.Ordinal);

        Assert.Contains(
            "GpuAppObservationPolicy.GetInterval(",
            codeBehind,
            StringComparison.Ordinal);

        string observationState = SliceMethod(
            codeBehind,
            "private void UpdateGpuAppObservationState()",
            "private async void OnDisplayRefreshTimerTick");
        Assert.Contains("GpuAppObservationPolicy.ShouldObserve", observationState, StringComparison.Ordinal);
        Assert.Contains("HomePage.Visibility", observationState, StringComparison.Ordinal);
        Assert.Contains("LaptopPage.Visibility", observationState, StringComparison.Ordinal);
        Assert.Contains("DashboardCardKind.PowerMode", observationState, StringComparison.Ordinal);
        Assert.True(
            CountOccurrences(codeBehind, "UpdateGpuAppObservationState();") >= 6);
    }

    [Fact]
    public void GpuAppCleanupWarningsExistInEveryTrayCatalog()
    {
        string[] keys =
        [
            "MainWindow_GpuApps_CloseRequestFailed",
            "MainWindow_GpuApps_FailureItem",
            "MainWindow_GpuApps_ListTruncatedTitle",
            "MainWindow_GpuApps_ListTruncatedWarning",
            "MainWindow_GpuApps_NotCloseableReason",
            "MainWindow_GpuApps_OtherAppsHeading",
            "MainWindow_GpuApps_SessionAgentFailure",
        ];

        foreach (string culture in new[] { "en-US", "ru-RU", "zh-CN", "qps-ploc" })
        {
            XDocument catalog = XDocument.Load(RepositoryPath(
                "src",
                "OpenBlade.Tray",
                "Strings",
                culture,
                "Resources.resw"));
            Dictionary<string, string> resources = catalog.Root!
                .Elements("data")
                .ToDictionary(
                    element => (string)element.Attribute("name")!,
                    element => element.Element("value")?.Value ?? string.Empty,
                    StringComparer.Ordinal);

            Assert.All(keys, key =>
            {
                Assert.True(resources.TryGetValue(key, out string? value));
                Assert.False(string.IsNullOrWhiteSpace(value));
            });
        }
    }

    [Fact]
    public void DisplayColorProfilePickerLocalizesItsNoSelectionPlaceholder()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        Assert.Contains(
            "{CustomResource MainWindow_DisplayColorProfilePickerText.PlaceholderText}",
            ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml"),
            StringComparison.Ordinal);
        Assert.Contains(
            "PlaceholderText=\"No profile selected\"",
            xaml,
            StringComparison.Ordinal);

        Dictionary<string, string> expected = new(StringComparer.Ordinal)
        {
            ["en-US"] = "No profile selected",
            ["ru-RU"] = "Профиль не выбран",
            ["zh-CN"] = "未选择颜色配置文件",
            ["qps-ploc"] = "[!! Nó prófílé séléctéd ~~~~~~ !!]",
        };
        foreach ((string culture, string value) in expected)
        {
            XDocument catalog = XDocument.Load(RepositoryPath(
                "src",
                "OpenBlade.Tray",
                "Strings",
                culture,
                "Resources.resw"));
            string? actual = catalog.Root!
                .Elements("data")
                .Single(element => string.Equals(
                    (string?)element.Attribute("name"),
                    "MainWindow_DisplayColorProfilePickerText.PlaceholderText",
                    StringComparison.Ordinal))
                .Element("value")
                ?.Value;
            Assert.Equal(value, actual);
        }
    }

    [Fact]
    public void ExecutableProjectsInheritTheSharedOpenBladeIcon()
    {
        string targets = ReadRepositoryFile("src", "Directory.Build.targets");
        string publish = ReadRepositoryFile("build", "Publish.ps1");

        Assert.Contains("'$(OutputType)' == 'Exe'", targets, StringComparison.Ordinal);
        Assert.Contains("'$(OutputType)' == 'WinExe'", targets, StringComparison.Ordinal);
        Assert.Contains("'$(ApplicationIcon)' == ''", targets, StringComparison.Ordinal);
        Assert.Contains(
            "OpenBlade.Tray\\Assets\\Brand\\OpenBlade.ico",
            targets,
            StringComparison.Ordinal);
        Assert.True(File.Exists(RepositoryPath(
            "src",
            "OpenBlade.Tray",
            "Assets",
            "Brand",
            "OpenBlade.ico")));

        string[] executableProjects =
        [
            "OpenBlade.Service",
            "OpenBlade.SessionAgent",
            "OpenBlade.Tray",
            "OpenBlade.Capture",
            "OpenBlade.Setup",
        ];
        foreach (string project in executableProjects)
        {
            Assert.Contains(
                $"src\\{project}\\{project}.csproj",
                publish,
                StringComparison.Ordinal);
            Assert.True(File.Exists(RepositoryPath("src", project, $"{project}.csproj")));
        }
    }

    [Fact]
    public void TrayDisablesRuntimeComWrapperDiagnosticsBookkeeping()
    {
        // .NET 10 ComWrappers appends every marshaled wrapper to a debugger-only list
        // that is never trimmed; each PropertyChanged delivered to a native {Binding}
        // re-registers MainViewModel, so the list reached 512 MB in one tray session.
        // The Tray therefore ships System.Diagnostics.Debugger.IsSupported=false.
        XDocument project = XDocument.Load(ProjectPath);
        XElement debuggerSupport = Assert.Single(
            project.Descendants(),
            element => element.Name.LocalName == "DebuggerSupport");

        Assert.Equal("false", debuggerSupport.Value.Trim());
        Assert.Null(Attribute(debuggerSupport, "Condition"));
        Assert.Null(Attribute(debuggerSupport.Parent!, "Condition"));
    }

    [Fact]
    public void TrayStartsOnlyItsExactSiblingSessionAgent()
    {
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        string launcher = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "SessionAgentLauncher.cs");

        Assert.Contains("SessionAgentLauncher.TryStartSibling()", app, StringComparison.Ordinal);
        Assert.Contains("AppContext.BaseDirectory", launcher, StringComparison.Ordinal);
        Assert.Contains("OpenBlade.SessionAgent.exe", launcher, StringComparison.Ordinal);
        Assert.Contains("UseShellExecute = false", launcher, StringComparison.Ordinal);
        Assert.DoesNotContain("Environment.GetEnvironmentVariable", launcher, StringComparison.Ordinal);
    }

    [Fact]
    public void ProfilesPageIsReadOnlyAndSubsystemPagesOwnProfileActions()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string profilesPage = SliceMethod(
            xaml,
            "<ScrollViewer x:Name=\"ProfilesPage\"",
            "<ScrollViewer x:Name=\"LaptopPage\"");

        Assert.Contains("x:Name=\"ProfilesComparisonLayout\"", xaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"ProfilesCompactLayout\"", xaml, StringComparison.Ordinal);
        Assert.Contains("Content=\"Import profiles\"", xaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnImportProfiles\"", xaml, StringComparison.Ordinal);
        Assert.Contains("AutomationProperties.Name=\"Import profiles from JSON\"", xaml, StringComparison.Ordinal);
        Assert.Contains("ViewModel.SelectedProfileComparisonOption", xaml, StringComparison.Ordinal);
        Assert.Contains("ViewModel.IsPluggedInProfileDraft", xaml, StringComparison.Ordinal);
        Assert.Contains("ViewModel.IsBatteryProfileDraft", xaml, StringComparison.Ordinal);
        Assert.Contains("ViewModel.IsUsbCProfileDraft", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("ViewModel.SavedActiveProfileSummary", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("ViewModel.PendingActiveProfileSummary", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain(
            "ViewModel.DiscardProfileDraftCommand",
            profilesPage,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "ViewModel.SaveProfilesCommand",
            profilesPage,
            StringComparison.Ordinal);
        Assert.Contains("ViewModel.DiscardProfileDraftCommand", xaml, StringComparison.Ordinal);
        Assert.Contains("ViewModel.SaveProfilesCommand", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("Text=\"Current display\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("OnCaptureCurrentDisplaySettings", xaml, StringComparison.Ordinal);
        Assert.Contains("ViewModel.SaveLaptopProfileDraftCommand", xaml, StringComparison.Ordinal);
        Assert.Contains("ViewModel.SaveLightingProfileDraftCommand", xaml, StringComparison.Ordinal);
        Assert.Contains("DisplayViewModel.CanSaveCurrentSettingsToProfile", xaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"DashboardPageHeader\"", xaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"LightingPageHeader\"", xaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"DisplayPageHeader\"", xaml, StringComparison.Ordinal);
        // Laptop, Lighting, Display and Cooling pad.
        Assert.Equal(4, CountOccurrences(
            xaml,
            "Content=\"{x:Bind ViewModel.SaveToActiveProfileLabel, Mode=OneWay}\""));
        Assert.Contains(
            "Content=\"{x:Bind ViewModel.DashboardProfileSaveLabel, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain("Text=\"Unsaved changes\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("Text=\"Not saved\"", xaml, StringComparison.Ordinal);
        Assert.Equal(4, CountOccurrences(xaml, "Content=\"Use profile settings\""));
        Assert.Equal(1, CountOccurrences(
            xaml,
            "Visibility=\"{x:Bind ViewModel.HasLaptopPageProfileRestoreOpportunity, Mode=OneWay}\""));
        Assert.Contains(
            "Visibility=\"{x:Bind ViewModel.HasDashboardProfileRestoreOpportunity, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Visibility=\"{x:Bind ViewModel.HasLightingProfileDifference, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Visibility=\"{x:Bind DisplayViewModel.HasProfileDifference, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Style=\"{StaticResource ProfileSaveStatusTextStyle}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Equal(4, CountOccurrences(
            xaml,
            "Style=\"{StaticResource ProfileSaveButtonStyle}\""));
        Assert.True(CountOccurrences(
            xaml,
            "Style=\"{StaticResource PageHeaderSecondaryButtonStyle}\"") >= 8);
        Assert.DoesNotContain(
            "Style=\"{StaticResource ProfileSaveOverflowButtonStyle}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "AutomationProperties.Name=\"More profile actions\"",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Fill=\"{ThemeResource SystemFillColorSuccessBrush}\" Visibility=\"{x:Bind ViewModel.IsConnected, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Fill=\"{ThemeResource SystemFillColorSuccessBrush}\" Visibility=\"{x:Bind ViewModel.IsReadinessReady, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain("HeaderActions.Margin", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("ViewModel.ThermalProfileRelationshipStatus", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("ViewModel.LightingProfileRelationshipStatus", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("DisplayViewModel.ProfileRelationshipStatus", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("Content=\"Save to profile\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("ToolTipService.ToolTip=\"Unsaved changes\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("AutomationProperties.Name=\"Unsaved changes\"", xaml, StringComparison.Ordinal);
        Assert.Equal(1, CountOccurrences(xaml, "Text=\"Unsaved\""));
        Assert.Equal(3, CountOccurrences(xaml, "Text=\"Changes pending\""));
        Assert.Equal(4, CountOccurrences(
            xaml,
            "Style=\"{StaticResource DraftStatusTextStyle}\""));
        string draftStatusStyle = SliceMethod(
            xaml,
            "<Style x:Key=\"DraftStatusTextStyle\"",
            "</Style>");
        Assert.Contains(
            "<Setter Property=\"TextWrapping\" Value=\"Wrap\" />",
            draftStatusStyle,
            StringComparison.Ordinal);
        Assert.Equal(1, CountOccurrences(xaml, "x:Name=\"LightingEffectPicker\""));
        Assert.DoesNotContain("PluggedInLightingEditor", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("BatteryLightingEditor", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("UsbCLightingEditor", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("ViewModel.SelectedManualChangeDurationOption", xaml, StringComparison.Ordinal);

        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        Assert.Contains("ViewModel.SaveDisplayProfileDraftCommand", window, StringComparison.Ordinal);
        Assert.Contains("DisplayViewModel.UserSettingsChanged +=", window, StringComparison.Ordinal);
        Assert.Contains(
            "args.PowerSource,",
            window,
            StringComparison.Ordinal);
        Assert.Contains("ViewModel.SavedDisplayProfileRestoreRequested +=", window, StringComparison.Ordinal);
        Assert.Contains("new SessionDisplaySettingsAdapter()", window, StringComparison.Ordinal);
        Assert.Contains("expectedPowerSource,", window, StringComparison.Ordinal);
        Assert.Contains("nameof(MainViewModel.ActivePowerSource)", window, StringComparison.Ordinal);
        Assert.Contains("DisplayViewModel.CurrentProfileSettings", window, StringComparison.Ordinal);
        Assert.Contains("DisplayViewModel.ActivePowerSource = ViewModel.ProfilePowerSource;", window, StringComparison.Ordinal);
        Assert.Contains("sourceAtStart != ViewModel.ProfilePowerSource", window, StringComparison.Ordinal);
        Assert.DoesNotContain("WindowsDisplaySettingsController", window, StringComparison.Ordinal);
        Assert.DoesNotContain("observedDisplayProfilePowerSource", window, StringComparison.Ordinal);
        Assert.Contains("ViewModel.ActiveSavedDisplayProfile", window, StringComparison.Ordinal);
    }

    [Fact]
    public void LogoAndFirmwareOnlyLaptopActionsUseTruthfulSettingsPatterns()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");

        Assert.Contains("Text=\"Laptop logo\"", xaml, StringComparison.Ordinal);
        Assert.Contains("Text=\"Laptop behavior\"", xaml, StringComparison.Ordinal);
        Assert.Contains("AccessibleName=\"Set function key behavior\"", xaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"GamingModeToggle\"", xaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"StartupAnimationToggle\"", xaml, StringComparison.Ordinal);
        Assert.Contains(
            "ItemsSource=\"{x:Bind AvailableFunctionKeyPrimaryOptions, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "SelectedItem=\"{x:Bind SelectedFunctionKeyPrimaryOption, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "PlaceholderText=\"{x:Bind FunctionKeyPrimaryStateLabel, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "SelectionChanged=\"OnFunctionKeyPrimaryChanged\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "IsEnabled=\"{x:Bind CanEditFunctionKeyPrimary, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Visibility=\"{x:Bind IsFunctionKeyFieldLoading, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "IsOn=\"{x:Bind GamingModeToggleIsOn, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "IsEnabled=\"{x:Bind CanEditGamingMode, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Visibility=\"{x:Bind IsGamingModeFieldLoading, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "IsOn=\"{x:Bind StartupAnimationToggleIsOn, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "IsEnabled=\"{x:Bind CanEditStartupAnimation, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Visibility=\"{x:Bind IsStartupAnimationFieldLoading, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains("x:Name=\"FunctionKeyFirmwareLoadingSlot\"", xaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"GamingModeFirmwareLoadingSlot\"", xaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"StartupAnimationFirmwareLoadingSlot\"", xaml, StringComparison.Ordinal);
        Assert.Equal(3, CountOccurrences(xaml, "FirmwareLoadingSlot\""));
        Assert.True(
            xaml.IndexOf("FunctionKeyFirmwareLoadingSlot", StringComparison.Ordinal)
            < xaml.IndexOf("AccessibleName=\"Set function key behavior\"", StringComparison.Ordinal));
        Assert.True(
            xaml.IndexOf("GamingModeFirmwareLoadingSlot", StringComparison.Ordinal)
            < xaml.IndexOf("x:Name=\"GamingModeToggle\"", StringComparison.Ordinal));
        Assert.True(
            xaml.IndexOf("StartupAnimationFirmwareLoadingSlot", StringComparison.Ordinal)
            < xaml.IndexOf("x:Name=\"StartupAnimationToggle\"", StringComparison.Ordinal));
        Assert.Contains("Toggled=\"OnGamingModeToggled\"", xaml, StringComparison.Ordinal);
        Assert.Contains(
            "Toggled=\"OnBlockWindowsKeyInGamingModeToggled\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Toggled=\"OnBlockAltTabInGamingModeToggled\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains("Toggled=\"OnStartupAnimationToggled\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("Content=\"Set&#x2026;\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("Content=\"Change\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Text=\"Laptop logo\" Style=\"{StaticResource CardTitleStyle}\"",
            xaml,
            StringComparison.Ordinal);

        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        string firmwareToggleHelper = SliceMethod(
            window,
            "private async Task ApplyLaptopBehaviorToggleAsync(",
            "private async void OnDashboardPerformanceChanged(");
        Assert.DoesNotContain("toggle.IsEnabled = false;", firmwareToggleHelper, StringComparison.Ordinal);
        Assert.DoesNotContain("toggle.IsEnabled = true;", firmwareToggleHelper, StringComparison.Ordinal);

        int functionKeys = xaml.IndexOf("AccessibleName=\"Set function key behavior\"", StringComparison.Ordinal);
        int gamingMode = xaml.IndexOf("x:Name=\"GamingModeToggle\"", StringComparison.Ordinal);
        int startupAnimation = xaml.IndexOf("x:Name=\"StartupAnimationToggle\"", StringComparison.Ordinal);
        Assert.True(functionKeys < gamingMode);
        Assert.True(gamingMode < startupAnimation);

        Assert.Contains("selected.Action", window, StringComparison.Ordinal);
        Assert.Contains("ViewModel.SelectedFunctionKeyPrimaryOption", window, StringComparison.Ordinal);
        Assert.Contains("ViewModel.ApplyOneShotLaptopControlCommand", window, StringComparison.Ordinal);
    }

    [Fact]
    public void FirmwareControlHandlers_DoNotOverrideBoundAvailability()
    {
        string window = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "MainWindow.xaml.cs");
        string hardwareHandlers = SliceMethod(
            window,
            "private async void OnDashboardPerformanceChanged(",
            "private void OnNavigationSelectionChanged(");

        Assert.DoesNotContain(
            ".IsEnabled =",
            hardwareHandlers,
            StringComparison.Ordinal);
    }

    [Fact]
    public void AboutPageOwnsSupportAndUsesBorderlessIconActions()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");

        Assert.Contains("x:Name=\"AboutNavigationItem\"", xaml, StringComparison.Ordinal);
        Assert.Contains("<NavigationView.FooterMenuItems>", xaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"AboutPage\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("Copy version information", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("OnCopyVersionInformation", window, StringComparison.Ordinal);
        Assert.DoesNotContain("DataTransferClipboard", window, StringComparison.Ordinal);
        Assert.Contains("AboutPage.Visibility = destination == \"about\"", window, StringComparison.Ordinal);
        Assert.Contains("LaptopPage.Visibility = destination == \"laptop\"", window, StringComparison.Ordinal);
        Assert.Contains("MainNavigation.SelectedItem = AboutNavigationItem", window, StringComparison.Ordinal);
        Assert.Contains("https://github.com/OpenBladeProject/openblade-core/issues", xaml, StringComparison.Ordinal);
        Assert.Contains("https://github.com/OpenBladeProject/openblade-docs", xaml, StringComparison.Ordinal);
        Assert.Contains("https://github.com/OpenBladeProject/openblade-core/blob/main/CHANGELOG.md", xaml, StringComparison.Ordinal);
        Assert.Contains("https://github.com/OpenBladeProject/openblade-core\"", xaml, StringComparison.Ordinal);
        Assert.Contains("ms-appx:///Assets/Brand/OpenBlade.png", xaml, StringComparison.Ordinal);
        Assert.Contains("Glyph=\"&#xE8A7;\"", xaml, StringComparison.Ordinal);
        Assert.Contains("Style=\"{StaticResource IconActionButtonStyle}\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("Content=\"Open\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("Content=\"View\"", xaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnShutdownOpenBlade\"", xaml, StringComparison.Ordinal);
        Assert.Contains("app.ShutdownOpenBladeAsync()", window, StringComparison.Ordinal);
        Assert.Contains("new ElevatedServiceControlLauncher()", app, StringComparison.Ordinal);
        Assert.Contains("app.StartOpenBladeAsync()", window, StringComparison.Ordinal);
        Assert.Contains("StartOpenBladeResult.AlreadyRunning", window, StringComparison.Ordinal);
        Assert.Contains("OpenBlade service is already running", window, StringComparison.Ordinal);
        Assert.Contains("StartOpenBladeProgressRing.IsActive", window, StringComparison.Ordinal);
        Assert.Contains("StartOpenBladeProgressRing.Visibility", window, StringComparison.Ordinal);
        Assert.DoesNotContain("StartOpenBladeProgressRing.Opacity", window, StringComparison.Ordinal);
        Assert.Contains("StartOpenBladeButtonLabel.Opacity", window, StringComparison.Ordinal);
        Assert.Contains("MainWindow_Start_Starting", window, StringComparison.Ordinal);
        Assert.Contains("MainWindow_Start_Button", window, StringComparison.Ordinal);
        Assert.Contains("SessionAgentLauncher.TryStopSibling()", app, StringComparison.Ordinal);
    }

    [Fact]
    public void TestedPlatformWarningUsesDashboardPillAndAboutDetails()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");

        Assert.Contains("x:Name=\"TestedPlatformWarningBadge\"", xaml, StringComparison.Ordinal);
        Assert.Contains(
            "Text=\"{x:Bind ViewModel.PlatformCompatibilityWarningTitle, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Visibility=\"{x:Bind ViewModel.HasUntestedPlatformVersion, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains("Click=\"OnTestedPlatformWarningClick\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain(
            "x:Name=\"DashboardTestedPlatformWarning\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains("x:Name=\"AboutTestedPlatformWarning\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain(
            "<InfoBar x:Name=\"AboutTestedPlatformWarning\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Background=\"{ThemeResource SystemFillColorCautionBrush}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain("Tested versions", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("AboutTestedPlatformCard", xaml, StringComparison.Ordinal);

        Assert.Contains(
            "private async void OnTestedPlatformWarningClick",
            window,
            StringComparison.Ordinal);
        Assert.Contains("ShowTestedPlatformWarningAsync", window, StringComparison.Ordinal);
        Assert.Contains(
            "NavigateToAboutTestedPlatformWarning",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "if (!ViewModel.HasIncompatibleFirmware)",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "Ignore this firmware mismatch and run anyway",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "SetFirmwareCompatibilityOverrideAsync",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "Text=\"Force run on incompatible firmware\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Visibility=\"{x:Bind ViewModel.HasIncompatibleFirmware, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "IsOn=\"{x:Bind ViewModel.AllowUntestedFirmware, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Toggled=\"OnFirmwareCompatibilityOverrideToggled\"",
            xaml,
            StringComparison.Ordinal);
    }

    [Fact]
    public void LabsGuidesLinkToCapabilityGatedControlsInTheirOriginalSection()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement navigation = NamedElement(document, "NavigationViewItem", "LabsNavigationItem");
        Assert.Equal("Labs", Attribute(navigation, "Content"));
        Assert.Equal("labs", Attribute(navigation, "Tag"));
        Assert.Equal("NavigationView.MenuItems", navigation.Parent?.Name.LocalName);
        Assert.Null(Attribute(navigation, "Visibility"));
        Assert.Null(Attribute(navigation, "IsEnabled"));

        XElement page = NamedElement(document, "ScrollViewer", "LabsPage");
        Assert.Equal("Explore experimental OpenBlade features.",
            Attribute(LocalizedElement(document, "TextBlock", "MainWindow_LabsDescription"), "Text"));
        XElement importCard = NamedElement(document, "Border", "ImportKeyboardLightingPresetCard");
        XElement rateCard = NamedElement(document, "Border", "LightingRefreshRateCard");
        XElement keyboard = NamedElement(document, "StackPanel", "LabsKeyboardSection");
        Assert.Contains(page, keyboard.Ancestors());
        XElement original = NamedElement(document, "StackPanel", "LightingKeyboardSection");
        XElement heading = keyboard.Elements().First();
        Assert.Equal(Attribute(original.Elements().First(), "Text"), Attribute(heading, "Text"));
        Assert.Equal("{StaticResource SectionHeaderStyle}", Attribute(heading, "Style"));
        Assert.Contains(original, importCard.Ancestors());
        Assert.Contains(original, rateCard.Ancestors());
        XElement importGuide = NamedElement(document, "Button", "LabsImportGuideButton");
        XElement rateGuide = NamedElement(document, "Button", "LabsLightingRateGuideButton");
        Assert.Contains(keyboard, importGuide.Ancestors());
        Assert.Contains(keyboard, rateGuide.Ancestors());
        Assert.Equal("OnOpenLabsLightingControl", Attribute(importGuide, "Click"));
        Assert.Equal("OnOpenLabsLightingControl", Attribute(rateGuide, "Click"));
        Assert.DoesNotContain(page.Descendants(), element => element.Name.LocalName == "ToggleSwitch");

        XElement iconStyle = KeyedElement(document, "Style", "LabsFeatureIconStyle");
        Assert.Equal("{StaticResource AppToolbarIconStyle}", Attribute(iconStyle, "BasedOn"));
        XElement glyph = Assert.Single(iconStyle.Elements(), element => Attribute(element, "Property") == "Glyph");
        XElement navigationIcon = Assert.Single(navigation.Descendants(), element => element.Name.LocalName == "FontIcon");
        Assert.Equal(Attribute(navigationIcon, "Glyph"), Attribute(glyph, "Value"));

        Assert.DoesNotContain(page.Descendants(), element =>
            Attribute(element, "Style") == "{StaticResource LabsFeatureIconStyle}");

        XElement[] featureTitles = [importCard, rateCard];
        foreach (XElement card in featureTitles)
        {
            XElement icon = Assert.Single(card.Descendants(), element =>
                element.Name.LocalName == "FontIcon"
                && Attribute(element, "Style") == "{StaticResource LabsFeatureIconStyle}");
            XElement title = Assert.Single(icon.Parent!.Elements(), element =>
                element.Name.LocalName == "TextBlock");
            Assert.Equal("{StaticResource CardTitleStyle}", Attribute(title, "Style"));
            Assert.Equal("Wrap", Attribute(title, "TextWrapping"));
            Assert.Equal("1", Attribute(title, "Grid.Column"));
        }
        XElement labControls = NamedElement(document, "StackPanel", "LightingLabControls");
        Assert.Equal("Collapsed", Attribute(labControls, "Visibility"));
        Assert.Contains(labControls, importCard.Ancestors());
        Assert.Contains(labControls, rateCard.Ancestors());
        Assert.Equal("{x:Bind ShowLightingEffectLabControls, Mode=OneWay}", Attribute(importCard, "Visibility"));
        Assert.Equal("{x:Bind ShowLightingEffectLabControls, Mode=OneWay}", Attribute(rateCard, "Visibility"));
        Assert.Equal("{x:Bind ViewModel.ShowLightingEffectLabControls, Mode=OneWay}", Attribute(keyboard, "Visibility"));

        XElement import = Assert.Single(importCard.Descendants(), element => element.Name.LocalName == "Button");
        Assert.Equal("Import keyboard lighting preset", Attribute(import, "AutomationProperties.Name"));
        Assert.Equal("{x:Bind CanControlLighting, Mode=OneWay}", Attribute(import, "IsEnabled"));
        Assert.Equal("OnImportKeyboardLighting", Attribute(import, "Click"));
        Assert.Equal(Attribute(import, "Name"), Attribute(importGuide, "Tag"));
        XElement importCue = Assert.Single(import.Descendants(), element =>
            element.Name.LocalName == "FontIcon" && Attribute(element, "Grid.Column") == "1");
        XElement guideCue = Assert.Single(importGuide.Descendants(), element =>
            element.Name.LocalName == "FontIcon" && Attribute(element, "Grid.Column") == "1");
        Assert.Equal(Attribute(guideCue, "Glyph"), Attribute(importCue, "Glyph"));
        Assert.Equal(Attribute(guideCue, "Style"), Attribute(importCue, "Style"));
        Assert.Equal("Raw", Attribute(importCue, "AutomationProperties.AccessibilityView"));
        XElement rate = Assert.Single(rateCard.Descendants(), element => element.Name.LocalName == "ToggleSwitch");
        Assert.Equal("{x:Bind IsSixtyHzLightingEnabled, Mode=OneWay}", Attribute(rate, "IsOn"));
        Assert.Equal("{x:Bind CanSetLightingRefreshRate, Mode=OneWay}", Attribute(rate, "IsEnabled"));
        Assert.Equal("OnLightingRefreshRateToggled", Attribute(rate, "Toggled"));
        Assert.Equal(Attribute(rate, "Name"), Attribute(rateGuide, "Tag"));

        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        Assert.DoesNotContain("LabFeaturesToggle", xaml, StringComparison.Ordinal);
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        Assert.Contains("LabsPage.Visibility = destination == \"labs\"", window, StringComparison.Ordinal);
        Assert.Contains("PrimaryNavigationItemKind.Labs => LabsNavigationItem", window, StringComparison.Ordinal);
        Assert.Contains("FileTypeFilter.Add(\".oblight\")", window, StringComparison.Ordinal);
        Assert.Contains("FileTypeFilter.Add(\".chroma\")", window, StringComparison.Ordinal);
        Assert.Contains("FileTypeFilter.Add(\".json\")", window, StringComparison.Ordinal);
        Assert.Contains("ReadBoundedKeyboardLightingFileAsync", window, StringComparison.Ordinal);
        Assert.Contains("MainWindow_LightingImport_ImportApplyButton", window, StringComparison.Ordinal);
        Assert.Contains("ViewModel.CanImportKeyboardLighting", window, StringComparison.Ordinal);
        Assert.Contains("ViewModel.TryImportKeyboardLighting", window, StringComparison.Ordinal);

        string search = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.GlobalSearchCatalog.cs");
        Assert.Contains("Page(LabsNavigationItem, LabsPage, \"MainWindow_LabsTitle.Text\")", search, StringComparison.Ordinal);
        Assert.Contains("Section(labs, LabsKeyboardSection, \"MainWindow_TextBlockKeyboard2.Text\",", search, StringComparison.Ordinal);
        Assert.Contains("Row(labsKeyboard, \"MainWindow_LabsImportTitle.Text\", nameof(LabsImportGuideButton))", search, StringComparison.Ordinal);
        Assert.Contains("Row(labsKeyboard, \"MainWindow_TextBlockSixtyHzLighting.Text\", nameof(LabsLightingRateGuideButton))", search, StringComparison.Ordinal);
        Assert.Contains("Row(keyboardLighting, \"MainWindow_TextBlockImportPreset.Text\", \"ImportKeyboardLightingPresetCard\",", search, StringComparison.Ordinal);
        Assert.Contains("Row(keyboardLighting, \"MainWindow_TextBlockSixtyHzLighting.Text\", \"LightingRefreshRateCard\",", search, StringComparison.Ordinal);
        Assert.DoesNotContain("LabFeaturesEnabled", search, StringComparison.Ordinal);
        Assert.DoesNotContain("LabFeaturesInfoButton", search, StringComparison.Ordinal);
        string guideScope = SliceMethod(search, "GlobalSearchResult labsKeyboard =", "Row(labsKeyboard,");
        Assert.Contains("exposed: () => ViewModel.ShowLightingEffectLabControls", guideScope, StringComparison.Ordinal);
        string guideHandler = SliceMethod(window, "private void OnOpenLabsLightingControl(",
            "public void NavigateToNotificationDestination(");
        Assert.Contains("!ViewModel.ShowLightingEffectLabControls", guideHandler, StringComparison.Ordinal);
        Assert.True(guideHandler.IndexOf("!ViewModel.ShowLightingEffectLabControls", StringComparison.Ordinal)
            < guideHandler.IndexOf("sections.Single(", StringComparison.Ordinal));
        Assert.Contains("OpenGlobalSearchResult(new GlobalSearchResult(", guideHandler, StringComparison.Ordinal);
    }

    [Fact]
    public void LightingAutoAppliesWithDebounceAndHasNoSeparateApplyAction()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");

        Assert.DoesNotContain("Apply lighting", xaml, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("Apply switch-off behavior", xaml, StringComparison.OrdinalIgnoreCase);
        Assert.Contains("TimeSpan.FromMilliseconds(500)", window, StringComparison.Ordinal);
        Assert.Contains("ScheduleLightingCommit", window, StringComparison.Ordinal);
        Assert.Contains(
            "CoalescingCommitState<LightingCommitRequest>",
            window,
            StringComparison.Ordinal);
        Assert.Contains("ViewModel.SetLightingCommand", window, StringComparison.Ordinal);
        Assert.Contains("ViewModel.SaveLightingPowerPolicyCommand", window, StringComparison.Ordinal);
        Assert.DoesNotContain("lightingCommitInProgress", window, StringComparison.Ordinal);
        Assert.DoesNotContain("chargeLimitCommitInProgress", window, StringComparison.Ordinal);
        Assert.DoesNotContain("gpuClockOffsetCommitInProgress", window, StringComparison.Ordinal);
        Assert.DoesNotContain("pendingChargeLimitPercent", window, StringComparison.Ordinal);
        Assert.DoesNotContain("pendingGpuClockOffsets", window, StringComparison.Ordinal);
    }

    [Fact]
    public void TrayCardSwitchesUseCompactRightAlignedPresentation()
    {
        string trayRoot = Path.GetDirectoryName(ProjectPath)!;
        string[] xamlFiles = Directory
            .EnumerateFiles(trayRoot, "*.xaml", SearchOption.AllDirectories)
            .Where(path => !path.Contains(
                    $"{Path.DirectorySeparatorChar}bin{Path.DirectorySeparatorChar}",
                    StringComparison.OrdinalIgnoreCase)
                && !path.Contains(
                    $"{Path.DirectorySeparatorChar}obj{Path.DirectorySeparatorChar}",
                    StringComparison.OrdinalIgnoreCase))
            .ToArray();

        Assert.NotEmpty(xamlFiles);
        List<(string Path, XElement Toggle)> switches = [];
        foreach (string path in xamlFiles)
        {
            XDocument document = XDocument.Load(path);
            XElement[] fileSwitches = document
                .Descendants()
                .Where(element => element.Name.LocalName == "ToggleSwitch")
                .ToArray();
            if (fileSwitches.Length == 0)
            {
                continue;
            }

            XElement style = Assert.Single(document.Descendants(), element =>
                element.Name.LocalName == "Style"
                && element.Attributes().Any(attribute =>
                    attribute.Name.LocalName == "Key"
                    && attribute.Value == "CompactCardToggleSwitchStyle"));
            Assert.Equal("ToggleSwitch", style.Attribute("TargetType")?.Value);
            Assert.Equal(
                "{StaticResource DefaultToggleSwitchStyle}",
                style.Attribute("BasedOn")?.Value);

            Dictionary<string, string> setters = style
                .Elements()
                .Where(element => element.Name.LocalName == "Setter")
                .ToDictionary(
                    element => element.Attribute("Property")!.Value,
                    element => element.Attribute("Value")!.Value,
                    StringComparer.Ordinal);
            Assert.Equal("Right", setters["HorizontalAlignment"]);
            Assert.Equal("Center", setters["VerticalAlignment"]);
            Assert.Equal("0", setters["MinWidth"]);
            Assert.Equal(string.Empty, setters["OffContent"]);
            Assert.Equal(string.Empty, setters["OnContent"]);

            switches.AddRange(fileSwitches.Select(element => (path, element)));
        }

        Assert.NotEmpty(switches);
        foreach ((string path, XElement toggle) in switches)
        {
            XAttribute? style = toggle.Attribute("Style");
            Assert.True(
                style is not null,
                $"{Path.GetRelativePath(trayRoot, path)} contains an unstyled ToggleSwitch.");
            Assert.Equal("{StaticResource CompactCardToggleSwitchStyle}", style.Value);
        }
    }

    [Fact]
    public void WindowsLightingOwnershipUsesCompactSettingsRow()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement toggle = NamedElement(document, "ToggleSwitch", "WindowsDynamicLightingToggle");
        XElement keyboardSection = NamedElement(document, "StackPanel", "LightingKeyboardSection");
        XElement row = toggle.Ancestors().First(element =>
            element.Name.LocalName == "Border"
            && Attribute(element, "Style") == "{StaticResource SettingsLastRowStyle}");
        Assert.Contains(keyboardSection, row.Ancestors());
        XElement heading = Assert.Single(keyboardSection.Elements(), element =>
            element.Name.LocalName == "TextBlock"
            && CanonicalLocalizedXaml.Identity(element) == "MainWindow_TextBlockKeyboard2");
        Assert.Equal("True", Attribute(heading, "CardReorder.IsHeader"));
        Assert.DoesNotContain(toggle.Ancestors(), ancestor =>
            Attribute(ancestor, "IsEnabled") == "{x:Bind CanRequestHardwareControl, Mode=OneWay}"
            || Attribute(ancestor, "Visibility") == "{x:Bind ShowOpenBladeKeyboardLightingControls, Mode=OneWay}");
        Assert.Equal("{StaticResource CompactCardToggleSwitchStyle}", Attribute(toggle, "Style"));
        Assert.Equal("1", Attribute(toggle, "Grid.Column"));
        string card = row.ToString();
        Assert.Contains(
            "Text=\"Use Windows for keyboard effects and brightness.\"",
            card,
            StringComparison.Ordinal);
        Assert.DoesNotContain("Content=\"Open settings\"", card, StringComparison.Ordinal);
        Assert.DoesNotContain(
            "NavigateUri=\"ms-settings:personalization-lighting\"",
            card,
            StringComparison.Ordinal);
        Assert.Contains(
            "Text=\"Choose the lighting mode for the Razer logo on the lid.\"",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "OpenBlade controls the lid logo, even when Windows controls the keyboard.",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "AutomationProperties.HelpText=\"Independent of Windows Dynamic Lighting.\"",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "OpenBlade stops all keyboard-lighting writes",
            card,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Windows Dynamic Lighting interface detected",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Quick effects observed in Synapse",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain("M1 through M5 are", xaml, StringComparison.Ordinal);
    }

    [Fact]
    public void SettingsExposeReorderableTelemetryAndTroubleshootingServiceControl()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");

        Assert.Contains("ViewModel.DashboardTelemetryItems", xaml, StringComparison.Ordinal);
        Assert.Contains("ViewModel.TrayHoverLabelItems", xaml, StringComparison.Ordinal);
        Assert.Contains("ItemsControl Grid.Row=\"1\"", xaml, StringComparison.Ordinal);
        Assert.Contains("CanDragItems=\"True\"", xaml, StringComparison.Ordinal);
        Assert.Contains("CanReorderItems=\"True\"", xaml, StringComparison.Ordinal);
        Assert.Contains("ReorderMode=\"Enabled\"", xaml, StringComparison.Ordinal);
        Assert.Contains("Style=\"{StaticResource DestructiveButtonStyle}\"", xaml, StringComparison.Ordinal);
        Assert.Contains("SystemFillColorCriticalBrush", xaml, StringComparison.Ordinal);
        Assert.Contains("Text=\"Shutdown\"", xaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"StopRazerServicesButton\"", xaml, StringComparison.Ordinal);
        Assert.Contains("AutomationProperties.LiveSetting=\"Polite\"", xaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnStopRazerServices\"", xaml, StringComparison.Ordinal);
        Assert.Contains("Stop Razer software?", window, StringComparison.Ordinal);
        Assert.Contains("Ending processes can discard unsaved changes", window, StringComparison.Ordinal);
        Assert.Contains("Keep running", window, StringComparison.Ordinal);
        string stopConfirmation = SliceMethod(
            window,
            "internal ContentDialog CreateRazerSoftwareStopConfirmation",
            "private async Task ShowRazerServiceStopResultAsync");
        Assert.Contains("DefaultButton = ContentDialogButton.Primary", stopConfirmation, StringComparison.Ordinal);
        Assert.Contains("TryPromptToStopRazerSoftware", window, StringComparison.Ordinal);
        Assert.Contains("PrimaryButtonStyle = (Style)Root.Resources[\"DestructiveButtonStyle\"]", window, StringComparison.Ordinal);
        Assert.Contains("RazerServiceStopOperation.ActiveServices", window, StringComparison.Ordinal);
        Assert.Contains("ElevatedServiceControlOutcome.Canceled", window, StringComparison.Ordinal);
        Assert.Contains("OpenBlade did not retry any stop request", window, StringComparison.Ordinal);
        Assert.Contains("StopRazerServicesProgressRing.IsActive = isBusy", window, StringComparison.Ordinal);
        Assert.Contains("MainWindow_StopRazer_Checking", window, StringComparison.Ordinal);
        Assert.Contains("MainWindow_StopRazer_Stopping", window, StringComparison.Ordinal);
        Assert.Contains("HandleStopRazerServicesAsync", window, StringComparison.Ordinal);
        Assert.Contains(
            "HandleStopRazerServicesAsync(prompted: false)",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "Volatile.Read(ref disposed) != 0 || Root.XamlRoot is not { } xamlRoot",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "\"ShowDialog\"",
            window,
            StringComparison.Ordinal);
        Assert.Contains("contentDialogGate.WaitAsync()", window, StringComparison.Ordinal);
        Assert.Contains("contentDialogGate.Release()", window, StringComparison.Ordinal);
        Assert.Contains("dialog.XamlRoot = xamlRoot", window, StringComparison.Ordinal);
        Assert.Contains(
            "Volatile.Read(ref disposed) == 0 && Root.XamlRoot is not null",
            window,
            StringComparison.Ordinal);
        string contentDialog = SliceMethod(
            window,
            "private async Task<ContentDialogResult?> ShowContentDialogAsync",
            "private async Task ShowMessageDialogAsync");
        Assert.Equal(1, CountOccurrences(contentDialog, "await dialog.ShowAsync()"));
        Assert.Contains("#47E10C", app, StringComparison.OrdinalIgnoreCase);
        Assert.Contains("x:Name=\"SettingsPageHeader\"", xaml, StringComparison.Ordinal);
        Assert.Contains("Text=\"Update channel\"", xaml, StringComparison.Ordinal);
        Assert.Contains(
            "ItemsSource=\"{x:Bind UpdateViewModel.ChannelOptions, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "SelectedItem=\"{x:Bind UpdateViewModel.SelectedChannelOption, Mode=TwoWay}\"",
            xaml,
            StringComparison.Ordinal);
        XElement settingsHeader = NamedElement(CanonicalLocalizedXaml.Load("MainWindow.xaml"), "Grid", "SettingsPageHeader");
        Assert.Equal("0,0,0,20", settingsHeader.Attribute("Margin")?.Value);
        Assert.Contains(
            "IsOn=\"{x:Bind ViewModel.AlwaysOverrideExternalLightingChanges, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Toggled=\"OnExternalLightingOverridePolicyToggled\"",
            xaml,
            StringComparison.Ordinal);

        int settingsShutdown = xaml.IndexOf(
            "x:Name=\"SettingsShutdownSection\"",
            StringComparison.Ordinal);
        int troubleshooting = xaml.IndexOf(
            "x:Name=\"TroubleshootingExpander\"",
            StringComparison.Ordinal);
        int stopRazerServices = xaml.IndexOf(
            "x:Name=\"StopRazerServicesButton\"",
            StringComparison.Ordinal);
        Assert.True(settingsShutdown >= 0);
        Assert.True(troubleshooting > settingsShutdown);
        Assert.True(stopRazerServices > troubleshooting);

        int dashboardSelector = xaml.IndexOf(
            "Text=\"Shown on Dashboard\"",
            StringComparison.Ordinal);
        int previousSubcard = xaml.LastIndexOf(
            "Style=\"{StaticResource SettingsEmphasizedSubcardStyle}\"",
            dashboardSelector,
            StringComparison.Ordinal);
        int previousRow = xaml.LastIndexOf(
            "Style=\"{StaticResource SettingsRowStyle}\"",
            dashboardSelector,
            StringComparison.Ordinal);
        Assert.True(previousRow > previousSubcard);
    }

    [Fact]
    public void DashboardCustomizerUsesTheSameNativeListViewReorderingAsTaskbarHover()
    {
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");

        Assert.Contains("new ObservableCollection<DashboardCardOption>()", window, StringComparison.Ordinal);
        Assert.Contains("CreateCustomizationDialog(", window, StringComparison.Ordinal);
        Assert.Contains("var reorderList = new Microsoft.UI.Xaml.Controls.ListView", window, StringComparison.Ordinal);
        Assert.Contains("CanDragItems = true", window, StringComparison.Ordinal);
        Assert.Contains("CanReorderItems = true", window, StringComparison.Ordinal);
        Assert.Contains("ReorderMode = ListViewReorderMode.Enabled", window, StringComparison.Ordinal);
        Assert.Contains("AllowDrop = true", window, StringComparison.Ordinal);
        Assert.Contains("DashboardCardOptionTemplate", window, StringComparison.Ordinal);
        Assert.Contains("ApplyDashboardCustomizerChanges()", window, StringComparison.Ordinal);
        Assert.Contains("HorizontalAlignment = Microsoft.UI.Xaml.HorizontalAlignment.Stretch", window, StringComparison.Ordinal);
        Assert.Contains("content = new StackPanel { Width = 600", window, StringComparison.Ordinal);
        Assert.Contains("MinWidth = 640", window, StringComparison.Ordinal);
        Assert.Contains("HorizontalContentAlignment = Microsoft.UI.Xaml.HorizontalAlignment.Stretch", window, StringComparison.Ordinal);
        Assert.DoesNotContain("Translation = new System.Numerics.Vector3(80, 0, 0)", window, StringComparison.Ordinal);
        Assert.DoesNotContain("grip.PointerMoved +=", window, StringComparison.Ordinal);
        Assert.Contains("x:Key=\"DashboardCardOptionTemplate\"", xaml, StringComparison.Ordinal);
        Assert.Contains("MinWidth=\"580\"", xaml, StringComparison.Ordinal);
        Assert.Contains("<ColumnDefinition Width=\"*\" />", xaml, StringComparison.Ordinal);
        Assert.Contains("<CheckBox Grid.Column=\"2\"", xaml, StringComparison.Ordinal);
        Assert.Contains("HorizontalAlignment=\"Right\"", xaml, StringComparison.Ordinal);
        Assert.Contains("RefreshDashboardCards();", window, StringComparison.Ordinal);
        Assert.Contains("Drag them into the order you want", window, StringComparison.Ordinal);
        Assert.DoesNotContain("CreateDashboardOrderButton", window, StringComparison.Ordinal);
        Assert.DoesNotContain("ObservableCollection<Grid>", window, StringComparison.Ordinal);
    }

    [Fact]
    public void DashboardCustomizationPreservesTheOriginalStatusCardWithoutRestarting()
    {
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");

        Assert.Contains("CreateDashboardLiveCard(option)", window, StringComparison.Ordinal);
        Assert.Contains("DashboardPowerModeCardTemplate", window, StringComparison.Ordinal);
        Assert.Contains("DashboardFansCardTemplate", window, StringComparison.Ordinal);
        Assert.Contains("DashboardBatteryCardTemplate", window, StringComparison.Ordinal);
        Assert.DoesNotContain("Content = \"Open\"", window, StringComparison.Ordinal);
        Assert.Contains("IAsyncDisposable, INotifyPropertyChanged", window, StringComparison.Ordinal);
        Assert.DoesNotContain(
            "DisplayViewModel.PropertyChanged += OnDisplayViewModelPropertyChanged",
            window,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "new PropertyChangedEventArgs(nameof(ViewModel))",
            window,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "new PropertyChangedEventArgs(nameof(DisplayViewModel))",
            window,
            StringComparison.Ordinal);
        Assert.Contains("dashboardCardPresentations", window, StringComparison.Ordinal);
        Assert.Contains("? DeviceStatusCard", window, StringComparison.Ordinal);
        Assert.Contains("DashboardCardHost.Children.Move", window, StringComparison.Ordinal);
        Assert.Contains("RefreshDashboardCards();", window, StringComparison.Ordinal);
        Assert.DoesNotContain("MoveCanonicalLaptopCardsIntoPlace", window, StringComparison.Ordinal);
        Assert.DoesNotContain("CompleteDashboardArrangement", window, StringComparison.Ordinal);
        Assert.DoesNotContain("DashboardLayoutRestartRequested", window, StringComparison.Ordinal);
        Assert.DoesNotContain("DashboardLayoutRestartRequested", app, StringComparison.Ordinal);
        Assert.DoesNotContain("--restart-after=", app, StringComparison.Ordinal);
        Assert.DoesNotContain("WaitForDashboardRestartParent", app, StringComparison.Ordinal);
    }

    [Fact]
    public void CanonicalLaptopCardsStartInTheirFinalHostBeforeLoaded()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement laptopHost = NamedElement(document, "StackPanel", "LaptopCardsHost");
        string[] cardNames = ["PowerModeCard", "FansCard", "BatteryCard"];
        Assert.Equal(cardNames, laptopHost.Elements().Take(cardNames.Length)
            .Select(element => Attribute(element, "Name")).ToArray());
        foreach (string cardName in cardNames)
        {
            XElement card = NamedElement(document, "ContentControl", cardName);
            Assert.Same(laptopHost, card.Parent);
            Assert.Equal("{x:Bind ViewModel}", Attribute(card, "Content"));
            string template = "Dashboard" + cardName + "Template";
            Assert.Equal("{StaticResource " + template + "}", Attribute(card, "ContentTemplate"));
            Assert.Single(document.Descendants(), element =>
                element.Name.LocalName == "DataTemplate" && Attribute(element, "Key") == template);
        }

        string loaded = SliceMethod(window, "private void OnRootLoaded(", "private void RegisterPageSections(");
        Assert.Contains("if (Volatile.Read(ref disposed) != 0)", loaded, StringComparison.Ordinal);
        Assert.True(loaded.IndexOf("Volatile.Read(ref disposed)", StringComparison.Ordinal)
            < loaded.IndexOf("rootLoaded.TrySetResult()", StringComparison.Ordinal));
        Assert.DoesNotContain("LaptopCardsHost.Children.Insert", window, StringComparison.Ordinal);
    }

    [Fact]
    public void EveryReusableDashboardCardBindsDirectlyToItsViewModel()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        string[] mainViewModelTemplates =
        [
            "DashboardPowerModeCardTemplate",
            "DashboardFansCardTemplate",
            "DashboardBatteryCardTemplate",
            "DashboardKeyboardBehaviorCardTemplate",
            "DashboardStartupAnimationCardTemplate",
            "DashboardLightingCardTemplate",
        ];

        foreach (string templateKey in mainViewModelTemplates)
        {
            string template = SliceMethod(
                xaml,
                $"<DataTemplate x:Key=\"{templateKey}\"",
                "</DataTemplate>");
            Assert.Contains("x:DataType=\"local:MainViewModel\"", template, StringComparison.Ordinal);
            Assert.DoesNotContain("x:Bind ViewModel.", template, StringComparison.Ordinal);
            Assert.DoesNotContain("DataContext=\"{x:Bind ViewModel", template, StringComparison.Ordinal);
        }

        string displayTemplate = SliceMethod(
            xaml,
            "<DataTemplate x:Key=\"DashboardDisplayCardTemplate\"",
            "</DataTemplate>");
        Assert.Contains(
            "x:DataType=\"local:DisplaySettingsViewModel\"",
            displayTemplate,
            StringComparison.Ordinal);
        Assert.DoesNotContain("x:Bind DisplayViewModel.", displayTemplate, StringComparison.Ordinal);
        Assert.DoesNotContain("DataContext=\"{x:Bind ViewModel", displayTemplate, StringComparison.Ordinal);

        string factory = SliceMethod(
            window,
            "private FrameworkElement CreateDashboardLiveCard",
            "private void OnRootLoaded");
        Assert.Contains("? DisplayViewModel", factory, StringComparison.Ordinal);
        Assert.Contains(": ViewModel", factory, StringComparison.Ordinal);
        Assert.Contains("Content = content", factory, StringComparison.Ordinal);
        Assert.DoesNotContain("Content = this", factory, StringComparison.Ordinal);

        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        foreach (string cardName in new[]
        {
            "PowerModeCard",
            "FansCard",
            "BatteryCard",
            "KeyboardBehaviorCard",
            "StartupAnimationCard",
            "LightingCard",
        })
        {
            XElement card = NamedElement(document, "ContentControl", cardName);
            Assert.Equal("{x:Bind ViewModel}", Attribute(card, "Content"));
        }

        XElement displayCard = NamedElement(document, "ContentControl", "DisplayCard");
        Assert.Equal("{x:Bind DisplayViewModel}", Attribute(displayCard, "Content"));
    }

    [Fact]
    public void ProductionPublishUsesSharedDotNetForInstalledAppsAndSelfContainedTools()
    {
        string publish = ReadRepositoryFile("build", "Publish.ps1");
        string validation = ReadRepositoryFile("build", "PublishPayloadValidation.ps1");
        string serviceProject = ReadRepositoryFile("src", "OpenBlade.Service", "OpenBlade.Service.csproj");
        string sessionAgentProject = ReadRepositoryFile(
            "src",
            "OpenBlade.SessionAgent",
            "OpenBlade.SessionAgent.csproj");
        string trayProject = ReadRepositoryFile("src", "OpenBlade.Tray", "OpenBlade.Tray.csproj");
        string setupProject = ReadRepositoryFile("src", "OpenBlade.Setup", "OpenBlade.Setup.csproj");
        string buildProperties = ReadRepositoryFile("Directory.Build.props");

        Assert.Contains(
            "$installedPublishArguments = @('--self-contained', 'false')",
            publish,
            StringComparison.Ordinal);
        Assert.Contains("'--property:PublishTrimmed=false'", publish, StringComparison.Ordinal);
        Assert.Contains("'--property:DebugType=None'", publish, StringComparison.Ordinal);
        Assert.Contains("'--property:DebugSymbols=false'", publish, StringComparison.Ordinal);
        Assert.Contains(
            "'--property:SatelliteResourceLanguages=en-US%3Bzh-CN%3Bru-RU'",
            publish,
            StringComparison.Ordinal);
        Assert.Contains("'--property:PublishSingleFile=true'", publish, StringComparison.Ordinal);
        Assert.Contains("'--property:EnableCompressionInSingleFile=true'", publish, StringComparison.Ordinal);
        string normalizedPublish = publish.Replace("\r\n", "\n", StringComparison.Ordinal);
        Assert.Contains("$payload ($installedPublishArguments + $serviceValidationArguments)", normalizedPublish);
        Assert.Contains("$payload $installedPublishArguments", normalizedPublish);
        Assert.Contains(
            "$stagingDeveloperTools ($productionPublishArguments + @('--self-contained', 'true'))",
            normalizedPublish);
        Assert.Contains(
            "$stagingBundle ($productionPublishArguments + $setupPublishArguments + @('--self-contained', 'true'))",
            normalizedPublish);
        Assert.Contains("<SelfContained>false</SelfContained>", serviceProject);
        Assert.Contains("<SelfContained>false</SelfContained>", sessionAgentProject);
        Assert.Contains("<SelfContained>false</SelfContained>", trayProject);
        Assert.Contains("<AppHostDotNetSearch>Global</AppHostDotNetSearch>", serviceProject);
        Assert.Contains("<AppHostDotNetSearch>Global</AppHostDotNetSearch>", sessionAgentProject);
        Assert.Contains("<AppHostDotNetSearch>Global</AppHostDotNetSearch>", trayProject);
        Assert.Contains(
            "<OpenBladeMinimumDotNetRuntimeVersion>10.0.12</OpenBladeMinimumDotNetRuntimeVersion>",
            buildProperties);
        Assert.Contains(
            "<FrameworkReference Update=\"Microsoft.NETCore.App\" RuntimeFrameworkVersion=\"$(OpenBladeMinimumDotNetRuntimeVersion)\" />",
            serviceProject);
        Assert.Contains(
            "<FrameworkReference Update=\"Microsoft.NETCore.App\" RuntimeFrameworkVersion=\"$(OpenBladeMinimumDotNetRuntimeVersion)\" />",
            sessionAgentProject);
        Assert.Contains(
            "<FrameworkReference Update=\"Microsoft.NETCore.App\" RuntimeFrameworkVersion=\"$(OpenBladeMinimumDotNetRuntimeVersion)\" />",
            trayProject);
        Assert.Contains("<WindowsAppSDKSelfContained>true</WindowsAppSDKSelfContained>", sessionAgentProject);
        Assert.Contains("<WindowsAppSDKSelfContained>true</WindowsAppSDKSelfContained>", trayProject);
        Assert.Contains("<PublishTrimmed>false</PublishTrimmed>", sessionAgentProject);
        Assert.Contains("<PublishTrimmed>false</PublishTrimmed>", trayProject);
        Assert.Contains(
            "<AssemblyMetadata Include=\"OpenBladeMinimumDotNetRuntimeVersion\"",
            setupProject);
        Assert.Contains("Assert-ProductionBundleFootprint", publish, StringComparison.Ordinal);
        Assert.Contains("OpenBlade setup must publish as one compressed executable", validation, StringComparison.Ordinal);
        Assert.Contains("must not pre-copy Setup into the payload", validation, StringComparison.Ordinal);
        Assert.Contains("Microsoft.Windows.AI.", validation, StringComparison.Ordinal);
        Assert.Contains("Microsoft.Windows.Widgets", validation, StringComparison.Ordinal);
        Assert.Contains("appsettings.Development.json", validation, StringComparison.Ordinal);
        Assert.Contains("CopyToPublishDirectory=\"Never\"", serviceProject, StringComparison.Ordinal);
    }

    private static string SliceMethod(string source, string startMarker, string endMarker)
    {
        int start = source.IndexOf(startMarker, StringComparison.Ordinal);
        Assert.True(start >= 0, $"Missing marker: {startMarker}");
        int end = source.IndexOf(endMarker, start, StringComparison.Ordinal);
        Assert.True(end > start, $"Missing marker: {endMarker}");
        return source[start..end];
    }

    [Fact]
    public void DashboardTelemetryUsesResponsiveSingleRowWithoutClipping()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string heroReadings = SliceMethod(
            xaml,
            "<Border x:Name=\"HeroReadings\"",
            ">");

        Assert.Contains("x:Name=\"HeroReadings\"", xaml, StringComparison.Ordinal);
        Assert.Contains("Padding=\"0,14,0,0\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Margin=\"0,18,0,0\"",
            heroReadings,
            StringComparison.Ordinal);
        Assert.Contains("<UniformGridLayout Orientation=\"Horizontal\"", xaml, StringComparison.Ordinal);
        Assert.Contains("MinItemWidth=\"100\"", xaml, StringComparison.Ordinal);
        Assert.Contains("MinColumnSpacing=\"0\"", xaml, StringComparison.Ordinal);
        Assert.Contains("MaximumRowsOrColumns=\"3\"", xaml, StringComparison.Ordinal);
        Assert.Contains("ItemsStretch=\"Fill\"", xaml, StringComparison.Ordinal);
        Assert.Contains("<StackPanel Spacing=\"3\">", xaml, StringComparison.Ordinal);
        Assert.Contains("TextWrapping=\"Wrap\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("<StackLayout Orientation=\"Horizontal\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("MinWidth=\"220\"", xaml, StringComparison.Ordinal);
    }

    [Fact]
    public void DashboardTelemetryPreferencesUseAConstrainedFullWidthRow()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");

        Assert.Contains("Grid.Row=\"1\"", xaml, StringComparison.Ordinal);
        Assert.Contains("Grid.ColumnSpan=\"2\"", xaml, StringComparison.Ordinal);
        Assert.Contains("ItemWidth=\"190\"", xaml, StringComparison.Ordinal);
    }

    [Fact]
    public void DashboardStatusPillsShareOneNeutralContainerStyle()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");

        Assert.Equal(3, CountOccurrences(
            xaml,
            "Style=\"{StaticResource StatusPillButtonStyle}\""));
        string warningBadge = SliceMethod(
            xaml,
            "x:Name=\"TestedPlatformWarningBadge\"",
            ">");
        Assert.Contains(
            "Style=\"{StaticResource StatusPillButtonStyle}\"",
            warningBadge,
            StringComparison.Ordinal);
        Assert.Contains(
            "<Setter Property=\"Background\" Value=\"{ThemeResource SubtleFillColorSecondaryBrush}\" />",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Background=\"{ThemeResource SystemFillColorCautionBackgroundBrush}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "<Setter Property=\"Foreground\" Value=\"{ThemeResource TextFillColorPrimaryBrush}\" />",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Visibility=\"{x:Bind ViewModel.HasActiveProfileDraft, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Fill=\"{ThemeResource AccentFillColorDefaultBrush}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Equal(2, CountOccurrences(xaml, "<ProgressRing Width=\"12\" Height=\"12\""));
    }

    [Fact]
    public void ExternalChangeFlyoutOffersTheScopedManualRecoveryAction()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string window = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "MainWindow.xaml.cs");

        Assert.Contains(
            "AutomationProperties.Name=\"Reapply OpenBlade settings\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "IsEnabled=\"{x:Bind ViewModel.CanReapplyChangedSettings, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Visibility=\"{x:Bind ViewModel.ShowReapplyChangedSettings, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains("OnReapplyChangedSettingsClick", window, StringComparison.Ordinal);
        Assert.Contains(
            "ViewModel.ReapplyChangedSettingsAsync(CancellationToken.None)",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "AutomationProperties.Name=\"Check current state\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Visibility=\"{x:Bind ViewModel.HasUnconfirmedWrites, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains("OnCheckCurrentStateClick", window, StringComparison.Ordinal);
        Assert.Contains(
            "ViewModel.CheckCurrentStateAsync(CancellationToken.None)",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "AutomationProperties.Name=\"Retry saved HyperBoost restore\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "IsEnabled=\"{x:Bind ViewModel.CanRecoverHyperBoostRestore, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Visibility=\"{x:Bind ViewModel.HasPendingHyperBoostRestore, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains("OnRecoverHyperBoostRestoreClick", window, StringComparison.Ordinal);
        Assert.Contains(
            "ViewModel.RecoverHyperBoostRestoreAsync(CancellationToken.None)",
            window,
            StringComparison.Ordinal);
    }

    [Fact]
    public void AttentionFlyoutIsDismissedWhenAttentionClears()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string window = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "MainWindow.xaml.cs").Replace("\r\n", "\n", StringComparison.Ordinal);

        Assert.Contains("x:Name=\"AttentionFlyout\"", xaml, StringComparison.Ordinal);
        Assert.Contains(
            "args.PropertyName == nameof(MainViewModel.HasAttention)\n"
                + "            && !ViewModel.HasAttention",
            window,
            StringComparison.Ordinal);
        Assert.Contains("AttentionFlyout.Hide()", window, StringComparison.Ordinal);
    }

    [Fact]
    public void StableComboBoxSelection_ReplaysTheViewModelAnchorAfterSourceChanges()
    {
        string source = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "StableComboBoxSelection.cs");

        Assert.Contains("ItemsControl.ItemsSourceProperty", source, StringComparison.Ordinal);
        Assert.Contains("comboBox.SelectionChanged += OnSelectionChanged", source, StringComparison.Ordinal);
        Assert.Contains("comboBox.Loaded += OnLoaded", source, StringComparison.Ordinal);
        Assert.Contains("QueueReconcile(comboBox, state)", source, StringComparison.Ordinal);
        Assert.Contains("TryFindEquivalentItem", source, StringComparison.Ordinal);
        Assert.Contains(
            "ReferenceEquals(item, anchor) || Equals(item, anchor)",
            source,
            StringComparison.Ordinal);
    }

    [Fact]
    public void ActiveProfileAndNestedControlStylesHaveSingleSemanticRoles()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");

        Assert.Equal(4, CountOccurrences(xaml, "Style=\"{StaticResource ActiveProfilePillStyle}\""));
        Assert.Equal(4, CountOccurrences(xaml, "Style=\"{StaticResource ActiveProfilePillTextStyle}\""));
        Assert.Contains("Text=\"Battery\" Style=\"{StaticResource CardTitleStyle}\" />", xaml, StringComparison.Ordinal);
        Assert.Contains("Text=\"Laptop performance\"", xaml, StringComparison.Ordinal);
        Assert.Contains("Text=\"Windows power mode\"", xaml, StringComparison.Ordinal);
        Assert.Equal(3, CountOccurrences(xaml, "Style=\"{StaticResource SettingsEmphasizedSubcardStyle}\""));
        Assert.Equal(2, CountOccurrences(xaml, "Style=\"{StaticResource SettingsLastEmphasizedSubcardStyle}\""));
        Assert.Equal(4, CountOccurrences(xaml, "Style=\"{StaticResource SettingsLastNeutralSubcardStyle}\""));
        Assert.Equal(4, CountOccurrences(xaml, "Style=\"{StaticResource SettingsLastEditorSubcardStyle}\""));
        Assert.DoesNotContain("x:Key=\"SettingsSubcardStyle\"", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("x:Key=\"SettingsLastSubcardStyle\"", xaml, StringComparison.Ordinal);
        Assert.Contains("<Setter Property=\"BorderThickness\" Value=\"0,1,0,0\" />", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("<Setter Property=\"Margin\" Value=\"16,0,16,14\" />", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("Text=\"On battery\"", xaml, StringComparison.Ordinal);
        // Accessory choices and opt-ins use the same single-line neutral role as Custom CPU,
        // while multi-control forms and command groups keep the hover-free editor role.
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement cpuTitle = LocalizedElement(document, "TextBlock", "MainWindow_TextBlockCPU");
        XElement cpuRow = cpuTitle.Ancestors().First(element => element.Name.LocalName == "Border");
        foreach (string name in new[] { "FanStopToggle", "AutomaticFanStopToggle" })
        {
            XElement row = NamedElement(document, "ToggleSwitch", name)
                .Ancestors().First(element => element.Name.LocalName == "Border");
            Assert.Equal(Attribute(cpuRow, "Style"), Attribute(row, "Style"));
            Assert.Null(Attribute(row, "Background"));
            Assert.Null(Attribute(row, "SettingsCardPointerVisual.IsEnabled"));
        }
        foreach (string name in new[]
                 {
                     "FanStopCpuLimitEditor", "FanStopCpuImmediateCutoffEditor",
                     "FanStopGpuLimitEditor", "FanStopGpuImmediateCutoffEditor", "FanStopExitSecondsEditor",
                     "AutomaticFanStopCpuLimitEditor", "AutomaticFanStopGpuLimitEditor", "AutomaticFanStopSecondsEditor",
                 })
        {
            XElement row = NamedElement(document, "NumberBox", name)
                .Ancestors().First(element => element.Name.LocalName == "Border");
            Assert.Equal("{StaticResource SettingsEditorSubcardStyle}", Attribute(row, "Style"));
            Assert.Null(Attribute(row, "Background"));
            Assert.Null(Attribute(row, "SettingsCardPointerVisual.IsEnabled"));
        }
        // Pad sections open with the laptop Fans card's first-row role; later rows are subcells.
        XElement fanModeRow = NamedElement(document, "ResponsiveChoiceSelector", "DashboardFanModeSelector")
            .Ancestors().First(element => element.Name.LocalName == "Border");
        foreach ((string name, string controlType) in new[]
                 {
                     ("CoolingPadFanLabel", "ResponsiveChoiceSelector"),
                     ("CoolingPadLightingLabel", "ResponsiveChoiceSelector"),
                     ("CoolingPadAutoProfileLabel", "ResponsiveChoiceSelector"),
                     ("CoolingPadDemandLabel", "ToggleSwitch"),
                     ("CoolingPadPrimaryColorLabel", "Button"),
                     ("CoolingPadWaveDirectionLabel", "ResponsiveChoiceSelector"),
                 })
        {
            XElement title = NamedElement(document, "TextBlock", name);
            XElement row = title.Ancestors().First(element => element.Name.LocalName == "Border");
            bool firstRow = name is "CoolingPadFanLabel" or "CoolingPadLightingLabel";
            Assert.Equal(Attribute(firstRow ? fanModeRow : cpuRow, "Style"), Attribute(row, "Style"));
            Assert.Equal(Attribute(cpuRow, "Padding"), Attribute(row, "Padding"));
            Assert.Equal(Attribute(cpuTitle, "Style"), Attribute(title, "Style"));
            Assert.Equal(Attribute(cpuTitle.Parent!, "VerticalAlignment"), Attribute(title, "VerticalAlignment"));
            Assert.Equal(Attribute(cpuTitle, "SizeChanged"), Attribute(title, "SizeChanged"));
            Assert.Equal(Attribute(cpuRow.Elements().Single(), "MinHeight"), Attribute(title.Parent!, "MinHeight"));
            Assert.Equal("20", Attribute(title.Parent!, "ColumnSpacing"));
            Assert.Equal("Wrap", Attribute(title, "TextWrapping"));
            XElement control = Assert.Single(row.Descendants(), element => element.Name.LocalName == controlType);
            if (controlType == "ToggleSwitch")
            {
                Assert.Equal("{StaticResource CompactCardToggleSwitchStyle}", Attribute(control, "Style"));
                Assert.Equal(Attribute(title, "Text"), Attribute(control, "AutomationProperties.Name"));
                Assert.Equal("{x:Bind ViewModel.CoolingPad.CanApply, Mode=OneWay}", Attribute(control, "IsEnabled"));
                Assert.Equal("{x:Bind ViewModel.CoolingPad.AllowDemandApi, Mode=TwoWay}", Attribute(control, "IsOn"));
                Assert.Equal("{x:Bind ViewModel.CoolingPad.ShowDemandApiOption, Mode=OneWay}", Attribute(row, "Visibility"));
            }
            foreach (string property in new[] { "Background", "Height", "Margin", "CornerRadius", "BorderThickness" })
            {
                Assert.Null(Attribute(row, property));
            }
        }
        foreach (string name in new[] { "CoolingPadFixedRpm", "CoolingPadBrightness" })
        {
            XElement control = document.Descendants().Single(element => Attribute(element, "Name") == name);
            XElement row = control.Ancestors().First(element => element.Name.LocalName == "Border");
            Assert.Equal("{StaticResource SettingsEditorSubcardStyle}", Attribute(row, "Style"));
            Assert.Null(Attribute(row, "Background"));
            Assert.Null(Attribute(row, "SettingsCardPointerVisual.IsEnabled"));
        }
        XElement curves = NamedElement(document, "Border", "CoolingPadCurves");
        Assert.Equal("{StaticResource SettingsEditorSubcardStyle}", Attribute(curves, "Style"));
        Assert.Null(Attribute(curves, "Background"));
        // Changes apply as they are made; the status row holds Release, or the check after an unconfirmed change.
        Assert.DoesNotContain(document.Descendants(), element => Attribute(element, "Name") is "CoolingPadCommands" or "CoolingPadApply" or "CoolingPadRefresh");
        XElement release = NamedElement(document, "Button", "CoolingPadRelease");
        XElement check = NamedElement(document, "Button", "CoolingPadCheck");
        Assert.Same(release.Parent, check.Parent);
        Assert.Equal(Attribute(release, "Grid.Column"), Attribute(check, "Grid.Column"));
        Assert.Equal("{StaticResource AppCommandButtonStyle}", Attribute(release, "Style"));
        Assert.Equal("{StaticResource AppAccentCommandButtonStyle}", Attribute(check, "Style"));
    }

    [Fact]
    public void DisplayBrightnessUsesSharedRowPresentationAndBoundedAccessibleEditor()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";
        XElement title = document.Descendants().Single(element => CanonicalLocalizedXaml.Identity(element) == "MainWindow_DisplayBrightnessTitle");
        XElement reference = document.Descendants().Single(element => CanonicalLocalizedXaml.Identity(element) == "MainWindow_TextBlockCPU");
        XElement row = title.Ancestors().First(element => element.Name.LocalName == "Border");
        XElement referenceRow = reference.Ancestors().First(element => element.Name.LocalName == "Border");
        Assert.Equal(reference.Attribute("Style")?.Value, title.Attribute("Style")?.Value);
        Assert.Equal("{StaticResource SettingsNeutralSubcardStyle}", referenceRow.Attribute("Style")?.Value);
        Assert.Equal("{StaticResource SettingsLastRowStyle}", row.Attribute("Style")?.Value);
        XElement lastStyle = document.Descendants().Single(element => (string?)element.Attribute(x + "Key") == "SettingsLastRowStyle");
        Assert.Equal("{StaticResource SettingsRowStyle}", lastStyle.Attribute("BasedOn")?.Value);
        XElement ordinaryStyle = document.Descendants().Single(element => (string?)element.Attribute(x + "Key") == "SettingsRowStyle");
        XElement neutralStyle = document.Descendants().Single(element => (string?)element.Attribute(x + "Key") == "SettingsNeutralSubcardStyle");
        foreach (string property in new[] { "Background", "local:SettingsCardPointerVisual.IsEnabled", "local:SettingsCardPointerVisual.PointerOverBackground" })
        {
            Assert.Equal(
                neutralStyle.Elements().Single(element => (string?)element.Attribute("Property") == property).Attribute("Value")?.Value,
                ordinaryStyle.Elements().Single(element => (string?)element.Attribute("Property") == property).Attribute("Value")?.Value);
        }
        Assert.Null(row.Attribute("Background"));
        Assert.Null(row.Attribute("Height"));
        XElement editor = row.Descendants().Single(element => element.Name.LocalName == "Slider");
        Assert.Equal("0", editor.Attribute("Minimum")?.Value);
        Assert.Equal("100", editor.Attribute("Maximum")?.Value);
        XElement lightingEditor = document.Descendants().Single(element =>
            (string?)element.Attribute(x + "Name") == "DashboardLightingBrightnessSlider");
        Assert.Equal(lightingEditor.Attribute("Style")?.Value, editor.Attribute("Style")?.Value);
        Assert.Equal("1", editor.Attribute("StepFrequency")?.Value);
        Assert.Equal("True", editor.Attribute("IsThumbToolTipEnabled")?.Value);
        Assert.Equal("{x:Bind BrightnessSliderValue, Mode=OneWay}", editor.Attribute("Value")?.Value);
        Assert.Equal("{x:Bind CanChangeBrightness, Mode=OneWay}", editor.Attribute("IsEnabled")?.Value);
        Assert.Equal("OnDisplayBrightnessSliderLoaded", editor.Attribute("Loaded")?.Value);
        Assert.Equal("OnDisplayBrightnessSliderUnloaded", editor.Attribute("Unloaded")?.Value);
        Assert.Equal("{x:Bind HasBrightnessReading, Mode=OneWay}", editor.Parent?.Attribute("Visibility")?.Value);
        XElement unavailable = row.Descendants().Single(element =>
            CanonicalLocalizedXaml.Identity(element) == "MainWindow_DisplayBrightnessUnavailableText");
        Assert.Equal("{x:Bind IsBrightnessUnavailable, Mode=OneWay}", unavailable.Attribute("Visibility")?.Value);
        Assert.DoesNotContain(row.Descendants(), element => element.Name.LocalName == "NumberBox");
        Assert.Contains(editor.Attributes(), attribute => attribute.Name.LocalName == "AutomationProperties.Name" && !string.IsNullOrWhiteSpace(attribute.Value));
    }

    [Fact]
    public void ReactiveRawInputBelongsToAlwaysRunningSessionAgent()
    {
        string source = ReadRepositoryFile(
            "src",
            "OpenBlade.SessionAgent",
            "WindowsReactiveKeyboardSource.cs");
        string agent = ReadRepositoryFile(
            "src",
            "OpenBlade.SessionAgent",
            "Program.cs");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");

        Assert.Contains("MessageOnlyWindow", source, StringComparison.Ordinal);
        Assert.Contains("RawInputDeviceInputSink", source, StringComparison.Ordinal);
        Assert.Contains("RawInputDeviceNotify", source, StringComparison.Ordinal);
        Assert.Contains("WindowMessageInputDeviceChange", source, StringComparison.Ordinal);
        Assert.Contains("TryResolveInputDevice", source, StringComparison.Ordinal);
        Assert.Contains("RazerBladeReactiveInputDevice", source, StringComparison.Ordinal);
        Assert.Contains("deviceKind != readVerifiedInputDeviceKind()", source, StringComparison.Ordinal);
        Assert.Contains("readBlade18KeyboardLayoutId()", source, StringComparison.Ordinal);
        Assert.Contains("readBlade14KeyboardEdition()", source, StringComparison.Ordinal);
        Assert.Contains("GetRawInputHeader", source, StringComparison.Ordinal);
        Assert.Contains("EnsureRawInputBuffer", source, StringComparison.Ordinal);
        Assert.Contains("stackalloc byte[SynapseRazerKeyReport.MaximumLength]", source, StringComparison.Ordinal);
        Assert.Contains("!profile.AcceptsReportLength(", source, StringComparison.Ordinal);
        // A hook-blocked edge produces no Raw Input packet, so the hook routes
        // its own confirmed edge instead of waiting for one.
        Assert.DoesNotContain("blade18Correlation", source, StringComparison.Ordinal);
        Assert.Contains("EmitAndRouteConfirmedBlade18Shortcut(", source, StringComparison.Ordinal);
        Assert.Contains("owner.ConfirmBlade18Input);", source, StringComparison.Ordinal);
        Assert.Contains("readSpecialKeyInputAdmitted", source, StringComparison.Ordinal);
        Assert.Contains(
            "readSpecialKeyInputAdmitted(specialKey)",
            source,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Rz09_0528PerformanceShortcutRawHidInput.TryCreateFunctionPTrigger",
            source,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "VirtualKeyPageUp",
            source,
            StringComparison.Ordinal);
        Assert.Contains("header.Type != RawInputTypeKeyboard", source, StringComparison.Ordinal);
        Assert.Contains("&& !targetDevice", source, StringComparison.Ordinal);
        Assert.True(
            source.IndexOf("hookHealth.Consume(", StringComparison.Ordinal)
                < source.IndexOf("EvaluateTargetPacket(", StringComparison.Ordinal),
            "Every keyboard packet must drain hook correlation before target recovery is evaluated.");
        Assert.DoesNotContain(
            "nint buffer = Marshal.AllocHGlobal(checked((int)size))",
            source,
            StringComparison.Ordinal);
        Assert.True(
            source.IndexOf("header.Type != RawInputTypeKeyboard", StringComparison.Ordinal)
                < source.IndexOf("EnsureRawInputBuffer(size)", StringComparison.Ordinal),
            "Non-target non-keyboard packets must be rejected before the full packet buffer is acquired.");
        Assert.DoesNotContain("GetForegroundWindow", source, StringComparison.Ordinal);
        Assert.DoesNotContain("rawInput.Keyboard.VirtualKey", source, StringComparison.Ordinal);
        Assert.Contains("ServiceReactiveLightingLoop", agent, StringComparison.Ordinal);
        Assert.DoesNotContain("ReactiveKeyPulsePump", window, StringComparison.Ordinal);
        Assert.DoesNotContain("WindowsRawKeyboardSource", window, StringComparison.Ordinal);
    }

    [Fact]
    public void ElevatedWindowInputDoesNotShipAUiAccessBroker()
    {
        string sessionProgram = ReadRepositoryFile(
            "src",
            "OpenBlade.SessionAgent",
            "Program.cs");
        string publish = ReadRepositoryFile("build", "Publish.ps1");
        string validation = ReadRepositoryFile(
            "build",
            "PublishPayloadValidation.ps1");

        Assert.Contains("WindowsReactiveKeyboardSourceFactory.Instance", sessionProgram, StringComparison.Ordinal);
        Assert.DoesNotContain("UiAccessInputKeyboardSourceFactory", sessionProgram, StringComparison.Ordinal);
        Assert.DoesNotContain("OpenBlade.InputAgent.csproj", publish, StringComparison.Ordinal);
        Assert.DoesNotContain("UiAccessSigningCertificateThumbprint", publish, StringComparison.Ordinal);
        Assert.Contains("SigningThumbprint", publish, StringComparison.Ordinal);
        Assert.Contains("Invoke-OpenBladeSigning", publish, StringComparison.Ordinal);
        Assert.Contains("must not contain the abandoned UIAccess input agent", validation, StringComparison.Ordinal);
        Assert.False(File.Exists(RepositoryPath(
            "src",
            "OpenBlade.InputAgent",
            "OpenBlade.InputAgent.csproj")));
        Assert.False(File.Exists(RepositoryPath(
            "tests",
            "OpenBlade.InputAgent.Tests",
            "OpenBlade.InputAgent.Tests.csproj")));
    }

    [Fact]
    public void SelfContainedPublishRequiresAndCopiesWinUiCompiledResources()
    {
        string project = ReadRepositoryFile("src", "OpenBlade.Tray", "OpenBlade.Tray.csproj");

        Assert.Contains("Name=\"PublishApplicationResourceIndex\"", project, StringComparison.Ordinal);
        Assert.Contains("AfterTargets=\"Publish\"", project, StringComparison.Ordinal);
        Assert.Contains("$(TargetDir)$(AssemblyName).pri", project, StringComparison.Ordinal);
        Assert.Contains("$(PublishDir)$(AssemblyName).pri", project, StringComparison.Ordinal);
        Assert.Contains("<OpenBladeCompiledXaml Include=\"$(TargetDir)*.xbf\" />", project, StringComparison.Ordinal);
        Assert.Contains("Condition=\"'@(OpenBladeCompiledXaml)' == ''\"", project, StringComparison.Ordinal);
        Assert.Contains("SourceFiles=\"@(OpenBladeCompiledXaml)\"", project, StringComparison.Ordinal);
        Assert.Contains("DestinationFolder=\"$(PublishDir)\"", project, StringComparison.Ordinal);
        Assert.Contains("<Error", project, StringComparison.Ordinal);
        Assert.Contains("!Exists('$(TargetDir)$(AssemblyName).pri')", project, StringComparison.Ordinal);
        Assert.Contains("<Copy", project, StringComparison.Ordinal);
    }

    [Fact]
    public void TrayExecutableIsPinnedUnpackagedFrameworkDependentWinUiAndContainsNoWpf()
    {
        string project = ReadRepositoryFile("src", "OpenBlade.Tray", "OpenBlade.Tray.csproj");
        string packageVersions = ReadRepositoryFile("Directory.Packages.props");
        Assert.Contains("<OutputType>WinExe</OutputType>", project, StringComparison.Ordinal);
        Assert.Contains("<TargetFramework>net10.0-windows10.0.26100.0</TargetFramework>", project, StringComparison.Ordinal);
        Assert.Contains("<SupportedOSPlatformVersion>10.0.26100.0</SupportedOSPlatformVersion>", project, StringComparison.Ordinal);
        Assert.Contains("<UseWinUI>true</UseWinUI>", project, StringComparison.Ordinal);
        Assert.Contains("<UseWindowsForms>true</UseWindowsForms>", project, StringComparison.Ordinal);
        Assert.Contains("<WindowsPackageType>None</WindowsPackageType>", project, StringComparison.Ordinal);
        Assert.Contains("<WindowsAppSDKSelfContained>true</WindowsAppSDKSelfContained>", project, StringComparison.Ordinal);
        Assert.Contains("<SelfContained>false</SelfContained>", project, StringComparison.Ordinal);
        Assert.Contains("<AppHostDotNetSearch>Global</AppHostDotNetSearch>", project, StringComparison.Ordinal);
        Assert.Contains(
            "<FrameworkReference Update=\"Microsoft.WindowsDesktop.App.WindowsForms\" RuntimeFrameworkVersion=\"$(OpenBladeMinimumDotNetRuntimeVersion)\" />",
            project,
            StringComparison.Ordinal);
        Assert.Contains("<RuntimeIdentifier>win-x64</RuntimeIdentifier>", project, StringComparison.Ordinal);
        Assert.Contains("<PlatformTarget>x64</PlatformTarget>", project, StringComparison.Ordinal);
        Assert.Contains("<Platforms>x64</Platforms>", project, StringComparison.Ordinal);
        Assert.Contains("<PublishTrimmed>false</PublishTrimmed>", project, StringComparison.Ordinal);
        Assert.Contains("<ApplicationManifest>app.manifest</ApplicationManifest>", project, StringComparison.Ordinal);
        Assert.Contains("<ApplicationIcon Condition=\"Exists('Assets\\Brand\\OpenBlade.ico')\">", project, StringComparison.Ordinal);
        Assert.Contains("Assets\\Brand\\**\\*.ico\" Condition=\"Exists('Assets\\Brand')", project, StringComparison.Ordinal);
        Assert.Contains("<Content Update=\"Assets\\Brand\\OpenBlade.png\">", project, StringComparison.Ordinal);
        Assert.Contains("<CopyToOutputDirectory>PreserveNewest</CopyToOutputDirectory>", project, StringComparison.Ordinal);
        Assert.Contains("<CopyToPublishDirectory>PreserveNewest</CopyToPublishDirectory>", project, StringComparison.Ordinal);
        Assert.Contains("<PackageReference Include=\"Microsoft.WindowsAppSDK.WinUI\" />", project, StringComparison.Ordinal);
        Assert.Contains("<PackageReference Include=\"Microsoft.WindowsAppSDK.Runtime\" />", project, StringComparison.Ordinal);
        Assert.Contains(
            "<PackageVersion Include=\"Microsoft.WindowsAppSDK.WinUI\" Version=\"[2.2.1]\" />",
            packageVersions,
            StringComparison.Ordinal);
        Assert.Contains(
            "<PackageVersion Include=\"Microsoft.WindowsAppSDK.Runtime\" Version=\"[2.2.0]\" />",
            packageVersions,
            StringComparison.Ordinal);
        Assert.Contains(
            "The umbrella package also deploys",
            packageVersions,
            StringComparison.Ordinal);
        Assert.DoesNotContain("Include=\"Microsoft.WindowsAppSDK\"", project, StringComparison.Ordinal);
        Assert.Contains("<ImportFrameworkWinFXTargets>true</ImportFrameworkWinFXTargets>", project, StringComparison.Ordinal);
        Assert.Contains("prevents the Windows Desktop SDK from sending WinUI XAML through the WPF compiler", project, StringComparison.Ordinal);
        Assert.DoesNotContain("UseWPF", project, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("PresentationCore", project, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("PresentationFramework", project, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("Microsoft.WindowsDesktop.App.WPF", project, StringComparison.OrdinalIgnoreCase);

        string manifest = ReadRepositoryFile("src", "OpenBlade.Tray", "app.manifest");
        Assert.Contains("<supportedOS Id=\"{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}\" />", manifest, StringComparison.Ordinal);
        Assert.Contains("<maxversiontested Id=\"10.0.26100.0\" />", manifest, StringComparison.Ordinal);
        Assert.Contains(">PerMonitorV2</dpiAwareness>", manifest, StringComparison.Ordinal);
        Assert.Contains(">true</longPathAware>", manifest, StringComparison.Ordinal);

        string trayRoot = Path.GetDirectoryName(ProjectPath)!;
        foreach (string file in Directory.EnumerateFiles(trayRoot, "*", SearchOption.AllDirectories)
                     .Where(path => (path.EndsWith(".cs") || path.EndsWith(".xaml"))
                         && !path.Contains($"{Path.DirectorySeparatorChar}bin{Path.DirectorySeparatorChar}")
                         && !path.Contains($"{Path.DirectorySeparatorChar}obj{Path.DirectorySeparatorChar}")))
        {
            string source = File.ReadAllText(file);
            Assert.DoesNotContain("using System.Windows;", source, StringComparison.Ordinal);
            Assert.DoesNotContain("System.Windows.Controls", source, StringComparison.Ordinal);
            Assert.DoesNotContain("DynamicResource", source, StringComparison.Ordinal);
            Assert.DoesNotContain("Wpf", source, StringComparison.OrdinalIgnoreCase);
        }
    }

    [Fact]
    public void WinUiSpecificAdaptersPreserveDispatchAndNotificationAreaContracts()
    {
        string dispatcher = ReadRepositoryFile("src", "OpenBlade.Tray", "WinUiDispatcher.cs");
        Assert.Contains("dispatcherQueue.HasThreadAccess", dispatcher, StringComparison.Ordinal);
        Assert.Contains("token.ThrowIfCancellationRequested()", dispatcher, StringComparison.Ordinal);
        Assert.Contains("dispatcherQueue.TryEnqueue", dispatcher, StringComparison.Ordinal);
        Assert.Contains("completion.TrySetCanceled", dispatcher, StringComparison.Ordinal);
        Assert.Contains("completion.TrySetException(exception)", dispatcher, StringComparison.Ordinal);

        string trayHost = ReadRepositoryFile("src", "OpenBlade.Tray", "WinFormsTrayIconHost.cs");
        Assert.Contains("TrayIconMenu_Open", trayHost, StringComparison.Ordinal);
        Assert.Contains("TrayIconMenu_Exit", trayHost, StringComparison.Ordinal);
        Assert.Contains("menu.Items.Add(new ToolStripSeparator())", trayHost, StringComparison.Ordinal);
        Assert.Contains(
            "trayIcon.MouseDoubleClick += OnTrayIconMouseDoubleClick",
            trayHost,
            StringComparison.Ordinal);
        Assert.Contains(
            "trayIcon.MouseDoubleClick -= OnTrayIconMouseDoubleClick",
            trayHost,
            StringComparison.Ordinal);
        Assert.Contains("viewModel.TrayHoverLabelText", trayHost, StringComparison.Ordinal);
        Assert.Contains("viewModel.PropertyChanged +=", trayHost, StringComparison.Ordinal);
        Assert.Contains("viewModel.PropertyChanged -=", trayHost, StringComparison.Ordinal);
        Assert.Contains("nameof(MainViewModel.TrayIconState)", trayHost, StringComparison.Ordinal);
        Assert.Contains("OpenBladeIconAssets.LoadTrayIcon", trayHost, StringComparison.Ordinal);
        Assert.Contains("Interlocked.Exchange(ref disposed, 1)", trayHost, StringComparison.Ordinal);
        Assert.Contains("trayIcon.Visible = false", trayHost, StringComparison.Ordinal);
        Assert.Contains("trayIcon.Dispose()", trayHost, StringComparison.Ordinal);
        Assert.Contains("notificationPresenter?.TryShow(notification)", trayHost, StringComparison.Ordinal);
        Assert.Contains("trayIcon.Icon = replacement", trayHost, StringComparison.Ordinal);
        Assert.Contains("ToolTipIcon.None", trayHost, StringComparison.Ordinal);
        Assert.DoesNotContain("ToolTipIcon.Info", trayHost, StringComparison.Ordinal);
        Assert.DoesNotContain("notificationIconRestoreTimer", trayHost, StringComparison.Ordinal);
        Assert.DoesNotContain("trayIcon.Icon = notificationIcon", trayHost, StringComparison.Ordinal);
        Assert.Contains("menu.Dispose()", trayHost, StringComparison.Ordinal);

        string notificationPresenter = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "WindowsAppNotificationPresenter.cs");
        Assert.Contains("AppNotificationManager.Default", notificationPresenter, StringComparison.Ordinal);
        Assert.Contains("manager.Register()", notificationPresenter, StringComparison.Ordinal);
        Assert.Contains("builder.SetAppLogoOverride(logoUri)", notificationPresenter, StringComparison.Ordinal);
        Assert.Contains("builder.SetTag(notification.ReplacementTag)", notificationPresenter, StringComparison.Ordinal);
        Assert.Contains(".AddArgument(\"destination\"", notificationPresenter, StringComparison.Ordinal);
        Assert.Contains("notificationInvoked(destination)", notificationPresenter, StringComparison.Ordinal);
        Assert.Contains("Enum.IsDefined(parsed)", notificationPresenter, StringComparison.Ordinal);
        Assert.Contains("\"OpenBlade.png\"", notificationPresenter, StringComparison.Ordinal);

        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        Assert.Contains("OpenBladeIconAssets.ApplicationIconPath is { } applicationIconPath", window, StringComparison.Ordinal);
        Assert.Contains("AppWindow.SetIcon(applicationIconPath)", window, StringComparison.Ordinal);
        Assert.Contains(
            "args.SelectedItem is not FanModeOption selected",
            window,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "args.AddedItems.FirstOrDefault() is not FanModeOption selected",
            window,
            StringComparison.Ordinal);

        string shellThemeSource = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "WindowsShellThemeSource.cs");
        Assert.Contains("SystemUsesLightTheme", shellThemeSource, StringComparison.Ordinal);
        Assert.Contains("ShellThemeSelectionPolicy.ShouldUseLightTrayIconGlyphs", shellThemeSource, StringComparison.Ordinal);
        Assert.Contains("SystemEvents.UserPreferenceChanged +=", shellThemeSource, StringComparison.Ordinal);
        Assert.Contains("private readonly UISettings uiSettings = new()", shellThemeSource, StringComparison.Ordinal);
        Assert.Contains("uiSettings.ColorValuesChanged += OnColorValuesChanged", shellThemeSource, StringComparison.Ordinal);
        Assert.Contains("OnColorValuesChanged(UISettings sender, object args) => QueueThemeRefresh()", shellThemeSource, StringComparison.Ordinal);
        Assert.Contains("uiSettings.ColorValuesChanged -= OnColorValuesChanged", shellThemeSource, StringComparison.Ordinal);
        Assert.Contains("dispatcherQueue.TryEnqueue(RefreshTheme)", shellThemeSource, StringComparison.Ordinal);
        Assert.Contains("TrayIconThemeChanged?.Invoke", shellThemeSource, StringComparison.Ordinal);
        Assert.Contains("SystemEvents.UserPreferenceChanged -=", shellThemeSource, StringComparison.Ordinal);
        Assert.DoesNotContain("CreateTimer()", shellThemeSource, StringComparison.Ordinal);
    }

    [Fact]
    public void PerformanceNotificationsShareAReplacementTag()
    {
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        Assert.Contains(
            "PerformanceNotificationReplacementTag = \"performance\"",
            app,
            StringComparison.Ordinal);

        int failureStart = app.IndexOf(
            "\"Performance mode could not be changed\"",
            StringComparison.Ordinal);
        int successStart = app.IndexOf(
            "\"Performance mode changed\"",
            StringComparison.Ordinal);
        int showNotification = app.IndexOf(
            "trayIconHost.ShowNotification(notification)",
            StringComparison.Ordinal);
        Assert.True(
            failureStart >= 0 && successStart > failureStart && showNotification > successStart,
            "The performance notification branches must remain discoverable.");

        Assert.Contains(
            "ReplacementTag: PerformanceNotificationReplacementTag",
            app[failureStart..successStart],
            StringComparison.Ordinal);
        Assert.Contains(
            "ReplacementTag: PerformanceNotificationReplacementTag",
            app[successStart..showNotification],
            StringComparison.Ordinal);
    }

    [Fact]
    public void NotificationSettingsKeepDurableFailureStatusIndependentFromToasts()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");

        Assert.Contains("Notification preferences", xaml, StringComparison.Ordinal);
        Assert.Contains("AppUpdateNotificationsEnabled", xaml, StringComparison.Ordinal);
        Assert.Contains("FirmwareUpdateNotificationsEnabled", xaml, StringComparison.Ordinal);
        Assert.Contains("ControllerAdvisoryNotificationsEnabled", xaml, StringComparison.Ordinal);
        Assert.Contains("OperationFailureNotificationsEnabled", xaml, StringComparison.Ordinal);
        Assert.Contains("ViewModel.TroubleshootingRecentErrorStatus", window, StringComparison.Ordinal);
        Assert.Contains("ViewModel.ControllerAdvisoryText", window, StringComparison.Ordinal);
    }

    [Fact]
    public void NotificationObservationWaitsForAppliedServiceStateAfterPreferencesLoad()
    {
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        string initialization = SliceMethod(
            window,
            "private async Task InitializeCoreAsync()",
            "private void OnViewModelPropertyChanged(");
        int preferences = initialization.IndexOf(
            "ApplyNotificationPreferences(initialNotifications)",
            StringComparison.Ordinal);
        int subscription = initialization.IndexOf(
            "ViewModel.PropertyChanged += OnViewModelPropertyChanged",
            StringComparison.Ordinal);
        int start = initialization.IndexOf("await ViewModel.StartAsync()", StringComparison.Ordinal);
        Assert.True(preferences >= 0 && subscription > preferences && start > subscription);

        string compactInitialization = string.Concat(
            initialization.Where(character => !char.IsWhiteSpace(character)));
        Assert.Contains(
            "if(ViewModel.HasAppliedServiceState&&!notificationCoordinator.ObservationReady){PrimeNotificationObservation();}",
            compactInitialization,
            StringComparison.Ordinal);

        string propertyHandler = SliceMethod(
            window,
            "private void OnViewModelPropertyChanged(",
            "private void ApplyThemeAndQueueSave(");
        string compactHandler = string.Concat(
            propertyHandler.Where(character => !char.IsWhiteSpace(character)));
        Assert.Contains(
            "if(args.PropertyName==nameof(MainViewModel.HasAppliedServiceState)"
                + "&&ViewModel.HasAppliedServiceState&&!notificationCoordinator.ObservationReady){PrimeNotificationObservation();}",
            compactHandler,
            StringComparison.Ordinal);
        Assert.True(propertyHandler.IndexOf("PrimeNotificationObservation()", StringComparison.Ordinal)
            < propertyHandler.IndexOf("ObserveNotificationState(args.PropertyName)", StringComparison.Ordinal));
    }

    [Fact]
    public void WindowPersistsUpdateKeysOnlyWhenTheNotificationCoordinatorChangesThem()
    {
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        int start = window.IndexOf("private void OnAppUpdateAvailable(", StringComparison.Ordinal);
        int end = window.IndexOf("private void ApplyNotificationPreferences(", start, StringComparison.Ordinal);
        Assert.True(start >= 0 && end > start);
        string handlers = window[start..end];
        string compact = string.Concat(handlers.Where(character => !char.IsWhiteSpace(character)));
        Assert.Contains(
            "if(notificationCoordinator.OnAppUpdateAvailable(args,notificationPreferences)){QueuePreferenceSave();}",
            compact, StringComparison.Ordinal);
        Assert.Contains(
            "if(notificationCoordinator.OnFirmwareUpdateAvailable(args,notificationPreferences)){QueuePreferenceSave();}",
            compact, StringComparison.Ordinal);
        Assert.Contains("notificationCoordinator.RestoreDeliveredUpdates(", window, StringComparison.Ordinal);
        Assert.Contains("LastNotifiedReleaseTag: notificationCoordinator.LastNotifiedReleaseTag", window, StringComparison.Ordinal);
        Assert.Contains("LastNotifiedFirmwareSignature: notificationCoordinator.LastNotifiedFirmwareSignature", window, StringComparison.Ordinal);
        Assert.Contains("notificationCoordinator.Prime(CaptureNotificationObservation())", window, StringComparison.Ordinal);
        Assert.Contains("UpdateViewModel.UpdateAvailable -= OnAppUpdateAvailable", window, StringComparison.Ordinal);
        Assert.Contains("FirmwareUpdateViewModel.UpdateAvailable -= OnFirmwareUpdateAvailable", window, StringComparison.Ordinal);

        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        Assert.Contains("if (host is null)", app, StringComparison.Ordinal);
        Assert.Contains("return false;", app, StringComparison.Ordinal);
        Assert.Contains("return true;", app, StringComparison.Ordinal);
    }

    [Fact]
    public void WinUiAppRoutesEveryExitSourceThroughLifecycleAndGuardsActivation()
    {
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        Assert.Contains("exitLifecycle.ExitAsync()", app, StringComparison.Ordinal);
        Assert.Contains("exitLifecycle.TryRunWhileActive", app, StringComparison.Ordinal);
        Assert.Contains("DiagnosticTrace.TraceException", app, StringComparison.Ordinal);
        Assert.Contains("RequestTrayExitAsync()", app, StringComparison.Ordinal);
        Assert.Contains("Keep background features running", app, StringComparison.Ordinal);
        Assert.Contains("Shut down completely", app, StringComparison.Ordinal);
        Assert.Contains("System.Windows.Forms.Application.EnableVisualStyles()", app, StringComparison.Ordinal);
        Assert.Contains("ShowTrayTaskDialog", app, StringComparison.Ordinal);
        Assert.Contains("WindowNative.GetWindowHandle(window.HostWindow)", app, StringComparison.Ordinal);
        Assert.Contains("service shutdown elevation was canceled", app, StringComparison.Ordinal);
        string compactApp = string.Concat(app.Where(character => !char.IsWhiteSpace(character)));
        Assert.Contains(
            "(_,_)=>Enqueue(()=>_=ExitTrayAsync())",
            compactApp,
            StringComparison.Ordinal);
        Assert.Contains(
            "newTrayExitController(ShowTrayExitDialog,ExitTrayAsync,ShutdownOpenBladeAsync);",
            compactApp,
            StringComparison.Ordinal);
        Assert.Contains(
            "WindowsServiceStateConfirmation.WaitForStoppedAsync,()=>_=SessionAgentLauncher.TryStopSibling(),ExitTrayAsync);",
            compactApp,
            StringComparison.Ordinal);
    }

    [Fact]
    public void ElevatedServiceHelpersRunBeforeTrayAndSessionInitialization()
    {
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        int helperGate = app.IndexOf(
            "ElevatedServiceControlLauncher.ParseHelperAction",
            StringComparison.Ordinal);
        int helperBranch = app.IndexOf("if (elevatedServiceHelper)", StringComparison.Ordinal);
        int helperCall = app.IndexOf(
            "_ = RunElevatedServiceControlHelperAsync(helperAction);",
            helperBranch,
            StringComparison.Ordinal);
        int helperReturn = app.IndexOf("return;", helperCall, StringComparison.Ordinal);
        int invalidHelperBranch = app.IndexOf(
            "if (helperParseResult == ElevatedServiceHelperParseResult.Invalid)",
            StringComparison.Ordinal);
        int invalidHelperExit = app.IndexOf("Exit();", invalidHelperBranch, StringComparison.Ordinal);
        int invalidHelperReturn = app.IndexOf(
            "return;",
            invalidHelperExit,
            StringComparison.Ordinal);
        int normalInitialization = app.IndexOf(
            "System.Windows.Forms.Application.EnableVisualStyles()",
            StringComparison.Ordinal);
        int instanceClaim = app.IndexOf(
            "TrayInstanceCoordinator.TryStart",
            StringComparison.Ordinal);
        int windowCreation = app.IndexOf("CreateMainWindow(", StringComparison.Ordinal);
        int sessionAgentStart = app.IndexOf("StartSessionAgent();", StringComparison.Ordinal);

        Assert.True(helperGate >= 0);
        Assert.True(helperGate < helperBranch);
        Assert.True(helperBranch < helperCall);
        Assert.True(helperCall < helperReturn);
        Assert.True(helperReturn < normalInitialization);
        Assert.True(invalidHelperBranch >= 0);
        Assert.True(invalidHelperBranch < invalidHelperExit);
        Assert.True(invalidHelperExit < invalidHelperReturn);
        Assert.True(invalidHelperReturn < normalInitialization);
        Assert.Contains("ElevatedServiceHelperParseResult.Invalid", app, StringComparison.Ordinal);
        Assert.Contains("rejected malformed elevated service helper arguments", app, StringComparison.Ordinal);
        Assert.True(normalInitialization < instanceClaim);
        Assert.True(normalInitialization < windowCreation);
        Assert.True(normalInitialization < sessionAgentStart);
        Assert.Contains("new ServiceClient()", app, StringComparison.Ordinal);
        Assert.Contains("new CancellationTokenSource(TimeSpan.FromSeconds(10))", app, StringComparison.Ordinal);
        Assert.Contains("serviceClient.ShutdownOpenBladeAsync", app, StringComparison.Ordinal);
        Assert.Contains("WindowsServiceStartOperation.StartAsync", app, StringComparison.Ordinal);
        Assert.Contains("RazerServiceStopOperation.StopAllAsync", app, StringComparison.Ordinal);
        Assert.Contains("OpenBlade.Tray.StopRazerServicesHelper", app, StringComparison.Ordinal);
        Assert.Contains("RazerServiceStopHardExitTimeout", app, StringComparison.Ordinal);
        Assert.Contains("_ => Environment.Exit(1)", app, StringComparison.Ordinal);
        Assert.Contains("new CancellationTokenSource(TimeSpan.FromSeconds(65))", app, StringComparison.Ordinal);
        string helper = SliceMethod(
            app,
            "private async Task RunElevatedServiceControlHelperAsync(",
            "private async Task RequestTrayExitAsync()");
        string compactHelper = string.Concat(
            helper.Where(character => !char.IsWhiteSpace(character)));
        Assert.Contains(
            "awaitTask.Run(()=>WindowsServiceStartOperation.StartAsync(timeout.Token),timeout.Token);",
            compactHelper,
            StringComparison.Ordinal);
        Assert.Contains("new TrayServiceStartCoordinator", app, StringComparison.Ordinal);
        Assert.Contains("WindowsServiceStateConfirmation.WaitForRunningAsync", app, StringComparison.Ordinal);
        Assert.Contains("TrayServiceStartResult.Unconfirmed", app, StringComparison.Ordinal);
        Assert.Contains("new TrayCompleteShutdownCoordinator", app, StringComparison.Ordinal);
        Assert.Contains("WindowsServiceStateConfirmation.WaitForStoppedAsync", app, StringComparison.Ordinal);
        Assert.Contains("TrayCompleteShutdownResult.Unconfirmed", app, StringComparison.Ordinal);
        Assert.Contains("did not retry the request", app, StringComparison.Ordinal);
        string launcher = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "ElevatedServiceControlLauncher.cs");
        int taskRun = launcher.IndexOf("await Task.Run(", StringComparison.Ordinal);
        int processStart = launcher.IndexOf("Process.Start(startInfo)", StringComparison.Ordinal);
        int waitForExit = launcher.IndexOf("WaitForExitAsync", StringComparison.Ordinal);
        Assert.True(taskRun >= 0);
        Assert.True(taskRun < processStart);
        Assert.True(processStart < waitForExit);
        Assert.DoesNotContain(
            "window.ViewModel.ShutdownOpenBladeAsync",
            app,
            StringComparison.Ordinal);
    }

    [Fact]
    public void RuntimeThemeUsesRootRequestedThemeWithoutLegacyThemeWatchers()
    {
        string themeManager = ReadRepositoryFile("src", "OpenBlade.Tray", "ThemeManager.cs");
        string appXaml = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml");
        Assert.Contains("ThemeSelectionPolicy.Resolve", themeManager, StringComparison.Ordinal);
        Assert.Contains("root.RequestedTheme", themeManager, StringComparison.Ordinal);

        string windowXaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        Assert.Contains(
            "Background=\"Transparent\"",
            windowXaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "x:Key=\"NavigationViewDefaultPaneBackground\"",
            windowXaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "x:Key=\"NavigationViewContentBackground\" Color=\"Transparent\"",
            windowXaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "x:Key=\"NavigationViewExpandedPaneBackground\"",
            windowXaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "x:Key=\"NavigationViewSelectionIndicatorForeground\"",
            windowXaml,
            StringComparison.Ordinal);
        Assert.Contains("MinimumWidthDip = 800", ReadRepositoryFile(
            "src", "OpenBlade.Tray", "MainWindow.xaml.cs"), StringComparison.Ordinal);
        Assert.Contains("MinimumHeightDip = 600", ReadRepositoryFile(
            "src", "OpenBlade.Tray", "MainWindow.xaml.cs"), StringComparison.Ordinal);

        Assert.DoesNotContain("RequestedTheme", appXaml, StringComparison.Ordinal);

        string trayRoot = Path.GetDirectoryName(ProjectPath)!;
        foreach (string file in Directory.EnumerateFiles(trayRoot, "*", SearchOption.AllDirectories)
                     .Where(path => (path.EndsWith(".cs") || path.EndsWith(".xaml"))
                         && !path.Contains($"{Path.DirectorySeparatorChar}bin{Path.DirectorySeparatorChar}")
                         && !path.Contains($"{Path.DirectorySeparatorChar}obj{Path.DirectorySeparatorChar}")))
        {
            string source = File.ReadAllText(file);
            bool isRegistryReader = file.EndsWith(
                "WindowsRegistryReader.cs",
                StringComparison.OrdinalIgnoreCase);
            bool isShellThemeSource = file.EndsWith(
                "WindowsShellThemeSource.cs",
                StringComparison.OrdinalIgnoreCase);
            bool isTextScaleConsumer = file.EndsWith(
                "MainWindow.xaml.cs",
                StringComparison.OrdinalIgnoreCase);
            bool isThxInstallerHostReader = file.EndsWith(
                "ThxAudioInstallLauncher.cs",
                StringComparison.OrdinalIgnoreCase);
            bool isInstalledApplicationReader = file.EndsWith(
                "InstalledApplicationDiscovery.cs",
                StringComparison.OrdinalIgnoreCase);
            if (!isRegistryReader && !isShellThemeSource && !isThxInstallerHostReader && !isInstalledApplicationReader)
            {
                Assert.DoesNotContain(
                    "Microsoft.Win32",
                    source.Replace("using Microsoft.Win32.SafeHandles;", string.Empty, StringComparison.Ordinal),
                    StringComparison.Ordinal);
            }
            if (!isShellThemeSource)
            {
                Assert.DoesNotContain("SystemEvents", source, StringComparison.Ordinal);
                Assert.DoesNotContain(@"Themes\Personalize", source, StringComparison.Ordinal);
            }
            if (isThxInstallerHostReader)
            {
                Assert.Contains("RegistryHive.LocalMachine", source, StringComparison.Ordinal);
                Assert.DoesNotContain("RegistryHive.CurrentUser", source, StringComparison.Ordinal);
            }
            bool isAccentColorManager = file.EndsWith(
                "AccentColorManager.cs",
                StringComparison.OrdinalIgnoreCase);
            // Reordering reads the native reduced-motion setting; it does not watch colors.
            bool isReducedMotionConsumer = file.EndsWith(
                "LiveReorderBehavior.cs",
                StringComparison.OrdinalIgnoreCase);
            if (!isAccentColorManager && !isTextScaleConsumer && !isShellThemeSource && !isReducedMotionConsumer)
            {
                Assert.DoesNotContain("UISettings", source, StringComparison.Ordinal);
            }
            if (!isAccentColorManager && !isShellThemeSource)
            {
                Assert.DoesNotContain("ColorValuesChanged", source, StringComparison.Ordinal);
            }
            Assert.DoesNotContain("Application.RequestedTheme", source, StringComparison.Ordinal);
        }
    }

    [Fact]
    public void PersonalizationSupportsAnimatedDashboardNavigationOrderAndAccentColor()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        string accentManager = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "AccentColorManager.cs");
        Assert.Contains("<AddDeleteThemeTransition", xaml, StringComparison.Ordinal);
        Assert.Contains("<RepositionThemeTransition", xaml, StringComparison.Ordinal);
        Assert.Contains("dashboardCardPresentations", window, StringComparison.Ordinal);
        Assert.Contains("DashboardCardHost.Children.Move", window, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"NavigationMenuExpander\"", xaml, StringComparison.Ordinal);
        Assert.Contains("ItemsSource=\"{x:Bind PrimaryNavigationItems, Mode=OneWay}\"", xaml, StringComparison.Ordinal);
        Assert.Contains("AutomationProperties.Name=\"Navigation menu pages\"", xaml, StringComparison.Ordinal);
        Assert.Contains("OnPrimaryNavigationItemsCollectionChanged", window, StringComparison.Ordinal);
        Assert.Contains("changingPrimaryNavigationOrder", window, StringComparison.Ordinal);
        Assert.Contains("ApplyNavigationDestination(destination)", window, StringComparison.Ordinal);
        Assert.DoesNotContain("OnCustomizeNavigation", window, StringComparison.Ordinal);
        Assert.DoesNotContain("Title = \"Customize navigation\"", window, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"TaskbarHoverLabelExpander\"", xaml, StringComparison.Ordinal);
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        foreach (string name in new[] { "NavigationMenuExpander", "TaskbarHoverLabelExpander" })
        {
            Assert.Equal("False", (string?)NamedElement(document, "Expander", name).Attribute("IsExpanded"));
        }
        Assert.Contains("App accent color", xaml, StringComparison.Ordinal);
        Assert.Contains("OpenBlade green", window, StringComparison.Ordinal);
        Assert.DoesNotContain("Razer green", window, StringComparison.Ordinal);
        Assert.DoesNotContain("OnResetAccentColor", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("OnResetAccentColor", window, StringComparison.Ordinal);
        Assert.Contains("Windows accent", window, StringComparison.Ordinal);
        Assert.Contains("ColorValuesChanged +=", accentManager, StringComparison.Ordinal);
        Assert.Contains("existing.Color = color", accentManager, StringComparison.Ordinal);
        Assert.Contains("GetAccentResourceDictionaries(applicationResources)", accentManager,
            StringComparison.Ordinal);
        Assert.Contains("ApplyBrushPalette(applicationResources)", accentManager,
            StringComparison.Ordinal);
        Assert.Contains("current.MergedDictionaries", accentManager,
            StringComparison.Ordinal);
        Assert.Contains("new[] { \"Light\", \"Dark\" }", accentManager,
            StringComparison.Ordinal);
        Assert.Contains("#47E10C", ReadRepositoryFile(
            "src",
            "OpenBlade.Tray.Core",
            "AppearancePreferences.cs"), StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public void RuntimeThemeSynchronizesMicaBackdropWithRootActualTheme()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");

        Assert.DoesNotContain("<Window.SystemBackdrop>", xaml, StringComparison.Ordinal);
        string attach = SliceMethod(window, "internal void AttachToHost()", "internal void DetachFromHost()");
        string detach = SliceMethod(window, "internal void DetachFromHost()", "public MainViewModel ViewModel");
        Assert.Contains("ContentHost.AttachBackdrop(HostWindow, Root)", attach, StringComparison.Ordinal);
        Assert.Contains("ContentHost.DetachBackdrop(Root)", detach, StringComparison.Ordinal);
        Assert.DoesNotContain("DisposeBackdrop", detach, StringComparison.Ordinal);
        Assert.DoesNotContain("new MicaBackdropHost", window, StringComparison.Ordinal);
        int ensureDispatcher = window.IndexOf(
            "dispatcherQueue.EnsureSystemDispatcherQueue()",
            StringComparison.Ordinal);
        int createBackdrop = window.IndexOf(
            "ContentHost.AttachBackdrop(HostWindow, Root)",
            StringComparison.Ordinal);
        Assert.True(ensureDispatcher >= 0 && ensureDispatcher < createBackdrop);

        string contentHost = ReadRepositoryFile("src", "OpenBlade.Tray", "WindowContentHost.cs");
        string attachBackdrop = SliceMethod(contentHost, "internal void AttachBackdrop", "internal void DetachBackdrop");
        Assert.Contains("if (backdrop is null)", attachBackdrop, StringComparison.Ordinal);
        Assert.Contains("backdrop = new MicaBackdropHost(window, themeSource)", attachBackdrop, StringComparison.Ordinal);
        Assert.Contains("backdrop.SetThemeSource(themeSource)", attachBackdrop, StringComparison.Ordinal);
        Assert.Equal(1, CountOccurrences(contentHost, "new MicaBackdropHost"));
        Assert.DoesNotContain("AttachBackdrop", ReadRepositoryFile("src", "OpenBlade.Tray", "TrayDashboardWindow.xaml.cs"), StringComparison.Ordinal);
        string dispose = SliceMethod(window, "public async ValueTask DisposeAsync()", "private async ValueTask DisposeOwnedResourcesAsync()");
        int ownerGuard = dispose.IndexOf("ownsHost && ReferenceEquals(ContentHost.ActiveView, this)", StringComparison.Ordinal);
        int releaseBackdrop = dispose.IndexOf("ContentHost.DisposeBackdrop", StringComparison.Ordinal);
        int releaseChrome = dispose.IndexOf("WindowTitleBarLifetime.Release", StringComparison.Ordinal);
        Assert.True(ownerGuard >= 0 && ownerGuard < releaseBackdrop && releaseBackdrop < releaseChrome);
        Assert.Equal(1, CountOccurrences(window, "ContentHost.DisposeBackdrop"));

        string host = ReadRepositoryFile("src", "OpenBlade.Tray", "MicaBackdropHost.cs");
        Assert.Contains("MicaController.IsSupported()", host, StringComparison.Ordinal);
        Assert.Contains("new SystemBackdropConfiguration", host, StringComparison.Ordinal);
        Assert.Contains("Theme = ToBackdropTheme(root.ActualTheme)", host, StringComparison.Ordinal);
        Assert.Contains("window.Activated += OnWindowActivated", host, StringComparison.Ordinal);
        Assert.Contains("window.Activated -= OnWindowActivated", host, StringComparison.Ordinal);
        string rebind = SliceMethod(host, "internal void SetThemeSource", "internal void DetachThemeSource");
        int clearOldRoot = rebind.IndexOf("root = null", StringComparison.Ordinal);
        int unsubscribe = rebind.IndexOf("previous.ActualThemeChanged -= OnActualThemeChanged", StringComparison.Ordinal);
        int subscribe = rebind.IndexOf("source.ActualThemeChanged += OnActualThemeChanged", StringComparison.Ordinal);
        Assert.True(clearOldRoot >= 0 && clearOldRoot < unsubscribe && unsubscribe < subscribe);
        Assert.Contains("source is not null && configuration is not null", rebind, StringComparison.Ordinal);
        Assert.Contains("configuration.Theme = ToBackdropTheme(source.ActualTheme)", rebind, StringComparison.Ordinal);
        Assert.Contains("ReferenceEquals(root, sender)", host, StringComparison.Ordinal);
        Assert.Contains("configuration.Theme = ToBackdropTheme(sender.ActualTheme)", host, StringComparison.Ordinal);
        Assert.Contains(
            "args.WindowActivationState != WindowActivationState.Deactivated",
            host,
            StringComparison.Ordinal);
        Assert.Contains("ElementTheme.Light => SystemBackdropTheme.Light", host, StringComparison.Ordinal);
        Assert.Contains("ElementTheme.Dark => SystemBackdropTheme.Dark", host, StringComparison.Ordinal);
        Assert.Contains("ElementTheme.Default => SystemBackdropTheme.Default", host, StringComparison.Ordinal);
        Assert.Contains("previousController?.Dispose()", host, StringComparison.Ordinal);
        Assert.Contains("FailedInitializationCleanup", host, StringComparison.Ordinal);
    }

    [Fact]
    public void WindowExtendsMicaThroughNativeCaptionArea()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        Assert.Contains("x:Name=\"AppTitleBar\"", xaml, StringComparison.Ordinal);
        Assert.Contains("Grid.Row=\"0\"", xaml, StringComparison.Ordinal);
        Assert.Equal("UserControl", CanonicalLocalizedXaml.Load("MainWindow.xaml").Root!.Name.LocalName);
        Assert.Contains("HostWindow.Title = \"OpenBlade\"", window, StringComparison.Ordinal);
        Assert.Contains("Background=\"Transparent\"", xaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"MainNavigation\"", xaml, StringComparison.Ordinal);
        Assert.Contains("Grid.Row=\"1\"", xaml, StringComparison.Ordinal);
        Assert.Contains("IsTitleBarAutoPaddingEnabled=\"False\"", xaml, StringComparison.Ordinal);

        int initialize = window.IndexOf("InitializeComponent()", StringComparison.Ordinal);
        int extend = window.IndexOf("ExtendsContentIntoTitleBar = true", StringComparison.Ordinal);
        int setTitleBar = window.IndexOf("SetTitleBar(AppTitleBar)", StringComparison.Ordinal);
        int createBackdrop = window.IndexOf("ContentHost.AttachBackdrop(HostWindow, Root)", StringComparison.Ordinal);
        Assert.True(initialize >= 0 && initialize < extend);
        Assert.True(extend < setTitleBar && setTitleBar < createBackdrop);
        Assert.DoesNotContain("SetDragRectangles", window, StringComparison.Ordinal);
        Assert.DoesNotContain("InputNonClientPointerSource", window, StringComparison.Ordinal);
        Assert.DoesNotContain("ButtonForegroundColor", window, StringComparison.Ordinal);
        Assert.Contains("AppWindowTitleBar.IsCustomizationSupported()", window, StringComparison.Ordinal);
        Assert.Contains("AppWindow.TitleBar.PreferredTheme", window, StringComparison.Ordinal);
        Assert.Contains("TitleBarTheme.UseDefaultAppMode", window, StringComparison.Ordinal);
        Assert.Contains("TitleBarTheme.Light", window, StringComparison.Ordinal);
        Assert.Contains("TitleBarTheme.Dark", window, StringComparison.Ordinal);
        Assert.Contains("Root.ActualThemeChanged += OnRootActualThemeChanged", window, StringComparison.Ordinal);
        Assert.Contains("Root.ActualThemeChanged -= OnRootActualThemeChanged", window, StringComparison.Ordinal);
        Assert.Contains("Root.ActualTheme switch", window, StringComparison.Ordinal);
        Assert.Contains("ElementTheme.Light => TitleBarTheme.Light", window, StringComparison.Ordinal);
        Assert.Contains("ElementTheme.Dark => TitleBarTheme.Dark", window, StringComparison.Ordinal);
        Assert.Contains("ThemeManager.Apply(Root, selectedTheme);" + Environment.NewLine
            + "        ApplyCaptionTheme();", window, StringComparison.Ordinal);
    }

    [Fact]
    public void DeveloperHarnessCompilesOnlyIntoHarnessBuilds()
    {
        string harness = ReadRepositoryFile("src", "OpenBlade.Tray", "App.DeveloperHarness.cs");
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        string project = ReadRepositoryFile("src", "OpenBlade.Tray", "OpenBlade.Tray.csproj");
        string tests = ReadRepositoryFile(
            "tests",
            "OpenBlade.Tray.Tests",
            "OpenBlade.Tray.Tests.csproj");
        string smoke = ReadRepositoryFile(
            "tests",
            "OpenBlade.Tray.Tests",
            "TrayXamlStartupSmokeTests.cs");

        Assert.Contains("#if OPENBLADE_DEVELOPER_HARNESS", harness, StringComparison.Ordinal);
        Assert.Contains("<Compile Remove=\"LocalizationSnapshotWindowInput.cs\" />", project, StringComparison.Ordinal);
        Assert.Contains(
            "private bool TryRunDeveloperHarness(string[] commandLineArguments) => false;",
            harness,
            StringComparison.Ordinal);
        Assert.EndsWith("#endif" + Environment.NewLine, harness, StringComparison.Ordinal);
        Assert.Contains(
            "if (TryRunDeveloperHarness(commandLineArguments))",
            app,
            StringComparison.Ordinal);
        Assert.DoesNotContain("--xaml-startup-smoke", app, StringComparison.Ordinal);
        Assert.Contains(
            "<DefineConstants Condition=\"'$(OpenBladeDeveloperHarness)' == 'true'\">$(DefineConstants);OPENBLADE_DEVELOPER_HARNESS</DefineConstants>",
            project,
            StringComparison.Ordinal);
        Assert.Contains(
            "<OpenBladeDeveloperHarness Condition=\"'$(OpenBladeDeveloperHarness)' == '' and '$(OpenBladeLocalizationPreview)' == 'true'\">true</OpenBladeDeveloperHarness>",
            project,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "OPENBLADE_DEVELOPER_HARNESS",
            project.Replace(
                "$(DefineConstants);OPENBLADE_DEVELOPER_HARNESS",
                string.Empty,
                StringComparison.Ordinal),
            StringComparison.Ordinal);
        Assert.Contains(
            "Properties=\"Configuration=$(Configuration);OpenBladeDeveloperHarness=true\"",
            tests,
            StringComparison.Ordinal);
        Assert.Contains(": \"bin-developer-harness\";", smoke, StringComparison.Ordinal);
    }

    [Fact]
    public void LocalizationSnapshotsDoNotActivateDormantApplicationResources()
    {
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs")
            + ReadRepositoryFile("src", "OpenBlade.Tray", "App.DeveloperHarness.cs");
        string canonicalizer = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "LocalizationSnapshotPixelCanonicalizer.cs");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        string capture = ReadRepositoryFile("build", "Capture-LocalizationSnapshots.ps1");

        Assert.DoesNotContain("InitializeComponent()", app, StringComparison.Ordinal);
        Assert.Contains(
            "Root.ActualTheme == ElementTheme.Dark",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "LaptopPageContent.Transitions.Clear()",
            window,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Application.Current.Resources[",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "[ValidateSet('en-US', 'qps-ploc', 'zh-CN', 'ru-RU')]",
            capture,
            StringComparison.Ordinal);
        Assert.Contains(
            "Root.RequestedTheme = ElementTheme.Light",
            window,
            StringComparison.Ordinal);
        int snapshotTitleForeground = window.IndexOf(
            "var snapshotTitleForeground",
            StringComparison.Ordinal);
        int activeTitleForeground = window.IndexOf(
            "AppTitleBar.Foreground = snapshotTitleForeground;",
            snapshotTitleForeground,
            StringComparison.Ordinal);
        int inactiveTitleForeground = window.IndexOf(
            "AppTitleBar.Resources[\"TitleBarDeactivatedForegroundBrush\"]",
            activeTitleForeground,
            StringComparison.Ordinal);
        int inactiveTitleValue = window.IndexOf(
            "snapshotTitleForeground;",
            inactiveTitleForeground,
            StringComparison.Ordinal);
        int snapshotAttachment = window.IndexOf(
            "AttachToHost();",
            inactiveTitleValue,
            StringComparison.Ordinal);
        Assert.True(snapshotTitleForeground >= 0);
        Assert.True(snapshotTitleForeground < activeTitleForeground);
        Assert.True(activeTitleForeground < inactiveTitleForeground);
        Assert.True(inactiveTitleForeground < inactiveTitleValue);
        Assert.True(inactiveTitleValue < snapshotAttachment);
        Assert.Contains(
            "ReadPresentedProductVersion(localizationSnapshotMode)",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "version.IndexOf('+', StringComparison.Ordinal)",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "return metadataSeparator < 0 ? version : version[..metadataSeparator]",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "CaptureCanonicalSnapshotFrameAsync(element)",
            app,
            StringComparison.Ordinal);
        Assert.Contains(
            "stableFrame.Pixels.AsSpan().SequenceEqual(candidate.Pixels)",
            app,
            StringComparison.Ordinal);
        Assert.Contains(
            "LocalizationSnapshotPixelCanonicalizer.Canonicalize(",
            app,
            StringComparison.Ordinal);
        Assert.Contains("majorityCount >= 6", canonicalizer, StringComparison.Ordinal);
        Assert.Contains(
            "firstCount != 4 || secondCount != 4",
            canonicalizer,
            StringComparison.Ordinal);
        Assert.Contains("GetRgbBrightness", canonicalizer, StringComparison.Ordinal);
        Assert.Contains("CountRingTransitions(pixels, width, centerX, centerY) == 2", canonicalizer, StringComparison.Ordinal);
        Assert.Contains("channelDelta > 16", canonicalizer, StringComparison.Ordinal);
        Assert.Contains(
            "bgra8-4-bit-midpoint-local-majority-edge-alpha-accent-fringe-v5",
            canonicalizer,
            StringComparison.Ordinal);
        Assert.Contains(
            "$env:OPENBLADE_LOCALIZATION_LANGUAGE = $Culture",
            capture,
            StringComparison.Ordinal);
        Assert.Contains("ShowNoninteractiveSnapshotWindow(snapshotDashboardWindow)", app, StringComparison.Ordinal);
        Assert.DoesNotContain("snapshotMainWindow.Activate()", app, StringComparison.Ordinal);
        Assert.DoesNotContain("snapshotDashboardWindow.Activate()", app, StringComparison.Ordinal);
        int noHitTest = app.IndexOf("((UIElement)window.Content).IsHitTestVisible = false", StringComparison.Ordinal);
        int guard = app.IndexOf("LocalizationSnapshotWindowInput.Apply(WindowNative.GetWindowHandle(window))", StringComparison.Ordinal);
        int prepare = app.IndexOf("PrepareNoninteractiveSnapshotWindow(window);", StringComparison.Ordinal);
        int show = app.IndexOf("window.Activate()", prepare, StringComparison.Ordinal);
        Assert.True(noHitTest >= 0 && guard > noHitTest);
        Assert.True(prepare >= 0 && show > prepare);
        Assert.DoesNotContain("window.AppWindow.Show(activateWindow: false)", app, StringComparison.Ordinal);
        Assert.Contains("A snapshot window unexpectedly took foreground.", app, StringComparison.Ordinal);
        Assert.Contains("window.AppWindow.IsShownInSwitchers = false", app, StringComparison.Ordinal);
        int activate = app.IndexOf("ShowNoninteractiveSnapshotWindow(snapshotMainWindow)", StringComparison.Ordinal);
        int initialLayoutDrain = app.IndexOf(
            "await WaitForSnapshotLayoutAsync()",
            activate,
            StringComparison.Ordinal);
        int pageLoop = app.IndexOf(
            "foreach (string destination",
            activate,
            StringComparison.Ordinal);
        Assert.True(activate >= 0 && activate < initialLayoutDrain);
        Assert.True(initialLayoutDrain < pageLoop);
        Assert.Contains(
            "OPENBLADE_LOCALIZATION_SNAPSHOT_PAGE",
            app,
            StringComparison.Ordinal);
        Assert.Contains("foreach ($trayPage", capture, StringComparison.Ordinal);
        Assert.Contains("'settings-appearance'", capture, StringComparison.Ordinal);
        Assert.Contains("'laptop-snap-tap-info'", capture, StringComparison.Ordinal);
        Assert.Contains("'profiles-narrow'", capture, StringComparison.Ordinal);
        Assert.Contains("'profiles-wide'", capture, StringComparison.Ordinal);
        Assert.Contains(
            "frameStabilization = 'two-consecutive-canonical-frames-v1'",
            capture,
            StringComparison.Ordinal);
        Assert.Contains(
            "pixelCanonicalization = 'bgra8-4-bit-midpoint-local-majority-edge-alpha-accent-fringe-v5'",
            capture,
            StringComparison.Ordinal);
        Assert.Contains(
            "windowActivation = 'stable-title-foreground-v1'",
            capture,
            StringComparison.Ordinal);
        Assert.Contains(
            "ShowLocalizationSnapshotSettingsAppearance()",
            app,
            StringComparison.Ordinal);
        Assert.Contains(
            "SettingsAppearanceSection.StartBringIntoView()",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "? new Windows.Graphics.SizeInt32(1920, 1000)",
            app,
            StringComparison.Ordinal);
        Assert.Contains(
            "new Windows.Graphics.SizeInt32(800, 820)",
            app,
            StringComparison.Ordinal);
        Assert.Contains(
            "new Windows.Graphics.SizeInt32(1600, 900)",
            app,
            StringComparison.Ordinal);
        Assert.Contains(
            ": new Windows.Graphics.SizeInt32(1120, 820)",
            app,
            StringComparison.Ordinal);
        Assert.Contains("\"profiles-narrow\"", app, StringComparison.Ordinal);
        Assert.Contains("\"profiles-wide\"", app, StringComparison.Ordinal);
        Assert.Contains(
            "snapshotMainWindow.AppWindow.Resize(snapshotSize)",
            app,
            StringComparison.Ordinal);
        int perPageResize = app.IndexOf(
            "snapshotMainWindow.AppWindow.Resize(snapshotSize)",
            pageLoop,
            StringComparison.Ordinal);
        int pageSelection = app.IndexOf(
            "snapshotMainWindow.SelectLocalizationSnapshotPage(navigationDestination)",
            pageLoop,
            StringComparison.Ordinal);
        Assert.True(pageLoop < perPageResize && perPageResize < pageSelection);
        int appearanceSnapshot = window.IndexOf(
            "internal void ShowLocalizationSnapshotSettingsAppearance()",
            StringComparison.Ordinal);
        int nextSnapshotMember = window.IndexOf(
            "internal bool HasLocalizedCheckNowButton",
            appearanceSnapshot,
            StringComparison.Ordinal);
        Assert.True(appearanceSnapshot >= 0 && appearanceSnapshot < nextSnapshotMember);
        Assert.DoesNotContain(
            "AppWindow.Resize",
            window[appearanceSnapshot..nextSnapshotMember],
            StringComparison.Ordinal);
        Assert.Contains(
            "$env:OPENBLADE_LOCALIZATION_SNAPSHOT_PAGE = $trayPage",
            capture,
            StringComparison.Ordinal);
    }

    [Fact]
    public void LocalizationSnapshotFailureEvidenceRunsOnlyAfterTheExistingTimeout()
    {
        string tray = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "App.DeveloperHarness.cs");
        string installer = ReadRepositoryFile(
            "build",
            "installer",
            "OpenBlade.Installer.UI.Tests",
            "InstallerWindowTests.cs");
        string trayProject = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "OpenBlade.Tray.csproj");

        AssertEvidenceFollowsTimeout(tray, "stableFrame = candidate;");
        AssertEvidenceFollowsTimeout(installer, "stable = candidate;");
        Assert.Contains(
            "Condition=\"'$(OpenBladeDeveloperHarness)' == 'true'\"",
            trayProject,
            StringComparison.Ordinal);

        static void AssertEvidenceFollowsTimeout(string source, string nextFrameAssignment)
        {
            int comparison = source.IndexOf(
                "canonical frames within 10 seconds.",
                StringComparison.Ordinal);
            int timeout = source.LastIndexOf(
                "stabilization.Elapsed >= TimeSpan.FromSeconds(10)",
                comparison,
                StringComparison.Ordinal);
            int retention = source.IndexOf(
                "LocalizationSnapshotFailureEvidence.TryWrite(",
                timeout,
                StringComparison.Ordinal);
            int originalFailure = source.IndexOf(
                "throw stabilizationException;",
                retention,
                StringComparison.Ordinal);
            int nextFrame = source.IndexOf(
                nextFrameAssignment,
                originalFailure,
                StringComparison.Ordinal);

            Assert.True(timeout >= 0 && timeout < retention);
            Assert.True(retention < originalFailure && originalFailure < nextFrame);
            Assert.Equal(
                retention,
                source.LastIndexOf(
                    "LocalizationSnapshotFailureEvidence.TryWrite(",
                    StringComparison.Ordinal));
        }
    }

    [Fact]
    public void SimplifiedChineseUsesOneLiveReadingsTermAcrossTraySurfaces()
    {
        string trayCore = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray.Core",
            "Properties",
            "Resources.zh-CN.resx");
        string tray = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "Strings",
            "zh-CN",
            "Resources.resw");

        Assert.DoesNotContain("实时监测", trayCore, StringComparison.Ordinal);
        Assert.DoesNotContain("实时监测", tray, StringComparison.Ordinal);
        Assert.Contains("<value>设备状态和实时数据</value>", trayCore, StringComparison.Ordinal);
        Assert.Contains("<value>实时数据</value>", tray, StringComparison.Ordinal);
    }

    [Fact]
    public void SimplifiedChineseProfileNotificationsDoNotInheritEnglishWordSpacing()
    {
        XDocument catalog = XDocument.Load(RepositoryPath(
            "src",
            "OpenBlade.Tray",
            "Strings",
            "zh-CN",
            "Resources.resw"));
        Dictionary<string, string> values = catalog.Root!
            .Elements("data")
            .ToDictionary(
                element => (string)element.Attribute("name")!,
                element => element.Element("value")!.Value,
                StringComparer.Ordinal);
        string body = values["MainWindow_Notification_ProfileChangedBody"];

        foreach (string profileKey in new[]
        {
            "MainWindow_Notification_ProfileAc",
            "MainWindow_Notification_ProfileActive",
            "MainWindow_Notification_ProfileBattery",
            "MainWindow_Notification_ProfileUsbC",
        })
        {
            string notification = string.Format(body, values[profileKey]);
            Assert.DoesNotContain(' ', notification);
        }

        Assert.Equal(
            "OpenBlade已切换到低功率配置方案。",
            string.Format(body, values["MainWindow_Notification_ProfileUsbC"]));
    }

    [Fact]
    public void AppAppliesPersistedLanguageBeforeWinUiResourcesLoad()
    {
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        Assert.Contains("static App()", app, StringComparison.Ordinal);
        Assert.Contains("ApplyLocalizationPreference();", app, StringComparison.Ordinal);
        Assert.Contains(
            "UiPreferenceStore.CreateDefault().LoadLanguagePreference()",
            app,
            StringComparison.Ordinal);

        int environment = app.IndexOf(
            "string? language = RequestedLocalizationLanguage()",
            StringComparison.Ordinal);
        int preference = app.IndexOf(
            "UiPreferenceStore.CreateDefault().LoadLanguagePreference()",
            StringComparison.Ordinal);
        int resourceOverride = app.IndexOf(
            "ApplicationLanguages.PrimaryLanguageOverride = resourceLanguage",
            StringComparison.Ordinal);
        Assert.True(environment >= 0 && environment < preference);
        Assert.True(preference < resourceOverride);
    }

    [Fact]
    public void LanguageChangesReplaceLocalizedViewsTransactionallyOnStableNativeShells()
    {
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs")
            + ReadRepositoryFile("src", "OpenBlade.Tray", "App.DeveloperHarness.cs");
        string window = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "MainWindow.xaml.cs");
        string smokeTests = ReadRepositoryFile(
            "tests",
            "OpenBlade.Tray.Tests",
            "TrayXamlStartupSmokeTests.cs");

        int refreshStart = app.IndexOf(
            "private async Task RefreshLanguageAsync",
            StringComparison.Ordinal);
        int refreshEnd = app.IndexOf(
            "private bool TryShowTrayNotification",
            refreshStart,
            StringComparison.Ordinal);
        Assert.True(refreshStart >= 0 && refreshStart < refreshEnd);
        string refresh = app[refreshStart..refreshEnd];

        int tryBlock = refresh.IndexOf(
            "        try",
            StringComparison.Ordinal);
        int temporaryOverride = refresh.IndexOf(
            "TrayLocalization.BeginTemporaryLanguageOverride(replacementTrayLanguage)",
            StringComparison.Ordinal);
        int apply = refresh.IndexOf(
            "ApplyRuntimeLocalizationPreference(",
            temporaryOverride,
            StringComparison.Ordinal);
        int create = refresh.IndexOf(
            "CreateMainWindow(",
            StringComparison.Ordinal);
        int initialize = refresh.IndexOf(
            "await replacementInitialization",
            StringComparison.Ordinal);
        int prepareSurfaces = refresh.IndexOf(
            "CreateLocalizedWindowSurfaces(replacement, previousDashboard?.HostWindow)",
            StringComparison.Ordinal);
        int attach = refresh.IndexOf(
            "AttachWindowSurfaces(",
            prepareSurfaces,
            StringComparison.Ordinal);
        int commit = refresh.IndexOf(
            "replacementCommitted = true",
            StringComparison.Ordinal);
        int commitTrayLanguage = refresh.IndexOf(
            "TrayLocalization.SetLanguageOverride(replacementTrayLanguage)",
            StringComparison.Ordinal);
        int disposePrevious = refresh.IndexOf(
            "await DisposeWindowSafelyAsync(previousWindow)",
            StringComparison.Ordinal);
        int detachPrevious = refresh.IndexOf("previousWindow.DetachFromHost()", StringComparison.Ordinal);
        int attachContent = refresh.IndexOf("replacement.AttachToHost()", StringComparison.Ordinal);
        Assert.True(
            tryBlock >= 0
            && tryBlock < temporaryOverride
            && temporaryOverride < apply
            && apply < create
            && create < initialize
            && initialize < prepareSurfaces
            && prepareSurfaces < detachPrevious
            && detachPrevious < attachContent
            && attachContent < attach
            && attach < commitTrayLanguage
            && commitTrayLanguage < commit
            && commit < disposePrevious);
        Assert.Contains("commitTrayLanguage: false", refresh, StringComparison.Ordinal);
        Assert.Contains("CreateTrayIconHost(replacement)", refresh, StringComparison.Ordinal);
        Assert.Contains("replacementCommitted = true", refresh, StringComparison.Ordinal);
        Assert.Contains("if (replacementCommitted)", refresh, StringComparison.Ordinal);
        // Keeping the same shell preserves native position/size/presenter state
        // without replaying placement over a newly created HWND.
        Assert.Contains("hostWindow: previousWindow.HostWindow", refresh, StringComparison.Ordinal);
        Assert.Contains("initialPlacementAttempted = hostWindow is not null", window, StringComparison.Ordinal);
        Assert.DoesNotContain("MoveAndResize", refresh, StringComparison.Ordinal);
        Assert.DoesNotContain("presenter.Maximize()", refresh, StringComparison.Ordinal);
        Assert.DoesNotContain("CloseWindowSafelyAsync", refresh, StringComparison.Ordinal);
        Assert.Contains("previousDashboard?.DetachFromHost()", refresh, StringComparison.Ordinal);
        Assert.Contains("replacementSurfaces.Dashboard?.AttachToHost()", refresh, StringComparison.Ordinal);
        Assert.Contains("replacement.ShowLanguageSettings()", refresh, StringComparison.Ordinal);
        Assert.Contains(
            "liveLocalizationSmokeContext?.PreferenceStore",
            refresh,
            StringComparison.Ordinal);
        Assert.Contains(
            "UpdateCheckInterval.ManualOnly",
            refresh,
            StringComparison.Ordinal);
        Assert.Contains(
            "start update checking after {preference} refresh",
            refresh,
            StringComparison.Ordinal);
        Assert.Contains(
            "dispose previous window before committing {preference}",
            refresh,
            StringComparison.Ordinal);
        Assert.Contains(
            "previous localized content retired for {preference}; native shells retained",
            refresh,
            StringComparison.Ordinal);
        Assert.Contains("window.Closed += OnClosed", app, StringComparison.Ordinal);
        Assert.Contains(
            "await closed.Task.WaitAsync(TimeSpan.FromSeconds(5))",
            app,
            StringComparison.Ordinal);
        string rollback = refresh[refresh.IndexOf("catch (Exception exception)", StringComparison.Ordinal)..];
        Assert.Contains("replacement?.DetachFromHost()", rollback, StringComparison.Ordinal);
        Assert.Contains("previousWindow.AttachToHost()", rollback, StringComparison.Ordinal);
        Assert.Contains("previousDashboard?.AttachToHost()", rollback, StringComparison.Ordinal);
        Assert.DoesNotContain("SessionAgentLauncher", refresh, StringComparison.Ordinal);

        int smokeStart = app.IndexOf(
            "private async Task RunLiveLocalizationSmokeAsync",
            StringComparison.Ordinal);
        int smokeEnd = app.IndexOf(
            "private static void AssertLiveLocalizationValue",
            smokeStart,
            StringComparison.Ordinal);
        Assert.True(smokeStart >= 0 && smokeStart < smokeEnd);
        string smoke = app[smokeStart..smokeEnd];
        Assert.Contains("() => RefreshLanguageAsync(", smoke, StringComparison.Ordinal);
        Assert.Contains("Injected replacement tray icon failure", smoke, StringComparison.Ordinal);
        Assert.Contains("ReferenceEquals(trayIconHost, initialTrayIcon)", smoke, StringComparison.Ordinal);
        Assert.Contains("expectMaximized", smoke, StringComparison.Ordinal);
        Assert.Contains(
            "The language refresh changed invariant M-key bindings.",
            smoke,
            StringComparison.Ordinal);
        Assert.Contains("ExpectedKeyboardShortcutAction", smoke, StringComparison.Ordinal);
        Assert.Contains("ExpectedActionAccessibleName", smoke, StringComparison.Ordinal);
        Assert.Contains("LiveLocalizationSmokeContext.RefreshTimeout", smoke, StringComparison.Ordinal);
        Assert.Contains("LiveLocalizationSmokeContext.CleanupTimeout", smoke, StringComparison.Ordinal);
        Assert.Contains("File.AppendAllText", app, StringComparison.Ordinal);
        Assert.Contains("operation().WaitAsync(timeout)", app, StringComparison.Ordinal);
        Assert.Contains(
            "exception is LiveLocalizationSmokePhaseTimeoutException",
            smoke,
            StringComparison.Ordinal);
        Assert.Contains(
            "initialUpdateCheckConsentOverride: initialUpdateCheckConsentOverride",
            app,
            StringComparison.Ordinal);
        Assert.Contains(
            "if (initialUpdateCheckConsentOverride is { } consentOverride)",
            window,
            StringComparison.Ordinal);
        Assert.Contains("initialUpdateCheckPromptShown = true", window, StringComparison.Ordinal);
        Assert.Contains(
            "preferenceStore ?? UiPreferenceStore.CreateDefault()",
            window,
            StringComparison.Ordinal);
        Assert.Contains("foreach (bool existingPreferences", smokeTests, StringComparison.Ordinal);
        Assert.Contains("isolatePreferences: true", smokeTests, StringComparison.Ordinal);
        Assert.Contains("Ctrl+Shift+M", smokeTests, StringComparison.Ordinal);
        Assert.Contains(
            "The localization smoke did not load the isolated M-key preferences.",
            smoke,
            StringComparison.Ordinal);
        Assert.Contains("Phase report:", smokeTests, StringComparison.Ordinal);
        Assert.Contains("TimeSpan.FromSeconds(45)", smokeTests, StringComparison.Ordinal);
        Assert.Contains("TimeSpan.FromSeconds(5)", smokeTests, StringComparison.Ordinal);
        Assert.Contains("unchecked((uint)process.ExitCode):X8", smokeTests, StringComparison.Ordinal);

        int languageChange = window.IndexOf(
            "if (args.PropertyName == nameof(MainViewModel.LanguagePreference))",
            StringComparison.Ordinal);
        int nextProperty = window.IndexOf(
            "if (args.PropertyName is nameof(MainViewModel.ControlPowerSource) or nameof(MainViewModel.ExternalPowerPresent)",
            languageChange,
            StringComparison.Ordinal);
        Assert.True(languageChange >= 0 && languageChange < nextProperty);
        string languageHandler = window[languageChange..nextProperty];
        int save = languageHandler.IndexOf("QueuePreferenceSave()", StringComparison.Ordinal);
        int notify = languageHandler.IndexOf(
            "LanguagePreferenceChanged?.Invoke",
            StringComparison.Ordinal);
        Assert.True(save >= 0 && save < notify);
        Assert.Contains(
            "initialLanguageOverride ?? preferences.EffectiveLanguage",
            window,
            StringComparison.Ordinal);
    }

    [Theory]
    [InlineData("MainWindow")]
    [InlineData("TrayDashboardWindow")]
    public void LocalizedViewsOwnContentWhileNativeShellsSurviveRetirement(string name)
    {
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", name + ".xaml.cs");
        XDocument xaml = CanonicalLocalizedXaml.Load(name + ".xaml");
        Assert.Equal("UserControl", xaml.Root!.Name.LocalName);
        Assert.Contains("Microsoft.UI.Xaml.Controls.UserControl", source, StringComparison.Ordinal);
        Assert.Contains("HostWindow = hostWindow ?? new Window()", source, StringComparison.Ordinal);
        Assert.Contains("ContentHost = WindowContentHost.GetOrCreate(HostWindow)", source, StringComparison.Ordinal);
        Assert.Contains("if (hostWindow is null)", source, StringComparison.Ordinal);
        string attach = SliceMethod(source, "internal void AttachToHost()", "internal void DetachFromHost()");
        string detach = SliceMethod(source, "internal void DetachFromHost()", "public MainViewModel ViewModel");
        Assert.Contains("ContentHost.Attach(this)", attach, StringComparison.Ordinal);
        Assert.Contains("ObjectDisposedException.ThrowIf", attach, StringComparison.Ordinal);
        Assert.Contains("ownsHost = false", detach, StringComparison.Ordinal);
        Assert.Contains("ReferenceEquals(ContentHost.ActiveView, this)", detach, StringComparison.Ordinal);
        Assert.Contains("ContentHost.Detach(this)", detach, StringComparison.Ordinal);
        Assert.DoesNotContain("HostWindow.Content =", source, StringComparison.Ordinal);
        Assert.DoesNotContain("HostWindow.Close()", detach, StringComparison.Ordinal);
        Assert.DoesNotContain("WindowTitleBarLifetime.Release", detach, StringComparison.Ordinal);
        Assert.Contains("WindowTitleBarLifetime.Release(HostWindow", source, StringComparison.Ordinal);
        Assert.Contains("WindowXamlBindingLifetime.Release(this, Bindings, Bindings.StopTracking)", source, StringComparison.Ordinal);
        Assert.DoesNotContain("WindowNative.GetWindowHandle(this)", source, StringComparison.Ordinal);
    }

    [Fact]
    public void NativeWindowContentKeepsOneRootAcrossLocalizedViewChanges()
    {
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "WindowContentHost.cs");
        string create = SliceMethod(source, "internal static WindowContentHost GetOrCreate", "internal void Attach");
        Assert.Contains("window.Content is WindowContentHost existing", create, StringComparison.Ordinal);
        Assert.Contains("return existing", create, StringComparison.Ordinal);
        Assert.Contains("if (window.Content is not null)", create, StringComparison.Ordinal);
        Assert.Contains("window.Content = host", create, StringComparison.Ordinal);
        Assert.Equal(1, CountOccurrences(source, "window.Content ="));
        string children = source[source.IndexOf("internal void Attach", StringComparison.Ordinal)..];
        Assert.Contains("Children.Add(view)", children, StringComparison.Ordinal);
        Assert.Contains("Children.Clear()", children, StringComparison.Ordinal);
        Assert.Contains("ReferenceEquals(ActiveView, view)", children, StringComparison.Ordinal);
        Assert.DoesNotContain("window.Content", children, StringComparison.Ordinal);
        Assert.DoesNotContain("static readonly", source, StringComparison.Ordinal);
    }

    [Theory]
    [InlineData("MainWindow")]
    [InlineData("TrayDashboardWindow")]
    public void NativeShellProjectionAndCloseHandlerFollowAttachedContent(string name)
    {
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", name + ".xaml.cs");
        int createHost = source.IndexOf("HostWindow = hostWindow ?? new Window()", StringComparison.Ordinal);
        int cacheProjection = source.IndexOf("AppWindow = HostWindow.AppWindow;", StringComparison.Ordinal);
        int getContentHost = source.IndexOf("ContentHost = WindowContentHost.GetOrCreate(HostWindow)", StringComparison.Ordinal);
        Assert.True(createHost >= 0 && createHost < cacheProjection && cacheProjection < getContentHost);
        Assert.Equal(1, CountOccurrences(source, "AppWindow = HostWindow.AppWindow;"));
        Assert.Contains("public AppWindow AppWindow { get; }", source, StringComparison.Ordinal);
        Assert.DoesNotContain("AppWindow =>", source, StringComparison.Ordinal);
        Assert.DoesNotContain("HostWindow.AppWindow.", source, StringComparison.Ordinal);
        string attach = SliceMethod(source, "internal void AttachToHost()", "internal void DetachFromHost()");
        string detach = SliceMethod(source, "internal void DetachFromHost()", "public MainViewModel ViewModel");
        Assert.Contains("closeHandler = new WindowsWindowCloseHandler(HostWindow, TryHideOnClose)", attach, StringComparison.Ordinal);
        Assert.Contains("DetachCloseHandler", detach, StringComparison.Ordinal);
        string release = SliceMethod(source, "private void DetachCloseHandler()", "private bool TryHideOnClose()");
        Assert.Contains("WindowsWindowCloseHandler? previous = closeHandler", release, StringComparison.Ordinal);
        Assert.True(release.IndexOf("closeHandler = null", StringComparison.Ordinal)
            < release.IndexOf("previous?.Dispose()", StringComparison.Ordinal));
        Assert.DoesNotContain("AppWindow.Closing", source, StringComparison.Ordinal);
        Assert.DoesNotContain("AppWindow.Changed +=", source, StringComparison.Ordinal);
    }

    [Fact]
    public void NativeClosePoliciesPreserveHideActionsAndAllowTerminalClose()
    {
        string main = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        string policy = SliceMethod(main, "private bool TryHideOnClose()", "private async void OnStartAtSignInToggled");
        Assert.Contains("app.ExitRequested", policy, StringComparison.Ordinal);
        Assert.Contains("WindowLifecyclePolicy.Decide(exitRequested) == WindowCloseDecision.Hide", policy, StringComparison.Ordinal);
        int endEdit = policy.IndexOf("EndTrayDashboardCustomization(showSettingsOverview: true)", StringComparison.Ordinal);
        int observe = policy.IndexOf("StartHiddenObservation()", StringComparison.Ordinal);
        int hide = policy.IndexOf("AppWindow.Hide()", StringComparison.Ordinal);
        int consumed = policy.IndexOf("return true", StringComparison.Ordinal);
        Assert.True(endEdit >= 0 && observe > endEdit && hide > observe && consumed > hide);
        Assert.Contains("return false", policy, StringComparison.Ordinal);
        string disposal = SliceMethod(main, "private async ValueTask DisposeOwnedResourcesAsync()", "private static void DisposeComponentSafely");
        Assert.Contains("DetachCloseHandler", disposal, StringComparison.Ordinal);

        string dashboard = ReadRepositoryFile("src", "OpenBlade.Tray", "TrayDashboardWindow.xaml.cs");
        string dashboardPolicy = SliceMethod(dashboard, "private bool TryHideOnClose()", "private void OnViewModelPropertyChanged");
        Assert.Contains("Volatile.Read(ref disposed) == 0", dashboardPolicy, StringComparison.Ordinal);
        Assert.Contains("Hide();", dashboardPolicy, StringComparison.Ordinal);
        Assert.True(dashboardPolicy.IndexOf("return true", StringComparison.Ordinal)
            > dashboardPolicy.IndexOf("Hide();", StringComparison.Ordinal));
        Assert.Contains("return false", dashboardPolicy, StringComparison.Ordinal);
        string dashboardDisposal = SliceMethod(dashboard, "private void DisposeOwnedResources()", "private void TrySetEditOwner");
        Assert.Contains("DetachFromHost();", dashboardDisposal, StringComparison.Ordinal);
    }

    [Fact]
    public void LocalizedContentBindingsDetachLoadingBeforeStoppingPropertyTracking()
    {
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "WindowXamlBindingLifetime.cs");
        string release = SliceMethod(source, "internal static void Release(FrameworkElement", "internal static void Release(Window");
        Assert.Contains("GetMethod(\"Loading\"", release, StringComparison.Ordinal);
        Assert.Contains("[typeof(FrameworkElement), typeof(object)]", release, StringComparison.Ordinal);
        int detach = release.IndexOf("element.Loading -=", StringComparison.Ordinal);
        int stop = release.IndexOf("stopTracking();", StringComparison.Ordinal);
        Assert.True(detach >= 0 && stop > detach);
        Assert.Contains("CreateDelegate<TypedEventHandler<FrameworkElement, object>>(bindings)", release, StringComparison.Ordinal);
        Assert.Contains("\"ResolveLoading\"", release, StringComparison.Ordinal);
        Assert.Contains("\"DetachLoading\"", release, StringComparison.Ordinal);
        Assert.Contains("\"StopTracking\"", release, StringComparison.Ordinal);
        Assert.Equal(2, CountOccurrences(release, "catch (Exception exception)"));
    }

    [Fact]
    public void LanguageChangesKeepNativeNotificationSubscriptionsAndRefreshOnlyLocalizedPresenter()
    {
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        string localized = SliceMethod(app, "private WindowSurfaceSet CreateLocalizedWindowSurfaces", "private void DetachWindowEvents");
        Assert.Contains("new TrayDashboardWindow", localized, StringComparison.Ordinal);
        Assert.Contains("new WindowSurfaceSet(dashboard, brightnessOsdHost, performanceNotificationHost,", localized, StringComparison.Ordinal);
        Assert.Contains("OwnsShellHosts: false", localized, StringComparison.Ordinal);
        Assert.DoesNotContain("CreateBestEffort", localized, StringComparison.Ordinal);
        string refresh = SliceMethod(app, "private async Task RefreshLanguageAsync", "private bool TryShowTrayNotification");
        Assert.Contains("CreateLocalizedWindowSurfaces(replacement, previousDashboard?.HostWindow)", refresh, StringComparison.Ordinal);
        string retirement = SliceMethod(refresh, "WindowSurfaceSet previousSurfaces", "DetachWindowEvents(previousWindow)");
        Assert.Contains("OwnsShellHosts: false", retirement, StringComparison.Ordinal);
        string surfaces = SliceMethod(app, "private sealed record WindowSurfaceSet", "private static void DisposeSurfaceSafely");
        Assert.Contains("bool OwnsShellHosts = true", surfaces, StringComparison.Ordinal);
        int guard = surfaces.IndexOf("if (OwnsShellHosts)", StringComparison.Ordinal);
        int disposeNotification = surfaces.IndexOf("DisposeSurfaceSafely(\"performance notification host\"", StringComparison.Ordinal);
        int disposeBrightness = surfaces.IndexOf("DisposeSurfaceSafely(\"brightness OSD host\"", StringComparison.Ordinal);
        Assert.True(guard >= 0 && guard < disposeNotification && disposeNotification < disposeBrightness);
        Assert.Contains("DisposeSurfaceSafely(\"dashboard window\", Dashboard)", surfaces, StringComparison.Ordinal);
        Assert.Contains("brightnessOsdHost?.Dispose()", app, StringComparison.Ordinal);
        Assert.Contains("performanceNotificationHost?.Dispose()", app, StringComparison.Ordinal);
        int commit = refresh.IndexOf("replacementCommitted = true", StringComparison.Ordinal);
        int reset = refresh.IndexOf("brightnessOsdHost?.ResetLocalizedPresenter()", StringComparison.Ordinal);
        Assert.True(commit >= 0 && reset > commit);
        string host = ReadRepositoryFile("src", "OpenBlade.Tray", "WindowsTrayBrightnessOsdHost.cs");
        string resetPresenter = SliceMethod(host, "internal void ResetLocalizedPresenter()", "private nint ProcessMessage");
        Assert.Contains("presenter = null", resetPresenter, StringComparison.Ordinal);
        Assert.Contains("previous?.Dispose()", resetPresenter, StringComparison.Ordinal);
        Assert.DoesNotContain("RemoveWindowSubclass", resetPresenter, StringComparison.Ordinal);
        Assert.DoesNotContain("Hosts.TryRemove", resetPresenter, StringComparison.Ordinal);
    }

    [Fact]
    public void ShellNotificationCallbackCannotCaptureTheInitialLocalizedView()
    {
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        string create = SliceMethod(app, "private WindowSurfaceSet CreateWindowSurfaces", "private void AttachWindowSurfaces");
        Assert.Contains("OnPerformanceNotificationSignal,", create, StringComparison.Ordinal);
        Assert.DoesNotContain("signal =>", create, StringComparison.Ordinal);
        string callback = SliceMethod(app, "private void OnPerformanceNotificationSignal", "private void ShowPerformanceNotification");
        Assert.Contains("Enqueue(() => ShowPerformanceNotification(signal))", callback, StringComparison.Ordinal);
        Assert.DoesNotContain("MainWindow", callback, StringComparison.Ordinal);
        string show = SliceMethod(app, "private void ShowPerformanceNotification", "public Task ExitTrayAsync");
        Assert.Contains("mainWindow?.IsNotificationEnabled(category)", show, StringComparison.Ordinal);
        Assert.Contains("mainWindow?.ViewModel.ActivePowerSource", show, StringComparison.Ordinal);
    }

    [Fact]
    public void MainWindowLoadsThemeBeforeWatchingAndOwnsPreferenceSaveLifetime()
    {
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        Assert.Contains("UiPreferenceStore.CreateDefault()", source, StringComparison.Ordinal);
        Assert.Contains("ViewModel.PropertyChanged += OnViewModelPropertyChanged", source, StringComparison.Ordinal);
        Assert.Contains("ViewModel.PropertyChanged -= OnViewModelPropertyChanged", source, StringComparison.Ordinal);
        Assert.Contains("preferenceSaveQueue.Enqueue", source, StringComparison.Ordinal);
        Assert.Contains("StartMinimized = preferences.StartMinimized", source, StringComparison.Ordinal);
        Assert.Contains("StartMinimizedToggle.IsOn = StartMinimized", source, StringComparison.Ordinal);
        Assert.Contains(
            "initialLanguage = initialLanguageOverride ?? preferences.EffectiveLanguage",
            source,
            StringComparison.Ordinal);
        Assert.Contains(
            "ViewModel.LanguagePreference = initialLanguage",
            source,
            StringComparison.Ordinal);
        Assert.Contains(
            "Language: ViewModel.LanguagePreference",
            source,
            StringComparison.Ordinal);
        Assert.Contains("\"preference save queue\"", source, StringComparison.Ordinal);
        Assert.Contains("preferenceSaveQueue.DisposeAsync", source, StringComparison.Ordinal);

        int load = source.IndexOf("await preferenceStore.LoadAsync", StringComparison.Ordinal);
        int apply = source.IndexOf("ApplyTheme(ViewModel.Theme)", StringComparison.Ordinal);
        int subscribe = source.IndexOf(
            "ViewModel.PropertyChanged += OnViewModelPropertyChanged",
            StringComparison.Ordinal);
        int watch = source.IndexOf("await ViewModel.StartAsync()", StringComparison.Ordinal);
        Assert.True(load >= 0 && load < apply && apply < subscribe && subscribe < watch);

        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        Assert.Contains(
            "AttachWindowSurfaces(window, surfaces, window.InitializeAsync())",
            app,
            StringComparison.Ordinal);
        Assert.Contains("await windowInitializationTask", app, StringComparison.Ordinal);
        Assert.True(
            app.IndexOf("await windowInitializationTask", StringComparison.Ordinal)
            < app.LastIndexOf("exitLifecycle.TryRunWhileActive", StringComparison.Ordinal));
    }

    [Fact]
    public void MainWindowStartsInitialDisplayRefreshWithoutBlockingReadiness()
    {
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        int initializeCore = source.IndexOf(
            "private async Task InitializeCoreAsync()",
            StringComparison.Ordinal);
        int propertyChanged = source.IndexOf(
            "private void OnViewModelPropertyChanged",
            initializeCore,
            StringComparison.Ordinal);
        Assert.True(initializeCore >= 0 && initializeCore < propertyChanged);

        string readinessPath = source[initializeCore..propertyChanged];
        Assert.Contains(
            "_ = RefreshDisplaySettingsAsync();",
            readinessPath,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "await RefreshDisplaySettingsAsync();",
            readinessPath,
            StringComparison.Ordinal);

        int refreshMethod = source.IndexOf(
            "private Task RefreshDisplaySettingsAsync()",
            StringComparison.Ordinal);
        int displaySettingsChanged = source.IndexOf(
            "private void OnDisplayUserSettingsChanged",
            refreshMethod,
            StringComparison.Ordinal);
        Assert.True(refreshMethod >= 0 && refreshMethod < displaySettingsChanged);
        string refreshPath = source[refreshMethod..displaySettingsChanged];
        Assert.Contains(
            "displayRefreshTask is { IsCompleted: false } activeRefresh",
            refreshPath,
            StringComparison.Ordinal);
        Assert.Contains("return activeRefresh;", refreshPath, StringComparison.Ordinal);

        int timerTick = source.IndexOf(
            "private async void OnDisplayRefreshTimerTick",
            StringComparison.Ordinal);
        int pinnedCheck = source.IndexOf(
            "private bool IsDashboardCardPinned",
            timerTick,
            StringComparison.Ordinal);
        Assert.True(timerTick >= 0 && timerTick < pinnedCheck);
        string timerPath = source[timerTick..pinnedCheck];
        Assert.Contains(
            "|| IsDisplayRefreshInProgress",
            timerPath,
            StringComparison.Ordinal);
    }

    [Fact]
    public void MainWindowUsesPostRequestRefreshBeforeCapturingProfile()
    {
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        int captureRefresh = source.IndexOf(
            "private async Task RefreshDisplaySettingsBeforeCaptureAsync()",
            StringComparison.Ordinal);
        int displaySettingsChanged = source.IndexOf(
            "private void OnDisplayUserSettingsChanged",
            captureRefresh,
            StringComparison.Ordinal);
        Assert.True(captureRefresh >= 0 && captureRefresh < displaySettingsChanged);

        string captureRefreshPath = source[captureRefresh..displaySettingsChanged];
        int snapshot = captureRefreshPath.IndexOf(
            "Task? refreshAtRequest = displayRefreshTask;",
            StringComparison.Ordinal);
        int joinExisting = captureRefreshPath.IndexOf(
            "await refreshAtRequest;",
            StringComparison.Ordinal);
        int refreshAgain = captureRefreshPath.IndexOf(
            "await RefreshDisplaySettingsAsync();",
            StringComparison.Ordinal);
        Assert.True(snapshot >= 0 && snapshot < joinExisting && joinExisting < refreshAgain);

        int saveHandler = source.IndexOf(
            "private async Task HandleSaveCurrentDisplaySettingsToProfileAsync()",
            StringComparison.Ordinal);
        int applyHandler = source.IndexOf(
            "private async void OnUseDisplayProfileSettings",
            saveHandler,
            StringComparison.Ordinal);
        Assert.True(saveHandler >= 0 && saveHandler < applyHandler);

        string savePath = source[saveHandler..applyHandler];
        Assert.Contains(
            "await RefreshDisplaySettingsBeforeCaptureAsync();",
            savePath,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "await RefreshDisplaySettingsAsync();",
            savePath,
            StringComparison.Ordinal);
    }

    [Fact]
    public void ObservationFollowsVisibilityAndBackgroundDemandAndStopsBeforeViewModelDisposal()
    {
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        string trayHost = ReadRepositoryFile(
            "src", "OpenBlade.Tray", "WinFormsTrayIconHost.cs");
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");

        Assert.Contains("new VisibleObservationLoop(ObserveVisibleSurfacesAsync", window, StringComparison.Ordinal);
        Assert.Contains("new VisibleObservationLoop(ViewModel.ObserveTrayStateAsync", window, StringComparison.Ordinal);
        Assert.Contains("ObserveGpuAppActivityAsync", window, StringComparison.Ordinal);
        Assert.Contains("gpuAppObservationLoop.StartOrWake()", window, StringComparison.Ordinal);
        Assert.Contains("gpuAppObservationLoop.Stop()", window, StringComparison.Ordinal);
        Assert.Contains("gpuAppObservationLoop.DisposeAsync", window, StringComparison.Ordinal);
        int gpuActionCancellation = window.IndexOf(
            "gpuAppCleanupCoordinator.Cancel",
            StringComparison.Ordinal);
        int gpuObservationDisposal = window.IndexOf(
            "gpuAppObservationLoop.DisposeAsync",
            StringComparison.Ordinal);
        Assert.True(
            gpuActionCancellation >= 0
                && gpuActionCancellation < gpuObservationDisposal);
        Assert.Contains("observationIntervalProvider: () => Timeout.InfiniteTimeSpan", window, StringComparison.Ordinal);
        Assert.Contains("trayIcon.MouseMove += OnTrayIconMouseMove", trayHost, StringComparison.Ordinal);
        int mouseMoveHandler = trayHost.IndexOf(
            "private void OnTrayIconMouseMove",
            StringComparison.Ordinal);
        int rateGate = trayHost.IndexOf(
            "hoverTelemetryRefreshGate.TryAcquire",
            mouseMoveHandler,
            StringComparison.Ordinal);
        int enqueueRequest = trayHost.IndexOf(
            "hoverTelemetryRefreshRequested()",
            mouseMoveHandler,
            StringComparison.Ordinal);
        Assert.True(mouseMoveHandler >= 0 && rateGate > mouseMoveHandler && enqueueRequest > rateGate);
        int mouseMoveHandlerEnd = trayHost.IndexOf(
            "private void UpdateTrayIcon()",
            mouseMoveHandler,
            StringComparison.Ordinal);
        string mouseMoveBody = trayHost[mouseMoveHandler..mouseMoveHandlerEnd];
        Assert.Contains(
            "Interlocked.Read(",
            mouseMoveBody,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "viewModel.LiveReadingsObservationInterval",
            mouseMoveBody,
            StringComparison.Ordinal);
        int propertyChangedHandler = trayHost.IndexOf(
            "private void OnViewModelPropertyChanged",
            StringComparison.Ordinal);
        int propertyChangedHandlerEnd = trayHost.IndexOf(
            "private void OnTrayIconThemeChanged",
            propertyChangedHandler,
            StringComparison.Ordinal);
        string propertyChangedBody =
            trayHost[propertyChangedHandler..propertyChangedHandlerEnd];
        Assert.Contains(
            "nameof(MainViewModel.LiveReadingsObservationInterval)",
            propertyChangedBody,
            StringComparison.Ordinal);
        Assert.Contains(
            "Interlocked.Exchange(",
            propertyChangedBody,
            StringComparison.Ordinal);
        Assert.Contains(
            "ref liveReadingsObservationIntervalTicks",
            propertyChangedBody,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "{x:Bind ViewModel.LiveReadings,",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "{x:Bind ViewModel.LiveReadings}",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "{x:Bind ViewModel.LiveReadings.",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain("AppWindow.Show(true)", app, StringComparison.Ordinal);
        int showMethod = window.IndexOf("public void ShowAndActivate()", StringComparison.Ordinal);
        int start = window.IndexOf("UpdateActiveObservationLoop()", showMethod, StringComparison.Ordinal);
        int show = window.IndexOf("AppWindow.Show(true)", showMethod, StringComparison.Ordinal);
        Assert.True(showMethod >= 0 && start > showMethod && show > start);

        int closing = window.IndexOf("private bool TryHideOnClose", StringComparison.Ordinal);
        int stop = window.IndexOf("StartHiddenObservation()", closing, StringComparison.Ordinal);
        int hide = window.IndexOf("AppWindow.Hide()", closing, StringComparison.Ordinal);
        Assert.True(closing >= 0 && stop > closing && hide > stop);

        Assert.Contains("window.StartHiddenObservation()", app, StringComparison.Ordinal);
        int hiddenMethod = window.IndexOf("public void StartHiddenObservation()", StringComparison.Ordinal);
        int hiddenMethodEnd = window.IndexOf(
            "public async Task StartUpdateCheckingAsync()",
            hiddenMethod,
            StringComparison.Ordinal);
        string hiddenBody = window[hiddenMethod..hiddenMethodEnd];
        Assert.DoesNotContain("trayObservationLoop.StartOrWake()", hiddenBody, StringComparison.Ordinal);
        Assert.Contains("ApplyProcessorVisibilityPolicy()", hiddenBody, StringComparison.Ordinal);
        Assert.Contains(
            "!window.UpdateViewModel.NeedsConsentPrompt",
            app,
            StringComparison.Ordinal);
        Assert.Contains("await window.StartUpdateCheckingAsync()", app, StringComparison.Ordinal);

        int disposeLoop = window.IndexOf(
            "visibleObservationLoop.DisposeAsync",
            StringComparison.Ordinal);
        int disposeTrayLoop = window.IndexOf(
            "trayObservationLoop.DisposeAsync",
            StringComparison.Ordinal);
        int disposeViewModel = window.IndexOf(
            "\"main view model\"",
            StringComparison.Ordinal);
        Assert.True(disposeLoop >= 0 && disposeTrayLoop > disposeLoop && disposeViewModel > disposeTrayLoop);
        Assert.DoesNotContain("trayDashboardObservationLoop", window, StringComparison.Ordinal);
        Assert.Contains("DisposeComponentSafelyAsync", window, StringComparison.Ordinal);
        int processorPolicy = window.IndexOf(
            "private void ApplyProcessorVisibilityPolicy()",
            StringComparison.Ordinal);
        int dashboardVisibility = window.IndexOf(
            "public void SetTrayDashboardVisible(bool visible)",
            StringComparison.Ordinal);
        string processorPolicyBody = window[processorPolicy..dashboardVisibility];
        Assert.Contains("windowVisible || trayDashboardVisible", processorPolicyBody, StringComparison.Ordinal);
        Assert.Contains("TrySetProcessEcoQos(enabled: false)", processorPolicyBody, StringComparison.Ordinal);
        Assert.Contains("TrySetProcessEcoQos(enabled: true)", processorPolicyBody, StringComparison.Ordinal);
    }

    [Fact]
    public void HiddenDischargeObservationReusesActiveLoopWithBatteryOnlyReadings()
    {
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        string observation = SliceMethod(
            window,
            "private async Task ObserveVisibleSurfacesAsync(",
            "private void UpdateActiveObservationLoop()");
        string compactObservation = string.Concat(
            observation.Where(character => !char.IsWhiteSpace(character)));
        Assert.Contains(
            "if(!Volatile.Read(refwindowVisible)&&!dashboardVisible&&!ViewModel.RequiresTelemetryObservation)"
                + "{awaitViewModel.ObserveExternalPowerDischargeAsync(cancellationToken).ConfigureAwait(false);}",
            compactObservation,
            StringComparison.Ordinal);
        Assert.Contains("ViewModel.ObserveTrayDashboardStateAsync(", observation, StringComparison.Ordinal);
        Assert.Contains("ViewModel.ObserveStateAsync(cancellationToken)", observation, StringComparison.Ordinal);

        foreach (string loopMethod in new[] { "WakeActiveObservationLoop", "UpdateActiveObservationLoop" })
        {
            int start = window.IndexOf($"private void {loopMethod}()", StringComparison.Ordinal);
            int end = window.IndexOf("\n    private ", start + 1, StringComparison.Ordinal);
            string loop = window[start..end];
            Assert.Contains("ViewModel.RequiresExternalPowerDischargeObservation", loop, StringComparison.Ordinal);
            Assert.Contains("visibleObservationLoop.StartOrWake()", loop, StringComparison.Ordinal);
        }
        string propertyHandler = SliceMethod(
            window,
            "private void OnViewModelPropertyChanged(",
            "private void ApplyThemeAndQueueSave(");
        Assert.Contains("nameof(MainViewModel.RequiresExternalPowerDischargeObservation)", propertyHandler, StringComparison.Ordinal);
        Assert.Contains("UpdateActiveObservationLoop();", propertyHandler, StringComparison.Ordinal);
        Assert.DoesNotContain("externalPowerDischargeObservationLoop", window, StringComparison.Ordinal);
    }

    [Fact]
    public void DischargeNotificationRowUsesSharedSingleLineSettingsPresentation()
    {
        XDocument xaml = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";
        XElement label = Assert.Single(xaml.Descendants(), element =>
            CanonicalLocalizedXaml.Identity(element) == "MainWindow_TextBlockExternalPowerDischarge");
        XElement reference = Assert.Single(xaml.Descendants(), element =>
            CanonicalLocalizedXaml.Identity(element) == "MainWindow_TextBlockGPUCoreClockOffset");
        XElement row = label.Ancestors().First(element => element.Name.LocalName == "Border");
        XElement referenceRow = reference.Ancestors().First(element => element.Name.LocalName == "Border");
        Assert.Equal("{StaticResource SettingsNeutralSubcardStyle}", (string?)row.Attribute("Style"));
        Assert.Equal((string?)referenceRow.Attribute("Padding"), (string?)row.Attribute("Padding"));
        Assert.Equal("{StaticResource DashboardSingleLineRowPadding}", (string?)row.Attribute("Padding"));
        XElement layout = Assert.Single(row.Elements());
        Assert.Equal("{StaticResource DashboardSingleLineRowContentMinHeight}", (string?)layout.Attribute("MinHeight"));
        Assert.Equal("20", (string?)layout.Attribute("ColumnSpacing"));
        Assert.Equal((string?)reference.Attribute("Style"), (string?)label.Attribute("Style"));
        Assert.Equal((string?)reference.Attribute("SizeChanged"), (string?)label.Attribute("SizeChanged"));
        Assert.Equal("Center", (string?)label.Parent?.Attribute("VerticalAlignment"));
        Assert.Null(row.Attribute("Background"));
        Assert.Null(row.Attribute("BorderBrush"));
        Assert.Null(row.Attribute("Height"));
        XElement toggle = Assert.Single(row.Descendants(), element => element.Name.LocalName == "ToggleSwitch");
        Assert.Equal("{x:Bind ExternalPowerDischargeNotificationsEnabled, Mode=TwoWay}", (string?)toggle.Attribute("IsOn"));
    }

    [Fact]
    public void FanStopRowUsesSharedSettingsPresentationAndAuthoritativeToggle()
    {
        XDocument xaml = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";
        XElement row = Assert.Single(xaml.Descendants(), element => (string?)element.Attribute(x + "Name") == "FanStopCell");
        Assert.Equal("{StaticResource SettingsExpanderRowStyle}", (string?)row.Attribute("Style"));
        XElement owner = row;
        row = row.Elements().Single().Elements().First();
        XElement reference = Assert.Single(xaml.Descendants(), element =>
            CanonicalLocalizedXaml.Identity(element) == "MainWindow_TextBlockGPUCoreClockOffset");
        XElement referenceRow = reference.Ancestors().First(element => element.Name.LocalName == "Border");
        Assert.Equal((string?)referenceRow.Attribute("Style"), (string?)row.Attribute("Style"));
        Assert.Equal((string?)referenceRow.Attribute("Padding"), (string?)row.Attribute("Padding"));
        XElement layout = Assert.Single(row.Elements());
        Assert.Equal("{StaticResource DashboardSingleLineRowContentMinHeight}", (string?)layout.Attribute("MinHeight"));
        Assert.Equal("20", (string?)layout.Attribute("ColumnSpacing"));
        Assert.Null(row.Attribute("Background"));
        Assert.Null(row.Attribute("Height"));
        XElement[] expanders = owner.Descendants().Where(element => element.Name.LocalName == "Expander").ToArray();
        Assert.Equal(2, expanders.Length);
        Assert.All(expanders, expander =>
        {
            Assert.Equal("False", (string?)expander.Attribute("IsExpanded"));
            Assert.Equal("{StaticResource CardContentExpanderStyle}", (string?)expander.Attribute("Style"));
            Assert.Null(expander.Attribute("Expanded"));
            Assert.Null(expander.Attribute("Collapsed"));
        });
        Assert.Single(owner.Descendants(), element => (string?)element.Attribute(x + "Name") == "ResumeAutomaticFanStopButton");
        foreach (string sensor in new[] { "Cpu", "Gpu" })
        {
            XElement cutoff = Assert.Single(owner.Descendants(), element =>
                (string?)element.Attribute(x + "Name") == $"FanStop{sensor}ImmediateCutoffEditor");
            Assert.Equal($"{{Binding FanStop{sensor}ImmediateCutoff, Mode=TwoWay}}", (string?)cutoff.Attribute("Value"));
            Assert.Equal("10", (string?)cutoff.Attribute("Minimum"));
            Assert.Equal("100", (string?)cutoff.Attribute("Maximum"));
            Assert.Contains(cutoff.Ancestors(), element => (string?)element.Attribute("Visibility") == "{x:Bind IsCustomFanStopEnd, Mode=OneWay}");
            Assert.Contains(cutoff.Attributes(), attribute => attribute.Name.LocalName == "AutomationProperties.Name");
        }
        Assert.All(owner.Descendants().Where(element => element.Name.LocalName == "NumberBox"), number =>
        {
            XElement editor = number.Ancestors().First(element => element.Name.LocalName == "Border");
            Assert.Equal("{StaticResource SettingsEditorSubcardStyle}", (string?)editor.Attribute("Style"));
            Assert.Equal("{StaticResource DashboardSingleLineRowPadding}", (string?)editor.Attribute("Padding"));
            Assert.Contains(editor.Descendants(), element => (string?)element.Attribute("SizeChanged") == "OnDashboardTextStackSizeChanged");
            Assert.Equal("OnFanStopSettingsLostFocus", (string?)number.Attribute("LostFocus"));
        });
        XElement toggle = Assert.Single(row.Descendants(), element => element.Name.LocalName == "ToggleSwitch");
        Assert.Equal("{x:Bind FanStopRequested, Mode=OneWay}", (string?)toggle.Attribute("IsOn"));
        Assert.Equal("{x:Bind CanToggleFanStop, Mode=OneWay}", (string?)toggle.Attribute("IsEnabled"));
        Assert.Contains(toggle.Attributes(), attribute => attribute.Name.LocalName == "AutomationProperties.Name" && !string.IsNullOrWhiteSpace(attribute.Value));
        XElement label = Assert.Single(row.Descendants(), element => CanonicalLocalizedXaml.Identity(element) == "MainWindow_FanStop");
        Assert.Equal((string?)reference.Attribute("Style"), (string?)label.Attribute("Style"));
        Assert.Equal("Wrap", (string?)label.Attribute("TextWrapping"));
        Assert.Equal("OnDashboardTextStackSizeChanged", (string?)label.Parent?.Attribute("SizeChanged"));
    }

    [Fact]
    public void ActivationAndSetupShutdownEndpointsExistWhileInitializationIsPending()
    {
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        int initializationAwait = app.IndexOf(
            "await windowInitializationTask",
            StringComparison.Ordinal);
        int exitLifecycle = app.IndexOf("exitLifecycle = new TrayExitLifecycle", StringComparison.Ordinal);
        int setupShutdown = app.IndexOf("shutdownRegistration =", StringComparison.Ordinal);
        int trayIcon = app.IndexOf("trayIconHost =", StringComparison.Ordinal);
        int initialShow = app.LastIndexOf(
            "ShowMainWindow(initialLaunch: true);",
            StringComparison.Ordinal);
        Assert.True(exitLifecycle >= 0 && exitLifecycle < initializationAwait);
        Assert.True(setupShutdown >= 0 && setupShutdown < initializationAwait);
        Assert.True(trayIcon >= 0 && trayIcon < initializationAwait);
        Assert.True(exitLifecycle < initialShow);
        Assert.True(setupShutdown < initialShow);
        Assert.True(trayIcon < initialShow);
        Assert.Contains("exitLifecycle.TryRunWhileActive", app, StringComparison.Ordinal);
        Assert.Contains(
            "&& window.StartMinimized",
            app,
            StringComparison.Ordinal);
        Assert.Contains(
            "ShowMainWindowWhenReadyAsync(initialLaunch: false)",
            app,
            StringComparison.Ordinal);
    }

    [Fact]
    public void DisabledStartupLaunchExitsBeforeClaimingTheTrayInstance()
    {
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        int startupGate = app.IndexOf(
            "registration.ShouldStartForLaunchArguments(",
            StringComparison.Ordinal);
        int commandLineArguments = app.IndexOf(
            "string[] commandLineArguments = Environment.GetCommandLineArgs()",
            StringComparison.Ordinal);
        int helperGate = app.IndexOf(
            "ElevatedServiceControlLauncher.ParseHelperAction",
            StringComparison.Ordinal);
        int instanceClaim = app.IndexOf(
            "TrayInstanceCoordinator.TryStart",
            StringComparison.Ordinal);

        Assert.True(
            commandLineArguments >= 0
            && commandLineArguments < helperGate
            && helperGate < startupGate
            && startupGate < instanceClaim);
        Assert.DoesNotContain("args.Arguments", app, StringComparison.Ordinal);
    }

    [Fact]
    public void InitialPlacementUsesWindowDpiAndDisplayRelativeMoveAndResize()
    {
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        Assert.Contains("WindowNative.GetWindowHandle(HostWindow)", source, StringComparison.Ordinal);
        Assert.Contains("GetDpiForWindow", source, StringComparison.Ordinal);
        Assert.Contains("DisplayArea.GetFromWindowId", source, StringComparison.Ordinal);
        Assert.Contains("DisplayAreaFallback.Primary", source, StringComparison.Ordinal);
        Assert.Contains("WindowPlacementPolicy.Center", source, StringComparison.Ordinal);
        Assert.Contains("AppWindow.MoveAndResize(rect, displayArea)", source, StringComparison.Ordinal);
        Assert.Contains("initialPlacementAttempted", source, StringComparison.Ordinal);
        Assert.DoesNotContain("Root.MinWidth", source, StringComparison.Ordinal);
        Assert.DoesNotContain("Root.MinHeight", source, StringComparison.Ordinal);
    }

    [Fact]
    public void WindowCodeBehindProvidesResponsiveProfilesAndImmediateDashboardHandlers()
    {
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");

        Assert.Contains("ProfilesStackThresholdDip = 900", source, StringComparison.Ordinal);
        Assert.Contains("Root.SizeChanged += OnRootSizeChanged", source, StringComparison.Ordinal);
        Assert.Contains("Root.SizeChanged -= OnRootSizeChanged", source, StringComparison.Ordinal);
        Assert.Contains("Root.FindName(\"ProfilesComparisonLayout\")", source, StringComparison.Ordinal);
        Assert.Contains("Root.FindName(\"ProfilesCompactLayout\")", source, StringComparison.Ordinal);
        Assert.Contains("comparisonLayout.Visibility", source, StringComparison.Ordinal);
        Assert.Contains("compactLayout.Visibility", source, StringComparison.Ordinal);
        Assert.Contains("ProfilesPage.ActualWidth", source, StringComparison.Ordinal);

        Assert.Contains("OnDashboardPerformanceChanged", source, StringComparison.Ordinal);
        Assert.Contains("OnDashboardFanModeSelectionChanged", source, StringComparison.Ordinal);
        Assert.Contains("OnDashboardChargeLimitPointerPressed", source, StringComparison.Ordinal);
        Assert.Contains("OnDashboardChargeLimitPointerCaptureLost", source, StringComparison.Ordinal);
        Assert.Contains("OnDashboardChargeLimitKeyUp", source, StringComparison.Ordinal);
        Assert.DoesNotContain("OnDashboardChargeLimitValueChanged", source, StringComparison.Ordinal);
        Assert.Contains("OnBatteryProtectionToggled", source, StringComparison.Ordinal);
        Assert.Contains("TimeSpan.FromMilliseconds(400)", source, StringComparison.Ordinal);
        Assert.Contains("dispatcherQueue.CreateTimer()", source, StringComparison.Ordinal);
        Assert.Contains("chargeLimitCommitTimer.IsRepeating = false", source, StringComparison.Ordinal);
        Assert.Contains("chargeLimitCommits.Schedule(new ChargeLimitCommitRequest(", source, StringComparison.Ordinal);
        Assert.Contains("ViewModel.ChargeLimitEditorRevision", source, StringComparison.Ordinal);
        Assert.Contains(
            "ViewModel.RevertUnappliedChargeLimitEdit(",
            source,
            StringComparison.Ordinal);
        Assert.DoesNotContain("pendingChargeLimitPercent", source, StringComparison.Ordinal);
        Assert.Contains("command.ExecuteAsync(commit)", source, StringComparison.Ordinal);
        Assert.Contains("SynchronizeBatteryProtectionToggle(toggle)", source, StringComparison.Ordinal);
    }

    [Fact]
    public void DisplayRefreshSelectionQueuesBehindRefreshAndRestoresConfirmedState()
    {
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        int handlerStart = source.IndexOf(
            "private async void OnDisplayRefreshRateChanged(",
            StringComparison.Ordinal);
        int handlerEnd = source.IndexOf(
            "private void OnDisplayPickerOpened(",
            handlerStart,
            StringComparison.Ordinal);
        Assert.True(handlerStart >= 0 && handlerEnd > handlerStart);
        string handler = source[handlerStart..handlerEnd];

        Assert.DoesNotContain("changingDisplaySettings", handler, StringComparison.Ordinal);
        Assert.DoesNotContain("RunDisplayOperationAsync", handler, StringComparison.Ordinal);
        Assert.Contains("RunHandlerAsync(", handler, StringComparison.Ordinal);
        Assert.Contains("DisplayViewModel.SelectRefreshRateAsync(option)", handler, StringComparison.Ordinal);
        Assert.Contains(
            "selector.SelectedItem = DisplayViewModel.SelectedRefreshRate",
            handler,
            StringComparison.Ordinal);
    }

    [Fact]
    public void DisplayHdrToggleQueuesBehindRefreshAndRestoresConfirmedState()
    {
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        int handlerStart = source.IndexOf(
            "private async void OnDisplayHdrToggled(",
            StringComparison.Ordinal);
        int handlerEnd = source.IndexOf(
            "private async void OnDisplayColorProfileChanged(",
            handlerStart,
            StringComparison.Ordinal);
        Assert.True(handlerStart >= 0 && handlerEnd > handlerStart);
        string handler = source[handlerStart..handlerEnd];

        Assert.DoesNotContain("RunDisplayOperationAsync", handler, StringComparison.Ordinal);
        Assert.Contains("bool requested = toggle.IsOn;", handler, StringComparison.Ordinal);
        Assert.DoesNotContain("toggle.IsEnabled =", handler, StringComparison.Ordinal);
        Assert.Contains("RunHandlerAsync(", handler, StringComparison.Ordinal);
        Assert.Contains(
            "DisplayViewModel.SetHdrEnabledAsync(requested)",
            handler,
            StringComparison.Ordinal);
        Assert.DoesNotContain("finally", handler, StringComparison.Ordinal);
        Assert.Contains(
            "toggle.IsOn = DisplayViewModel.IsHdrEnabled;",
            handler,
            StringComparison.Ordinal);

        int capture = handler.IndexOf("bool requested = toggle.IsOn;", StringComparison.Ordinal);
        int queue = handler.IndexOf("await RunHandlerAsync(", StringComparison.Ordinal);
        int restore = handler.IndexOf(
            "toggle.IsOn = DisplayViewModel.IsHdrEnabled;",
            StringComparison.Ordinal);
        Assert.True(capture < queue && queue < restore);
        Assert.DoesNotContain("RunDisplayOperationAsync", source, StringComparison.Ordinal);
    }

    [Fact]
    public void DisplayColorProfileSelectionUsesResponsiveEventAndRestoresConfirmedState()
    {
        string source = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        int handlerStart = source.IndexOf(
            "private async void OnDisplayColorProfileChanged(",
            StringComparison.Ordinal);
        int handlerEnd = source.IndexOf(
            "private Task RefreshDisplaySettingsAsync()",
            handlerStart,
            StringComparison.Ordinal);
        Assert.True(handlerStart >= 0 && handlerEnd > handlerStart);
        string handler = source[handlerStart..handlerEnd];

        Assert.Contains(
            "ResponsiveChoiceSelectionChangedEventArgs args",
            handler,
            StringComparison.Ordinal);
        Assert.Contains(
            "sender is not ResponsiveChoiceSelector selector",
            handler,
            StringComparison.Ordinal);
        Assert.Contains(
            "args.SelectedItem is not DisplayColorProfileOption option",
            handler,
            StringComparison.Ordinal);
        Assert.DoesNotContain("changingDisplaySettings", handler, StringComparison.Ordinal);
        Assert.DoesNotContain("RunDisplayOperationAsync", handler, StringComparison.Ordinal);
        Assert.Contains("RunHandlerAsync(", handler, StringComparison.Ordinal);
        Assert.Contains(
            "DisplayViewModel.SelectColorProfileAsync(option)",
            handler,
            StringComparison.Ordinal);
        Assert.Contains(
            "selector.SelectedItem = DisplayViewModel.SelectedColorProfile",
            handler,
            StringComparison.Ordinal);
    }

    [Fact]
    public void LaptopPageHostsPersistentSpecialKeyBindings()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        string bindingViewModel = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "SpecialKeyBindingViewModel.cs");

        Assert.Contains("Text=\"Shortcut keys\"", xaml, StringComparison.Ordinal);
        Assert.Contains(
            "ItemsSource=\"{x:Bind SpecialKeyBindings, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Visibility=\"{x:Bind IsEditable, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "SpecialKeyBindingsObservedOnlyInfoBar",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Text=\"{x:Bind AccessLabel, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "SelectedItem=\"{x:Bind SelectedAction, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "ItemsSource=\"{x:Bind AvailableActions, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Text=\"{x:Bind SlotLabel, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "AutomationProperties.Name=\"{x:Bind ActionAccessibleName, Mode=OneWay}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Tag=\"{x:Bind Slot}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "SelectionChanged=\"OnSpecialKeyActionSelectionChanged\"",
            xaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Text=\"{x:Bind PhysicalKeyLabel}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Text=\"{x:Bind Value, Mode=TwoWay, UpdateSourceTrigger=PropertyChanged}\"",
            xaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "public ObservableCollection<SpecialKeyBindingViewModel> SpecialKeyBindings",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "ApplySpecialKeyBindingPreferences(specialKeyBindings)",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            ".Select(binding => binding.ToPreference())",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "comboBox.Tag is not SpecialKeySlot slot",
            window,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "AutomationProperties.GetName(comboBox)",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "binding.SelectedAction = selectedAction;",
            window,
            StringComparison.Ordinal);
        Assert.Contains("CreateActionOptions()", bindingViewModel, StringComparison.Ordinal);
        Assert.Contains(
            "availableActions.Single(option => option.Kind == normalized.Kind)",
            bindingViewModel,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "public static IReadOnlyList<SpecialKeyActionOption> ActionOptions",
            bindingViewModel,
            StringComparison.Ordinal);
        Assert.DoesNotContain("Slot.ToString()", bindingViewModel, StringComparison.Ordinal);
    }

    [Fact]
    public void SpecialKeyEditorResourcesCoverEveryActionAndSlotInEveryCatalog()
    {
        string source = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "SpecialKeyBindingViewModel.cs");
        string[] resourceKeys = System.Text.RegularExpressions.Regex.Matches(
                source,
                "LocalizedResources\\.(?:Get|Format)\\(\\s*\\\"(?<key>SpecialKey_[^\\\"]+)\\\"")
            .Select(match => match.Groups["key"].Value)
            .Distinct(StringComparer.Ordinal)
            .Order(StringComparer.Ordinal)
            .ToArray();
        System.Text.RegularExpressions.Match[] actionOptions =
            System.Text.RegularExpressions.Regex.Matches(
                source,
                "new\\(SpecialKeyActionKind\\.(?<kind>\\w+),\\s*"
                + "LocalizedResources\\.Get\\(\\s*\\\"(?<key>SpecialKey_Action_[^\\\"]+)\\\"")
            .ToArray();
        System.Text.RegularExpressions.Match[] slotLabels =
            System.Text.RegularExpressions.Regex.Matches(
                source,
                "SpecialKeySlot\\.(?<slot>\\w+)\\s*=>\\s*"
                + "LocalizedResources\\.Get\\(\\s*\\\"(?<key>SpecialKey_Slot_[^\\\"]+)\\\"")
            .ToArray();
        string[] actionKeys = actionOptions
            .Select(match => match.Groups["key"].Value)
            .ToArray();
        string[] slotKeys = slotLabels
            .Select(match => match.Groups["key"].Value)
            .ToArray();

        Assert.Equal(
            Enum.GetNames<SpecialKeyActionKind>().Order(StringComparer.Ordinal),
            actionOptions
                .Select(match => match.Groups["kind"].Value)
                .Order(StringComparer.Ordinal));
        Assert.Equal(actionKeys.Length, actionKeys.Distinct(StringComparer.Ordinal).Count());
        Assert.Equal(
            Enum.GetNames<SpecialKeySlot>().Order(StringComparer.Ordinal),
            slotLabels
                .Select(match => match.Groups["slot"].Value)
                .Order(StringComparer.Ordinal));
        Assert.Equal(slotKeys.Length, slotKeys.Distinct(StringComparer.Ordinal).Count());
        Assert.Contains("SpecialKey_Action_AccessibleName", resourceKeys);

        foreach (string culture in new[] { "en-US", "ru-RU", "zh-CN", "qps-ploc" })
        {
            XDocument catalog = XDocument.Load(RepositoryPath(
                "src",
                "OpenBlade.Tray",
                "Strings",
                culture,
                "Resources.resw"));
            HashSet<string> catalogKeys = catalog.Root!
                .Elements("data")
                .Select(element => (string)element.Attribute("name")!)
                .ToHashSet(StringComparer.Ordinal);
            Assert.All(resourceKeys, key => Assert.Contains(key, catalogKeys));
        }
    }

    [Fact]
    public void TrayDashboardShowsOperationFailuresAcrossDashboardAndDetailPages()
    {
        XDocument document = CanonicalLocalizedXaml.Load("TrayDashboardWindow.xaml");
        XElement operationError = NamedElement(
            document,
            "InfoBar",
            "QuickControlsOperationErrorInfoBar");

        Assert.Equal("Error", Attribute(operationError, "Severity"));
        Assert.Equal("True", Attribute(operationError, "IsClosable"));
        Assert.Equal(
            "{x:Bind ViewModel.HasOperationFeedback, Mode=OneWay}",
            Attribute(operationError, "IsOpen"));
        Assert.Equal(
            "{x:Bind ViewModel.HasOperationFeedback, Mode=OneWay}",
            Attribute(operationError, "Visibility"));
        Assert.Equal(
            "{x:Bind ViewModel.OperationFeedbackMessage, Mode=OneWay}",
            Attribute(operationError, "Message"));
        Assert.Equal(
            "TrayDashboardWindow_OperationErrorInfoBarText",
            CanonicalLocalizedXaml.Identity(operationError));
        Assert.Equal("1", Attribute(
            NamedElement(document, "Grid", "DashboardPage"),
            "Grid.Row"));
        Assert.Equal("1", Attribute(
            NamedElement(document, "Grid", "DetailPage"),
            "Grid.Row"));
    }

    [Fact]
    public void TrayDashboardEditorWiringKeepsPreferencePersistenceAndObservationInTheWindow()
    {
        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        Assert.Contains("trayDashboardEditor.EditAccepted += OnTrayDashboardEditorEditAccepted;",
            window, StringComparison.Ordinal);
        Assert.Contains("trayDashboardEditor.EditAccepted -= OnTrayDashboardEditorEditAccepted;",
            window, StringComparison.Ordinal);
        Assert.Contains("trayDashboardEditor.AvailabilityChanged += UpdateTrayDashboardEditorAvailability;",
            window, StringComparison.Ordinal);
        Assert.Contains("trayDashboardEditor.AvailabilityChanged -= UpdateTrayDashboardEditorAvailability;",
            window, StringComparison.Ordinal);
        Assert.Contains("trayDashboardEditor.Dispose", window, StringComparison.Ordinal);
        foreach (string name in new[] { "Controls", "Sliders", "StatusItems" })
        {
            Assert.Contains($"=> trayDashboardEditor.{name};", window, StringComparison.Ordinal);
            Assert.Contains($"ItemsSource=\"{{x:Bind TrayDashboardEditor{name}, Mode=OneWay}}\"",
                xaml, StringComparison.Ordinal);
        }
        foreach (string action in new[] { "AddControl", "RemoveControl", "AddSlider", "RemoveSlider" })
        {
            Assert.Contains($"trayDashboardEditor.{action}(option);", window, StringComparison.Ordinal);
        }
        Assert.Contains("trayDashboardEditor.Load(preference);", window, StringComparison.Ordinal);
        Assert.Contains("trayDashboardEditor.Reset();", window, StringComparison.Ordinal);
        string acceptedEdit = SliceMethod(window,
            "private void OnTrayDashboardEditorEditAccepted(",
            "private void UpdateTrayDashboardEditorAvailability()");
        Assert.Equal(1, CountOccurrences(acceptedEdit,
            "ApplyTrayDashboardPreference(preference, queueSave: true);"));
        string apply = SliceMethod(window,
            "private void ApplyTrayDashboardPreference(",
            "private void ApplyPageLayoutPreferences(");
        string[] orderedOperations =
        [
            "trayDashboardPreference = TrayDashboardPreferenceDefaults.Normalize(preference);",
            "Volatile.Write(ref trayDashboardLiveReadingSensors, sensors);",
            "TrayDashboardPreferenceChanged?.Invoke(trayDashboardPreference);",
            "if (trayDashboardVisible && sensors != previousSensors)",
            "visibleObservationLoop.StartOrWake();",
            "if (queueSave)",
            "QueuePreferenceSave();",
        ];
        int previous = -1;
        foreach (string operation in orderedOperations)
        {
            int position = apply.IndexOf(operation, StringComparison.Ordinal);
            Assert.True(position > previous, $"Missing or reordered operation: {operation}");
            previous = position;
        }
    }

    [Fact]
    public void TrayDashboardUsesSingleClickAndSettingsOwnedLiveCustomization()
    {
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");
        string trayHost = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "WinFormsTrayIconHost.cs");
        string mainXaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string mainWindow = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "MainWindow.xaml.cs");
        string dashboardXaml = CanonicalLocalizedXaml.Read("TrayDashboardWindow.xaml");
        string dashboardWindow = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "TrayDashboardWindow.xaml.cs");
        string popupPositioner = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "WindowsPopupPositioner.cs");
        string dashboardPreferences = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray.Core",
            "TrayDashboardPreferences.cs");
        int dashboardDispose = dashboardWindow.IndexOf(
            "public void Dispose()",
            StringComparison.Ordinal);
        int dashboardTrySetOwner = dashboardWindow.IndexOf(
            "private void TrySetEditOwner(",
            dashboardDispose,
            StringComparison.Ordinal);
        Assert.Contains(
            "gpuClockOffsetCommits.Dispose();",
            dashboardWindow[dashboardDispose..dashboardTrySetOwner],
            StringComparison.Ordinal);
        Assert.Contains("trayIcon.MouseClick += OnTrayIconMouseClick", trayHost, StringComparison.Ordinal);
        Assert.Contains(
            "trayIcon.MouseDoubleClick += OnTrayIconMouseDoubleClick",
            trayHost,
            StringComparison.Ordinal);
        Assert.Contains("TrayIconActivationPolicy.Resolve(button)", trayHost, StringComparison.Ordinal);
        Assert.Contains(
            "TrayIconActivationPolicy.ResolveDoubleClick(button)",
            trayHost,
            StringComparison.Ordinal);
        Assert.Contains(
            "TrayIconActivationPolicy.ShouldSuppressTrailingClick(",
            trayHost,
            StringComparison.Ordinal);
        Assert.Contains("SystemInformation.DoubleClickTime", trayHost, StringComparison.Ordinal);
        Assert.Contains("System.Drawing.Point cursorPosition = Cursor.Position", trayHost, StringComparison.Ordinal);
        Assert.Contains("TrayIconMenu_Open", trayHost, StringComparison.Ordinal);
        Assert.DoesNotContain(
            "TrayIconMenu_DoubleClick",
            trayHost,
            StringComparison.Ordinal);
        Assert.DoesNotContain("ShortcutKeyDisplayString", trayHost, StringComparison.Ordinal);
        Assert.Contains("TrayIconMenu_Exit", trayHost, StringComparison.Ordinal);
        Assert.Contains("new TrayDashboardWindow(", app, StringComparison.Ordinal);
        Assert.Contains("WindowNative.GetWindowHandle(window.HostWindow)", app, StringComparison.Ordinal);
        Assert.Contains("window.SetTrayDashboardVisible(visible)", app, StringComparison.Ordinal);
        Assert.Contains("OpenMainWindowFromTrayIcon", app, StringComparison.Ordinal);
        Assert.Contains("DismissForMainWindow()", app, StringComparison.Ordinal);
        Assert.Contains("TrayDashboardEditSessionChanged +=", app, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnCustomizeTrayDashboard\"", mainXaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"TrayDashboardCustomizationPage\"", mainXaml, StringComparison.Ordinal);
        Assert.Contains("ItemsSource=\"{x:Bind TrayDashboardEditorControls, Mode=OneWay}\"", mainXaml, StringComparison.Ordinal);
        Assert.Contains("ItemsSource=\"{x:Bind TrayDashboardEditorSliders, Mode=OneWay}\"", mainXaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnAddTrayDashboardControl\"", mainXaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnAddTrayDashboardSlider\"", mainXaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnResetTrayDashboard\"", mainXaml, StringComparison.Ordinal);
        Assert.Contains("TrayDashboardEditSessionChanged?.Invoke(true)", mainWindow, StringComparison.Ordinal);
        Assert.Contains("TrayDashboardEditSessionChanged?.Invoke(false)", mainWindow, StringComparison.Ordinal);
        Assert.Contains("EndTrayDashboardCustomization(showSettingsOverview: false)", mainWindow, StringComparison.Ordinal);
        Assert.DoesNotContain("HandleCustomizeTrayDashboardAsync", mainWindow, StringComparison.Ordinal);
        Assert.DoesNotContain("Tray dashboard controls", mainWindow, StringComparison.Ordinal);
        Assert.Contains("AppWindow.Show(activateWindow: !editing)", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("private const int PopupWidth = 360", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("presenter.IsAlwaysOnTop = false", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("MonitorFromPoint(", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("GetDpiForMonitor(", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("MonitorDpiType.Effective", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("TryPositionAt(", dashboardWindow, StringComparison.Ordinal);
        Assert.DoesNotContain("GetDpiForWindow(", dashboardWindow, StringComparison.Ordinal);
        int beginEdit = dashboardWindow.IndexOf(
            "public void BeginEditSession()",
            StringComparison.Ordinal);
        int endEdit = dashboardWindow.IndexOf(
            "public void EndEditSession()",
            beginEdit,
            StringComparison.Ordinal);
        string beginEditBody = dashboardWindow[beginEdit..endEdit];
        Assert.True(
            beginEditBody.IndexOf("TrySetEditOwner(editOwnerWindowHandle)", StringComparison.Ordinal)
            < beginEditBody.IndexOf("ShowAt(", StringComparison.Ordinal));
        Assert.Contains(
            "checked(workArea.X + workArea.Width - 1)",
            beginEditBody,
            StringComparison.Ordinal);
        Assert.Contains(
            "checked(workArea.Y + workArea.Height - 1)",
            beginEditBody,
            StringComparison.Ordinal);
        int dismissForMainWindow = dashboardWindow.IndexOf(
            "public void DismissForMainWindow()",
            endEdit,
            StringComparison.Ordinal);
        Assert.Contains(
            "TrySetEditOwner(0)",
            dashboardWindow[endEdit..dismissForMainWindow],
            StringComparison.Ordinal);
        int showAt = dashboardWindow.IndexOf(
            "private void ShowAt(",
            StringComparison.Ordinal);
        int tryPosition = dashboardWindow.IndexOf(
            "private void TryPositionAt(",
            showAt,
            StringComparison.Ordinal);
        string showAtBody = dashboardWindow[showAt..tryPosition];
        Assert.Contains("if (!editing)", showAtBody, StringComparison.Ordinal);
        Assert.Contains("TryEstablishForeground()", showAtBody, StringComparison.Ordinal);
        Assert.Contains("TryStartReveal(placement, displayArea, editing)", showAtBody, StringComparison.Ordinal);
        int establishForeground = dashboardWindow.IndexOf(
            "private bool TryEstablishForeground()",
            tryPosition,
            StringComparison.Ordinal);
        Assert.Contains(
            "Activate();",
            dashboardWindow[establishForeground..],
            StringComparison.Ordinal);
        int position = dashboardWindow.IndexOf(
            "private void PositionAt(",
            tryPosition,
            StringComparison.Ordinal);
        Assert.Contains(
            "catch (Exception exception)",
            dashboardWindow[tryPosition..position],
            StringComparison.Ordinal);
        Assert.Contains("TrayDashboardInteractionPolicy.ShouldSuppressReopen", dashboardWindow, StringComparison.Ordinal);
        int updateSliderRows = dashboardWindow.IndexOf(
            "private void UpdateSliderRows()",
            StringComparison.Ordinal);
        int updateFansDetails = dashboardWindow.IndexOf(
            "private void UpdateFansDetailsAvailability()",
            updateSliderRows,
            StringComparison.Ordinal);
        string updateSliderRowsBody = dashboardWindow[updateSliderRows..updateFansDetails];
        Assert.Contains("if (!slider.IsVisible)", updateSliderRowsBody, StringComparison.Ordinal);
        Assert.DoesNotContain("IsGpuClockTuningVisible", updateSliderRowsBody, StringComparison.Ordinal);
        Assert.Contains("WindowOwnerIndex = -8", popupPositioner, StringComparison.Ordinal);
        Assert.Contains("SetWindowLongPtr", popupPositioner, StringComparison.Ordinal);
        Assert.Contains("DwmFlush()", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("PostMessage(hostWindowHandle", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("SetWindowSubclass(", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("DispatcherQueuePriority.High", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("StartRevealFrameClock()", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("Thread? revealFrameClockThread", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("new Thread(RunRevealFrameClock)", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("revealFrameClockThread is { IsAlive: true }", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("IsBackground = true", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("Thread.Sleep(16)", dashboardWindow, StringComparison.Ordinal);
        Assert.DoesNotContain("Task.Run(() => RunRevealFrameClock", dashboardWindow, StringComparison.Ordinal);
        Assert.DoesNotContain("revealFrameClockCancellation", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains(
            "WindowsPopupSlidePolicy.DurationMilliseconds + 100",
            dashboardWindow,
            StringComparison.Ordinal);
        Assert.Contains(
            "revealCompletionTimer.IsRepeating = false",
            dashboardWindow,
            StringComparison.Ordinal);
        Assert.Equal(
            1,
            CountOccurrences(
                dashboardWindow,
                "revealCompletionPending = false;"));
        Assert.Equal(
            1,
            CountOccurrences(
                dashboardWindow,
                "revealCompletionPending = true;"));
        Assert.Contains("WindowsPopupSlidePolicy.ResolvePosition(", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("TrayDashboardResolvedPlacement resolvedPlacement", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("resolvedPlacement.RevealGeometry", dashboardWindow, StringComparison.Ordinal);
        Assert.DoesNotContain("ResolveRevealGeometry", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("Root.UpdateLayout()", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("WindowsMotionSettings.AreAnimationsEnabled()", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("WindowsPopupPositioner.PositionInFront(", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("NotTopmostWindow", popupPositioner, StringComparison.Ordinal);
        Assert.Contains("GetSystemMetrics(VirtualScreenLeftMetric)", popupPositioner, StringComparison.Ordinal);
        Assert.Contains("GetSystemMetrics(VirtualScreenTopMetric)", popupPositioner, StringComparison.Ordinal);
        Assert.DoesNotContain("TopmostWindow = new(-1)", popupPositioner, StringComparison.Ordinal);
        Assert.Contains("WindowsPopupPositioner.DisableTransitions(", dashboardWindow, StringComparison.Ordinal);
        Assert.DoesNotContain("TryPrimeSurface", dashboardWindow, StringComparison.Ordinal);
        int dashboardConstructor = dashboardWindow.IndexOf(
            "public TrayDashboardWindow(",
            StringComparison.Ordinal);
        Assert.True(dashboardConstructor >= 0);
        int dashboardConstructorEnd = dashboardWindow.IndexOf(
            "internal Window HostWindow",
            dashboardConstructor,
            StringComparison.Ordinal);
        Assert.True(dashboardConstructorEnd > dashboardConstructor);
        string dashboardConstructorBody = dashboardWindow[
            dashboardConstructor..dashboardConstructorEnd];
        // Construction also attaches a newly created shell. Neither that path
        // nor view replacement may show or activate it implicitly.
        string dashboardInitialization = dashboardConstructorBody
            + SliceMethod(dashboardWindow, "internal void AttachToHost()", "internal void DetachFromHost()");
        Assert.DoesNotContain(
            "AppWindow.Show(",
            dashboardInitialization,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Activate();",
            dashboardInitialization,
            StringComparison.Ordinal);
        string dashboardShow = SliceMethod(dashboardWindow, "private void ShowAt(", "private void TryPositionAt(");
        Assert.Contains("AppWindow.Show(activateWindow: !editing)", dashboardShow, StringComparison.Ordinal);
        Assert.DoesNotContain("Activate();", dashboardShow, StringComparison.Ordinal);
        Assert.Contains("TryStartDismissAnimation()", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("hiding: revealHiding", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("HideSurface();", dashboardWindow, StringComparison.Ordinal);
        int hideSurface = dashboardWindow.IndexOf(
            "private void HideSurface()",
            StringComparison.Ordinal);
        Assert.True(hideSurface >= 0);
        int toRect = dashboardWindow.IndexOf(
            "private static RectInt32 ToRectInt32(",
            hideSurface,
            StringComparison.Ordinal);
        Assert.True(toRect > hideSurface);
        string hideSurfaceBody = dashboardWindow[hideSurface..toRect];
        int offscreenPosition = hideSurfaceBody.IndexOf(
            "WindowsPopupPositioner.PositionOffscreen(",
            StringComparison.Ordinal);
        int hideWindow = hideSurfaceBody.IndexOf(
            "AppWindow.Hide();",
            StringComparison.Ordinal);
        int releaseShownState = hideSurfaceBody.IndexOf(
            "surfaceShown = false;",
            StringComparison.Ordinal);
        Assert.True(offscreenPosition >= 0);
        Assert.True(hideWindow > offscreenPosition);
        Assert.True(releaseShownState > hideWindow);
        int tryStartReveal = dashboardWindow.IndexOf(
            "private bool TryStartReveal(",
            StringComparison.Ordinal);
        Assert.True(tryStartReveal >= 0);
        int advanceReveal = dashboardWindow.IndexOf(
            "private void AdvanceRevealAnimation()",
            tryStartReveal,
            StringComparison.Ordinal);
        Assert.True(advanceReveal > tryStartReveal);
        string tryStartRevealBody = dashboardWindow[tryStartReveal..advanceReveal];
        int updateLayout = tryStartRevealBody.IndexOf(
            "Root.UpdateLayout();",
            StringComparison.Ordinal);
        int showSurface = tryStartRevealBody.IndexOf(
            "AppWindow.Show(activateWindow: false);",
            StringComparison.Ordinal);
        Assert.True(updateLayout >= 0);
        Assert.True(showSurface > updateLayout);
        Assert.Contains("surfaceShown = true;", tryStartRevealBody, StringComparison.Ordinal);
        Assert.Contains("foregroundTimer.IsRepeating = false", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("ScheduleForegroundCheckOrDismiss()", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("ShouldRetryForegroundActivation(", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("WindowsPopupPositioner.TryActivate(", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("SetForegroundWindow", popupPositioner, StringComparison.Ordinal);
        int onActivated = dashboardWindow.IndexOf(
            "private void OnActivated(",
            StringComparison.Ordinal);
        int moveFocus = dashboardWindow.IndexOf(
            "private void MoveFocusOffInitialTile()",
            onActivated,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Hide(",
            dashboardWindow[onActivated..establishForeground],
            StringComparison.Ordinal);
        Assert.Contains(
            "foregroundTimer.Start();",
            dashboardWindow[onActivated..establishForeground],
            StringComparison.Ordinal);
        int foregroundTimerTick = dashboardWindow.IndexOf(
            "private void OnForegroundTimerTick(",
            moveFocus,
            StringComparison.Ordinal);
        int onClosing = dashboardWindow.IndexOf(
            "private bool TryHideOnClose(",
            foregroundTimerTick,
            StringComparison.Ordinal);
        Assert.Contains(
            "WindowsPopupPositioner.IsShellTrayWindow(foreground)",
            dashboardWindow[foregroundTimerTick..onClosing],
            StringComparison.Ordinal);
        Assert.Contains("GetClassName", popupPositioner, StringComparison.Ordinal);
        Assert.Contains(
            "TrayDashboardInteractionPolicy.IsShellTrayWindowClass",
            popupPositioner,
            StringComparison.Ordinal);
        Assert.DoesNotContain("trayDashboardObservationLoop", mainWindow, StringComparison.Ordinal);
        Assert.Contains("private async Task ObserveVisibleSurfacesAsync(", mainWindow, StringComparison.Ordinal);
        Assert.Contains("windowVisible || trayDashboardVisible", mainWindow, StringComparison.Ordinal);
        Assert.Contains("UpdateActiveObservationLoop();", mainWindow, StringComparison.Ordinal);
        Assert.Contains("ViewModel.ObserveTrayDashboardStateAsync", mainWindow, StringComparison.Ordinal);
        int trayDashboardVisibility = mainWindow.IndexOf(
            "public void SetTrayDashboardVisible(bool visible)",
            StringComparison.Ordinal);
        int telemetryPresentation = mainWindow.IndexOf(
            "private void UpdateDashboardTelemetryPresentationState()",
            StringComparison.Ordinal);
        Assert.Contains(
            "ViewModel.SetTrayDashboardTelemetryPresentationActive(visible)",
            mainWindow[trayDashboardVisibility..telemetryPresentation],
            StringComparison.Ordinal);
        int requestTrayRefresh = mainWindow.IndexOf(
            "public void RequestTrayTelemetryRefresh()",
            telemetryPresentation,
            StringComparison.Ordinal);
        string telemetryPresentationBody =
            mainWindow[telemetryPresentation..requestTrayRefresh];
        Assert.Contains(
            "windowVisible && HomePage.Visibility == Visibility.Visible",
            telemetryPresentationBody,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "trayDashboardVisible",
            telemetryPresentationBody,
            StringComparison.Ordinal);
        int hideDashboard = dashboardWindow.IndexOf(
            "private void Hide(bool suppressNextTrayToggle = false)",
            StringComparison.Ordinal);
        int activatedDashboard = dashboardWindow.IndexOf(
            "private void OnActivated(",
            hideDashboard,
            StringComparison.Ordinal);
        string hideDashboardBody =
            dashboardWindow[hideDashboard..activatedDashboard];
        int startDismiss = hideDashboardBody.IndexOf(
            "TryStartDismissAnimation()",
            StringComparison.Ordinal);
        int reportWithoutAnimation = hideDashboardBody.IndexOf(
            "ReportVisibility(false)",
            StringComparison.Ordinal);
        Assert.True(startDismiss >= 0 && reportWithoutAnimation > startDismiss);
        int revealRendering = dashboardWindow.IndexOf(
            "private void AdvanceRevealAnimation()",
            StringComparison.Ordinal);
        int cancelReveal = dashboardWindow.IndexOf(
            "private void CancelRevealAnimation()",
            revealRendering,
            StringComparison.Ordinal);
        string revealRenderingBody = dashboardWindow[revealRendering..cancelReveal];
        int hiddenDismiss = revealRenderingBody.IndexOf(
            "HideSurface();",
            StringComparison.Ordinal);
        int reportedDismissed = revealRenderingBody.IndexOf(
            "ReportVisibility(false);",
            hiddenDismiss,
            StringComparison.Ordinal);
        Assert.True(hiddenDismiss >= 0 && reportedDismissed > hiddenDismiss);
        int completionTimerTick = revealRenderingBody.IndexOf(
            "private void OnRevealCompletionTimerTick(",
            StringComparison.Ordinal);
        Assert.Contains(
            "if (!revealCompletionPending)",
            revealRenderingBody[completionTimerTick..],
            StringComparison.Ordinal);
        Assert.Contains(
            "CompleteRevealAnimation();",
            revealRenderingBody[completionTimerTick..],
            StringComparison.Ordinal);
        int startRevealClock = dashboardWindow.IndexOf(
            "private void StartRevealFrameClock()",
            cancelReveal,
            StringComparison.Ordinal);
        Assert.Contains(
            "revealCompletionPending = false;",
            dashboardWindow[cancelReveal..startRevealClock],
            StringComparison.Ordinal);
        Assert.Contains(
            "revealCompletionTimer.Stop();",
            dashboardWindow[cancelReveal..startRevealClock],
            StringComparison.Ordinal);
        int ensureRevealClock = dashboardWindow.IndexOf(
            "private void EnsureRevealFrameClock()",
            startRevealClock,
            StringComparison.Ordinal);
        Assert.Contains(
            "revealCompletionPending = true;",
            dashboardWindow[startRevealClock..ensureRevealClock],
            StringComparison.Ordinal);
        Assert.Contains(
            "revealCompletionTimer.Start();",
            dashboardWindow[startRevealClock..ensureRevealClock],
            StringComparison.Ordinal);
        int primeFrame = revealRenderingBody.IndexOf(
            "if (!revealHiding && revealPrimingFrames < 2)",
            StringComparison.Ordinal);
        int elapsedFrame = revealRenderingBody.IndexOf(
            "TimeSpan elapsed =",
            primeFrame,
            StringComparison.Ordinal);
        Assert.Contains(
            "revealStartedTimestamp = Stopwatch.GetTimestamp();",
            revealRenderingBody[primeFrame..elapsedFrame],
            StringComparison.Ordinal);
        Assert.Contains(
            "return;",
            revealRenderingBody[primeFrame..elapsedFrame],
            StringComparison.Ordinal);
        Assert.Contains(
            "TryEstablishForeground();",
            revealRenderingBody,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "DisplayInformation.DisplayContentsInvalidated",
            dashboardWindow,
            StringComparison.Ordinal);
        Assert.Contains("x:Name=\"ControlGrid\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"ControlScroller\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("VerticalScrollBarVisibility=\"Auto\"", dashboardXaml, StringComparison.Ordinal);
        int controlGrid = dashboardXaml.IndexOf(
            "x:Name=\"ControlGrid\"",
            StringComparison.Ordinal);
        int performanceTile = dashboardXaml.IndexOf(
            "x:Name=\"PerformanceTile\"",
            controlGrid,
            StringComparison.Ordinal);
        Assert.Equal(
            3,
            CountOccurrences(
                dashboardXaml[controlGrid..performanceTile],
                "<ColumnDefinition Width=\"*\" />"));
        Assert.Contains("QuickTileSurfaceStyle", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("<Setter Property=\"Height\" Value=\"48\" />", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("<Setter Property=\"CornerRadius\" Value=\"6\" />", dashboardXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("<Setter Property=\"CornerRadius\" Value=\"8\" />", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains(
            "<x:Double x:Key=\"QuickTileIconSize\">16</x:Double>",
            dashboardXaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "<x:Double x:Key=\"DashboardPrimaryIconSize\">20</x:Double>",
            dashboardXaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "<Setter Property=\"FontSize\" Value=\"{StaticResource DashboardPrimaryIconSize}\" />",
            dashboardXaml,
            StringComparison.Ordinal);
        Assert.Contains("<Setter Property=\"FontSize\" Value=\"12\" />", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("<Setter Property=\"FontSize\" Value=\"11\" />", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains(
            "<x:Double x:Key=\"SliderHorizontalThumbWidth\">16</x:Double>",
            dashboardXaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "<x:Double x:Key=\"SliderHorizontalThumbHeight\">16</x:Double>",
            dashboardXaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain("x:Key=\"SliderTrackThemeHeight\"", dashboardXaml, StringComparison.Ordinal);
        int quickSliderIconStyle = dashboardXaml.IndexOf(
            "<Style x:Key=\"QuickSliderIconStyle\"",
            StringComparison.Ordinal);
        int quickSliderButtonStyle = dashboardXaml.IndexOf(
            "<Style x:Key=\"QuickSliderIconButtonStyle\"",
            quickSliderIconStyle,
            StringComparison.Ordinal);
        Assert.Contains(
            "<Setter Property=\"FontSize\" Value=\"{StaticResource DashboardPrimaryIconSize}\" />",
            dashboardXaml[quickSliderIconStyle..quickSliderButtonStyle],
            StringComparison.Ordinal);
        Assert.Contains("Padding=\"20,14,20,10\"", dashboardXaml, StringComparison.Ordinal);
        int dashboardPage = dashboardXaml.IndexOf(
            "<Grid x:Name=\"DashboardPage\"",
            StringComparison.Ordinal);
        int controlScroller = dashboardXaml.IndexOf(
            "<ScrollViewer x:Name=\"ControlScroller\"",
            dashboardPage,
            StringComparison.Ordinal);
        string dashboardRows = dashboardXaml[dashboardPage..controlScroller];
        Assert.Contains("<RowDefinition Height=\"*\" />", dashboardRows, StringComparison.Ordinal);
        Assert.Contains("<RowDefinition Height=\"Auto\" />", dashboardRows, StringComparison.Ordinal);
        Assert.DoesNotContain("Height=\"211\"", dashboardRows, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"SliderSection\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("Visibility=\"Collapsed\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"SliderGrid\"", dashboardXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("x:Name=\"SliderScroller\"", dashboardXaml, StringComparison.Ordinal);
        int sliderSection = dashboardXaml.IndexOf(
            "<Border x:Name=\"SliderSection\"",
            StringComparison.Ordinal);
        int detailPage = dashboardXaml.IndexOf(
            "<Grid x:Name=\"DetailPage\"",
            sliderSection,
            StringComparison.Ordinal);
        string sliderSectionXaml = dashboardXaml[sliderSection..detailPage];
        Assert.Contains("CanToggleGpuClockTuning", sliderSectionXaml, StringComparison.Ordinal);
        Assert.Contains("CanEditGpuClockTuning", sliderSectionXaml, StringComparison.Ordinal);
        Assert.Equal(8, CountOccurrences(sliderSectionXaml, "<ColumnDefinition"));
        Assert.Equal(
            4,
            CountOccurrences(sliderSectionXaml, "<ColumnDefinition Width=\"36\" />"));
        Assert.Equal(4, CountOccurrences(sliderSectionXaml, "ColumnSpacing=\"8\""));
        Assert.Equal(4, CountOccurrences(sliderSectionXaml, "Margin=\"0,0,10,0\""));
        Assert.Contains("Padding=\"12,7\"", sliderSectionXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("<ColumnDefinition Width=\"28\" />", sliderSectionXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("Grid.Column=\"2\"", sliderSectionXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("QuickSliderValueStyle", dashboardXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("TrayDashboardChargeLimitLabel", sliderSectionXaml, StringComparison.Ordinal);
        Assert.DoesNotContain(" MHz", sliderSectionXaml, StringComparison.Ordinal);
        Assert.DoesNotContain(" %", sliderSectionXaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"ChargeLimitSliderRow\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains(
            "Maximum=\"{x:Bind ViewModel.ChargeLimitMaximumPercent, Mode=OneWay}\"",
            sliderSectionXaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "StepFrequency=\"{x:Bind ViewModel.ChargeLimitStepPercent, Mode=OneWay}\"",
            sliderSectionXaml,
            StringComparison.Ordinal);
        Assert.Contains("x:Name=\"LightingBrightnessSliderRow\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains(
            "AutomationProperties.Name=\"Keyboard brightness\"",
            dashboardXaml,
            StringComparison.Ordinal);
        int lightingBrightnessRow = dashboardXaml.IndexOf(
            "x:Name=\"LightingBrightnessSliderRow\"",
            StringComparison.Ordinal);
        int gpuCoreClockRow = dashboardXaml.IndexOf(
            "x:Name=\"GpuCoreClockSliderRow\"",
            lightingBrightnessRow,
            StringComparison.Ordinal);
        Assert.Contains(
            "Glyph=\"&#xED39;\"",
            dashboardXaml[lightingBrightnessRow..gpuCoreClockRow],
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Glyph=\"&#xE706;\"",
            dashboardXaml[lightingBrightnessRow..gpuCoreClockRow],
            StringComparison.Ordinal);
        Assert.Contains("x:Name=\"GpuCoreClockSliderRow\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"GpuMemoryClockSliderRow\"", dashboardXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("x:Name=\"BatteryTile\"", dashboardXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("x:Name=\"BatteryDetail\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"BatteryProtectionTile\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"FunctionRowTile\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"GamingModeTile\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"GpuTuningTile\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnFunctionRowCycleClick\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnGamingModeCycleClick\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnGamingModeDetailsClick\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnBatteryProtectionClick\"", dashboardXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("IsChecked=\"{Binding BatteryProtectionEnabled, Mode=OneWay}\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("IsEnabled=\"{x:Bind ViewModel.CanChangeBatteryProtection, Mode=OneWay}\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"BatteryPowerStatus\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"PowerSourceStatus\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"FanSpeedStatus\"", dashboardXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("x:Name=\"FansStatus\"", dashboardXaml, StringComparison.Ordinal);
        int statusIconStyle = dashboardXaml.IndexOf(
            "x:Key=\"StatusIconStyle\"",
            StringComparison.Ordinal);
        int endStatusIconStyle = dashboardXaml.IndexOf(
            "x:Key=\"QuickSliderIconButtonStyle\"",
            statusIconStyle,
            StringComparison.Ordinal);
        string statusIconStyleBody = dashboardXaml[statusIconStyle..endStatusIconStyle];
        Assert.Contains(
            "<Setter Property=\"Width\" Value=\"{StaticResource DashboardPrimaryIconSize}\" />",
            statusIconStyleBody,
            StringComparison.Ordinal);
        Assert.Contains(
            "<Setter Property=\"Height\" Value=\"{StaticResource DashboardPrimaryIconSize}\" />",
            statusIconStyleBody,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "<ColumnDefinition Width=\"{StaticResource DashboardPrimaryIconSize}\" />",
            dashboardXaml,
            StringComparison.Ordinal);
        Assert.DoesNotContain("Glyph=\"&#xE713;\"", dashboardXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("AutomationProperties.Name=\"Open OpenBlade\"", dashboardXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("Click=\"OnSettingsClick\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("DisplayMemberPath=\"Label\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains(
            "ItemsSource=\"{x:Bind ViewModel.AvailableLaptopPerformanceOptions, Mode=OneWay}\"",
            dashboardXaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "SelectedItem=\"{x:Bind ViewModel.SelectedLaptopPerformanceOption, Mode=OneWay}\"",
            dashboardXaml,
            StringComparison.Ordinal);
        Assert.Contains(
            "Text=\"{x:Bind ViewModel.ActivePerformanceLabel, Mode=OneWay}\"",
            dashboardXaml,
            StringComparison.Ordinal);
        Assert.Equal(
            2,
            CountOccurrences(
                dashboardXaml,
                "IsEnabled=\"{x:Bind ViewModel.CanSelectLaptopPerformance, Mode=OneWay}\""));
        Assert.Contains(
            "ViewModel.SetLaptopPerformanceOptionAsync(",
            dashboardWindow,
            StringComparison.Ordinal);
        Assert.Contains(
            "ViewModel.RestoreLaptopPerformanceSelection();",
            dashboardWindow,
            StringComparison.Ordinal);
        Assert.Contains(
            "ViewModel.RestoreFanModeSelection();",
            dashboardWindow,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "PerformanceDetail.SelectedItem =",
            dashboardWindow,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "FansDetail.SelectedItem =",
            dashboardWindow,
            StringComparison.Ordinal);
        Assert.DoesNotContain("SizeChanged=\"OnRootSizeChanged\"", dashboardXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("private void OnRootSizeChanged(", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"DetailPage\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnDetailBackClick\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnPerformanceCycleClick\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnPerformanceDetailsClick\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnFansCycleClick\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("Click=\"OnLightingCycleClick\"", dashboardXaml, StringComparison.Ordinal);
        int fansTile = dashboardXaml.IndexOf(
            "x:Name=\"FansTile\"",
            performanceTile,
            StringComparison.Ordinal);
        int lightingTile = dashboardXaml.IndexOf(
            "x:Name=\"LightingTile\"",
            fansTile,
            StringComparison.Ordinal);
        Assert.Contains("Glyph=\"&#xEC4A;\"", dashboardXaml[performanceTile..fansTile], StringComparison.Ordinal);
        Assert.DoesNotContain("Glyph=\"&#xE7F4;\"", dashboardXaml[performanceTile..fansTile], StringComparison.Ordinal);
        Assert.Contains("Data=\"M8,6.5", dashboardXaml[fansTile..lightingTile], StringComparison.Ordinal);
        Assert.DoesNotContain("Glyph=\"&#xE895;\"", dashboardXaml[fansTile..lightingTile], StringComparison.Ordinal);
        Assert.Contains("x:Name=\"FansDetailsColumn\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("AvailableActiveFanModeOptions.Count > 1", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("UpdateSliderRows();", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("SliderSection.Visibility = row == 0", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("MaximumVisibleSliders", mainWindow, StringComparison.Ordinal);
        Assert.Contains("Choose up to two sliders", mainXaml, StringComparison.Ordinal);
        Assert.Contains("MaximumVisibleStatusItems", mainWindow, StringComparison.Ordinal);
        Assert.Contains("Choose up to three live readings", mainXaml, StringComparison.Ordinal);
        Assert.Contains("IsEnabled=\"{x:Bind IsEnabled, Mode=OneWay}\"", mainXaml, StringComparison.Ordinal);
        Assert.Contains("gpuClockOffsetCommits.Schedule(requested)", dashboardWindow, StringComparison.Ordinal);
        Assert.Equal(
            2,
            CountOccurrences(
                dashboardWindow,
                "GpuClockOffsetCommitPolicy.CanCommit("));
        Assert.Equal(
            2,
            CountOccurrences(
                mainWindow,
                "GpuClockOffsetCommitPolicy.CanCommit("));
        Assert.Contains("trayDashboardEditor.AvailableSliders", mainWindow, StringComparison.Ordinal);
        Assert.Contains("TrayDashboardSliderOptionTemplate", mainXaml, StringComparison.Ordinal);
        Assert.Contains("TrayDashboardInteractionPolicy.ResolveNextIndex(", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("x:Name=\"InitialFocusTarget\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("IsTabStop=\"True\"", dashboardXaml[dashboardXaml.IndexOf("x:Name=\"InitialFocusTarget\"", StringComparison.Ordinal)..], StringComparison.Ordinal);
        Assert.Contains("TabIndex=\"2147483647\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("MoveFocusOffInitialTile();", dashboardWindow, StringComparison.Ordinal);
        Assert.Contains("DispatcherQueuePriority.Low", dashboardWindow, StringComparison.Ordinal);
        Assert.DoesNotContain("Glyph=\"&#xE895;\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Equal(
            2,
            CountOccurrences(dashboardXaml, "Data=\"M8,6.5"));
        Assert.DoesNotContain("Glyph=\"&#xE9D0;\"", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("TrayDashboardBatteryPowerFlowLabel", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("TrayDashboardTemperatureLabel", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("TrayDashboardPowerSourceLabel", dashboardXaml, StringComparison.Ordinal);
        Assert.Contains("TrayDashboardFanSpeedLabel", dashboardXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("TrayDashboardFanModeLabel", dashboardXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("Customize", dashboardXaml, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("Preview", dashboardXaml, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("ControlGrid.Children.Remove", dashboardWindow, StringComparison.Ordinal);
        Assert.DoesNotContain("ControlGrid.Children.Add", dashboardWindow, StringComparison.Ordinal);
        Assert.DoesNotContain("x:Name=\"ExpandedControlContainer\"", dashboardXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("Content=\"More\"", dashboardXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("IsSizeEnabled", mainXaml, StringComparison.Ordinal);
        Assert.DoesNotContain("UpdateSizeAvailability", mainWindow, StringComparison.Ordinal);
        Assert.DoesNotContain("GetEffectiveExpandedControl", mainWindow, StringComparison.Ordinal);
        Assert.DoesNotContain("TrayDashboardControlSize", dashboardPreferences, StringComparison.Ordinal);
        Assert.DoesNotContain("ExpandedControl", dashboardPreferences, StringComparison.Ordinal);
        Assert.Contains("CurrentSchemaVersion = 2", dashboardPreferences, StringComparison.Ordinal);
        Assert.Contains("The first six controls remain visible.", mainXaml, StringComparison.Ordinal);
    }

    [Fact]
    public void DiagnosticDestinationUsesWindowOwnedWindowsAppSdkPicker()
    {
        string source = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "WinUiDiagnosticArchiveDestination.cs");
        Assert.Contains("Microsoft.Windows.Storage.Pickers", source, StringComparison.Ordinal);
        Assert.Contains("new FileSavePicker(windowId)", source, StringComparison.Ordinal);
        Assert.Contains(
            "Path.GetFileNameWithoutExtension(suggestedFileName)",
            source,
            StringComparison.Ordinal);
        Assert.Contains("SuggestedFileName = suggestedBaseName", source, StringComparison.Ordinal);
        Assert.Contains("DefaultFileExtension = \".zip\"", source, StringComparison.Ordinal);
        Assert.Contains(
            "DiagnosticArchivePicker_ZipArchives",
            source,
            StringComparison.Ordinal);
        Assert.Contains("ShowOverwritePrompt = true", source, StringComparison.Ordinal);
        Assert.Contains(
            "DiagnosticArchivePicker_Title",
            source,
            StringComparison.Ordinal);
        Assert.Contains("PickSaveFileAsync().AsTask(token)", source, StringComparison.Ordinal);
        Assert.Contains("return result?.Path", source, StringComparison.Ordinal);
        Assert.DoesNotContain("using Windows.Storage.Pickers", source, StringComparison.Ordinal);
        Assert.DoesNotContain("Microsoft.Win32", source, StringComparison.Ordinal);
        Assert.DoesNotContain("DispatcherQueue", source, StringComparison.Ordinal);
        Assert.DoesNotContain("FileStream", source, StringComparison.Ordinal);
        Assert.DoesNotContain("File.Write", source, StringComparison.Ordinal);
        Assert.DoesNotContain("File.Move", source, StringComparison.Ordinal);
        Assert.DoesNotContain("File.Delete", source, StringComparison.Ordinal);
        Assert.DoesNotContain("new ZipArchive(", source, StringComparison.Ordinal);
        Assert.DoesNotContain(".tmp", source, StringComparison.Ordinal);

        string window = ReadRepositoryFile("src", "OpenBlade.Tray", "MainWindow.xaml.cs");
        Assert.Contains(
            "IThxAudioAdapter thxAudioAdapter = CreateThxAudioAdapter(localizationSnapshotMode);",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "new ThxAudioDiagnosticProvider(thxAudioAdapter)",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "ThxViewModel = CreateThxAudioViewModel(thxAudioAdapter, localizationSnapshotMode);",
            window,
            StringComparison.Ordinal);
        Assert.Contains("return new ThxAudioViewModel(adapter, installStack: installer.RequestAsync,", window, StringComparison.Ordinal);
        Assert.Contains("canInstallStack: ThxAudioInstallLauncher.IsSupportedHost);", window, StringComparison.Ordinal);
        Assert.Contains("\"disconnected-preview\"", window, StringComparison.Ordinal);
        Assert.Contains("}, () => false, async token =>", window, StringComparison.Ordinal);
        Assert.Contains(
            "IServiceClient serviceClient = snapshotServiceClient ?? new ServiceClient();",
            window.Replace("\r\n", "\n", StringComparison.Ordinal),
            StringComparison.Ordinal);
        Assert.Contains("snapshotServiceClient is not null && !localizationSnapshotMode", window, StringComparison.Ordinal);
        Assert.Contains("snapshotServiceClient: serviceClient", window, StringComparison.Ordinal);
        Assert.Contains(
            "string uiVersion = ReadPresentedProductVersion(localizationSnapshotMode);",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "uiVersion: uiVersion",
            window,
            StringComparison.Ordinal);
    }

    [Fact]
    public void ThermalPolicyDisclosureIsAccessibleExplicitAndForcesVisibleLaunch()
    {
        string xaml = CanonicalLocalizedXaml.Read("MainWindow.xaml");
        string window = ReadRepositoryFile(
            "src",
            "OpenBlade.Tray",
            "MainWindow.xaml.cs");
        string app = ReadRepositoryFile("src", "OpenBlade.Tray", "App.xaml.cs");

        int disclosureStart = xaml.IndexOf(
            "x:Name=\"ThermalPolicyUpgradeDisclosureInfoBar\"",
            StringComparison.Ordinal);
        Assert.True(disclosureStart >= 0);
        string disclosure = xaml[disclosureStart..xaml.IndexOf(
            "</InfoBar>",
            disclosureStart,
            StringComparison.Ordinal)];
        Assert.Contains("IsClosable=\"False\"", disclosure, StringComparison.Ordinal);
        Assert.Contains(
            "AcknowledgeThermalPolicyUpgradeDisclosureCommand",
            disclosure,
            StringComparison.Ordinal);
        Assert.Contains("AutomationProperties.Name", disclosure, StringComparison.Ordinal);
        Assert.Contains("AutomationProperties.HelpText", disclosure, StringComparison.Ordinal);
        Assert.DoesNotContain("Click=", disclosure, StringComparison.Ordinal);

        Assert.Contains("x:Name=\"ThermalControlPolicySelector\"", xaml, StringComparison.Ordinal);
        Assert.Contains("DisplayMemberPath=\"Label\"", xaml[disclosureStart..], StringComparison.Ordinal);
        Assert.Contains("OnThermalControlPolicyChanged", xaml, StringComparison.Ordinal);
        Assert.Contains("ThermalConvergenceExplicitReapplyRequired", xaml, StringComparison.Ordinal);
        Assert.DoesNotContain("Background=\"#", xaml[disclosureStart..], StringComparison.Ordinal);
        Assert.Contains("ShowAndActivate();", window, StringComparison.Ordinal);
        Assert.Contains(
            "ShouldForceWindowVisibleForThermalDisclosure",
            window,
            StringComparison.Ordinal);
        Assert.Contains(
            "!window.ViewModel.ShouldForceWindowVisibleForThermalDisclosure",
            app,
            StringComparison.Ordinal);
    }

    private static string ProjectPath => GetProjectPath();

    private static string ReadRepositoryFile(params string[] segments) =>
        File.ReadAllText(RepositoryPath(segments));

    private static string RepositoryPath(params string[] segments) =>
        Path.GetFullPath(Path.Combine(
            Path.GetDirectoryName(ProjectPath)!,
            "..",
            "..",
            Path.Combine(segments)));

    private static string GetProjectPath([CallerFilePath] string testPath = "") =>
        Path.GetFullPath(Path.Combine(
            Path.GetDirectoryName(testPath)!,
            "..",
            "..",
            "src",
            "OpenBlade.Tray",
            "OpenBlade.Tray.csproj"));

    private static int CountOccurrences(string value, string token) =>
        value.Split(token, StringSplitOptions.None).Length - 1;

    private static string? Attribute(XElement element, string localName) =>
        element.Attributes()
            .SingleOrDefault(attribute => attribute.Name.LocalName == localName)
            ?.Value;

    private static XElement NamedElement(
        XDocument document,
        string elementName,
        string name) => Assert.Single(document.Descendants(), element =>
            element.Name.LocalName == elementName
            && Attribute(element, "Name") == name);

    private static XElement LocalizedElement(
        XDocument document,
        string elementName,
        string uid) => Assert.Single(document.Descendants(), element =>
            element.Name.LocalName == elementName
            && CanonicalLocalizedXaml.Identity(element) == uid);

    private static XElement KeyedElement(
        XDocument document,
        string elementName,
        string key) => Assert.Single(document.Descendants(), element =>
            element.Name.LocalName == elementName
            && Attribute(element, "Key") == key);
}
