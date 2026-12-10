using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

public sealed partial class ExperimentalThermalExpansionTests
{
    [Theory]
    [InlineData(0x029F, true, true, true)]
    [InlineData(0x029D, false, true, true)]
    [InlineData(0x02C5, false, false, true)]
    [InlineData(0x0255, false, false, true)]
    [InlineData(0x02A0, true, true, true)]
    public void Capabilities_AdmitOnlyExactModelCommands(int pid, bool boost, bool maximum, bool fixedFans)
    {
        DeviceCapabilities caps = ExperimentalBladePort.CreateCapabilities(Model(pid), true);
        Assert.True(caps.CustomPerformance!.IsWellFormed);
        Assert.Contains(PerformancePreset.Custom, caps.PerformancePresets);
        Assert.Equal(boost, caps.CustomPerformance!.Supports(new(CustomPerformanceLevel.Boost, CustomPerformanceLevel.High)));
        Assert.Equal(boost, caps.CustomPerformance.Supports(new(CustomPerformanceLevel.High, CustomPerformanceLevel.High)));
        Assert.Equal(maximum, caps.CustomPerformance.SupportsMaximumFans);
        Assert.Equal(fixedFans, caps.FanModes.Contains(FanMode.Fixed));
        Assert.Equal(fixedFans, caps.ReportsPerformanceWithManualFans);
        Assert.False(caps.SupportsManualFansOnLimitedPower);
        Assert.True(caps.FanModes.Contains(FanMode.ManualCurve));
        Assert.False(ExperimentalBladePort.CreateCapabilities(Model(pid), false).PerformancePresets.Any());
        Assert.False(ExperimentalBladePort.CreateCapabilities(Model(pid), false).ReportsPerformanceWithManualFans);
    }

    [Fact]
    public async Task Blade16_CustomBoostHighAndMaximumFans_RoundTripAndPreserveFlagOnLevelChange()
    {
        var session = new Session { Mode = 4, MaximumFans = true };
        await using var port = Create(0x029F, session);
        var target = new CustomPerformanceSettings(CustomPerformanceLevel.Boost, CustomPerformanceLevel.High)
        {
            MaximumFans = true,
        };
        await port.SetCustomPerformanceAsync(target, CancellationToken.None);
        Assert.Equal(target, (await port.QueryPerformanceFanStateAsync(CancellationToken.None)).CustomPerformance);
        Assert.DoesNotContain(session.Commands, item => item.ClassId == 7 && item.CommandId == 0x0F);
        await port.SetCustomPerformanceAsync(target with { MaximumFans = false }, CancellationToken.None);
        Assert.False(session.MaximumFans);
        Assert.Single(session.Commands, item => item.ClassId == 7 && item.CommandId == 0x0F);
    }

