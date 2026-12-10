using OpenBlade.Contracts;
using OpenBlade.SessionAgent;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

public sealed class DriverKeyboardOutputTests
{
    private static readonly SnapTapKeyStroke ADown = new(0x1E, true);
    private static readonly SnapTapKeyStroke AUp = new(0x1E, false);
    private static readonly SnapTapKeyStroke DDown = new(0x20, true);
    private const RazerBladeInputDeviceKind Device = RazerBladeInputDeviceKind.Rz09_0581;

    [Fact]
    public void ARefusedReleaseIsSentAgainBeforeTheStopCountsAsClean()
    {
        var rig = new Rig();
        Assert.True(rig.Snap.Handle(ADown));
        rig.Decision = DriverOutputDecision.StopRequested;
        // The user lets go of A during the stall; the stop refuses the forwarded up.
        Assert.False(rig.Snap.Handle(AUp));
        Assert.True(rig.Output.SnapStopRefused);
        Assert.Equal(1, rig.Output.DeliveredCount);

        StopRefusalExit exit = rig.Exit();
        Assert.True(exit.MayRelease);
        rig.Decision = DriverOutputDecision.Allowed;
        Assert.True(rig.Output.TryReleaseDelivered());

        Assert.Empty(rig.HeldInWindows);
        Assert.True(exit.IsClean(keysReleased: true, closed: true, functionStopped: true));
    }

    [Fact]
    public void ARefusedPriorityChangeReleasesTheEarlierWinner()
    {
        var rig = new Rig();
        Assert.True(rig.Snap.Handle(ADown));
        rig.Decision = DriverOutputDecision.StopRequested;
        Assert.False(rig.Snap.Handle(DDown));

        rig.Decision = DriverOutputDecision.Allowed;
        Assert.True(rig.Exit().MayRelease);
        Assert.True(rig.Output.TryReleaseDelivered());
        Assert.Empty(rig.HeldInWindows);
    }

    [Fact]
    public void ARefusedFirstPressNeedsNoRelease()
    {
        var rig = new Rig();
        rig.Decision = DriverOutputDecision.StopRequested;
        Assert.False(rig.Snap.Handle(ADown));

        Assert.True(rig.Exit().MayRelease);
        rig.Decision = DriverOutputDecision.Allowed;
        Assert.True(rig.Output.TryReleaseDelivered());
        Assert.Empty(rig.Submitted);
    }

    [Fact]
    public void AFailedOrRefusedReleaseKeepsTheStopFailed()
    {
        var throwing = new Rig();
        Assert.True(throwing.Snap.Handle(ADown));
        throwing.Decision = DriverOutputDecision.StopRequested;
        Assert.False(throwing.Snap.Handle(AUp));
        throwing.Decision = DriverOutputDecision.Allowed;
        throwing.FailSubmit = true;
        Assert.False(throwing.Output.TryReleaseDelivered());
        Assert.True(throwing.Output.ReleaseUncertain);
        Assert.False(throwing.Exit().IsClean(keysReleased: false, closed: true, functionStopped: true));

        var refused = new Rig();
        Assert.True(refused.Snap.Handle(ADown));
        refused.Decision = DriverOutputDecision.StopRequested;
        Assert.False(refused.Snap.Handle(AUp));
        refused.Decision = DriverOutputDecision.TargetChanged;
        Assert.False(refused.Output.TryReleaseDelivered());
        Assert.False(refused.Output.ReleaseUncertain);
        Assert.Equal(1, refused.Output.DeliveredCount);
    }

    [Fact]
    public void ARefusalNotCausedByTheStopOrAfterASubmissionIsNeverReleased()
    {
        var focus = new Rig();
        Assert.True(focus.Snap.Handle(ADown));
        focus.Decision = DriverOutputDecision.TargetChanged;
        Assert.False(focus.Snap.Handle(AUp));
        Assert.False(focus.Output.SnapStopRefused);
        Assert.False(focus.Exit().MayRelease);

        // Releasing D restores the still-held A in one batch; its second stroke is
        // refused after the first was submitted.
        var partial = new Rig();
        Assert.True(partial.Snap.Handle(ADown));
        Assert.True(partial.Snap.Handle(DDown));
        partial.RefuseAfter = partial.Submitted.Count + 1;
        Assert.False(partial.Snap.Handle(new(0x20, false)));
        Assert.False(partial.Output.SnapStopRefused);
        Assert.True(partial.Snap.Failure?.MayHaveSubmitted);
        Assert.False(partial.Exit().MayRelease);
    }

