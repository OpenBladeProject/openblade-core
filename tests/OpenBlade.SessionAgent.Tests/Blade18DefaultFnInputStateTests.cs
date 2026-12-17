using OpenBlade.SessionAgent;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

public sealed class Blade18DefaultFnInputStateTests
{
    [Theory]
    [InlineData("RZ09-0483", 0x19u, false, true)] // P
    [InlineData("RZ09-0483", 0x13u, false, true)] // R
    [InlineData("RZ09-0483", 0x14u, false, true)] // T
    [InlineData("RZ09-0483", 0x53u, true, true)]  // Delete
    [InlineData("RZ09-0287", 0x19u, false, false)]
    [InlineData("RZ09-0287", 0x13u, false, false)]
    [InlineData("RZ09-0287", 0x14u, false, false)]
    [InlineData("RZ09-0287", 0x53u, true, false)]
    [InlineData("RZ09-0287", 0x3Bu, false, true)] // F1
    [InlineData("RZ09-0287", 0x48u, true, true)]  // Up
    [InlineData("RZ09-0370", 0x53u, true, true)]
    [InlineData("RZ09-0529", 0x53u, true, false)]
    [InlineData("RZ09-0529", 0x19u, false, true)]
    [InlineData("RZ09-0581", 0x19u, false, true)]
    [InlineData("RZ09-0581", 0x13u, false, true)]
    [InlineData("RZ09-0581", 0x53u, true, false)]
    [InlineData("RZ09-0581", 0x48u, true, true)]
    [InlineData("RZ09-0581", 0x3Bu, false, false)] // Driver mode owns F1-F12
    [InlineData("RZ09-0581", 0x58u, false, false)]
    [InlineData("RZ09-0528", 0x14u, false, true)]
    [InlineData("RZ09-0528", 0x3Cu, false, false)]
    public void HookHandlesOnlyTheModelsOwnSynapseAssignments(
        string modelNumber,
        uint scanCode,
        bool extended,
        bool assigned)
    {
        Assert.Equal(
            assigned,
            Blade18DefaultFnInputState.ProfileAssigns(
                SynapseDefaultFnLayerCatalog.Find(modelNumber),
                scanCode,
                extended));
    }

    [Fact]
    public void HookHandlesNothingWithoutAProfile()
    {
        Assert.False(Blade18DefaultFnInputState.ProfileAssigns(null, 0x3B, false));
        Assert.False(Blade18DefaultFnInputState.ProfileAssigns(
            SynapseDefaultFnLayerCatalog.Find("RZ09-9999"), 0x19, false));
    }

    [Fact]
    public void FreshPassThroughIsTakenOncePerPhysicalPress()
    {
        var state = new Blade18DefaultFnInputState();
        // Fn held but not admitted for suppression: the key goes through.
        Assert.False(state.Process(0x19, false, true, false, functionHeld: true, admitted: false, out _));
        Assert.True(state.TryTakeFreshPassThrough(0x19, false, out Blade18DefaultFnAction action));
        Assert.Equal(Blade18DefaultFnAction.Performance, action);
        Assert.False(state.TryTakeFreshPassThrough(0x19, false, out _));
        // A held repeat is not a fresh press.
        Assert.False(state.Process(0x19, false, true, true, functionHeld: true, admitted: false, out _));
        Assert.False(state.TryTakeFreshPassThrough(0x19, false, out _));
        Assert.False(state.Process(0x19, false, false, false, functionHeld: true, admitted: false, out _));
        Assert.False(state.TryTakeFreshPassThrough(0x19, false, out _));
    }

