using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

public sealed partial class ExperimentalThermalExpansionTests
{
    [Fact]
    public async Task Blade18BalancedBatteryFixedFans_KeepModeZeroAndConfirmTheSharedTarget()
    {
        var session = new Session { AdapterPowerPayload = [0, 0x11] };
        await using var port = Create(0x02A0, session, power: () => PowerSource.Battery);
        await port.SetFanTargetsAsync(3000, 3000, CancellationToken.None);
        Assert.Equal(0, session.Mode);
        Assert.Equal(1, session.Fan);
        Assert.Equal(30, session.FirstTarget);
        Assert.Equal(30, session.SecondTarget);
        Assert.All(session.Writes.Where(command => command.CommandId == 2),
            command => Assert.Equal(new byte[] { 0, 1 }, command.Arguments.ToArray()[2..]));
    }

    [Fact]
    public async Task Blade18FixedFans_RejectWrongTargetRegisterClassBeforeAnyWrite()
    {
        var session = new Session { FanTargetClassOverride = 0 };
        await using var port = Create(0x02A0, session);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanTargetsAsync(3000, 3000, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
        Assert.Equal([(0x0D, 0x81, FirmwareQueryOutcome.ContentRejected)], session.RetainedQueryFailures);
    }

    [Fact]
    public void Blade18FixedFans_ExposePresetRangesAndBalancedCurveWithoutDirectTransitions()
    {
        DeviceCapabilities caps = ExperimentalBladePort.CreateCapabilities(Model(0x02A0), true);
        Assert.Equal(new FanSpeedRange(2200, 3800, 100), caps.FanSpeedRange);
        Assert.Equal(new FanSpeedRange(2200, 3800, 100),
            caps.GetFanSpeedRange(PerformancePreset.Balanced));
        Assert.Equal(new FanSpeedRange(2200, 5300, 100),
            caps.GetFanSpeedRange(PerformancePreset.Silent));
        Assert.Null(caps.GetFanSpeedRange(PerformancePreset.Performance));
        Assert.True(caps.FanModes.SetEquals(
            [FanMode.Automatic, FanMode.Fixed, FanMode.ManualCurve]));
        Assert.False(caps.SupportsDirectManualFanTransitions);
        Assert.True(caps.ReportsPerformanceWithManualFans);
        Assert.Null(ExperimentalBladePort.CreateCapabilities(Model(0x02A0), false).FanSpeedRange);
    }

    // KI890 EC 1.07 limits Silent to 2200-3800 RPM; 5300 keeps older saved settings valid.
    [Theory]
    [InlineData(2200)]
    [InlineData(5300)]
    public async Task Blade18SilentFixedFans_UseModeFiveAndSilentRange(int speedRpm)
    {
        var session = new Session
        {
            Mode = 5,
            FirstTarget = 30,
            SecondTarget = 30,
        };
        await using var port = Create(0x02A0, session);

        await port.SetFanControlAsync(
            new FanControlSettings(FanMode.Fixed, speedRpm, ManualFanCurve.Default),
            CancellationToken.None);

        Assert.Equal(5, session.Mode);
        Assert.Equal(1, session.Fan);
        Assert.Equal(speedRpm / 100, session.FirstTarget);
        Assert.Equal(speedRpm / 100, session.SecondTarget);
        Assert.All(session.Writes.Where(command => command.CommandId == 2),
            command => Assert.Equal(new byte[] { 5, 1 }, command.Arguments.ToArray()[2..]));
    }

    [Fact]
    public async Task Blade18BalancedFixedFans_ConfirmBothStoredTargetsAndRestoreBaseline()
    {
        var session = new Session { FirstTarget = 38, SecondTarget = 38 };
        await using var port = Create(0x02A0, session);

        await port.SetFanControlAsync(new FanControlSettings(FanMode.Fixed, 3000, ManualFanCurve.Default), CancellationToken.None);
        Assert.Equal(0, session.Mode);
        Assert.Equal(1, session.Fan);
        Assert.Equal(30, session.FirstTarget);
        Assert.Equal(30, session.SecondTarget);
        Assert.DoesNotContain(session.Commands, command => command.CommandId == 0x88);
        Assert.All(session.Commands.Where(command => command.CommandId == 0x81),
            command => Assert.Equal(1, command.Arguments.Span[0]));
        RazerCommandSpec[] writes = session.Writes.ToArray();
        Assert.Equal(new byte[] { 2, 2, 1, 1 }, writes.Select(command => command.CommandId));
        Assert.All(writes.Take(2), command => Assert.Equal(new byte[] { 0, 1 }, command.Arguments.ToArray()[2..]));

        await port.SetFanControlAsync(new FanControlSettings(FanMode.Fixed, 3800, ManualFanCurve.Default), CancellationToken.None);
        await port.SetFanModeAsync(FanMode.Automatic, CancellationToken.None);
        Assert.Equal(0, session.Mode);
        Assert.Equal(0, session.Fan);
        Assert.Equal(38, session.FirstTarget);
        Assert.Equal(38, session.SecondTarget);
    }

    [Theory]
    [InlineData(4)]
    [InlineData(2)]
    [InlineData(7)]
    public async Task Blade18FixedFans_RejectOtherPresetsWithoutChangingThem(byte mode)
    {
        var session = new Session { Mode = mode };
        await using var port = Create(0x02A0, session);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanControlAsync(new FanControlSettings(FanMode.Fixed, 3000, ManualFanCurve.Default), CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
        Assert.Equal(mode, session.Mode);
    }

    [Theory]
    [InlineData(2100, 2100)]
    [InlineData(5400, 5400)]
    public async Task Blade18FixedFans_RejectUnsupportedTargetsBeforeTraffic(int first, int second)
    {
        var session = new Session();
        await using var port = Create(0x02A0, session);
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() =>
            port.SetFanTargetsAsync(first, second, CancellationToken.None));
        Assert.Empty(session.Commands);
    }

    // A Fixed baseline's stored targets are its restoration baseline and must be
    // admitted before any write. From Automatic, stored targets outside every
    // admitted range select targets-first entry instead (issue #1032).
    [Theory]
    [InlineData(1)]
    [InlineData(0)]
    public async Task Blade18FixedFans_RequireRestorableStoredTargetsOnlyForFixedBaseline(byte fan)
    {
        var session = new Session { Fan = fan, FirstTarget = 0 };
        await using var port = Create(0x02A0, session);
        Task request = port.SetFanControlAsync(
            new FanControlSettings(FanMode.Fixed, 3000, ManualFanCurve.Default), CancellationToken.None);
        if (fan == 1)
        {
            BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() => request);
            Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
            Assert.Empty(session.Writes);
            Assert.Equal(0, session.FirstTarget);
            Assert.Equal([(0x0D, 0x81, FirmwareQueryOutcome.ContentRejected)], session.RetainedQueryFailures);
            return;
        }
        await request;
        Assert.Equal(new byte[] { 1, 1, 2, 2 }, session.Writes.Select(command => command.CommandId));
        Assert.Equal((30, 30), ((int)session.FirstTarget, (int)session.SecondTarget));
        Assert.Equal(1, session.Fan);
        Assert.Empty(session.RetainedQueryFailures);
    }