    [Fact]
    public void AFunctionRowReleaseRefusedByTheStopIsReleasedAndStaysUncertainOtherwise()
    {
        var rig = new Rig();
        Assert.True(rig.Function.Handle(new(0x3F, true), Device, false, FunctionKeyPrimaryMode.FunctionKeys, true));
        rig.Decision = DriverOutputDecision.StopRequested;
        Assert.False(rig.Function.Handle(new(0x3F, false), Device, false, FunctionKeyPrimaryMode.FunctionKeys, true));
        // The processor keeps its own uncertainty; only the output knows nothing was submitted.
        Assert.True(rig.Function.OutputUncertain);
        Assert.True(rig.Output.FunctionStopRefused);

        StopRefusalExit exit = rig.Exit();
        Assert.True(exit.MayRelease);
        rig.Decision = DriverOutputDecision.Allowed;
        Assert.True(rig.Output.TryReleaseDelivered());
        Assert.Empty(rig.HeldInWindows);

        // Any other refusal of a forwarded function-row key stays uncertain.
        var other = new Rig();
        Assert.True(other.Function.Handle(new(0x3F, true), Device, false, FunctionKeyPrimaryMode.FunctionKeys, true));
        other.FunctionDecision = DriverOutputDecision.TargetChanged;
        Assert.False(other.Function.Handle(new(0x3F, false), Device, false, FunctionKeyPrimaryMode.FunctionKeys, true));
        Assert.True(other.Function.OutputUncertain);
        Assert.False(other.Exit().MayRelease);
    }

    [Fact]
    public void AForwardedFunctionKeyFollowsFocusWhileTheSnapTapTargetChanged()
    {
        // Alt+F4: F4 down reaches the old window, which closes before F4 up is sent.
        var rig = new Rig { FunctionDecision = DriverOutputDecision.Allowed };
        Assert.True(rig.Function.Handle(new(0x3E, true), Device, false, FunctionKeyPrimaryMode.FunctionKeys, true));
        rig.Decision = DriverOutputDecision.TargetChanged;
        Assert.True(rig.Function.Handle(new(0x3E, false), Device, false, FunctionKeyPrimaryMode.FunctionKeys, true));
        Assert.False(rig.Function.Faulted);
        Assert.False(rig.Function.OutputUncertain);
        Assert.Empty(rig.HeldInWindows);
        Assert.Equal(0, rig.Output.DeliveredCount);

        // A/D output stays bound to its target.
        Assert.False(rig.Snap.Handle(ADown));
        Assert.Empty(rig.HeldInWindows);
    }

    [Fact]
    public void AStopReleasesADeliveredFunctionKeyAfterFocusMovedButNotAnAdKey()
    {
        var rig = new Rig { FunctionDecision = DriverOutputDecision.Allowed };
        Assert.True(rig.Function.Handle(new(0x3E, true), Device, false, FunctionKeyPrimaryMode.FunctionKeys, true));
        rig.Decision = DriverOutputDecision.TargetChanged;
        Assert.True(rig.Output.TryReleaseDelivered());
        Assert.Empty(rig.HeldInWindows);

        var mixed = new Rig { FunctionDecision = DriverOutputDecision.Allowed };
        Assert.True(mixed.Snap.Handle(ADown));
        Assert.True(mixed.Function.Handle(new(0x3E, true), Device, false, FunctionKeyPrimaryMode.FunctionKeys, true));
        mixed.Decision = DriverOutputDecision.TargetChanged;
        Assert.False(mixed.Output.TryReleaseDelivered());
        Assert.False(mixed.Output.ReleaseUncertain);
        // A's refusal is decided before submission, so F4 is still released after it.
        Assert.Equal(new ushort[] { 0x1E }, mixed.HeldInWindows);
        Assert.Equal(1, mixed.Output.DeliveredCount);
    }

    [Fact]
    public void AFunctionKeyDeferredByTheTransportUsesItsOwnDecisionToNameTheStop()
    {
        // The stop arrives during the send's admission while the A/D target also moved.
        var rig = new Rig { FunctionDecision = DriverOutputDecision.Allowed, Decision = DriverOutputDecision.TargetChanged };
        rig.DeferFunctionAs = DriverOutputDecision.StopRequested;
        Assert.False(rig.Function.Handle(new(0x3F, true), Device, false, FunctionKeyPrimaryMode.FunctionKeys, true));
        Assert.True(rig.Output.FunctionStopRefused);
        Assert.Equal((ushort)0x3F, rig.Output.FunctionRefusedDown);
        Assert.Empty(rig.Submitted);
    }