    [Fact]
    public void SuppressedAndAlreadyHeldPressesAreNeverFreshPassThrough()
    {
        var state = new Blade18DefaultFnInputState();
        Assert.True(state.Process(0x13, false, true, false, functionHeld: true, admitted: true, out _));
        Assert.False(state.TryTakeFreshPassThrough(0x13, false, out _));
        // A key first seen while already held keeps its unknown start.
        Assert.False(state.Process(0x14, false, true, true, functionHeld: true, admitted: false, out _));
        Assert.False(state.TryTakeFreshPassThrough(0x14, false, out _));
        // Topology loss before the Raw Input packet keeps the press passing through.
        Assert.False(state.Process(0x19, false, true, false, functionHeld: true, admitted: false, out _));
        state.PassThroughAllPresses();
        Assert.True(state.TryTakeFreshPassThrough(0x19, false, out _));
        // A press the hook saw without Fn stays a plain key even if Fn's
        // report arrives before its Raw Input packet.
        Assert.False(state.Process(0x13, false, false, false, functionHeld: true, admitted: true, out _));
        Assert.False(state.Process(0x13, false, true, false, functionHeld: false, admitted: false, out _));
        Assert.False(state.TryTakeFreshPassThrough(0x13, false, out _));
    }

    public static TheoryData<uint, bool, int> Mappings => new()
    {
        { 0x19, false, (int)Blade18DefaultFnAction.Performance },
        { 0x13, false, (int)Blade18DefaultFnAction.RefreshRate },
        { 0x14, false, (int)Blade18DefaultFnAction.Touchpad },
        { 0x3B, false, (int)Blade18DefaultFnAction.VolumeMute },
        { 0x3C, false, (int)Blade18DefaultFnAction.VolumeDown },
        { 0x3D, false, (int)Blade18DefaultFnAction.VolumeUp },
        { 0x3E, false, (int)Blade18DefaultFnAction.Project },
        { 0x3F, false, (int)Blade18DefaultFnAction.PreviousTrack },
        { 0x40, false, (int)Blade18DefaultFnAction.PlayPause },
        { 0x41, false, (int)Blade18DefaultFnAction.NextTrack },
        { 0x42, false, (int)Blade18DefaultFnAction.DisplayBrightnessDown },
        { 0x43, false, (int)Blade18DefaultFnAction.DisplayBrightnessUp },
        { 0x44, false, (int)Blade18DefaultFnAction.KeyboardBrightnessDown },
        { 0x57, false, (int)Blade18DefaultFnAction.KeyboardBrightnessUp },
        { 0x58, false, (int)Blade18DefaultFnAction.PrintScreen },
        { 0x48, true, (int)Blade18DefaultFnAction.PageUp },
        { 0x4B, true, (int)Blade18DefaultFnAction.Home },
        { 0x50, true, (int)Blade18DefaultFnAction.PageDown },
        { 0x4D, true, (int)Blade18DefaultFnAction.End },
        { 0x53, true, (int)Blade18DefaultFnAction.Insert },
    };

    [Theory]
    [MemberData(nameof(Mappings))]
    public void MapsExactDefaultLayerAndConsumesThroughRelease(
        uint scanCode,
        bool extended,
        int expectedValue)
    {
        var state = new Blade18DefaultFnInputState();

        Assert.True(Process(
            state,
            scanCode,
            extended,
            keyDown: true,
            keyWasAlreadyDown: false,
            functionHeld: true,
            admitted: true,
            out Blade18DefaultFnInputEvent? down));
        Assert.Equal(
            new Blade18DefaultFnInputEvent(
                scanCode,
                (Blade18DefaultFnAction)expectedValue,
                FunctionRowInputPhase.Down),
            down);

        Assert.True(Process(
            state,
            scanCode,
            extended,
            keyDown: false,
            keyWasAlreadyDown: false,
            functionHeld: false,
            admitted: false,
            out Blade18DefaultFnInputEvent? up));
        Assert.Equal(
            new Blade18DefaultFnInputEvent(
                scanCode,
                (Blade18DefaultFnAction)expectedValue,
                FunctionRowInputPhase.Up),
            up);
    }

    [Theory]
    [MemberData(nameof(Mappings))]
    public void ExactExtendedIdentityIsRequired(
        uint scanCode,
        bool extended,
        int _)
    {
        var state = new Blade18DefaultFnInputState();

        Assert.False(Process(
            state,
            scanCode,
            !extended,
            keyDown: true,
            keyWasAlreadyDown: false,
            functionHeld: true,
            admitted: true,
            out Blade18DefaultFnInputEvent? inputEvent));
        Assert.Null(inputEvent);
    }

