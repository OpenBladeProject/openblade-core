using OpenBlade.SessionAgent;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

public sealed class PassThroughFnShortcutTests
{
    private static SynapseFnLayerDevice Laptop(string model) =>
        new(SynapseDefaultFnLayerCatalog.Find(model), ProfiledKeyboard: true);

    [Theory]
    [InlineData("RZ09-0483", (int)Blade18DefaultFnAction.Performance, Blade18FnShortcut.Performance)]
    [InlineData("RZ09-0581", (int)Blade18DefaultFnAction.Performance, Blade18FnShortcut.Performance)]
    [InlineData("RZ09-0528", (int)Blade18DefaultFnAction.RefreshRate, Blade18FnShortcut.RefreshRate)]
    [InlineData("RZ09-0484", (int)Blade18DefaultFnAction.Touchpad, Blade18FnShortcut.Touchpad)]
    public void ConfirmedLaptopPressStillActs(
        string model, int action, Blade18FnShortcut expected)
    {
        Assert.True(WindowsReactiveKeyboardSource.TryCreatePassThroughFnShortcut(
            (Blade18DefaultFnAction)action, Laptop(model), admitted: true, functionHeld: true, out Blade18FnShortcut shortcut));
        Assert.Equal(expected, shortcut);
    }

    [Fact]
    public void OtherKeysAndUnadmittedPressesNeverAct()
    {
        SynapseFnLayerDevice laptop = Laptop("RZ09-0483");
        // F-row, navigation and Insert would produce both the key and the action.
        Assert.False(WindowsReactiveKeyboardSource.TryCreatePassThroughFnShortcut(
            Blade18DefaultFnAction.VolumeUp, laptop, true, true, out _));
        Assert.False(WindowsReactiveKeyboardSource.TryCreatePassThroughFnShortcut(
            Blade18DefaultFnAction.PageUp, laptop, true, true, out _));
        Assert.False(WindowsReactiveKeyboardSource.TryCreatePassThroughFnShortcut(
            Blade18DefaultFnAction.Insert, laptop, true, true, out _));
        Assert.False(WindowsReactiveKeyboardSource.TryCreatePassThroughFnShortcut(
            Blade18DefaultFnAction.Performance, laptop, admitted: false, functionHeld: true, out _));
        Assert.False(WindowsReactiveKeyboardSource.TryCreatePassThroughFnShortcut(
            Blade18DefaultFnAction.Performance, laptop, admitted: true, functionHeld: false, out _));
        // A packet from another keyboard has no verified profile.
        Assert.False(WindowsReactiveKeyboardSource.TryCreatePassThroughFnShortcut(
            Blade18DefaultFnAction.Performance, SynapseFnLayerDevice.None, true, true, out _));
        // A model without the Synapse assignment keeps the key only.
        Assert.False(WindowsReactiveKeyboardSource.TryCreatePassThroughFnShortcut(
            Blade18DefaultFnAction.Performance, Laptop("RZ09-0287"), true, true, out _));
    }
}
