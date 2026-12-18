using OpenBlade.SessionAgent;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

public sealed class Blade18FnHookConfirmationTests
{
    [Fact]
    public void KnownShortcutConfirmationEmitsClosedDiagnosticAndRoutes()
    {
        (Blade18DefaultFnAction Action, Blade18FnShortcut Shortcut)[] expected =
        [
            (Blade18DefaultFnAction.Performance, Blade18FnShortcut.Performance),
            (Blade18DefaultFnAction.RefreshRate, Blade18FnShortcut.RefreshRate),
            (Blade18DefaultFnAction.Touchpad, Blade18FnShortcut.Touchpad),
        ];
        foreach ((Blade18DefaultFnAction action, Blade18FnShortcut shortcut) in expected)
        {
            var diagnostics = new List<Blade18FnDiagnostic>();
            var routed = new List<(Blade18DefaultFnInputEvent Input, bool Extended)>();
            var input = new Blade18DefaultFnInputEvent(
                0x19,
                action,
                FunctionRowInputPhase.Up);

            WindowsReactiveKeyboardSource.EmitAndRouteConfirmedBlade18Shortcut(
                input,
                extended: true,
                diagnostics.Add,
                (item, extended) => routed.Add((item, extended)));

            Assert.Equal(
                new Blade18FnDiagnostic(
                    Blade18FnDiagnosticStage.HookConfirmed,
                    shortcut,
                    FunctionRowInputPhase.Up),
                Assert.Single(diagnostics));
            Assert.Equal((input, true), Assert.Single(routed));
        }
    }

    [Fact]
    public void UnsupportedShortcutDoesNotEmitButStillRoutes()
    {
        var diagnostics = new List<Blade18FnDiagnostic>();
        var routed = new List<Blade18DefaultFnInputEvent>();
        var input = new Blade18DefaultFnInputEvent(
            0x20,
            Blade18DefaultFnAction.VolumeMute,
            FunctionRowInputPhase.Down);

        WindowsReactiveKeyboardSource.EmitAndRouteConfirmedBlade18Shortcut(
            input,
            extended: false,
            diagnostics.Add,
            (item, _) => routed.Add(item));

        Assert.Empty(diagnostics);
        Assert.Equal(input, Assert.Single(routed));
    }

    [Fact]
    public void ThrowingDiagnosticSinkDoesNotPreventConfirmedRoute()
    {
        var routed = new List<Blade18DefaultFnInputEvent>();
        var input = new Blade18DefaultFnInputEvent(
            0x19,
            Blade18DefaultFnAction.Performance,
            FunctionRowInputPhase.Down);

        WindowsReactiveKeyboardSource.EmitAndRouteConfirmedBlade18Shortcut(
            input,
            extended: false,
            _ => throw new InvalidOperationException("private"),
            (item, _) => routed.Add(item));

        Assert.Equal(input, Assert.Single(routed));
    }
}