    [Fact]
    public void TheWorkerWiringBindsOnlyAdOutputToTheTargetAndChecksTheStopAtSubmission()
    {
        bool stopping = false;
        bool stopRequested = false;
        bool stopDuringAdmission = false;
        DriverOutputDecision adDecision = DriverOutputDecision.Allowed;
        var sent = new List<(SnapTapKeyStroke Stroke, bool? FinalCheck)>();
        DriverKeyboardOutput output = SnapTapDriverLoop.CreateOutput(() => adDecision,
            () => stopping, () => stopRequested, (stroke, canSubmit) =>
            {
                // The final check runs after the send's admission, when a stop may have arrived.
                if (stopDuringAdmission) { stopRequested = true; }
                bool? allowed = canSubmit?.Invoke();
                if (allowed == false) { throw new KeyboardSubmissionDeferredException(); }
                sent.Add((stroke, allowed));
            });

        // A/D keeps the transport's construction-time target check.
        Assert.Equal(DriverOutputDecision.Allowed, output.Send(ADown));
        Assert.Equal((ADown, (bool?)null), Assert.Single(sent));
        adDecision = DriverOutputDecision.TargetChanged;
        Assert.Equal(DriverOutputDecision.TargetChanged, output.Send(AUp));

        output.SendFunctionRow(new(0x3E, true));
        // The final check is the stop-only decision, not the A/D transport default.
        Assert.Equal((new SnapTapKeyStroke(0x3E, true), (bool?)true), sent[^1]);
        Assert.Equal(2, sent.Count);

        stopDuringAdmission = true;
        Assert.Throws<KeyboardSubmissionDeferredException>(() => output.SendFunctionRow(new(0x3E, false)));
        Assert.True(output.FunctionStopRefused);
        Assert.Equal(2, sent.Count);
        stopDuringAdmission = false;
        stopping = true;
        output.SendFunctionRow(new(0x3E, false));
        Assert.Equal(1, output.DeliveredCount);
        Assert.True(output.IsDelivered(0x1E));
    }

    [Theory]
    [InlineData(true, false, false, false, false, 0, true)]
    [InlineData(false, false, false, false, false, 0, false)]
    [InlineData(true, true, false, false, false, 0, false)]
    [InlineData(true, false, true, false, false, 0, false)]
    [InlineData(true, false, false, true, false, 0, false)]
    [InlineData(true, false, false, false, true, 0, false)]
    [InlineData(true, false, false, false, false, 1, false)]
    public void ADesktopLossPausesOnlyAfterADrainedCertainStop(bool loss, bool failed, bool session, bool snap,
        bool function, int delivered, bool expected)
    {
        DiagnosticFailure failure = new("SnapTapWorker", "Run", "InputLoop", "x", false);
        Assert.Equal(expected, SnapTapDriverLoop.CanTakeDesktopPause(loss, failed, session ? failure : null,
            snap ? failure : null, function ? failure : null, delivered));
    }

    [Fact]
    public void PassThroughFollowsFocusAndOnlyTheStopRefusesIt()
    {
        bool stopRequested = false;
        DriverOutputDecision adDecision = DriverOutputDecision.TargetChanged; // no focused window
        var sent = new List<(SnapTapKeyStroke Stroke, bool? FinalCheck)>();
        DriverKeyboardOutput output = SnapTapDriverLoop.CreateOutput(() => adDecision,
            () => false, () => stopRequested, (stroke, canSubmit) =>
            {
                bool? allowed = canSubmit?.Invoke();
                if (allowed == false) { throw new KeyboardSubmissionDeferredException(); }
                sent.Add((stroke, allowed));
            });
        var snap = new SnapTapDriverInputProcessor(output.SendBatch, passThrough: output.SendPassThrough);

        // Priority is off: A reaches Windows with no target, checked only against the stop.
        Assert.True(snap.Handle(ADown));
        Assert.Equal((ADown, (bool?)true), Assert.Single(sent));
        Assert.True(output.IsDelivered(0x1E));

        // The stop's release of a passed-through key ignores the missing target too.
        stopRequested = true;
        Assert.False(snap.Handle(AUp));
        Assert.True(output.SnapStopRefused);
        Assert.False(snap.Failure?.MayHaveSubmitted);
        stopRequested = false;
        Assert.True(output.TryReleaseDelivered());
        Assert.Equal((AUp, (bool?)true), sent[^1]);
        Assert.Equal(0, output.DeliveredCount);
    }