    [Fact]
    public void FunctionPressedAfterHeldKeyDoesNotActivateShortcut()
    {
        var state = new Blade18DefaultFnInputState();

        Assert.False(ProcessDown(state, 0x19, functionHeld: false, out _));
        Assert.False(Process(
            state,
            0x19,
            extended: false,
            keyDown: true,
            keyWasAlreadyDown: true,
            functionHeld: true,
            admitted: true,
            out Blade18DefaultFnInputEvent? repeat));
        Assert.Null(repeat);
        Assert.False(ProcessUp(state, 0x19, out Blade18DefaultFnInputEvent? up));
        Assert.Null(up);
    }

    [Fact]
    public void UnknownHeldFirstEdgeIsLatchedAsPassThrough()
    {
        var state = new Blade18DefaultFnInputState();

        Assert.False(Process(
            state,
            0x13,
            extended: false,
            keyDown: true,
            keyWasAlreadyDown: true,
            functionHeld: true,
            admitted: true,
            out Blade18DefaultFnInputEvent? inputEvent));
        Assert.Null(inputEvent);
        Assert.False(ProcessUp(state, 0x13, out _));
    }

    [Fact]
    public void AdmissionDecisionIsLatchedUntilRelease()
    {
        var state = new Blade18DefaultFnInputState();

        Assert.False(Process(
            state,
            0x14,
            extended: false,
            keyDown: true,
            keyWasAlreadyDown: false,
            functionHeld: true,
            admitted: false,
            out _));
        Assert.False(Process(
            state,
            0x14,
            extended: false,
            keyDown: true,
            keyWasAlreadyDown: true,
            functionHeld: true,
            admitted: true,
            out _));
        Assert.False(ProcessUp(state, 0x14, out _));
    }

    [Theory]
    [InlineData(0x3C, false)]
    [InlineData(0x42, false)]
    [InlineData(0x48, true)]
    [InlineData(0x53, true)]
    public void RepeatableActionsPublishRepeat(uint scanCode, bool extended)
    {
        var state = new Blade18DefaultFnInputState();
        Assert.True(ProcessDown(state, scanCode, extended, true, out Blade18DefaultFnInputEvent? down));

        Assert.True(Process(
            state,
            scanCode,
            extended,
            keyDown: true,
            keyWasAlreadyDown: true,
            functionHeld: false,
            admitted: false,
            out Blade18DefaultFnInputEvent? repeat));

        Assert.Equal(down?.Action, repeat?.Action);
        Assert.Equal(FunctionRowInputPhase.Repeat, repeat?.Phase);
    }

    [Theory]
    [InlineData(0x19)]
    [InlineData(0x13)]
    [InlineData(0x14)]
    [InlineData(0x3B)]
    [InlineData(0x3E)]
    [InlineData(0x3F)]
    [InlineData(0x40)]
    [InlineData(0x41)]
    [InlineData(0x58)]
    public void OneShotActionsConsumeRepeatWithoutPublishing(uint scanCode)
    {
        var state = new Blade18DefaultFnInputState();
        Assert.True(ProcessDown(state, scanCode, functionHeld: true, out _));

        Assert.True(Process(
            state,
            scanCode,
            extended: false,
            keyDown: true,
            keyWasAlreadyDown: true,
            functionHeld: true,
            admitted: true,
            out Blade18DefaultFnInputEvent? repeat));
        Assert.Null(repeat);
    }

    [Fact]
    public void CancelKeepsConsumedPressSuppressedUntilReleaseWithoutEvents()
    {
        var state = new Blade18DefaultFnInputState();
        Assert.True(ProcessDown(state, 0x13, functionHeld: true, out _));

        state.Cancel();

        Assert.True(Process(
            state,
            0x13,
            extended: false,
            keyDown: true,
            keyWasAlreadyDown: true,
            functionHeld: true,
            admitted: true,
            out Blade18DefaultFnInputEvent? repeat));
        Assert.Null(repeat);
        Assert.True(ProcessUp(state, 0x13, out Blade18DefaultFnInputEvent? up));
        Assert.Null(up);
    }

