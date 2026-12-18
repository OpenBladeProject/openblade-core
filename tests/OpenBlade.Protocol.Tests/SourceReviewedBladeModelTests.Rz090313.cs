using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

// RZ09-0313 (1532:024B), Synapse product 587. Evidence:
// evidence/source-reviewed-blades/2026-12-17-rz09-0313.json and its keyboard-effects
// record. Product 587's UI renders Custom through the Low/Medium/High CPU toggle, so
// CPU Boost stays unadmitted; the Wattage GPU selector, the Balanced 3700-5300 RPM
// list entry and the 03/0A effects come from 587's own sources, not from RZ09-0301.
public sealed partial class SourceReviewedBladeModelTests
{
    [Fact]
    public void Rz090313_CapabilitiesExposeOnlyItsOwnReviewedFeatures()
    {
        ExperimentalBladeModel model = Model(0x024B);
        Assert.Equal("RZ09-0313", model.ModelNumber);
        Assert.Equal("Blade 15 Advanced Model - Late 2019", model.ProductName);
        DeviceCapabilities capabilities = ExperimentalBladePort.CreateCapabilities(model, true);
        Assert.Equal(new[] { PerformancePreset.Balanced, PerformancePreset.Custom }.Order(), capabilities.PerformancePresets.Order());
        Assert.Equal(new[] { FanMode.Automatic, FanMode.Fixed, FanMode.ManualCurve }.Order(), capabilities.FanModes.Order());
        Assert.Equal(new FanSpeedRange(3700, 5300, 100), capabilities.GetFanSpeedRange(PerformancePreset.Balanced));
        Assert.Null(capabilities.GetFanSpeedRange(PerformancePreset.Custom));
        Assert.Empty(capabilities.ChargeLimits);
        Assert.Null(capabilities.HyperBoostAccess);
        Assert.Null(capabilities.ThxAudio);
        Assert.Empty(capabilities.OneShotLaptopControls);
        Assert.Empty(capabilities.HostManagedLaptopControls);

        CustomPerformanceCapabilities custom = Assert.IsType<CustomPerformanceCapabilities>(capabilities.CustomPerformance);
        Assert.Equal(9, custom.AllowedCombinations.Count);
        Assert.False(custom.SupportsMaximumFans);
        Assert.All(custom.AllowedCombinations, pair =>
        {
            Assert.InRange((int)pair.Cpu, 0, 2);
            Assert.InRange((int)pair.Gpu, 0, 2);
        });

        // Built-in matrix effects without effect readback; no MCU getter or host frames.
        Assert.Equal(new[] { LightingEffect.Off, LightingEffect.Static, LightingEffect.Breathing,
            LightingEffect.Spectrum, LightingEffect.Wave }.Order(), capabilities.LightingEffects.Order());
        Assert.True(capabilities.KeyboardEffectReadbackUnavailable);
        Assert.False(capabilities.SupportsUniformLightingFrames);
        Assert.Equal(new[] { LogoLightingMode.Off, LogoLightingMode.Static, LogoLightingMode.Breathing }.Order(),
            capabilities.LogoLightingModes.Order());
        Assert.False(ExperimentalBladePort.SupportsReviewedMcuLighting(model));

        IReadOnlyList<ExperimentalFeatureEvidence> evidence = ExperimentalBladeModels.FeatureEvidenceFor(model);
        Assert.Contains(evidence, item => item.Feature == "PerformanceAndCustomLevels0To2");
        Assert.DoesNotContain(evidence, item => item.Feature == "PerformanceAndCustomCpu0To3Gpu0To2");
        Assert.Contains(evidence, item => item.Feature == "CustomGpuWattageLevels0To2"
            && item.Basis == "SynapseSourceBackedWithoutPhysicalValidation");
        Assert.Equal("NotEstablished", Assert.Single(evidence, item => item.Feature == "MaximumFans").Basis);
        Assert.Equal("NotEstablished", Assert.Single(evidence, item => item.Feature == "ChargeLimits50To80Step5AndOff").Basis);
        Assert.DoesNotContain(evidence, item => item.Feature == "ActiveKeyboardLightingAndBrightness");
        Assert.DoesNotContain(evidence, item => item.Feature == "FanStopAndGuardianAuto");
        Assert.All(evidence.Where(item => item.Feature != OrdinaryThermalPowerAdmission.FeatureName
            && item.Feature != "KeyboardBuiltInEffectsWithoutEffectReadback").SelectMany(item => item.Sources),
            source => Assert.StartsWith("https://apps.razer.com/synapse/products/587/", source));
    }