    [Fact]
    public void AKeyReleasesThroughThePathThatLastDeliveredIt()
    {
        var rig = new Rig();
        rig.Snap.Disable();
        Assert.True(rig.Snap.Handle(ADown)); // passed through
        Assert.True(rig.Snap.Handle(AUp));
        Assert.True(rig.Snap.Enable());
        Assert.True(rig.Snap.Handle(ADown)); // priority output, bound to the target
        rig.Decision = DriverOutputDecision.TargetChanged;
        rig.FunctionDecision = DriverOutputDecision.Allowed;
        // A focus-free release would wrongly reach a window that never got this down.
        Assert.False(rig.Output.TryReleaseDelivered());
        Assert.Equal(1, rig.Output.DeliveredCount);
    }

    [Theory]
    [InlineData(false, false, (int)DriverOutputDecision.Allowed)]
    [InlineData(false, true, (int)DriverOutputDecision.StopRequested)]
    [InlineData(true, true, (int)DriverOutputDecision.Allowed)]
    [InlineData(true, false, (int)DriverOutputDecision.Allowed)]
    public void FunctionRowOutputIsRefusedOnlyByTheStop(bool stopping, bool stopRequested, int expected) =>
        Assert.Equal((DriverOutputDecision)expected, SnapTapDriverLoop.FunctionRowOutputDecision(stopping, stopRequested));

    [Fact]
    public void AnyOtherFailureKeepsTheStopFailed()
    {
        var rig = new Rig();
        Assert.True(rig.Snap.Handle(ADown));
        rig.Decision = DriverOutputDecision.StopRequested;
        Assert.False(rig.Snap.Handle(AUp));
        StopRefusalExit exit = rig.Exit();
        DiagnosticFailure other = SnapTapDiagnosticFailure.Create(SnapTapDiagnosticFailure.Worker, "Run", "InputLoop", "ForegroundChanged", true);

        Assert.False((exit with { PublishFailed = true }).MayRelease);
        Assert.False((exit with { SessionFailure = other }).MayRelease);
        Assert.False((exit with { LoopFailure = other }).MayRelease);
        Assert.False((exit with { SnapFailure = null }).MayRelease);
        Assert.False((exit with { SnapFailure = exit.SnapFailure! with { MayHaveSubmitted = true } }).MayRelease);
        Assert.False((exit with { FunctionFaulted = true }).MayRelease);
        Assert.False((exit with { SnapStopRefused = false, FunctionStopRefused = true }).MayRelease);
        Assert.False(exit.IsClean(keysReleased: true, closed: false, functionStopped: true));
        Assert.False(exit.IsClean(keysReleased: true, closed: true, functionStopped: false));
        Assert.False(exit.IsClean(keysReleased: false, closed: true, functionStopped: true));
    }

    [Fact]
    public void ACombinedStopReleasesBothTheWinnerAndAForwardedFunctionKey()
    {
        var rig = new Rig();
        Assert.True(rig.Snap.Handle(ADown));
        Assert.True(rig.Function.Handle(new(0x3F, true), Device, false, FunctionKeyPrimaryMode.FunctionKeys, true));
        rig.Decision = DriverOutputDecision.StopRequested;
        // The F5 repeat is refused; F5 itself was delivered, so it is released.
        Assert.False(rig.Function.Handle(new(0x3F, true), Device, false, FunctionKeyPrimaryMode.FunctionKeys, true));

        StopRefusalExit exit = rig.Exit();
        Assert.True(exit.FunctionKeysSettled);
        Assert.True(exit.MayRelease);
        rig.Decision = DriverOutputDecision.Allowed;
        Assert.True(rig.Output.TryReleaseDelivered());
        Assert.Empty(rig.HeldInWindows);
    }

    [Fact]
    public void AHeldMediaKeyKeepsTheStopFailed()
    {
        var rig = new Rig();
        Assert.True(rig.Function.Handle(new(0x43, true), Device, false, FunctionKeyPrimaryMode.MultimediaKeys, true));
        Assert.Empty(rig.Submitted);
        rig.Decision = DriverOutputDecision.StopRequested;
        Assert.False(rig.Snap.Handle(ADown));

        StopRefusalExit exit = rig.Exit();
        Assert.False(exit.FunctionKeysSettled);
        Assert.False(exit.MayRelease);
    }

    [Fact]
    public void ARefusedFunctionPressIsTheOnlyUndeliveredKeyAllowed()
    {
        var rig = new Rig();
        rig.Decision = DriverOutputDecision.StopRequested;
        Assert.False(rig.Function.Handle(new(0x3F, true), Device, false, FunctionKeyPrimaryMode.FunctionKeys, true));
        Assert.Equal((ushort)0x3F, rig.Output.FunctionRefusedDown);
        Assert.True(rig.Exit().MayRelease);
    }

