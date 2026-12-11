using System.ComponentModel;
using OpenBlade.SessionAgent;
using OpenBlade.Tray;

namespace OpenBlade.SessionAgent.Tests;

public sealed class SnapTapDriverInputProcessorTests
{
    [Fact]
    public void AllFiveEventSequencesMatchIndependentPressOrderOracle()
    {
        SnapTapKeyStroke[] events = [new(0x1E, true), new(0x1E, false), new(0x20, true), new(0x20, false)];
        for (int sequence = 0; sequence < 1024; sequence++)
        {
            HashSet<ushort> delivered = [];
            var processor = new SnapTapDriverInputProcessor(batch =>
            {
                for (int index = 0; index < batch.Count; index++)
                {
                    SnapTapKeyStroke stroke = index == 0 ? batch.First : batch.Second;
                    if (stroke.IsDown) { delivered.Add(stroke.ScanCode); }
                    else { delivered.Remove(stroke.ScanCode); }
                    Assert.True(delivered.Count <= 1);
                }
                return batch.Count;
            });
            Assert.True(processor.Enable());
            Dictionary<ushort, int> pressedAt = [];
            int encoded = sequence;
            for (int step = 0; step < 5; step++)
            {
                SnapTapKeyStroke stroke = events[encoded % events.Length];
                encoded /= events.Length;
                if (stroke.IsDown) { pressedAt.TryAdd(stroke.ScanCode, step); }
                else { pressedAt.Remove(stroke.ScanCode); }
                Assert.True(processor.Handle(stroke));
                ushort winner = pressedAt.Count == 0 ? (ushort)0 : pressedAt.MaxBy(pair => pair.Value).Key;
                Assert.Equal(winner, processor.Winner);
                Assert.Equal(winner == 0 ? [] : new HashSet<ushort> { winner }, delivered);
            }
        }
    }

    [Fact]
    public void FailedOriginalForwardPoisonsWithoutRetryOrCleanupOutput()
    {
        int submissions = 0;
        var processor = new SnapTapDriverInputProcessor(_ => { submissions++; return 0; });
        Assert.True(processor.Enable());
        Assert.False(processor.Handle(new(0x1E, true)));
        Assert.True(processor.Faulted);
        Assert.Equal("OutputCountMismatch", processor.Failure?.Reason);
        Assert.False(processor.Failure?.MayHaveSubmitted);
        Assert.False(processor.Handle(new(0x20, true)));
        processor.Disable();
        Assert.Equal(1, submissions);
    }

    [Fact]
    public void UnknownScanCodeNeverReachesOutput()
    {
        int submissions = 0;
        var processor = new SnapTapDriverInputProcessor(_ => { submissions++; return 1; });
        Assert.True(processor.Enable());
        Assert.False(processor.Handle(new(0x2C, true)));
        Assert.True(processor.Faulted);
        Assert.Null(processor.Failure);
        Assert.Equal(0, submissions);
    }

    [Fact]
    public void WaitingForReleaseForwardsHeldInputWithoutPriorityChanges()
    {
        List<SnapTapKeyStroke> delivered = [];
        var processor = new SnapTapDriverInputProcessor(batch =>
        {
            Assert.Equal(1, batch.Count);
            delivered.Add(batch.First);
            return 1;
        });
        Assert.True(processor.Handle(new(0x1E, true)));
        Assert.False(processor.Enable());
        Assert.True(processor.Handle(new(0x1E, false)));
        Assert.True(processor.ArePhysicallyReleased);
        Assert.True(processor.Enable());
        Assert.Equal(new[] { new SnapTapKeyStroke(0x1E, true), new SnapTapKeyStroke(0x1E, false) }, delivered);
    }

