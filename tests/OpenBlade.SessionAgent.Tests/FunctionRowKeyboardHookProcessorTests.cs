using OpenBlade.Contracts;
using OpenBlade.SessionAgent;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

public sealed class FunctionRowKeyboardHookProcessorTests
{
    [Fact]
    public void PublishesReleaseWhenRecoveredKeyUpMustPassThrough()
    {
        var state = new RazerBladeFunctionRowInputState();
        var published = new List<FunctionRowInputEvent>();

        Assert.True(Process(state, keyDown: true, published.Add));
        Assert.True(state.ReconcilePassedThroughEdge(
            0x43,
            keyDown: true,
            out FunctionRowInputEvent? recoveryEvent));
        Assert.Null(recoveryEvent);

        Assert.False(Process(state, keyDown: false, published.Add));
        Assert.Equal(
            [
                new FunctionRowInputEvent(
                    0x43,
                    FunctionRowAction.DisplayBrightnessUp,
                    FunctionRowInputPhase.Down),
                new FunctionRowInputEvent(
                    0x43,
                    FunctionRowAction.DisplayBrightnessUp,
                    FunctionRowInputPhase.Up),
            ],
            published);
    }

    [Fact]
    public void PassThroughDoesNotPublishFunctionRowInput()
    {
        var state = new RazerBladeFunctionRowInputState();
        var published = new List<FunctionRowInputEvent>();

        bool suppress = FunctionRowKeyboardHookProcessor.Process(
            state,
            RazerBladeInputDeviceKind.Rz09_0581,
            scanCode: 0x43,
            keyDown: true,
            keyWasAlreadyDown: false,
            functionKeyPressed: false,
            FunctionKeyPrimaryMode.MultimediaKeys,
            driverModeActive: false,
            published.Add);

        Assert.False(suppress);
        Assert.Empty(published);
    }

    [Fact]
    public void NewPhysicalDownClearsStalePassThroughLatch()
    {
        var state = new RazerBladeFunctionRowInputState();
        var published = new List<FunctionRowInputEvent>();

        Assert.False(FunctionRowKeyboardHookProcessor.Process(
            state,
            RazerBladeInputDeviceKind.Rz09_0581,
            scanCode: 0x43,
            keyDown: true,
            keyWasAlreadyDown: false,
            functionKeyPressed: false,
            FunctionKeyPrimaryMode.MultimediaKeys,
            driverModeActive: false,
            published.Add));

        Assert.True(Process(
            state,
            keyDown: true,
            published.Add,
            keyWasAlreadyDown: false));
        Assert.Single(published);
        Assert.Equal(FunctionRowInputPhase.Down, published[0].Phase);
    }

    [Fact]
    public void HeldRepeatPreservesExistingSuppression()
    {
        var state = new RazerBladeFunctionRowInputState();
        var published = new List<FunctionRowInputEvent>();

        Assert.True(Process(state, keyDown: true, published.Add));
        Assert.True(Process(
            state,
            keyDown: true,
            published.Add,
            keyWasAlreadyDown: true));

        Assert.Equal(
            [FunctionRowInputPhase.Down, FunctionRowInputPhase.Repeat],
            published.Select(inputEvent => inputEvent.Phase));
    }

    [Fact]
    public void SwallowedRepeatWithoutTheHeldBitStaysOnePress()
    {
        // Windows never sets the async key-down bit for a key a low-level hook
        // swallowed, so its repeats arrive looking like fresh downs.
        var state = new RazerBladeFunctionRowInputState();
        var published = new List<FunctionRowInputEvent>();

        Assert.True(Process(state, keyDown: true, published.Add));
        Assert.True(Process(
            state,
            keyDown: true,
            published.Add,
            keyWasAlreadyDown: false));
        Assert.True(Process(state, keyDown: false, published.Add));
        Assert.True(Process(state, keyDown: true, published.Add));

        Assert.Equal(
            [
                FunctionRowInputPhase.Down,
                FunctionRowInputPhase.Repeat,
                FunctionRowInputPhase.Up,
                FunctionRowInputPhase.Down,
            ],
            published.Select(inputEvent => inputEvent.Phase));
    }

    [Fact]
    public void HeldOneShotKeyActsOnceWithoutTheHeldBit()
    {
        var state = new RazerBladeFunctionRowInputState();
        var published = new List<FunctionRowInputEvent>();

        for (int edge = 0; edge < 4; edge++)
        {
            Assert.True(ProcessMute(keyDown: true));
        }
        Assert.True(ProcessMute(keyDown: false));

        Assert.Equal(
            [
                new FunctionRowInputEvent(0x3B, FunctionRowAction.VolumeMute, FunctionRowInputPhase.Down),
                new FunctionRowInputEvent(0x3B, FunctionRowAction.VolumeMute, FunctionRowInputPhase.Up),
            ],
            published);

        bool ProcessMute(bool keyDown) => FunctionRowKeyboardHookProcessor.Process(
            state,
            RazerBladeInputDeviceKind.Rz09_0581,
            scanCode: 0x3B,
            keyDown,
            keyWasAlreadyDown: false,
            functionKeyPressed: false,
            FunctionKeyPrimaryMode.MultimediaKeys,
            driverModeActive: true,
            published.Add);
    }

    private static bool Process(
        RazerBladeFunctionRowInputState state,
        bool keyDown,
        Action<FunctionRowInputEvent> publish,
        bool keyWasAlreadyDown = false) =>
        FunctionRowKeyboardHookProcessor.Process(
            state,
            RazerBladeInputDeviceKind.Rz09_0581,
            scanCode: 0x43,
            keyDown,
            keyWasAlreadyDown,
            functionKeyPressed: false,
            FunctionKeyPrimaryMode.MultimediaKeys,
            driverModeActive: true,
            publish);
}
