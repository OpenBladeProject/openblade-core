using System.Xml.Linq;

namespace OpenBlade.Tray.Tests;

public sealed class ControlsOffNoticeXamlTests
{
    private const string Shown = "{x:Bind ViewModel.HasControlsOffMessage, Mode=OneWay}";
    private const string Text = "{x:Bind ViewModel.ControlsOffMessage, Mode=OneWay}";

    [Theory]
    [InlineData("ProfilesPage")]
    [InlineData("ApplicationProfileEditorPage")]
    [InlineData("LaptopPage")]
    public void PageShowsTheSharedNotice(string page)
    {
        XElement notice = Assert.Single(
            Named(CanonicalLocalizedXaml.Load("MainWindow.xaml"), page).Descendants(),
            element => Attribute(element, "ContentTemplate") == "{StaticResource ControlsOffNoticeTemplate}");
        Assert.Equal("ContentControl", notice.Name.LocalName);
        Assert.Equal("{x:Bind ViewModel}", Attribute(notice, "Content"));
    }

    [Fact]
    public void SharedNoticeStaysOpenWithTheReason()
    {
        XElement template = Assert.Single(
            CanonicalLocalizedXaml.Load("MainWindow.xaml").Descendants(),
            element => element.Name.LocalName == "DataTemplate"
                && Attribute(element, "Key") == "ControlsOffNoticeTemplate");
        XElement notice = Assert.Single(template.Elements());
        AssertNotice(
            notice,
            Shown.Replace("ViewModel.", string.Empty, StringComparison.Ordinal),
            Text.Replace("ViewModel.", string.Empty, StringComparison.Ordinal));
    }

    // Windows applies the other display settings, so the notice belongs to the local-dimming row.
    [Fact]
    public void DisplayPageShowsTheNoticeOnlyWithLocalDimming()
    {
        XElement notice = Named(CanonicalLocalizedXaml.Load("MainWindow.xaml"), "LocalDimmingControlsOffInfoBar");
        AssertNotice(notice, Shown, Text);
        Assert.Equal(
            "{x:Bind ViewModel.ShowLocalDimmingClear, Mode=OneWay}",
            Attribute(notice.Parent!, "Visibility"));
        Assert.Contains(notice.Ancestors(), element => Attribute(element, "Name") == "DisplayPage");
    }

    [Fact]
    public void QuickControlsShowTheNoticeOnEveryPage()
    {
        XElement notice = Named(CanonicalLocalizedXaml.Load("TrayDashboardWindow.xaml"), "QuickControlsOffInfoBar");
        AssertNotice(notice, Shown, Text);
        // The first row lies above both the dashboard and the detail pages.
        Assert.Null(Attribute(notice.Parent!, "Grid.Row"));
        Assert.Contains(notice.Parent!.Elements(), element =>
            Attribute(element, "Name") == "QuickControlsOperationErrorInfoBar");
    }

    // Check the fans first, then apply the settings. The two buttons exist once, inside
    // the Dashboard's own notice.
    [Fact]
    public void DashboardNoticeHoldsTheTwoActionsAfterDataWasSetAside()
    {
        XDocument document = CanonicalLocalizedXaml.Load("MainWindow.xaml");
        XElement actions = Named(document, "SetAsideActions");
        AssertNotice(
            actions.Parent!,
            "{x:Bind ViewModel.HasHardwareControlUnavailableMessage, Mode=OneWay}",
            "{x:Bind ViewModel.HardwareControlUnavailableMessage, Mode=OneWay}");
        Assert.Equal("{x:Bind ViewModel.ShowSetAsideActions, Mode=OneWay}", Attribute(actions, "Visibility"));

        XElement[] buttons = [.. actions.Descendants().Where(element => element.Name.LocalName == "Button")];
        Assert.Equal(
            ["{x:Bind ViewModel.SetAsideFansToAutomaticCommand}", "{x:Bind ViewModel.ApplySettingsAfterSetAsideCommand}"],
            buttons.Select(button => Attribute(button, "Command")));
        Assert.All(buttons, button => Assert.Equal("{StaticResource AppCommandButtonStyle}", Attribute(button, "Style")));
        Assert.Equal("{x:Bind ViewModel.ShowSetAsideFansAction, Mode=OneWay}", Attribute(buttons[0].Parent!, "Visibility"));
        // Each button has the progress ring of its own action beside it.
        Assert.Equal(
            ["{x:Bind ViewModel.IsSetAsideFansActionInProgress, Mode=OneWay}", "{x:Bind ViewModel.IsSetAsideApplyInProgress, Mode=OneWay}"],
            buttons.Select(button => Attribute(Assert.Single(button.Parent!.Elements(), element => element.Name.LocalName == "ProgressRing"), "IsActive")));
        Assert.Equal(2, new[] { "MainWindow.xaml", "TrayDashboardWindow.xaml" }.Sum(file => CanonicalLocalizedXaml.Load(file)
            .Descendants().Count(element => Attribute(element, "Command")?.Contains("SetAside", StringComparison.Ordinal) == true)));

        XElement[] texts = [.. actions.Descendants().Where(element => element.Name.LocalName == "TextBlock")];
        Assert.Equal(
            [
                "{x:Bind ViewModel.SetAsideFansText, Mode=OneWay}",
                "Select Apply my settings to use your saved settings on this laptop, including:",
                "{x:Bind ViewModel.SetAsideSettingsText, Mode=OneWay}",
                "{x:Bind ViewModel.SetAsideHyperBoostText}",
            ],
            texts.Select(text => Attribute(text, "Text")));
        Assert.All(texts, text =>
        {
            Assert.Equal("{StaticResource AppBodyTextStyle}", Attribute(text, "Style"));
            Assert.Equal("Wrap", Attribute(text, "TextWrapping"));
        });
        Assert.Equal("{x:Bind ViewModel.ShowSetAsideHyperBoost, Mode=OneWay}", Attribute(texts[^1], "Visibility"));
        // The heading ends with "including:", so it does not stand without the list.
        Assert.All(texts[1..3], text => Assert.Equal("{x:Bind ViewModel.ShowSetAsideSettings, Mode=OneWay}", Attribute(text, "Visibility")));
    }

    private static void AssertNotice(XElement notice, string shown, string text)
    {
        Assert.Equal("InfoBar", notice.Name.LocalName);
        Assert.Equal(shown, Attribute(notice, "IsOpen"));
        Assert.Equal(shown, Attribute(notice, "Visibility"));
        Assert.Equal(text, Attribute(notice, "Message"));
        Assert.Equal("Warning", Attribute(notice, "Severity"));
        Assert.Equal("False", Attribute(notice, "IsClosable"));
    }

    private static XElement Named(XDocument document, string name) =>
        Assert.Single(document.Descendants(), element => Attribute(element, "Name") == name);

    private static string? Attribute(XElement element, string name) =>
        element.Attributes().FirstOrDefault(attribute => attribute.Name.LocalName == name)?.Value;
}
