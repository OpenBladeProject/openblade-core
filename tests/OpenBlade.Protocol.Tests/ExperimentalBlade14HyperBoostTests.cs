using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

public sealed partial class ExperimentalThermalExpansionTests
{
    [Theory]
    [InlineData(false, 0, PerformancePreset.Balanced, 0)]
    [InlineData(true, 0, PerformancePreset.Balanced, 0)]
    [InlineData(false, 5, PerformancePreset.Silent, 1)]
    [InlineData(true, 5, PerformancePreset.Silent, 1)]
    [InlineData(false, 4, PerformancePreset.Custom, 0)]
    [InlineData(true, 4, PerformancePreset.Custom, 0)]
    public async Task Blade14HyperBoost_UsesOwnFirmwareAndBasesWithoutStaging(bool padPresent,
        byte mode, PerformancePreset baseline, byte fan)
    {
        var session = new Session { Mode = mode, Fan = fan, Cpu = 1, Gpu = 2, HyperBoostFirmware = [1, 1, 1, 3] };
        var pad = new Pad { State = padPresent ? CoolingPadConnectionState.PresentExact : CoolingPadConnectionState.Absent };
        await using var port = HyperBoostPort(session, pad, pid: 0x029D);
        Assert.Equal(DeviceFeatureAccess.ReadWrite, port.Capabilities.HyperBoostAccess);
        Assert.DoesNotContain(PerformancePreset.Performance, port.Capabilities.PerformancePresets);
        Assert.Equal(PerformancePreset.Balanced, HyperBoostCapabilityPolicy.EntryBaseMode(port.Capabilities, padPresent));
        await port.SetHyperBoostAsync(true, baseline, padPresent, CancellationToken.None);
        Assert.Equal(new byte[][] { [1, 1, 7, 0], [1, 2, 7, 0] },
            session.Writes.Select(command => command.Arguments.ToArray()).ToArray());
        Assert.True((await port.QueryPerformanceFanStateAsync(CancellationToken.None)).HyperBoostActive);
        pad.State = CoolingPadConnectionState.Absent;
        await port.SetHyperBoostAsync(false, baseline, padPresent, CancellationToken.None);
        Assert.Equal(baseline, (await port.QueryPerformanceFanStateAsync(CancellationToken.None)).Performance);
        Assert.Equal(4, session.Writes.Count());
        Assert.DoesNotContain(session.Commands, command => command.ClassId == 7 && command.CommandId == 0x0F
            || command.ClassId == 0 && command.CommandId == 0x58);
    }

    [Fact]
    public async Task Blade14HyperBoost_DefaultOverloadDoesNotInventPerformanceMode()
    {
        var session = new Session { HyperBoostFirmware = [1, 1, 1, 3] };
        await using var port = HyperBoostPort(session, new Pad { State = CoolingPadConnectionState.Absent }, pid: 0x029D);
        await port.SetHyperBoostAsync(true, CancellationToken.None);
        await port.SetHyperBoostAsync(false, CancellationToken.None);
        Assert.Equal(0, session.Mode);
        Assert.DoesNotContain(session.Writes, command => command.Arguments.Span[2] == 2);
    }