    [Fact]
    public void OutputExceptionPoisonsAndNeverForwardsTheNewWinner()
    {
        int submissions = 0;
        var processor = new SnapTapDriverInputProcessor(_ =>
        {
            if (++submissions == 2) { throw new IOException("hidden", new Win32Exception(5)); }
            return 1;
        });
        Assert.True(processor.Enable());
        Assert.True(processor.Handle(new(0x1E, true)));
        Assert.False(processor.Handle(new(0x20, true)));
        Assert.True(processor.Faulted);
        Assert.Equal(2, submissions);
        Assert.Equal("OutputSubmissionFailed", processor.Failure?.Reason);
        Assert.True(processor.Failure?.MayHaveSubmitted);
        Assert.Equal(5, processor.Failure?.Cause?.NativeErrorCode);
    }
    [Fact]
    public void AFocusLossSuspendsPriorityOnlyAtAnIdleUnfaultedPair()
    {
        var processor = new SnapTapDriverInputProcessor(batch => batch.Count);
        // Priority off already: nothing to suspend.
        Assert.False(SnapTapDriverLoop.ShouldSuspendPriority(processor));
        Assert.True(processor.Enable());
        Assert.True(SnapTapDriverLoop.ShouldSuspendPriority(processor));
        // A held winner keeps the ForegroundChanged path instead.
        Assert.True(processor.Handle(new(0x20, true)));
        Assert.False(SnapTapDriverLoop.ShouldSuspendPriority(processor));
        Assert.True(processor.Handle(new(0x20, false)));
        Assert.True(SnapTapDriverLoop.ShouldSuspendPriority(processor));
        processor.Poison();
        Assert.False(SnapTapDriverLoop.ShouldSuspendPriority(processor));
    }

    [Fact]
    public void ADesktopPauseRequiresNoTrackedPhysicalHoldOrUncertainOutput()
    {
        var processor = new SnapTapDriverInputProcessor(batch => batch.Count);
        Assert.True(SnapTapDriverLoop.CanPauseForDesktopLoss(processor));
        Assert.True(processor.Handle(new(0x1E, true)));
        Assert.Equal(0, processor.Winner); // Disabled pass-through still tracks the hold.
        Assert.False(SnapTapDriverLoop.CanPauseForDesktopLoss(processor));
        Assert.True(processor.Handle(new(0x1E, false)));
        Assert.True(SnapTapDriverLoop.CanPauseForDesktopLoss(processor));
        Assert.True(processor.Enable());
        Assert.True(processor.Handle(new(0x20, true)));
        Assert.False(SnapTapDriverLoop.CanPauseForDesktopLoss(processor));
        Assert.True(processor.Handle(new(0x20, false)));
        Assert.True(SnapTapDriverLoop.CanPauseForDesktopLoss(processor));
        processor.Poison();
        Assert.False(SnapTapDriverLoop.CanPauseForDesktopLoss(processor));
    }

    [Fact]
    public void SubscribingNeedsAnIdleKeyboardOnThisDesktopButNoFocusedWindow()
    {
        short Up(int key) => 0;
        // No focused window: the worker still subscribes once everything is up.
        Assert.True(SnapTapDriverLoop.AllReleased(Up, () => true, () => true));
        // Another desktop has the input, where every key reads as up.
        Assert.False(SnapTapDriverLoop.AllReleased(Up, () => false, () => true));
        Assert.False(SnapTapDriverLoop.AllReleased(Up, () => true, () => false));
        // Any key or mouse button down, including a modifier.
        Assert.False(SnapTapDriverLoop.AllReleased(key => key == 0x10 ? unchecked((short)0x8000) : (short)0,
            () => true, () => true));
        Assert.False(SnapTapDriverLoop.AllReleased(key => key == 0x01 ? unchecked((short)0x8000) : (short)0,
            () => true, () => true));
        // The low bit only says the key was pressed since the last call.
        Assert.True(SnapTapDriverLoop.AllReleased(_ => 1, () => true, () => true));

        // Off the input desktop the scan is skipped; a switch during it still fails.
        int reads = 0;
        Assert.False(SnapTapDriverLoop.AllReleased(_ => { reads++; return 0; }, () => false, () => true));
        Assert.Equal(0, reads);
        int checks = 0;
        Assert.False(SnapTapDriverLoop.AllReleased(Up, () => ++checks == 1, () => true));
        Assert.Equal(2, checks);
    }

