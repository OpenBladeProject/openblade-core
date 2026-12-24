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