    [Fact]
    public void CancelPreservesPassThroughLatch()
    {
        var state = new Blade18DefaultFnInputState();
        Assert.False(ProcessDown(state, 0x19, functionHeld: false, out _));

        state.Cancel();

        Assert.False(Process(
            state,
            0x19,
            extended: false,
            keyDown: true,
            keyWasAlreadyDown: true,
            functionHeld: true,
            admitted: true,
            out _));
        Assert.False(ProcessUp(state, 0x19, out _));
    }

    [Fact]
    public void FreshPhysicalDownReplacesStaleDecision()
    {
        var state = new Blade18DefaultFnInputState();
        Assert.False(ProcessDown(state, 0x19, functionHeld: false, out _));

        Assert.True(ProcessDown(
            state,
            0x19,
            functionHeld: true,
            out Blade18DefaultFnInputEvent? down));
        Assert.Equal(Blade18DefaultFnAction.Performance, down?.Action);
        Assert.Equal(FunctionRowInputPhase.Down, down?.Phase);
    }

    // Windows never sets the async key-down bit for a key a low-level hook
    // swallowed, so the hook sees a consumed press's repeats as fresh downs.
    [Theory]
    [InlineData(0x3B, false, null)]
    [InlineData(0x19, false, null)]
    [InlineData(0x3D, false, FunctionRowInputPhase.Repeat)]
    [InlineData(0x48, true, FunctionRowInputPhase.Repeat)]
    public void SwallowedRepeatsWithoutTheHeldBitStayOnePress(
        uint scanCode,
        bool extended,
        FunctionRowInputPhase? repeatPhase)
    {
        var state = new Blade18DefaultFnInputState();
        Assert.True(ProcessDown(state, scanCode, extended, true, out Blade18DefaultFnInputEvent? down));
        Assert.Equal(FunctionRowInputPhase.Down, down?.Phase);

        for (int repeat = 0; repeat < 3; repeat++)
        {
            Assert.True(Process(
                state,
                scanCode,
                extended,
                keyDown: true,
                keyWasAlreadyDown: false,
                functionHeld: true,
                admitted: true,
                out Blade18DefaultFnInputEvent? repeated));
            Assert.Equal(repeatPhase, repeated?.Phase);
        }

        Assert.True(Process(
            state,
            scanCode,
            extended,
            keyDown: false,
            keyWasAlreadyDown: false,
            functionHeld: true,
            admitted: true,
            out Blade18DefaultFnInputEvent? up));
        Assert.Equal(down?.Action, up?.Action);
        Assert.Equal(FunctionRowInputPhase.Up, up?.Phase);
    }

    [Fact]
    public void SwallowedPressStaysSwallowedAfterFnReleaseAndActsOnRelease()
    {
        var state = new Blade18DefaultFnInputState();
        Assert.True(ProcessDown(state, 0x19, functionHeld: true, out _));

        Assert.True(Process(
            state,
            0x19,
            extended: false,
            keyDown: true,
            keyWasAlreadyDown: false,
            functionHeld: false,
            admitted: true,
            out Blade18DefaultFnInputEvent? repeat));
        Assert.Null(repeat);
        Assert.True(ProcessUp(state, 0x19, out Blade18DefaultFnInputEvent? up));
        Assert.Equal(
            new Blade18DefaultFnInputEvent(0x19, Blade18DefaultFnAction.Performance, FunctionRowInputPhase.Up),
            up);
    }

    [Fact]
    public void CanceledSwallowedPressDoesNotActAgainOnItsRepeat()
    {
        var state = new Blade18DefaultFnInputState();
        Assert.True(ProcessDown(state, 0x3B, functionHeld: true, out _));

        state.Cancel();

        Assert.True(Process(
            state,
            0x3B,
            extended: false,
            keyDown: true,
            keyWasAlreadyDown: false,
            functionHeld: true,
            admitted: true,
            out Blade18DefaultFnInputEvent? repeat));
        Assert.Null(repeat);
        Assert.True(ProcessUp(state, 0x3B, out Blade18DefaultFnInputEvent? up));
        Assert.Null(up);
    }