    [Fact]
    public async Task Blade14HyperBoost_RejectsUnadmittedPerformanceBaseBeforeTraffic()
    {
        var session = new Session();
        await using var port = HyperBoostPort(session, new Pad(), pid: 0x029D);
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() =>
            port.SetHyperBoostAsync(true, PerformancePreset.Performance, true, CancellationToken.None));
        Assert.Empty(session.Commands);
    }

    [Fact]
    public async Task Blade14HyperBoost_RejectsMcuImmediatelyBelowItsOwnMinimum()
    {
        var session = new Session { HyperBoostFirmware = [1, 1, 1, 2] };
        await using var port = HyperBoostPort(session, new Pad(), pid: 0x029D);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetHyperBoostAsync(true, PerformancePreset.Balanced, true, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Contains("1.1.1.3", failure.Message);
        Assert.Empty(session.Writes);
    }

    // Leaving HyperBoost restores the Custom levels, and a stored Synapse level 4 is not one
    // OpenBlade can restore. Maximum Fans must stay on too.
    [Theory]
    [InlineData(0x029D)]
    [InlineData(0x029F)]
    public async Task HyperBoostFromCustom_IsRefusedWithoutWritesWhileTheLevelsAreUnknown(int product)
    {
        var session = new Session { Mode = 4, Cpu = 4, Gpu = 2, PowerModeControlFlags = 2, HyperBoostFirmware = [9, 9, 9, 9] };
        await using var port = HyperBoostPort(session, new Pad(), pid: (ushort)product);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetHyperBoostAsync(true, PerformancePreset.Custom, true, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Contains("Choose the Custom CPU and GPU levels", failure.Message);
        Assert.Empty(session.Writes);
    }

    [Fact]
    public async Task Blade14HyperBoost_ClearsMaximumFansBeforeModeSevenLikeProduct669()
    {
        // Product 669 clears Maximum Fans before any non-Custom thermal setter.
        var session = new Session { Mode = 4, Cpu = 1, Gpu = 2, PowerModeControlFlags = 2, HyperBoostFirmware = [1, 1, 1, 3] };
        await using var port = HyperBoostPort(session, new Pad(), pid: 0x029D);
        await port.SetHyperBoostAsync(true, PerformancePreset.Custom, true, CancellationToken.None);
        Assert.Equal(0, session.PowerModeControlFlags);
        Assert.Equal(7, session.Mode);
        Assert.Equal(new byte[][] { [0], [1, 1, 7, 0], [1, 2, 7, 0] },
            session.Writes.Select(command => command.Arguments.ToArray()).ToArray());
        Assert.Equal((0x07, 0x0F), (session.Writes.First().ClassId, session.Writes.First().CommandId));
    }

    [Theory]
    [InlineData("")]
    [InlineData("00")]
    public async Task Blade14HyperBoost_MaximumFansCleanupAcceptsStatusOnlyAck(string ackHex)
    {
        var session = new Session { Mode = 4, Cpu = 1, Gpu = 2, PowerModeControlFlags = 2, HyperBoostFirmware = [1, 1, 1, 3], MaximumAckPayloadOverride = Convert.FromHexString(ackHex) };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029D));
        await using var port = HyperBoostPort(session, new Pad(), policy, pid: 0x029D);

        await port.SetHyperBoostAsync(true, PerformancePreset.Custom, true, CancellationToken.None);

        Assert.Equal(0, session.PowerModeControlFlags);
        Assert.Equal(7, session.Mode);
        Assert.True(policy.WritesAllowed);
        Assert.True(session.Writes.First().AllowVariableResponseLength);
    }

    public enum StopAfterCleanup
    {
        PadAdmissionLost,
        ExactHostLost,
        NativeGuardRefusal,
    }

    [Theory]
    [InlineData(StopAfterCleanup.PadAdmissionLost)]
    [InlineData(StopAfterCleanup.ExactHostLost)]
    [InlineData(StopAfterCleanup.NativeGuardRefusal)]
    public async Task Blade14HyperBoost_KnownStopAfterConfirmedCleanupReportsTheClearedFlag(StopAfterCleanup stop)
    {
        // The cleanup is confirmed and mode 7 was never sent: the state is known,
        // so writes stay allowed, every such stop names the cleared flag, and
        // the service can reapply the saved Custom intent.
        var session = new Session { Mode = 4, Cpu = 1, Gpu = 2, PowerModeControlFlags = 2, HyperBoostFirmware = [1, 1, 1, 3] };
        var pad = new Pad();
        var policy = new ExperimentalFeaturesPolicy(Model(0x029D));
        bool hostPresent = true;
        session.BeforeSubmission = command =>
        {
            bool cleanupConfirmed = session.Writes.Any(item => item.ClassId == 0x07 && item.CommandId == 0x0F);
            if (stop == StopAfterCleanup.NativeGuardRefusal ? command.ClassId == 0x0D && command.CommandId == 0x02
                : command.ClassId == 0x07 && command.CommandId == 0x8F && cleanupConfirmed)
            {
                if (stop == StopAfterCleanup.ExactHostLost)
                {
                    hostPresent = false;
                }
                else
                {
                    pad.State = CoolingPadConnectionState.Absent;
                }
            }
        };
        await using var port = new ExperimentalBladePort(session, new(), Model(0x029D), policy, () => hostPresent,
            () => PowerSource.ExternalUnknown, coolingPadDiscovery: pad);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetHyperBoostAsync(true, PerformancePreset.Custom, true, CancellationToken.None));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.EndsWith(ExperimentalBladePort.MaximumFansClearedForHyperBoostNotice, failure.Message, StringComparison.Ordinal);
        Assert.True(failure.MaximumFansClearedBeforeFailure);
        Assert.True(policy.WritesAllowed);
        Assert.Equal(0, session.PowerModeControlFlags);
        Assert.Equal(4, session.Mode);
        Assert.Equal(new byte[][] { [0] }, session.Writes.Select(command => command.Arguments.ToArray()).ToArray());
    }

    [Fact]
    public async Task Blade14HyperBoost_UnconfirmedCleanupStaysIndeterminate()
    {
        var session = new Session { Mode = 4, Cpu = 1, Gpu = 2, PowerModeControlFlags = 2, HyperBoostFirmware = [1, 1, 1, 3], IgnoreMaximum = true };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029D));
        await using var port = HyperBoostPort(session, new Pad(), policy, pid: 0x029D);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetHyperBoostAsync(true, PerformancePreset.Custom, true, CancellationToken.None));

        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(failure.MaximumFansClearedBeforeFailure);
        Assert.DoesNotContain(ExperimentalBladePort.MaximumFansClearedForHyperBoostNotice, failure.Message, StringComparison.Ordinal);
        Assert.False(policy.WritesAllowed);
        Assert.Equal(4, session.Mode);
        Assert.DoesNotContain(session.Writes, command => command.ClassId == 0x0D);
    }

    [Fact]
    public async Task HyperBoost_ModelWithoutMaximumFansIntentRefusesToClearTheFlag()
    {
        // Every shipped HyperBoost model admits Maximum Fans, so this guard is
        // reached only through a synthetic exact-product policy without it.
        ExperimentalBladeModel synthetic = Model(0x029D) with
        {
            ThermalPolicy = new SourceReviewedThermalPolicy("synthetic", EvidenceSources: [],
                Presets: [new(PerformancePreset.Balanced, null), new(PerformancePreset.Custom, null)],
                SupportsMaximumFans: false, SupportsCpuBoost: false, SupportsGpuBoost: false, SupportsOrdinaryExternalPower: false,
                Lighting: SourceReviewedLighting.None, KeyboardEffects: null, SupportsGpuWattageSelector: false,
                SupportsHostGamingMode: false, ObservedFeatures: []),
        };
        var session = new Session { Mode = 4, Cpu = 1, Gpu = 2, PowerModeControlFlags = 2, HyperBoostFirmware = [1, 1, 1, 3] };
        var policy = new ExperimentalFeaturesPolicy(synthetic);
        await using var port = new ExperimentalBladePort(session, new(), synthetic, policy, () => true,
            () => PowerSource.ExternalUnknown, coolingPadDiscovery: new Pad());
        Assert.False(port.Capabilities.CustomPerformance!.SupportsMaximumFans);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetHyperBoostAsync(true, PerformancePreset.Custom, true, CancellationToken.None));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Contains("cannot restore", failure.Message, StringComparison.Ordinal);
        Assert.Equal(2, session.PowerModeControlFlags);
        Assert.Empty(session.Writes);
        Assert.True(policy.WritesAllowed);
    }

    [Theory]
    [InlineData(3)]
    [InlineData(6)]
    [InlineData(10)]
    public async Task Blade14HyperBoost_MaximumFansWithOtherPowerOptionsBlocksWithoutClearing(byte flags)
    {
        var session = new Session { Mode = 4, Cpu = 1, Gpu = 2, PowerModeControlFlags = flags, HyperBoostFirmware = [1, 1, 1, 3] };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029D));
        await using var port = HyperBoostPort(session, new Pad(), policy, pid: 0x029D);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetHyperBoostAsync(true, PerformancePreset.Custom, true, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Contains("maximum fans", failure.Message);
        Assert.Equal(flags, session.PowerModeControlFlags);
        Assert.Empty(session.Writes);
        Assert.True(policy.WritesAllowed);
    }

    [Fact]
    public async Task Blade14HyperBoost_KeepsOtherPowerFlagsWithoutWholeByteWrites()
    {
        var session = new Session { PowerModeControlFlags = 1 };
        await using var port = HyperBoostPort(session, new Pad(), pid: 0x029D);
        await port.SetHyperBoostAsync(true, PerformancePreset.Balanced, true, CancellationToken.None);
        Assert.Equal(1, session.PowerModeControlFlags);
        Assert.Equal(2, session.Writes.Count());
        Assert.All(session.Writes, command => Assert.Equal(0x0D, command.ClassId));
    }

    [Fact]
    public async Task Blade14HyperBoost_AmbiguousSecondSelectorPausesWithoutReplay()
    {
        var session = new Session { FailModeWrite = 2 };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029D));
        await using var port = HyperBoostPort(session, new Pad { State = CoolingPadConnectionState.Absent }, policy, pid: 0x029D);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetHyperBoostAsync(true, PerformancePreset.Balanced, false, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.Equal(2, session.Writes.Count());
        Assert.False(policy.WritesAllowed);
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() =>
            port.SetHyperBoostAsync(true, PerformancePreset.Balanced, false, CancellationToken.None));
        Assert.Equal(2, session.Writes.Count());
    }

    [Theory]
    [InlineData(PowerSource.Battery, 0, 17, 6)]
    [InlineData(PowerSource.UsbC, 7, 17, 0)]
    public async Task Blade14HyperBoost_LowPowerExitUsesOwnBalancedMapping(PowerSource source,
        byte actual, byte recommended, byte mode)
    {
        var session = new Session { Mode = 7, AdapterPowerPayload = [actual, recommended] };
        await using var port = HyperBoostPort(session, new Pad(), power: () => source, pid: 0x029D);
        await port.SetHyperBoostAsync(false, PerformancePreset.Balanced, true, CancellationToken.None);
        Assert.Equal(mode, session.Mode);
        Assert.Equal(FanMode.Automatic, (await port.QueryPerformanceFanStateAsync(CancellationToken.None)).Fans);
        Assert.Equal(2, session.Writes.Count());
    }
}