    [Theory]
    [InlineData(true, true, true, (int)SnapTapDriverLoop.FocusLossAction.Keep)]
    [InlineData(true, false, false, (int)SnapTapDriverLoop.FocusLossAction.Keep)]
    [InlineData(false, false, true, (int)SnapTapDriverLoop.FocusLossAction.DesktopPause)]
    [InlineData(false, false, false, (int)SnapTapDriverLoop.FocusLossAction.DesktopPause)]
    [InlineData(false, true, true, (int)SnapTapDriverLoop.FocusLossAction.SuspendPriority)]
    [InlineData(false, true, false, (int)SnapTapDriverLoop.FocusLossAction.Keep)]
    public void OnlyLosingTheInputDesktopPausesTheWorker(bool hasTarget, bool receivesInput, bool canSuspend,
        int expected)
    {
        int reads = 0;
        Assert.Equal((SnapTapDriverLoop.FocusLossAction)expected,
            SnapTapDriverLoop.DecideFocusLoss(hasTarget, () => { reads++; return receivesInput; }, canSuspend));
        // A focused window proves this desktop has the input; it is not read then.
        Assert.Equal(hasTarget ? 0 : 1, reads);
    }

    [Fact]
    public void PriorityOutputIsBoundAndPassThroughIsUsedOnlyWhilePriorityIsOff()
    {
        var bound = new List<SnapTapOutputBatch>();
        var forwarded = new List<SnapTapOutputBatch>();
        var processor = new SnapTapDriverInputProcessor(
            batch => { bound.Add(batch); return batch.Count; },
            passThrough: batch => { forwarded.Add(batch); return batch.Count; });

        Assert.True(processor.Handle(new(0x1E, true)));
        Assert.True(processor.Handle(new(0x1E, false)));
        Assert.Empty(bound);
        Assert.Equal(2, forwarded.Count);

        Assert.True(processor.Enable());
        Assert.True(processor.Handle(new(0x1E, true)));
        Assert.True(processor.Handle(new(0x20, true)));
        Assert.Equal(2, forwarded.Count);
        Assert.NotEmpty(bound);

        // Disable at the release emits the winner's up through the priority path.
        int boundBefore = bound.Count;
        processor.Disable();
        Assert.Equal(boundBefore + 1, bound.Count);
        Assert.Equal(new SnapTapKeyStroke(0x20, false), bound[^1].First);
        // The physical releases that follow pass through.
        Assert.True(processor.Handle(new(0x20, false)));
        Assert.True(processor.Handle(new(0x1E, false)));
        Assert.Equal(4, forwarded.Count);
    }

    [Fact]
    public void ARefusedPassThroughFaultsLikeAPriorityRefusal()
    {
        var processor = new SnapTapDriverInputProcessor(batch => batch.Count, passThrough: _ => 0);
        Assert.False(processor.Handle(new(0x1E, true)));
        Assert.True(processor.Faulted);
        Assert.Equal("OutputCountMismatch", processor.Failure?.Reason);
        Assert.False(processor.Failure?.MayHaveSubmitted);
    }

    [Theory]
    [InlineData(false, false, true, false, (int)SnapTapRuntimeState.Armed)]
    [InlineData(false, false, false, true, (int)SnapTapRuntimeState.Active)]
    [InlineData(true, true, true, false, (int)SnapTapRuntimeState.Armed)]
    [InlineData(true, true, true, true, (int)SnapTapRuntimeState.Active)]
    [InlineData(true, false, false, false, (int)SnapTapRuntimeState.Armed)]
    [InlineData(true, false, false, true, (int)SnapTapRuntimeState.Active)]
    [InlineData(true, false, true, false, (int)SnapTapRuntimeState.WaitingForRelease)]
    [InlineData(true, false, true, true, (int)SnapTapRuntimeState.WaitingForRelease)]
    public void AFocusLossOnThisDesktopIsNotReportedAsPaused(bool snapEnabled, bool priorityOn, bool hasFocus,
        bool confirmedInput, int expected) =>
        Assert.Equal((SnapTapRuntimeState)expected,
            SnapTapDriverLoop.LoopState(snapEnabled, priorityOn, hasFocus, confirmedInput));

}
