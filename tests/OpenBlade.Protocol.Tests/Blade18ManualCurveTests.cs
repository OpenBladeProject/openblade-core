using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

public sealed partial class ExperimentalThermalExpansionTests
{
    [Fact]
    public async Task Blade18ManualCurve_EntersBalancedManualModeAtMaximumLinkedTarget()
    {
        var session = new Session { FirstTarget = 30, SecondTarget = 30 };
        var fanAtTargetSet = new List<byte>();
        session.BeforeSubmission = command =>
        {
            if (command.ClassId == 0x0D && command.CommandId == 0x01) { fanAtTargetSet.Add(session.Fan); }
        };
        await using var port = Create(0x02A0, session);

        await port.SetFanControlAsync(
            new FanControlSettings(FanMode.ManualCurve, 3000, ManualFanCurve.Default),
            CancellationToken.None);

        Assert.Equal(0, session.Mode);
        Assert.Equal(1, session.Fan);
        Assert.Equal(38, session.FirstTarget);
        Assert.Equal(38, session.SecondTarget);
        // The maximum targets are written while the flags are still Automatic.
        Assert.Equal(
            new byte[] { 0x01, 0x01, 0x02, 0x02 },
            session.Writes.Select(command => command.CommandId));
        Assert.Equal(new byte[] { 0, 0 }, fanAtTargetSet);
    }

    [Fact]
    public async Task Blade18ManualCurveContinuation_PreservesIndependentZoneTargets()
    {
        var session = new Session
        {
            Fan = 1,
            FirstTarget = 38,
            SecondTarget = 38,
        };
        await using var port = Create(0x02A0, session);

        await port.SetFanTargetsAsync(2600, 3400, CancellationToken.None);

        Assert.Equal(26, session.FirstTarget);
        Assert.Equal(34, session.SecondTarget);
        Assert.Equal(
            new byte[] { 0x01, 0x01 },
            session.Writes.Select(command => command.CommandId));
        Assert.Equal(new byte[] { 26, 34 },
            session.Writes.Select(command => command.Arguments.Span[2]));
    }

    [Fact]
    public async Task Blade18ManualCurveContinuation_StillRejectsOutOfRangeInputBeforeTraffic()
    {
        var session = new Session { Fan = 1 };
        await using var port = Create(0x02A0, session);

        await Assert.ThrowsAsync<CapabilityUnavailableException>(() =>
            port.SetFanTargetsAsync(2100, 3400, CancellationToken.None));

        Assert.Empty(session.Commands);
    }

    [Fact]
    public async Task Blade18ManualCurve_EntersCurrentSilentAtItsMaximumWithoutPresetReset()
    {
        var session = new Session
        {
            Mode = 5,
            FirstTarget = 45,
            SecondTarget = 45,
        };
        await using var port = Create(0x02A0, session);

        await port.SetFanControlAsync(
            new FanControlSettings(FanMode.ManualCurve, 4500, ManualFanCurve.Default), CancellationToken.None);

        Assert.Equal(5, session.Mode);
        Assert.Equal(1, session.Fan);
        Assert.Equal((53, 53), ((int)session.FirstTarget, (int)session.SecondTarget));
        Assert.All(session.Writes.Where(command => command.CommandId == 0x02),
            command => Assert.Equal(5, command.Arguments.Span[2]));
    }
}
