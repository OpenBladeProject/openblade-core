using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

// The 2024 models offer both Maximum Fans (0x02) and temporary full charge (0x04) in
// the shared 07/0F byte, so each control must refuse while the other bit is set.
public sealed partial class SourceReviewedBladeModelTests
{
    [Theory]
    [InlineData(0x02B6)]
    [InlineData(0x02B7)]
    [InlineData(0x02B8)]
    public async Task FullCharge_WithMaximumFansOnRefusesEverySharedByteWrite(int product)
    {
        const byte both = TemporaryFullChargeProtocol.TemporaryFullChargeBit | TemporaryFullChargeProtocol.MaximumFanSpeedBit;
        var session = new Session { Mode = 4, Flags = both };
        var policy = new ExperimentalFeaturesPolicy(Model(product));
        await using var port = Create(product, session, policy);
        Assert.True(await port.QueryTemporaryFullChargeAsync(default));

        foreach (Func<Task> write in new Func<Task>[]
        {
            () => port.SetTemporaryFullChargeAsync(false, default),
            () => port.SetCustomPerformanceAsync(new(CustomPerformanceLevel.Low, CustomPerformanceLevel.Low), default),
            () => port.SetPerformanceAsync(PerformancePreset.Silent, default),
            () => port.SetChargeLimitAsync(75, default),
        })
        {
            BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(write);
            Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        }

        Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);
        Assert.Equal(both, session.Flags);
        Assert.Equal((byte)4, session.Mode);
        Assert.True(policy.WritesAllowed);
    }

    [Theory]
    [InlineData(0x02B6)]
    [InlineData(0x02B7)]
    [InlineData(0x02B8)]
    public async Task FullCharge_AndMaximumFansRefuseToReplaceEachOther(int product)
    {
        var session = new Session { Mode = 4 };
        var policy = new ExperimentalFeaturesPolicy(Model(product));
        await using var port = Create(product, session, policy);
        var maximumFans = new CustomPerformanceSettings(CustomPerformanceLevel.Low, CustomPerformanceLevel.Low) { MaximumFans = true };

        await port.SetTemporaryFullChargeAsync(true, default);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetCustomPerformanceAsync(maximumFans, default));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Contains("temporary full charge", failure.Message);
        Assert.Equal(TemporaryFullChargeProtocol.TemporaryFullChargeBit, session.Flags);

        await port.SetTemporaryFullChargeAsync(false, default);
        await port.SetCustomPerformanceAsync(maximumFans, default);
        failure = await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(true, default));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Contains("maximum fan speed", failure.Message);

        Assert.Equal(TemporaryFullChargeProtocol.MaximumFanSpeedBit, session.Flags);
        Assert.Equal(new byte[] { 4, 0, 2 }, session.Commands
            .Where(command => command is { ClassId: 0x07, CommandId: 0x0F }).Select(command => command.Arguments.Span[0]));
        Assert.True(policy.WritesAllowed);
    }

    // Leaving Custom clears only Maximum Fans, so a full charge on its own survives.
    [Theory]
    [InlineData(0x02B6)]
    [InlineData(0x02B7)]
    [InlineData(0x02B8)]
    public async Task FullCharge_AloneSurvivesPresetChange(int product)
    {
        var session = new Session { Mode = 4, Flags = TemporaryFullChargeProtocol.TemporaryFullChargeBit };
        await using var port = Create(product, session);

        await port.SetPerformanceAsync(PerformancePreset.Silent, default);

        Assert.Equal((byte)5, session.Mode);
        Assert.True(await port.QueryTemporaryFullChargeAsync(default));
        Assert.DoesNotContain(session.Commands, command => command is { ClassId: 0x07, CommandId: 0x0F });
    }
}