    [Fact]
    public async Task Rz090313_CustomBoostIsRejectedBeforeAnyCommand()
    {
        var session = new Session { Mode = 4 };
        await using var port = Create(0x024B, session);
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetCustomPerformanceAsync(
            new(CustomPerformanceLevel.Boost, CustomPerformanceLevel.High), default));
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetCustomPerformanceAsync(
            new(CustomPerformanceLevel.High, CustomPerformanceLevel.High) { MaximumFans = true }, default));
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetFanModeAsync(FanMode.Maximum, default));
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetChargeLimitAsync(80, default));
        foreach (PerformancePreset preset in new[] { PerformancePreset.Turbo, PerformancePreset.Silent,
            PerformancePreset.Gaming, PerformancePreset.Creator, PerformancePreset.BatteryBalanced })
        {
            await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetPerformanceAsync(preset, default));
        }
        Assert.Empty(session.Commands);
    }

    [Fact]
    public async Task Rz090313_GpuWattageLevelsUseReviewedSelectorBytesAndIndependentReadback()
    {
        var session = new Session();
        await using var port = Create(0x024B, session);
        var requested = new CustomPerformanceSettings(CustomPerformanceLevel.High, CustomPerformanceLevel.Medium);
        await port.SetCustomPerformanceAsync(requested, default);
        Assert.Equal(requested, (await port.QueryPerformanceFanStateAsync(default)).CustomPerformance);
        RazerCommandSpec[] levels = session.Commands.Where(command => command.CommandId == 0x07).ToArray();
        Assert.Equal(2, levels.Length);
        Assert.Equal(new byte[] { 1, 1, 2 }, levels[0].Arguments.ToArray());
        Assert.Equal(new byte[] { 1, 2, 1 }, levels[1].Arguments.ToArray());
        Assert.All(levels, command => Assert.Equal(0x0D, command.ClassId));
        Assert.Contains(session.Commands, command => command.CommandId == 0x87
            && command.Arguments.Span.SequenceEqual(new byte[] { 1, 2, 0 }));
        AssertFreshAdapterBeforeSetters(session);
    }

    [Fact]
    public async Task Rz090313_IdentityLostBeforeGpuSetterPausesWithoutReplayAndRecoversReadOnly()
    {
        var session = new Session { Mode = 4 };
        bool identity = true;
        session.BeforeSubmission = command =>
        {
            if (command.ClassId == 0x0D && command.CommandId == 0x07
                && command.Arguments.Span[1] == 2)
            {
                identity = false;
            }
        };
        var policy = new ExperimentalFeaturesPolicy(Model(0x024B));
        await using var port = Create(0x024B, session, policy, identity: () => identity);
        var requested = new CustomPerformanceSettings(CustomPerformanceLevel.High, CustomPerformanceLevel.High);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetCustomPerformanceAsync(requested, default));
        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        Assert.Single(session.Commands, command => command.CommandId == 0x07);
        int before = session.Commands.Count;
        await Assert.ThrowsAsync<BladeWriteException>(() => port.SetCustomPerformanceAsync(requested, default));
        Assert.Equal(before, session.Commands.Count);
        identity = true;
        ConfirmedDeviceState recovered = await port.ReadRecoveryStateAsync(default);
        Assert.Equal(new CustomPerformanceSettings(CustomPerformanceLevel.High, CustomPerformanceLevel.Low),
            recovered.CustomPerformance);
        Assert.Null(recovered.Battery);
        Assert.False(policy.WritesAllowed);
        Assert.All(session.Commands.Skip(before), command => Assert.True(command.CommandId >= 0x80));
    }

    [Fact]
    public async Task Rz090313_FixedFansUseFreshDynamicRangeAndAutomaticHandback()
    {
        var session = new Session { DynamicFanRange = [0, 0, 0, 0, 0, 0, 40, 0, 45, 0, 50, 0] };
        await using var port = Create(0x024B, session);
        await port.SetFanTargetsAsync(4600, 4700, default);
        Assert.Equal((byte)1, session.Manual);
        Assert.Equal((byte)0, session.Mode);
        Assert.Equal((46, 47), ((int)session.Fan1, (int)session.Fan2));
        Assert.Contains(session.Commands, command => command.CommandId == 0x83);
        AssertFreshAdapterBeforeSetters(session);
        await port.SetFanModeAsync(FanMode.Automatic, default);
        Assert.Equal((byte)0, session.Manual);
        Assert.Equal((byte)0, session.Mode);
    }

    [Fact]
    public async Task Rz090313_RangeDisjointFromItsOwnEnvelopeBlocksBeforeWrites()
    {
        // 0D/83 reports 1000-3000 RPM, outside product 587's 3700-5300 Balanced entry.
        var session = new Session { DynamicFanRange = [0, 0, 0, 0, 0, 0, 10, 0, 20, 0, 30, 0] };
        var policy = new ExperimentalFeaturesPolicy(Model(0x024B));
        await using var port = Create(0x024B, session, policy);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetFanTargetsAsync(4500, 4500, default));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.True(policy.WritesAllowed);
        Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);
    }
}
