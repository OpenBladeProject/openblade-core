using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

public sealed class SynapseFnLayerInputStateTests
{
    private static readonly SynapseFnLayerDevice Blade18 =
        new(SynapseDefaultFnLayerCatalog.Find("RZ09-0484"));
    private static readonly SynapseFnLayerDevice Blade16Of2023 =
        new(SynapseDefaultFnLayerCatalog.Find("RZ09-0483"));

    [Theory]
    [InlineData(10)]
    [InlineData(11)]
    public void Snapshot_AcceptsEitherSourceBackedFnIdInEverySlot(byte key)
    {
        for (int slot = 1; slot < 16; slot++)
        {
            var state = new SynapseFnLayerInputState();
            byte[] report = new byte[16];
            report[0] = 4;
            report[slot] = key;
            state.ObserveHid(Blade18, 1, report, true);
            Assert.True(state.FunctionHeld);
            report[slot] = 0;
            state.ObserveHid(Blade18, 1, report, true);
            Assert.False(state.FunctionHeld);
        }
    }

    [Theory]
    [InlineData(2)]
    [InlineData(3)]
    [InlineData(16)]
    [InlineData(64)]
    public void UnpinnedReportLength_AcceptsEveryVendorParsedSnapshot(int length)
    {
        // The pinned mapping engine reads every byte after the report ID as a
        // held key, whatever the report length.
        var state = new SynapseFnLayerInputState();
        byte[] report = new byte[length];
        report[0] = 4;
        report[^1] = 0x0B;
        state.ObserveHid(Blade16Of2023, 1, report, true);
        Assert.True(state.FunctionHeld);
        report[^1] = 0x13;
        state.ObserveHid(Blade16Of2023, 1, report, true);
        Assert.False(state.FunctionHeld);
    }

    [Theory]
    [InlineData(1)]
    [InlineData(65)]
    public void UnpinnedReportLength_RejectsLengthsOutsideTheSnapshotBounds(int length)
    {
        var state = new SynapseFnLayerInputState();
        state.ObserveHid(Blade16Of2023, 1, [4, 10], true);
        Assert.True(state.FunctionHeld);
        byte[] report = new byte[length];
        report[0] = 4;
        state.ObserveHid(Blade16Of2023, 1, report, true);
        Assert.False(state.FunctionHeld);
        Assert.Null(state.Read());
    }

    [Fact]
    public void Snapshot_ReportsFirstAdmittedReportAndOnlyHeldTransitions()
    {
        var state = new SynapseFnLayerInputState();
        byte[] released = new byte[16];
        released[0] = 4;
        var diagnostics = new List<Blade18FnDiagnostic>();
        Blade18FnReportObservation first = WindowsReactiveKeyboardSource.ObserveBlade18FnReport(
            state,
            Blade18,
            1,
            released,
            true,
            diagnostics.Add);
        Assert.Equal(Blade18FnReportObservation.FirstReleased, first);
        Assert.Equal(
            new Blade18FnDiagnostic(
                Blade18FnDiagnosticStage.FnReportObserved,
                Phase: FunctionRowInputPhase.Up),
            Assert.Single(diagnostics));
        Assert.Equal(
            Blade18FnReportObservation.None,
            WindowsReactiveKeyboardSource.ObserveBlade18FnReport(
                state,
                Blade18,
                1,
                released,
                true,
                diagnostics.Add));
        Assert.Single(diagnostics);

        byte[] pressed = (byte[])released.Clone();
        pressed[1] = 10;
        Assert.Equal(
            Blade18FnReportObservation.Pressed,
            state.ObserveHid(Blade18, 1, pressed, true));
        Assert.Equal(
            Blade18FnReportObservation.None,
            state.ObserveHid(Blade18, 1, pressed, true));
        Assert.Equal(
            Blade18FnReportObservation.Released,
            state.ObserveHid(Blade18, 1, released, true));
    }

    [Fact]
    public void DiagnosticEmissionRejectsRawUnsupportedAndUnadmittedReports()
    {
        var state = new SynapseFnLayerInputState();
        var diagnostics = new List<Blade18FnDiagnostic>();
        byte[] raw = new byte[16];
        raw[0] = 5;

        WindowsReactiveKeyboardSource.ObserveBlade18FnReport(
            state, Blade18, 1, raw, true, diagnostics.Add);
        raw[0] = 4;
        WindowsReactiveKeyboardSource.ObserveBlade18FnReport(
            state, SynapseFnLayerDevice.None, 1, raw, true, diagnostics.Add);
        WindowsReactiveKeyboardSource.ObserveBlade18FnReport(
            state, Blade18, 1, raw, false, diagnostics.Add);

        Assert.Empty(diagnostics);
    }