    [Fact]
    public void UnknownScanCodePassesThroughWithoutLatch()
    {
        var state = new Blade18DefaultFnInputState();

        Assert.False(ProcessDown(state, 0x20, functionHeld: true, out _));
        Assert.False(ProcessUp(state, 0x20, out _));
    }

    [Fact]
    public void MissedMappedDownLatchesPassThroughUntilRelease()
    {
        var state = new Blade18DefaultFnInputState();

        Assert.True(state.ReconcilePassedThroughEdge(
            0x19,
            extended: false,
            keyDown: true,
            allowUntrackedEdge: true,
            out Blade18DefaultFnInputEvent? recovery));
        Assert.Null(recovery);
        Assert.False(Process(
            state,
            0x19,
            extended: false,
            keyDown: true,
            keyWasAlreadyDown: true,
            functionHeld: true,
            admitted: true,
            out _));
        Assert.False(ProcessUp(state, 0x19, out _));
    }

    [Fact]
    public void MissedReleaseClosesConsumedPress()
    {
        var state = new Blade18DefaultFnInputState();
        Assert.True(ProcessDown(state, 0x42, functionHeld: true, out _));

        Assert.True(state.ReconcilePassedThroughEdge(
            0x42,
            extended: false,
            keyDown: false,
            allowUntrackedEdge: true,
            out Blade18DefaultFnInputEvent? release));
        Assert.Equal(
            new Blade18DefaultFnInputEvent(
                0x42,
                Blade18DefaultFnAction.DisplayBrightnessDown,
                FunctionRowInputPhase.Up),
            release);
        Assert.False(ProcessUp(state, 0x42, out _));
    }

    [Fact]
    public void ForeignPressCancellationKeepsSuppressionWithoutAction()
    {
        var state = new Blade18DefaultFnInputState();
        Assert.True(ProcessDown(state, 0x13, functionHeld: true, out _));

        state.CancelPress(0x13, extended: false);

        Assert.True(Process(
            state,
            0x13,
            extended: false,
            keyDown: true,
            keyWasAlreadyDown: true,
            functionHeld: true,
            admitted: true,
            out Blade18DefaultFnInputEvent? repeat));
        Assert.Null(repeat);
        Assert.True(ProcessUp(state, 0x13, out Blade18DefaultFnInputEvent? up));
        Assert.Null(up);
    }

    [Fact]
    public void UnmappedEdgeDoesNotRequestHookRecovery()
    {
        var state = new Blade18DefaultFnInputState();

        Assert.False(state.ReconcilePassedThroughEdge(
            0x20,
            extended: false,
            keyDown: true,
            allowUntrackedEdge: true,
            out Blade18DefaultFnInputEvent? inputEvent));
        Assert.Null(inputEvent);
    }

    private static bool ProcessDown(
        Blade18DefaultFnInputState state,
        uint scanCode,
        bool functionHeld,
        out Blade18DefaultFnInputEvent? inputEvent) => ProcessDown(
            state,
            scanCode,
            extended: false,
            functionHeld,
            out inputEvent);

    private static bool ProcessDown(
        Blade18DefaultFnInputState state,
        uint scanCode,
        bool extended,
        bool functionHeld,
        out Blade18DefaultFnInputEvent? inputEvent) => Process(
            state,
            scanCode,
            extended,
            keyDown: true,
            keyWasAlreadyDown: false,
            functionHeld,
            admitted: true,
            out inputEvent);

    private static bool ProcessUp(
        Blade18DefaultFnInputState state,
        uint scanCode,
        out Blade18DefaultFnInputEvent? inputEvent) => Process(
            state,
            scanCode,
            extended: false,
            keyDown: false,
            keyWasAlreadyDown: false,
            functionHeld: false,
            admitted: false,
            out inputEvent);

    private static bool Process(
        Blade18DefaultFnInputState state,
        uint scanCode,
        bool extended,
        bool keyDown,
        bool keyWasAlreadyDown,
        bool functionHeld,
        bool admitted,
        out Blade18DefaultFnInputEvent? inputEvent) => state.Process(
            scanCode,
            extended,
            keyDown,
            keyWasAlreadyDown,
            functionHeld,
            admitted,
            out inputEvent);
}