    [Theory]
    [InlineData(0x029D)]
    [InlineData(0x02C5)]
    [InlineData(0x0255)]
    public async Task OtherModels_RejectBoostAndHighHighBeforeTraffic(int pid)
    {
        var session = new Session();
        await using var port = Create(pid, session);
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetCustomPerformanceAsync(
            new(CustomPerformanceLevel.Boost, CustomPerformanceLevel.High), CancellationToken.None));
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetCustomPerformanceAsync(
            new(CustomPerformanceLevel.High, CustomPerformanceLevel.High), CancellationToken.None));
        Assert.Empty(session.Commands);
    }

    [Theory]
    [InlineData(0x029D)]
    [InlineData(0x02C5)]
    [InlineData(0x0255)]
    public async Task NewCustomProfiles_ConfirmStoredLevelsEntryAndEachChange(int pid)
    {
        var session = new Session();
        await using var port = Create(pid, session);
        await port.SetCustomPerformanceAsync(CustomPerformanceSettings.Default, CancellationToken.None);
        Assert.Equal(4, session.Mode);
        Assert.Equal(1, session.Cpu);
        Assert.Equal(2, session.Gpu);
        // Only 029D admits Custom Maximum Fans here; it reads Power Mode Control but writes nothing.
        Assert.DoesNotContain(session.Commands, item => item.ClassId == 7 && item.CommandId is not (0x8C or 0x8F));
        Assert.DoesNotContain(session.Writes, item => item.ClassId == 7);
        Assert.Equal(pid == 0x029D, session.Commands.Any(item => item.ClassId == 7 && item.CommandId == 0x8F));
    }

    [Fact]
    public async Task Gaming_UsesCodeOneOnBlade15()
    {
        var session = new Session();
        await using var port = Create(0x0255, session);
        await port.SetPerformanceAsync(PerformancePreset.Performance, CancellationToken.None);
        Assert.Equal(1, session.Mode);
        Assert.All(session.Commands.Where(item => item.CommandId == 2), item => Assert.Equal(1, item.Arguments.Span[2]));
    }

    [Theory]
    [InlineData(0x029F, PerformancePreset.Balanced)]
    [InlineData(0x029F, PerformancePreset.Silent)]
    [InlineData(0x029F, PerformancePreset.Performance)]
    [InlineData(0x029D, PerformancePreset.Balanced)]
    [InlineData(0x029D, PerformancePreset.Silent)]
    public async Task PresetChanges_PreserveFixedFlagAndIndependentTargets(int pid, PerformancePreset preset)
    {
        var session = new Session { Mode = 4, Fan = 1, FirstTarget = 30, SecondTarget = 40 };
        await using var port = Create(pid, session);
        await port.SetPerformanceAsync(preset, CancellationToken.None);
        ProductionPerformanceFanState readback = await port.QueryPerformanceFanStateAsync(CancellationToken.None);
        Assert.Equal(preset, readback.Performance);
        Assert.Equal(FanMode.Fixed, readback.Fans);
        Assert.Equal(30, session.FirstTarget);
        Assert.Equal(40, session.SecondTarget);
        Assert.Equal(2, session.Writes.Count());
        Assert.All(session.Writes, command => Assert.Equal(1, command.Arguments.Span[3]));
    }

    [Fact]
    public async Task PresetChange_UnexpectedFixedTargetChangePausesWrites()
    {
        var session = new Session { Mode = 4, Fan = 1, ResetTargetsOnModeWrite = true };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029F));
        await using var port = Create(0x029F, session, policy);
        BladeWriteException error = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetPerformanceAsync(PerformancePreset.Silent, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.Indeterminate, error.SubmissionState);
        Assert.False(policy.WritesAllowed);
        Assert.Equal(2, session.Writes.Count());
    }

    [Theory]
    [InlineData(PerformancePreset.BatterySaver, 3)]
    [InlineData(PerformancePreset.BatteryBalanced, 6)]
    public async Task BatteryModes_UseExactBlade14Codes(PerformancePreset preset, byte wire)
    {
        var session = new Session { Mode = 6 };
        await using var port = Create(0x02C5, session, power: () => PowerSource.Battery);
        await port.SetPerformanceAsync(preset, CancellationToken.None);
        Assert.Equal(wire, session.Mode);
    }

    [Fact]
    public async Task BatteryMode_PowerLossAtNativeSubmissionStopsWithoutWrite()
    {
        var session = new Session { Mode = 6 };
        PowerSource power = PowerSource.Battery;
        session.BeforeSubmission = command =>
        {
            if (command.CommandId == 2)
            {
                power = PowerSource.PluggedIn;
            }
        };
        var policy = new ExperimentalFeaturesPolicy(Model(0x02C5));
        await using var port = Create(0x02C5, session, policy, () => power);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetPerformanceAsync(PerformancePreset.BatterySaver, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
        Assert.True(policy.WritesAllowed);
    }

    [Theory]
    [InlineData(0x029F, 2000)]
    [InlineData(0x029D, 2200)]
    public async Task FixedFans_PreserveCustomAndReadTargetsSeparatelyFromActualRpm(int pid, int minimum)
    {
        var session = new Session { Mode = 4 };
        await using var port = Create(pid, session);
        await port.SetFanTargetsAsync(minimum, 5000, CancellationToken.None);
        Assert.Equal(4, session.Mode);
        Assert.Equal(1, session.Fan);
        Assert.Equal(minimum / 100, session.FirstTarget);
        Assert.Equal(50, session.SecondTarget);
        Assert.DoesNotContain(session.Commands, item => item.CommandId == 0x88);
        await port.SetFanModeAsync(FanMode.Automatic, CancellationToken.None);
        Assert.Equal(4, session.Mode);
        Assert.Equal(0, session.Fan);
    }

    [Theory]
    [InlineData(0x029F, PowerSource.Battery, 0x00, 0x11)]
    [InlineData(0x029D, PowerSource.Battery, 0x00, 0x11)]
    public async Task FixedFans_AdmitSourceMatchedBatteryWithoutChangingPreset(
        int pid,
        PowerSource source,
        byte adapterActual,
        byte adapterRecommended)
    {
        int minimum = pid == 0x029F ? 2000 : 2200;
        var session = new Session
        {
            Mode = 0,
            AdapterPowerPayload = [adapterActual, adapterRecommended],
        };
        await using var port = Create(pid, session, power: () => source);

        await port.SetFanTargetsAsync(minimum, 5000, CancellationToken.None);

        Assert.Equal(6, session.Mode);
        Assert.Equal(1, session.Fan);
        Assert.Equal(minimum / 100, session.FirstTarget);
        Assert.Equal(50, session.SecondTarget);
    }

    [Theory]
    [InlineData(0x029F, PowerSource.UsbC)]
    [InlineData(0x029D, PowerSource.UsbC)]
    [InlineData(0x029F, PowerSource.ExternalUnknown)]
    [InlineData(0x029D, PowerSource.ExternalUnknown)]
    public async Task FixedFans_LimitedExternalRetainsExistingManualCapabilityBoundary(int pid, PowerSource source)
    {
        var session = new Session { AdapterPowerPayload = [0x07, 0x11] };
        await using var port = Create(pid, session, power: () => source);
        BladeWriteException error = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanTargetsAsync(pid == 0x029F ? 2000 : 2200, 5000, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, error.SubmissionState);
        Assert.Empty(session.Writes);
        if (source == PowerSource.UsbC) { Assert.Empty(session.Commands); }
        else { Assert.Contains(session.Commands, command => command.CommandId == 0x8C); }
    }

    [Theory]
    [InlineData(0x029F)]
    [InlineData(0x029D)]
    public async Task FixedFans_RawWindowsExternalPresenceUsesFreshFullPowerClassification(int pid)
    {
        var session = new Session { AdapterPowerPayload = [0x11, 0x11], Mode = 5 };
        await using var port = Create(pid, session, power: () => PowerSource.ExternalUnknown);
        await port.SetFanTargetsAsync(pid == 0x029F ? 2000 : 2200, 5000, default);
        Assert.Equal(5, session.Mode);
        Assert.Equal(1, session.Fan);
        Assert.Equal(4, session.Writes.Count());
    }

    [Theory]
    [InlineData(0x029F)]
    [InlineData(0x02A0)]
    public async Task LimitedExternal_PreservesAutomaticPresetAndCustomMaximumFansCapabilities(int pid)
    {
        var session = new Session { AdapterPowerPayload = [0x02, 0x11] };
        await using var port = Create(pid, session, power: () => PowerSource.UsbC);
        await port.SetPerformanceAsync(PerformancePreset.Silent, default);
        Assert.Equal(5, session.Mode);
        Assert.Equal(0, session.Fan);
        await port.SetCustomPerformanceAsync(new(CustomPerformanceLevel.Medium, CustomPerformanceLevel.High)
        {
            MaximumFans = true,
        }, default);
        Assert.Equal(4, session.Mode);
        Assert.Equal(0, session.Fan);
        Assert.True(session.MaximumFans);
        Assert.False(port.Capabilities.SupportsManualFansOnLimitedPower);
        Assert.Equal(AdapterPowerState.UsbCPower45W, await port.QueryAdapterPowerStateAsync(default));
    }

    [Theory]
    [InlineData(0x029F)]
    [InlineData(0x029D)]
    public async Task AutomaticFans_AdmitUsbCHandback(int pid)
    {
        var session = new Session
        {
            Fan = 1,
            AdapterPowerPayload = [0x07, 0x11],
        };
        await using var port = Create(pid, session, power: () => PowerSource.UsbC);

        await port.SetFanModeAsync(FanMode.Automatic, CancellationToken.None);

        Assert.Equal(0, session.Fan);
        Assert.All(session.Writes.Where(command => command.CommandId == 0x02),
            command => Assert.Equal(0, command.Arguments.Span[3]));
    }

    [Fact]
    public async Task FixedFans_KnownSourceChangeAtNativeSubmissionStopsWithoutWrite()
    {
        PowerSource source = PowerSource.Battery;
        var session = new Session { AdapterPowerPayload = [0x00, 0x11] };
        session.BeforeSubmission = command =>
        {
            if (command.CommandId == 0x02)
            {
                source = PowerSource.UsbC;
            }
        };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029F));
        await using var port = Create(0x029F, session, policy, () => source);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanTargetsAsync(2000, 5000, CancellationToken.None));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
        Assert.True(policy.WritesAllowed);
    }

    [Fact]
    public async Task IgnoredTarget_StopsBeforeOtherZoneAndRequiresReadOnlyRecovery()
    {
        var session = new Session { Fan = 1, IgnoreFanTargets = true };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029F));
        await using var port = Create(0x029F, session, policy);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanTargetsAsync(3000, 4000, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.Single(session.Writes);
        Assert.False(policy.WritesAllowed);
        int writes = session.Writes.Count();
        await port.QueryPerformanceFanStateAsync(CancellationToken.None);
        Assert.Equal(writes, session.Writes.Count());
    }

    [Theory]
    [InlineData(0x029F, 4)]
    [InlineData(0x029D, 4)]
    [InlineData(0x029F, 5)]
    [InlineData(0x029D, 0)]
    public async Task CustomLevels_PreserveAdmittedFixedFlagAndTargets(int pid, byte initialMode)
    {
        var session = new Session { Mode = initialMode, Fan = 1, FirstTarget = 30, SecondTarget = 40 };
        await using var port = Create(pid, session);
        await port.SetCustomPerformanceAsync(CustomPerformanceSettings.Default, CancellationToken.None);

        ProductionPerformanceFanState confirmed = await port.QueryPerformanceFanStateAsync(CancellationToken.None);
        Assert.Equal(PerformancePreset.Custom, confirmed.Performance);
        Assert.Equal(FanMode.Fixed, confirmed.Fans);
        Assert.Equal(CustomPerformanceSettings.Default, confirmed.CustomPerformance);
        Assert.Equal(30, session.FirstTarget);
        Assert.Equal(40, session.SecondTarget);
        RazerCommandSpec[] modeWrites = session.Writes.Where(item => item.CommandId == 2).ToArray();
        Assert.Equal(initialMode == 4 ? 0 : 2, modeWrites.Length);
        Assert.All(modeWrites, item => Assert.Equal(1, item.Arguments.Span[3]));
        Assert.DoesNotContain(session.Writes, item => item.CommandId == 1);
    }

    [Theory]
    [InlineData(4)]
    [InlineData(5)]
    public async Task MaximumFans_FixedBaselineRejectsBeforeAnyWrite(byte initialMode)
    {
        var session = new Session { Mode = initialMode, Fan = 1 };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029F));
        await using var port = Create(0x029F, session, policy);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(CustomPerformanceSettings.Default with { MaximumFans = true }, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
        Assert.True(policy.WritesAllowed);
    }

    [Fact]
    public async Task CustomEntry_UnexpectedTargetChangePausesWithoutChangingLevels()
    {
        var session = new Session { Fan = 1, ResetTargetsOnModeWrite = true };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029F));
        await using var port = Create(0x029F, session, policy);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(CustomPerformanceSettings.Default, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        Assert.DoesNotContain(session.Writes, item => item.CommandId == 7);
    }

    [Theory]
    [InlineData(0x029F, "")]
    [InlineData(0x029F, "00")]
    [InlineData(0x029F, "02")]
    [InlineData(0x02A0, "")]
    [InlineData(0x02A0, "00")]
    [InlineData(0x02A0, "02")]
    public async Task SourceBackedMaximumFans_BoundedStatusAckConfirmsWithIndependentGet(
        int pid,
        string ackHex)
    {
        var session = new Session
        {
            Mode = 4,
            MaximumAckPayloadOverride = Convert.FromHexString(ackHex),
        };
        await using var port = Create(pid, session);

        await port.SetCustomPerformanceAsync(
            CustomPerformanceSettings.Default with { MaximumFans = true }, CancellationToken.None);

        Assert.True(session.MaximumFans);
        RazerCommandSpec setter = Assert.Single(session.Writes,
            command => command.ClassId == 0x07 && command.CommandId == 0x0F);
        Assert.True(setter.AllowVariableResponseLength);
        Assert.NotNull(setter.PayloadValidator);
        Assert.True(setter.PayloadValidator(Array.Empty<byte>()));
        Assert.True(setter.PayloadValidator(new byte[] { 0 }));
        Assert.False(setter.PayloadValidator(new byte[] { 0, 0 }));
        int setterIndex = session.Commands.IndexOf(setter);
        Assert.Contains(session.Commands.Skip(setterIndex + 1),
            command => command.ClassId == 0x07 && command.CommandId == 0x8F);
        Assert.Equal(1, session.MaximumSetAttempts);
    }


    [Fact]
    public async Task Blade18MaximumFans_OversizedAckPausesWithoutReplay()
    {
        var session = new Session { Mode = 4, MaximumAckPayloadOverride = [0, 0] };
        var policy = new ExperimentalFeaturesPolicy(Model(0x02A0));
        await using var port = Create(0x02A0, session, policy);
        var requested = CustomPerformanceSettings.Default with { MaximumFans = true };

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(requested, CancellationToken.None));

        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        Assert.Equal(1, session.MaximumSetAttempts);
        int commandCount = session.Commands.Count;
        BladeWriteException blocked = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(requested, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, blocked.SubmissionState);
        Assert.Equal(commandCount, session.Commands.Count);
        Assert.Equal(1, session.MaximumSetAttempts);
    }

    [Theory]
    [InlineData(HidProtocolValidationFailure.Status)]
    [InlineData(HidProtocolValidationFailure.TransactionMismatch)]
    public async Task Blade18MaximumFans_StatusOrCorrelationFailurePausesWithoutReplay(
        HidProtocolValidationFailure protocolFailure)
    {
        var session = new Session { Mode = 4, MaximumAckProtocolFailure = protocolFailure };
        var policy = new ExperimentalFeaturesPolicy(Model(0x02A0));
        await using var port = Create(0x02A0, session, policy);
        var requested = CustomPerformanceSettings.Default with { MaximumFans = true };

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(requested, CancellationToken.None));

        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        Assert.Equal(1, session.MaximumSetAttempts);
        int commandCount = session.Commands.Count;
        await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(requested, CancellationToken.None));
        Assert.Equal(commandCount, session.Commands.Count);
        Assert.Equal(1, session.MaximumSetAttempts);
    }

    [Fact]
    public async Task MaximumFlagAckWithoutApplication_PausesWritesWithoutReplay()
    {
        var session = new Session { Mode = 4, IgnoreMaximum = true, MaximumAckPayloadOverride = [] };
        var policy = new ExperimentalFeaturesPolicy(Model(0x02A0));
        await using var port = Create(0x02A0, session, policy);
        var requested = CustomPerformanceSettings.Default with { MaximumFans = true };

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(requested, CancellationToken.None));

        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        Assert.Equal(1, session.MaximumSetAttempts);
        int commandCount = session.Commands.Count;
        await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(requested, CancellationToken.None));
        Assert.Equal(commandCount, session.Commands.Count);
        Assert.Equal(1, session.MaximumSetAttempts);
    }

    [Theory]
    [InlineData("")]
    [InlineData("10")]
    public async Task Blade18MaximumFans_MalformedIndependentGetPausesWithoutReplay(string payloadHex)
    {
        var session = new Session
        {
            Mode = 4,
            MaximumAckPayloadOverride = [],
            MaximumReadbackPayloadOverride = Convert.FromHexString(payloadHex),
        };
        var policy = new ExperimentalFeaturesPolicy(Model(0x02A0));
        await using var port = Create(0x02A0, session, policy);
        var requested = CustomPerformanceSettings.Default with { MaximumFans = true };

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(requested, CancellationToken.None));

        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        Assert.Equal(1, session.MaximumSetAttempts);
        int commandCount = session.Commands.Count;
        await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(requested, CancellationToken.None));
        Assert.Equal(commandCount, session.Commands.Count);
        Assert.Equal(1, session.MaximumSetAttempts);
    }

    [Theory]
    [InlineData(8, false)]
    [InlineData(10, true)]
    [InlineData(4, false)]
    [InlineData(1, false)]
    public async Task MaximumFans_ReadsOnlyItsBitFromSharedPowerModeControl(byte flags, bool expected)
    {
        var session = new Session { Mode = 4, PowerModeControlFlags = flags };
        await using var port = Create(0x029F, session);
        Assert.Equal(expected, (await port.QueryPerformanceFanStateAsync(CancellationToken.None)).CustomPerformance!.MaximumFans);
        Assert.Empty(session.Writes);
    }

    [Theory]
    [InlineData("10")]
    [InlineData("80")]
    [InlineData("")]
    [InlineData("0000")]
    public async Task MaximumFans_RejectsUnknownBitsAndWrongPayloadLengths(string hex)
    {
        var session = new Session { Mode = 4, PowerModePayloadOverride = Convert.FromHexString(hex) };
        await using var port = Create(0x029F, session);
        RazerProtocolException error = await Assert.ThrowsAsync<RazerProtocolException>(() =>
            port.QueryPerformanceFanStateAsync(CancellationToken.None));
        Assert.Equal(DeviceStateQuery.PerformanceAndFans, error.StateQuery);
        Assert.Equal([(0x07, 0x8F, FirmwareQueryOutcome.ContentRejected)], session.RetainedQueryFailures);
        Assert.Empty(session.Writes);
    }

    [Theory]
    [InlineData(0x029F, 8)]
    [InlineData(0x029F, 10)]
    [InlineData(0x029F, 4)]
    [InlineData(0x029F, 1)]
    [InlineData(0x02A0, 8)]
    [InlineData(0x02A0, 10)]
    [InlineData(0x02A0, 4)]
    [InlineData(0x02A0, 1)]
    public async Task MaximumFans_OtherPowerModeBitsBlockBeforeAnyCustomWrite(int pid, byte flags)
    {
        var session = new Session { Mode = 4, PowerModeControlFlags = flags };
        var policy = new ExperimentalFeaturesPolicy(Model(pid));
        await using var port = Create(pid, session, policy);
        var desired = CustomPerformanceSettings.Default with { MaximumFans = (flags & 2) == 0 };
        BladeWriteException error = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(desired, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, error.SubmissionState);
        Assert.Empty(session.Writes);
        Assert.Equal(flags, session.PowerModeControlFlags);
        Assert.True(policy.WritesAllowed);
    }

    [Fact]
    public async Task MaximumFans_FreshGuardRejectsOtherBitArrivingAfterLevelChanges()
    {
        var session = new Session { Mode = 4 };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029F));
        session.BeforeSubmission = command =>
        {
            if (command.ClassId == 7 && command.CommandId == 0x8F && session.Writes.Any())
            {
                session.PowerModeControlFlags = 8;
            }
        };
        await using var port = Create(0x029F, session, policy);
        BladeWriteException error = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(CustomPerformanceSettings.Default with { MaximumFans = true }, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.Indeterminate, error.SubmissionState);
        Assert.DoesNotContain(session.Writes, command => command.ClassId == 7 && command.CommandId == 0x0F);
        Assert.Equal(8, session.PowerModeControlFlags);
        Assert.False(policy.WritesAllowed);
    }

    [Theory]
    [InlineData(8)]
    [InlineData(10)]
    public async Task CustomLevels_PreserveOtherPowerModeBitsWithoutMaximumFanWrite(byte flags)
    {
        var session = new Session { Mode = 4, PowerModeControlFlags = flags };
        await using var port = Create(0x029F, session);
        await port.SetCustomPerformanceAsync(CustomPerformanceSettings.Default with { MaximumFans = (flags & 2) != 0 },
            CancellationToken.None);
        Assert.Equal(flags, session.PowerModeControlFlags);
        Assert.DoesNotContain(session.Writes, command => command.ClassId == 7);
    }

    [Fact]
    public async Task MaximumFans_BlocksConflictingFixedTargetBeforeWrite()
    {
        var session = new Session { Mode = 4, MaximumFans = true };
        await using var port = Create(0x029F, session);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanTargetsAsync(3000, 3000, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
    }

    [Theory]
    [InlineData(0)]
    [InlineData(2)]
    [InlineData(5)]
    public async Task FixedTargets_RejectObservedMaximumFlagOutsideCustomBeforeWrites(byte mode)
    {
        var session = new Session { Mode = mode, MaximumFans = true };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029F));
        await using var port = Create(0x029F, session, policy);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanTargetsAsync(3000, 3000, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
        Assert.True(session.MaximumFans);
        Assert.True(policy.WritesAllowed);
        Assert.Contains(policy.Snapshot().Observations, item => item.Operation == "MaximumFans"
            && item.ConfirmedValue!.Contains("MaximumFans=True", StringComparison.Ordinal));
    }

    // A Fixed baseline's stored targets are its restoration baseline.
    [Fact]
    public async Task InvalidStoredFanTarget_RetainsFailureReplyWithoutWriting()
    {
        var session = new Session { Fan = 1, FirstTarget = 0 };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029F));
        await using var port = Create(0x029F, session, policy);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanTargetsAsync(3000, 3000, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
        Assert.Equal([(0x0D, 0x81, FirmwareQueryOutcome.ContentRejected)], session.RetainedQueryFailures);
        // The rejected replies stay in the exported observation for diagnosis.
        Assert.Contains(policy.Snapshot().Observations, item => item.Operation == "FanTargets"
            && item.FailureCategory == "OutsideRepresentableTargets"
            && item.ConfirmedValue == "Reply1=000100;Reply2=000219");
    }

    // Entry from Automatic with admitted stored targets keeps the old order,
    // flags then targets, with no extra target write or exact re-read.
    [Fact]
    public async Task AutomaticFixedEntry_AdmittedStoredTargetsKeepFlagsThenTargets()
    {
        var session = new Session();
        var fanAtTargetSet = new List<byte>();
        session.BeforeSubmission = command =>
        {
            if (command.ClassId == 0x0D && command.CommandId == 0x01) { fanAtTargetSet.Add(session.Fan); }
        };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029F));
        await using var port = Create(0x029F, session, policy);

        await port.SetFanTargetsAsync(3000, 3000, CancellationToken.None);

        Assert.Equal(new byte[] { 0x02, 0x02, 0x01, 0x01 }, session.Writes.Select(command => command.CommandId));
        Assert.Equal(new byte[] { 1, 1 }, fanAtTargetSet);
        Assert.Equal(6, session.Commands.Count(command => command.ClassId == 0x0D && command.CommandId == 0x81));
        Assert.Equal((30, 30), ((int)session.FirstTarget, (int)session.SecondTarget));
        Assert.Equal(1, session.Fan);
        Assert.True(policy.WritesAllowed);
        Assert.Contains(policy.Snapshot().Observations, item => item.Operation == "Fans" && item.Stage == "Baseline"
            && item.ConfirmedValue == "Balanced/Automatic;Fan1TargetRpm=2500;Fan2TargetRpm=2500");
        Assert.DoesNotContain(policy.Snapshot().Observations,
            item => item.ConfirmedValue?.Contains("StoredTargetRpm", StringComparison.Ordinal) == true);
    }

    // From Automatic the stored registers are not a restoration baseline, so
    // values outside every admitted range select targets-first entry (issue #1032).
    [Fact]
    public async Task AutomaticFixedEntry_StaticRangeAcceptsUnadmittedStoredTargets()
    {
        var session = new Session { FirstTarget = 0, SecondTarget = 0 };
        var fanAtTargetSet = new List<byte>();
        session.BeforeSubmission = command =>
        {
            if (command.ClassId == 0x0D && command.CommandId == 0x01) { fanAtTargetSet.Add(session.Fan); }
        };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029F));
        await using var port = Create(0x029F, session, policy);

        await port.SetFanTargetsAsync(3000, 3000, CancellationToken.None);

        Assert.Equal((30, 30), ((int)session.FirstTarget, (int)session.SecondTarget));
        Assert.Equal(1, session.Fan);
        Assert.Equal(new byte[] { 0x01, 0x01, 0x02, 0x02 }, session.Writes.Select(command => command.CommandId));
        Assert.Equal(new byte[] { 0, 0 }, fanAtTargetSet);
        Assert.Empty(session.RetainedQueryFailures);
        Assert.True(policy.WritesAllowed);
        Assert.Contains(policy.Snapshot().Observations, item => item.Operation == "Fans" && item.Stage == "Baseline"
            && item.ConfirmedValue == "Balanced/Automatic;Fan1StoredTargetRpm=0;Fan2StoredTargetRpm=0");
    }

    [Theory]
    [InlineData(0x029F)]
    [InlineData(0x02A0)]
    public async Task TargetsFirstEntry_FlagWriteThatReplacesConfirmedTargetsPausesWithoutReplay(int pid)
    {
        // The EC rewrites zone one while applying the mode flag.
        var session = new Session { FirstTarget = 0, SecondTarget = 0, ResetTargetsOnModeWrite = true };
        var policy = new ExperimentalFeaturesPolicy(Model(pid));
        await using var port = Create(pid, session, policy);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanTargetsAsync(3500, 3500, CancellationToken.None));

        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.Contains("changed during manual entry", failure.Message, StringComparison.Ordinal);
        Assert.Equal(new byte[] { 0x01, 0x01, 0x02, 0x02 }, session.Writes.Select(command => command.CommandId));
        Assert.Equal((30, 35), ((int)session.FirstTarget, (int)session.SecondTarget));
        Assert.False(policy.WritesAllowed);
        int commandCount = session.Commands.Count;
        await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanTargetsAsync(3500, 3500, CancellationToken.None));
        await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanModeAsync(FanMode.Automatic, CancellationToken.None));
        Assert.Equal(commandCount, session.Commands.Count);
        Assert.Equal(2, session.FanTargetSetAttempts);
        Assert.Equal(2, session.FanModeSetAttempts);
    }

    // Targets-first entry submits 01, 01, 02, 02. A source change at the first
    // target setter stops it with nothing submitted; one at the first flag
    // setter stops that flag after confirmed targets, leaving fans Automatic.
    [Theory]
    [InlineData(0x01)]
    [InlineData(0x02)]
    public async Task TargetsFirstEntry_KnownSourceChangeAtNativeSubmissionStopsThatSetter(byte setter)
    {
        PowerSource source = PowerSource.Battery;
        var session = new Session { AdapterPowerPayload = [0x00, 0x11], FirstTarget = 0, SecondTarget = 0 };
        session.BeforeSubmission = command =>
        {
            if (command.ClassId == 0x0D && command.CommandId == setter)
            {
                source = PowerSource.UsbC;
            }
        };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029F));
        await using var port = Create(0x029F, session, policy, () => source);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanTargetsAsync(2000, 5000, CancellationToken.None));

        Assert.Equal(0, session.Fan);
        Assert.Equal(0, session.Mode);
        if (setter == 0x01)
        {
            Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
            Assert.Empty(session.Writes);
            Assert.True(policy.WritesAllowed);
            return;
        }
        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.Equal(new byte[] { 0x01, 0x01 }, session.Writes.Select(command => command.CommandId));
        Assert.Equal((20, 50), ((int)session.FirstTarget, (int)session.SecondTarget));
        Assert.False(policy.WritesAllowed);
        int commandCount = session.Commands.Count;
        await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanModeAsync(FanMode.Automatic, CancellationToken.None));
        Assert.Equal(commandCount, session.Commands.Count);
    }

    private static ExperimentalBladeModel Model(int pid) => ExperimentalBladeModels.All.Single(item => item.ProductId == pid);

    private static ExperimentalBladePort Create(int pid, Session session, ExperimentalFeaturesPolicy? policy = null,
        Func<PowerSource>? power = null) => new(session, new(), Model(pid), policy ?? new(Model(pid)),
            () => true, power ?? (() => PowerSource.PluggedIn));

    private sealed class Session : IRazerCommandSession
    {
        internal byte Mode { get; set; }
        internal byte Fan { get; set; }
        internal byte Cpu { get; set; }
        internal byte Gpu { get; set; }
        internal byte FirstTarget { get; set; } = 25;
        internal byte SecondTarget { get; set; } = 25;
        internal byte PowerModeControlFlags { get; set; }
        internal byte[]? PowerModePayloadOverride { get; init; }
        internal byte[]? MaximumAckPayloadOverride { get; init; }
        internal HidProtocolValidationFailure? MaximumAckProtocolFailure { get; init; }
        internal byte[]? MaximumReadbackPayloadOverride { get; init; }
        internal byte[]? FanModeAckPayloadOverride { get; init; }
        internal byte[]? FanTargetAckPayloadOverride { get; init; }
        internal HidProtocolValidationFailure? FanModeAckProtocolFailure { get; init; }
        internal HidProtocolValidationFailure? FanTargetAckProtocolFailure { get; init; }
        internal byte[]? FanModeReadbackPayloadOverride { get; init; }
        internal byte[]? FanTargetReadbackPayloadOverride { get; init; }
        internal byte[]? CustomLevelAckPayloadOverride { get; init; }
        internal HidProtocolValidationFailure? CustomLevelAckProtocolFailure { get; init; }
        internal byte[]? CustomLevelReadbackPayloadOverride { get; init; }
        internal byte[] AdapterPowerPayload { get; set; } = [0x11, 0x11];
        internal HidSessionResult<ReadOnlyMemory<byte>>? AdapterPowerResult { get; set; }
        internal byte[] HyperBoostFirmware { get; init; } = [1, 5, 0, 0];
        internal bool MaximumFans
        {
            get => (PowerModeControlFlags & 2) != 0;
            set => PowerModeControlFlags = (byte)((PowerModeControlFlags & ~2) | (value ? 2 : 0));
        }
        internal byte? FanTargetClassOverride { get; init; }
        internal bool IgnoreFanTargets { get; init; }
        internal bool IgnoreFanMode { get; init; }
        internal bool IgnoreCustomLevels { get; init; }
        internal bool IgnoreMaximum { get; init; }
        internal HidProtocolValidationFailure? PowerModeReadProtocolFailure { get; init; }
        internal bool ResetTargetsOnModeWrite { get; init; }
        internal Action<RazerCommandSpec>? BeforeSubmission { get; set; }
        internal bool IgnoreHyperBoost { get; init; }
        internal int? FailModeWrite { get; init; }
        private int modeWrites;
        private bool maximumWriteSeen;
        private bool fanModeWriteSeen;
        private bool fanTargetWriteSeen;
        private bool customLevelWriteSeen;
        internal int MaximumSetAttempts { get; private set; }
        internal int FanModeSetAttempts { get; private set; }
        internal int FanTargetSetAttempts { get; private set; }
        internal int CustomLevelSetAttempts { get; private set; }
        internal List<RazerCommandSpec> Commands { get; } = [];
        internal IEnumerable<RazerCommandSpec> Writes => Commands.Where(item => item.CommandId < 0x80);
        internal List<(int ClassId, int CommandId, FirmwareQueryOutcome Outcome)> RetainedQueryFailures { get; } = [];
        public RazerCommandSessionDisposition Disposition => RazerCommandSessionDisposition.Healthy;
        public void RetainQueryFailure(byte classId, byte commandId, FirmwareQueryOutcome outcome) =>
            RetainedQueryFailures.Add((classId, commandId, outcome));

        public Task<HidSessionResult<ReadOnlyMemory<byte>>> ExecuteAsync(RazerCommandSpec command,
            Func<TransactionIdAssignment> assignTransactionId, TimeSpan exchangeTimeout, CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            BeforeSubmission?.Invoke(command);
            if (command.SubmissionAllowed?.Invoke() == false)
            {
                return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(default, HidSessionFailureKind.IdentityBlocked)
                {
                    Diagnostic = new(HidSessionFailurePhase.Guard, HidSessionFailureKind.IdentityBlocked, null, null),
                });
            }
            Commands.Add(command);
            _ = assignTransactionId();
            byte[] payload = command.Arguments.ToArray();
            switch ((command.ClassId, command.CommandId))
            {
                case (0x00, 0x87): payload = HyperBoostFirmware; break;
                case (0x07, 0x8C):
                    if (AdapterPowerResult is { } adapterResult) { return Task.FromResult(adapterResult); }
                    payload = AdapterPowerPayload;
                    break;
                case (0x0D, 0x82):
                    payload = fanModeWriteSeen && FanModeReadbackPayloadOverride is not null
                        ? FanModeReadbackPayloadOverride
                        : [payload[0], payload[1], Mode, Fan];
                    break;
                case (0x0D, 0x87):
                    payload = customLevelWriteSeen && CustomLevelReadbackPayloadOverride is not null
                        ? CustomLevelReadbackPayloadOverride
                        : [payload[0], payload[1], payload[1] == 1 ? Cpu : Gpu];
                    break;
                case (0x0D, 0x81):
                    payload = fanTargetWriteSeen && FanTargetReadbackPayloadOverride is not null
                        ? FanTargetReadbackPayloadOverride
                        : [FanTargetClassOverride ?? payload[0], payload[1], payload[1] == 1 ? FirstTarget : SecondTarget];
                    break;
                case (0x07, 0x8F):
                    if (PowerModeReadProtocolFailure is { } readFailure) { return ProtocolFailure(readFailure); }
                    payload = maximumWriteSeen && MaximumReadbackPayloadOverride is not null
                        ? MaximumReadbackPayloadOverride
                        : PowerModePayloadOverride ?? [PowerModeControlFlags];
                    break;
                case (0x0D, 0x02):
                    FanModeSetAttempts++;
                    if (++modeWrites == FailModeWrite)
                    {
                        return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(default, HidSessionFailureKind.Timeout));
                    }
                    if (!IgnoreFanMode && (!IgnoreHyperBoost || payload[2] != 7)) { Mode = payload[2]; Fan = payload[3]; }
                    if (ResetTargetsOnModeWrite) { FirstTarget = 30; }
                    fanModeWriteSeen = true;
                    payload = FanModeAckPayloadOverride ?? payload;
                    if (FanModeAckProtocolFailure is { } modeFailure)
                    {
                        return ProtocolFailure(modeFailure);
                    }
                    break;
                case (0x0D, 0x07):
                    CustomLevelSetAttempts++;
                    if (!IgnoreCustomLevels)
                    {
                        if (payload[1] == 1) { Cpu = payload[2]; } else { Gpu = payload[2]; }
                    }
                    customLevelWriteSeen = true;
                    payload = CustomLevelAckPayloadOverride ?? payload;
                    if (CustomLevelAckProtocolFailure is { } levelFailure)
                    {
                        return ProtocolFailure(levelFailure);
                    }
                    break;
                case (0x07, 0x0F):
                    MaximumSetAttempts++;
                    if (!IgnoreMaximum) { PowerModeControlFlags = payload[0]; }
                    maximumWriteSeen = true;
                    payload = MaximumAckPayloadOverride ?? payload;
                    if (MaximumAckProtocolFailure is { } failure)
                    {
                        return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(
                            default, HidSessionFailureKind.ProtocolFailure)
                        {
                            Diagnostic = new(
                                HidSessionFailurePhase.ProtocolValidation,
                                HidSessionFailureKind.ProtocolFailure,
                                null,
                                91)
                            {
                                ProtocolValidationFailure = failure,
                            },
                        });
                    }
                    break;
                case (0x0D, 0x01):
                    FanTargetSetAttempts++;
                    if (!IgnoreFanTargets)
                    {
                        if (payload[1] == 1) { FirstTarget = payload[2]; } else { SecondTarget = payload[2]; }
                    }
                    fanTargetWriteSeen = true;
                    payload = FanTargetAckPayloadOverride ?? payload;
                    if (FanTargetAckProtocolFailure is { } targetFailure)
                    {
                        return ProtocolFailure(targetFailure);
                    }
                    break;
                default: throw new InvalidOperationException($"Unexpected command {command.ClassId:X2}/{command.CommandId:X2}.");
            }
            return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(payload, null));
        }

        private static Task<HidSessionResult<ReadOnlyMemory<byte>>> ProtocolFailure(
            HidProtocolValidationFailure failure) => Task.FromResult(
                new HidSessionResult<ReadOnlyMemory<byte>>(
                    default, HidSessionFailureKind.ProtocolFailure)
                {
                    Diagnostic = new(
                        HidSessionFailurePhase.ProtocolValidation,
                        HidSessionFailureKind.ProtocolFailure,
                        null,
                        91)
                    {
                        ProtocolValidationFailure = failure,
                    },
                });

        public ValueTask DisposeAsync() => ValueTask.CompletedTask;
    }
}