    [Fact]
    public void ThrowingDiagnosticSinkDoesNotPreventReportObservation()
    {
        var state = new SynapseFnLayerInputState();
        byte[] pressed = new byte[16];
        pressed[0] = 4;
        pressed[1] = 10;

        Blade18FnReportObservation observation =
            WindowsReactiveKeyboardSource.ObserveBlade18FnReport(
                state,
                Blade18,
                1,
                pressed,
                true,
                _ => throw new InvalidOperationException("private"));

        Assert.Equal(Blade18FnReportObservation.Pressed, observation);
        Assert.True(state.FunctionHeld);
    }

    [Fact]
    public void Snapshot_DuplicatesAndOrderDoNotChangeHeldState()
    {
        var state = Held();
        Observe(state, 1, 4, 11, 10, 10);
        Assert.True(state.FunctionHeld);
        Observe(state, 1, 4, 0, 11);
        Assert.True(state.FunctionHeld);
        Observe(state, 1, 4);
        Assert.False(state.FunctionHeld);
    }

    [Fact]
    public void UnrelatedHardwareReport_DoesNotReleaseFn()
    {
        var state = Held();
        Observe(state, 1, 5);
        Assert.True(state.FunctionHeld);
    }

    [Fact]
    public void CompetingCollection_RemainsAmbiguousUntilLifecycleReset()
    {
        var state = Held();
        Observe(state, 2, 4, 10);
        Assert.False(state.FunctionHeld);
        state.ObserveHid(Blade18, 1, [], true);
        Observe(state, 1, 4, 10);
        Assert.False(state.FunctionHeld);
        state.Reset();
        Observe(state, 2, 4, 10);
        Assert.True(state.FunctionHeld);
    }

    [Theory]
    [InlineData(0)]
    [InlineData(3)]
    [InlineData(15)]
    [InlineData(17)]
    public void PinnedReportLength_ClearsHeldStateOnOtherGeometry(int length)
    {
        var state = Held();
        byte[] report = new byte[length];
        if (length > 0)
        {
            report[0] = 4;
        }
        state.ObserveHid(Blade18, 1, report, true);
        Assert.False(state.FunctionHeld);
    }

    [Fact]
    public void IdentityAndAdmission_FailClosed()
    {
        var state = new SynapseFnLayerInputState();
        byte[] report = new byte[16];
        report[0] = 4;
        report[1] = 10;
        state.ObserveHid(SynapseFnLayerDevice.None, 1, report, true);
        Assert.False(state.FunctionHeld);
        state.ObserveHid(Blade18, 0, report, true);
        Assert.False(state.FunctionHeld);
        state.ObserveHid(Blade18, 1, report, true);
        Assert.True(state.FunctionHeld);
        state.ObserveHid(Blade18, 1, report, false);
        Assert.False(state.FunctionHeld);
        state.Reset();
        Assert.False(state.FunctionHeld);
    }

    [Fact]
    public void UnverifiedProfiledKeyboard_LeavesFnUnknown()
    {
        var state = Held();
        byte[] report = new byte[16];
        report[0] = 4;
        report[1] = 10;
        Assert.Equal(
            Blade18FnReportObservation.None,
            state.ObserveHid(new SynapseFnLayerDevice(null, ProfiledKeyboard: true), 1, report, true));
        Assert.False(state.FunctionHeld);
        Assert.Null(state.Read());
        Assert.True(new SynapseFnLayerDevice(null, ProfiledKeyboard: true).OwnsRazerKeyReport);
        Assert.False(SynapseFnLayerDevice.None.OwnsRazerKeyReport);
    }

    private static SynapseFnLayerInputState Held()
    {
        var state = new SynapseFnLayerInputState();
        Observe(state, 1, 4, 10);
        return state;
    }

    private static void Observe(SynapseFnLayerInputState state, nint collection, params byte[] bytes)
    {
        byte[] report = new byte[16];
        bytes.CopyTo(report, 0);
        state.ObserveHid(Blade18, collection, report, true);
    }
}