    [Fact]
    public async Task Blade18FixedFans_IgnoredFirstTargetPausesBeforeSecondTargetWithoutReplay()
    {
        var session = new Session { Fan = 1, IgnoreFanTargets = true };
        var policy = new ExperimentalFeaturesPolicy(Model(0x02A0));
        await using var port = Create(0x02A0, session, policy);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanControlAsync(new FanControlSettings(FanMode.Fixed, 3000, ManualFanCurve.Default), CancellationToken.None));
        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.Single(session.Writes);
        Assert.False(policy.WritesAllowed);
        await port.QueryPerformanceFanStateAsync(CancellationToken.None);
        Assert.Single(session.Writes);
    }

    [Fact]
    public async Task Blade18FixedFans_PowerChangeAtNativeSubmissionBlocksBeforeWrite()
    {
        PowerSource power = PowerSource.PluggedIn;
        var session = new Session();
        session.BeforeSubmission = command =>
        {
            if (command.CommandId == 2) { power = PowerSource.Battery; }
        };
        var policy = new ExperimentalFeaturesPolicy(Model(0x02A0));
        await using var port = Create(0x02A0, session, policy, () => power);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanControlAsync(new FanControlSettings(FanMode.Fixed, 3000, ManualFanCurve.Default), CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
        Assert.True(policy.WritesAllowed);
    }

    // Targets-first entry submits 01, 01, 02, 02. A power change at the first
    // target setter blocks it with nothing submitted; one at the first flag
    // setter blocks that flag after confirmed targets, leaving fans Automatic.
    [Theory]
    [InlineData(1)]
    [InlineData(2)]
    public async Task Blade18TargetsFirstEntry_PowerChangeAtNativeSubmissionBlocksThatSetter(byte setter)
    {
        PowerSource power = PowerSource.PluggedIn;
        var session = new Session { FirstTarget = 0, SecondTarget = 0 };
        session.BeforeSubmission = command =>
        {
            if (command.ClassId == 0x0D && command.CommandId == setter) { power = PowerSource.Battery; }
        };
        var policy = new ExperimentalFeaturesPolicy(Model(0x02A0));
        await using var port = Create(0x02A0, session, policy, () => power);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanControlAsync(new FanControlSettings(FanMode.Fixed, 3000, ManualFanCurve.Default), CancellationToken.None));
        Assert.Equal(0, session.Fan);
        if (setter == 1)
        {
            Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
            Assert.Empty(session.Writes);
            Assert.True(policy.WritesAllowed);
            return;
        }
        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.Equal(new byte[] { 1, 1 }, session.Writes.Select(command => command.CommandId));
        Assert.Equal((30, 30), ((int)session.FirstTarget, (int)session.SecondTarget));
        Assert.False(policy.WritesAllowed);
        int commandCount = session.Commands.Count;
        await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanModeAsync(FanMode.Automatic, CancellationToken.None));
        Assert.Equal(commandCount, session.Commands.Count);
    }

    [Theory]
    [InlineData(0x02A0, PerformancePreset.Balanced, 0, 30, 38)]
    [InlineData(0x02A0, PerformancePreset.Silent, 5, 37, 53)]
    [InlineData(0x029F, PerformancePreset.Balanced, 0, 30, 50)]
    [InlineData(0x029D, PerformancePreset.Silent, 5, 30, 50)]
    public async Task SamePerformanceWithFixedFans_ConfirmsStateWithoutSubmittingWrites(
        int pid, PerformancePreset performance, byte mode, byte firstTarget, byte secondTarget)
    {
        var session = new Session
        {
            Mode = mode,
            Fan = 1,
            FirstTarget = firstTarget,
            SecondTarget = secondTarget,
        };
        var policy = new ExperimentalFeaturesPolicy(Model(pid));
        await using var port = Create(pid, session, policy);

        await port.SetPerformanceAsync(performance, CancellationToken.None);

        Assert.Empty(session.Writes);
        Assert.Equal(mode, session.Mode);
        Assert.Equal(1, session.Fan);
        Assert.Equal(firstTarget, session.FirstTarget);
        Assert.Equal(secondTarget, session.SecondTarget);
        Assert.True(policy.WritesAllowed);
        Assert.Equal(new byte[] { 0x82, 0x82, 0x81, 0x81 },
            session.Commands.Select(command => command.CommandId));
        Assert.Contains(policy.Snapshot().Observations, observation =>
            observation.Operation == "Performance"
            && observation.Stage == "Baseline"
            && observation.ConfirmedValue == $"{performance}/Fixed");
    }

    [Fact]
    public async Task Blade18PerformanceSetters_DoNotCarryFixedFansIntoAnotherPreset()
    {
        var session = new Session { Fan = 1 };
        await using var port = Create(0x02A0, session);
        await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetPerformanceAsync(PerformancePreset.Silent, CancellationToken.None));
        await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(CustomPerformanceSettings.Default, CancellationToken.None));
        Assert.Empty(session.Writes);
        await port.SetFanModeAsync(FanMode.Automatic, CancellationToken.None);
        await port.SetCustomPerformanceAsync(CustomPerformanceSettings.Default, CancellationToken.None);
        Assert.Equal(4, session.Mode);
        Assert.Equal(0, session.Fan);
        Assert.DoesNotContain(session.Writes, command => command.CommandId == 1);
    }
}