    [Fact]
    public void TheTransportsFinalRefusalCountsOnlyWhenTheStopStillHolds()
    {
        var stop = new Rig { DeferSubmitAs = DriverOutputDecision.StopRequested };
        Assert.False(stop.Snap.Handle(ADown));
        Assert.True(stop.Output.SnapStopRefused);
        Assert.False(stop.Snap.Failure?.MayHaveSubmitted);
        Assert.Equal(0, stop.Output.DeliveredCount);
        Assert.True(stop.Exit().MayRelease);

        // The decision flipped back, so the refusal cannot be attributed to the stop.
        var flicker = new Rig { DeferSubmitAs = DriverOutputDecision.Allowed };
        Assert.False(flicker.Snap.Handle(ADown));
        Assert.False(flicker.Output.SnapStopRefused);
        Assert.False(flicker.Exit().MayRelease);

        // A release refused by the transport's final check is not an uncertain submission.
        var release = new Rig();
        Assert.True(release.Snap.Handle(ADown));
        release.DeferSubmitAs = DriverOutputDecision.TargetChanged;
        Assert.False(release.Output.TryReleaseDelivered());
        Assert.False(release.Output.ReleaseUncertain);
        Assert.Equal(1, release.Output.DeliveredCount);
    }

    [Theory]
    [InlineData(7, 9, false, false, (int)DriverOutputDecision.Allowed)]
    [InlineData(7, 9, false, true, (int)DriverOutputDecision.StopRequested)]
    [InlineData(7, 9, true, true, (int)DriverOutputDecision.Allowed)]
    [InlineData(8, 9, false, true, (int)DriverOutputDecision.TargetChanged)]
    [InlineData(7, 0, false, false, (int)DriverOutputDecision.TargetChanged)]
    public void OutputDecisionReadsOneSnapshot(int window, int layout, bool stopping, bool stopRequested,
        int expected) =>
        Assert.Equal((DriverOutputDecision)expected, SnapTapDriverLoop.OutputDecision(7, 9, window, layout, stopping, stopRequested));

    private sealed class Rig
    {
        internal Rig()
        {
            Action<SnapTapKeyStroke> submit = stroke =>
            {
                if (FailSubmit) { throw new IOException("uncertain"); }
                if (DeferFunctionAs is { } functionLate && stroke.ScanCode is not (0x1E or 0x20))
                {
                    FunctionDecision = functionLate;
                    throw new KeyboardSubmissionDeferredException();
                }
                if (DeferSubmitAs is { } late)
                {
                    // The transport's own final check refuses before DeviceIoControl.
                    Decision = late;
                    throw new KeyboardSubmissionDeferredException();
                }
                Submitted.Add(stroke);
                if (stroke.IsDown) { HeldInWindows.Add(stroke.ScanCode); }
                else { HeldInWindows.Remove(stroke.ScanCode); }
            };
            // The function-row decision follows Decision unless a test sets its own,
            // as the production loop's focus-independent decision does.
            Output = new DriverKeyboardOutput(Decide, submit,
                () => FunctionDecision is { } function && Submitted.Count < RefuseAfter ? function : Decide(), submit);
            Snap = new SnapTapDriverInputProcessor(Output.SendBatch, passThrough: Output.SendPassThrough);
            Assert.True(Snap.Enable());
            Function = new FunctionRowDriverInputProcessor(Output.SendFunctionRow, _ => { }, () => { });
        }

        private DriverOutputDecision Decide() =>
            Submitted.Count >= RefuseAfter ? DriverOutputDecision.StopRequested : Decision;

        internal DriverOutputDecision Decision { get; set; } = DriverOutputDecision.Allowed;
        internal DriverOutputDecision? FunctionDecision { get; set; }
        internal DriverOutputDecision? DeferFunctionAs { get; set; }
        internal int RefuseAfter { get; set; } = int.MaxValue;
        internal bool FailSubmit { get; set; }
        internal DriverOutputDecision? DeferSubmitAs { get; set; }
        internal List<SnapTapKeyStroke> Submitted { get; } = [];
        internal HashSet<ushort> HeldInWindows { get; } = [];
        internal DriverKeyboardOutput Output { get; }
        internal SnapTapDriverInputProcessor Snap { get; }
        internal FunctionRowDriverInputProcessor Function { get; }

        internal StopRefusalExit Exit() => new(Output.SnapStopRefused, Output.FunctionStopRefused, false, null,
            Snap.Faulted, Snap.Failure, Function.Faulted, Function.Failure, Function.Failure ?? Snap.Failure,
            Function.TracksOnly(code => Output.IsDelivered(code) || code == Output.FunctionRefusedDown));
    }
}
