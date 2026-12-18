using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

// RZ09-0313 (1532:024B), Synapse product 587. Evidence:
// evidence/source-reviewed-blades/2026-12-17-rz09-0313.json and its keyboard-effects
// record. Shared legacy theories cover its presets, Balanced fixed fans and curves,
// lighting and recovery; these tests pin what product 587's own sources add: the
// Wattage GPU selector, the Low/Medium/High Custom toggle without CPU Boost, and
// its own Balanced envelope.
public sealed partial class SourceReviewedBladeModelTests
{
    [Fact]
    public void Rz090313_FeatureEvidenceCitesOnlyProduct587Sources()
    {
        ExperimentalBladeModel model = Model(0x024B);
        Assert.Equal("RZ09-0313", model.ModelNumber);
        Assert.Equal("Blade 15 Advanced Model - Late 2019", model.ProductName);
        DeviceCapabilities capabilities = ExperimentalBladePort.CreateCapabilities(model, true);
        Assert.True(capabilities.KeyboardEffectReadbackUnavailable);
        Assert.False(capabilities.SupportsUniformLightingFrames);
        Assert.False(ExperimentalBladePort.SupportsReviewedMcuLighting(model));

        IReadOnlyList<ExperimentalFeatureEvidence> evidence = ExperimentalBladeModels.FeatureEvidenceFor(model);
        Assert.Contains(evidence, item => item.Feature == "PerformanceAndCustomLevels0To2");
        Assert.DoesNotContain(evidence, item => item.Feature == "PerformanceAndCustomCpu0To3Gpu0To2");
        Assert.Contains(evidence, item => item.Feature == "CustomGpuWattageLevels0To2"
            && item.Basis == "SynapseSourceBackedWithoutPhysicalValidation");
        Assert.DoesNotContain(evidence, item => item.Feature == "ActiveKeyboardLightingAndBrightness");
        Assert.DoesNotContain(evidence, item => item.Feature == "FanStopAndGuardianAuto");
        Assert.All(evidence.Where(item => item.Feature != OrdinaryThermalPowerAdmission.FeatureName
            && item.Feature != "KeyboardBuiltInEffectsWithoutEffectReadback").SelectMany(item => item.Sources),
            source => Assert.StartsWith("https://apps.razer.com/synapse/products/587/", source));
    }

    [Fact]
    public async Task Rz090313_BoostAndAbsentPresetsAreRejectedFromCustomBeforeAnyCommand()
    {
        var session = new Session { Mode = 4 };
        await using var port = Create(0x024B, session);
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetCustomPerformanceAsync(
            new(CustomPerformanceLevel.Boost, CustomPerformanceLevel.High), default));
        foreach (PerformancePreset preset in new[] { PerformancePreset.Gaming, PerformancePreset.Creator })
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
