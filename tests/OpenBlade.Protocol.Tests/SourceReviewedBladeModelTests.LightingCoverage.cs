using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

public sealed partial class SourceReviewedBladeModelTests
{
    public static TheoryData<int, bool> IndependentLightingProducts => new()
    {
        { 0x0234, true },
        { 0x0245, true },
        { 0x0246, false },
        { 0x024C, true },
        { 0x0253, true },
        { 0x0268, false },
        { 0x026F, false },
        { 0x0270, true },
        { 0x0276, true },
        { 0x02B6, true },
    };

    [Theory]
    [MemberData(nameof(IndependentLightingProducts))]
    public async Task IndependentLighting_ExposesOnlyReviewedCapabilitiesAndQueries(int product, bool hasLogo)
    {
        DeviceCapabilities capabilities = ExperimentalBladePort.CreateCapabilities(Model(product), true);
        Assert.True(capabilities.SupportsIndependentLightingControls);
        Assert.True(capabilities.SupportsKeyboardBrightness);
        Assert.Equal(hasLogo ? 3 : 0, capabilities.LogoLightingModes.Count);
        Assert.Equal(product is 0x0245 or 0x0276, capabilities.LightingEffects.Count > 0);
        Assert.Equal(product == 0x0276, capabilities.KeyboardEffectsWriteOnly);
        Assert.NotEmpty(capabilities.ObservedLightingEffects);
        Assert.Equal(product == 0x0245, capabilities.SupportsUniformLightingFrames);
        Assert.Null(capabilities.KeyboardLightingLayoutId);
        var session = new Session();
        await using var port = Create(product, session);
        if (product == 0x0245)
        {
            Assert.NotNull(await port.ReadStateAsync(default));
            Assert.Contains(session.Commands, command => command.ClassId == 0x0F && command.CommandId == 0x82);
        }
        else
        {
            Assert.Null(await port.ReadStateAsync(default));
            Assert.Empty(session.Commands);
        }
        session.Commands.Clear();
        Assert.Equal(new IndependentLightingSettings(50, hasLogo ? LogoLightingMode.Static : null),
            await port.ReadIndependentLightingAsync(default));
        Assert.All(session.Commands, command => Assert.True(command.ClassId == 3
            && command.CommandId is 0x83 or 0x80 or 0x82));
        if (!hasLogo)
        {
            Assert.Single(session.Commands);
        }
    }

    [Theory]
    [MemberData(nameof(IndependentLightingProducts))]
    public async Task IndependentLighting_ConfirmsOnlyRequestedBrightnessAndRetainsUnknownEffects(int product, bool hasLogo)
    {
        var session = new Session { McuLighting = [0, 5, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0] };
        await using var port = Create(product, session);
        await port.SetIndependentLightingAsync(new(73, null), default);
        Assert.Equal(187, session.Brightness);
        Assert.Equal(new IndependentLightingSettings(73, null),
            await port.ReadIndependentLightingAsync(new(0, null), default));
        Assert.All(session.Commands, command => Assert.True(command.ClassId == 3
            && command.CommandId is 3 or 0x83));
        Assert.Single(session.Commands, command => command.CommandId == 3);
        Assert.Null(await port.ReadStateAsync(default));
        if (product != 0x0245)
        {
            await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetLightingAsync(
                LightingSettingsFactory.SpectrumCycling(73), default));
        }
        Assert.Equal(hasLogo ? 3 : 0, port.Capabilities.LogoLightingModes.Count);
    }

    [Fact]
    public async Task Rz090409_ExplicitBuiltInEffectsUseExactSynapsePayloadsAndKeepEffectUnknown()
    {
        var session = new Session();
        await using var port = Create(0x0276, session);
        Assert.True(port.Capabilities.LightingEffects.SetEquals(
            [LightingEffect.Off, LightingEffect.Static, LightingEffect.Breathing, LightingEffect.Spectrum, LightingEffect.Wave]));
        Assert.False(port.Capabilities.SupportsUniformLightingFrames);
        Assert.Null(port.Capabilities.KeyboardLightingLayoutId);

        RgbColor first = new(1, 2, 3);
        RgbColor second = new(4, 5, 6);
        (LightingSettings Settings, byte[] Arguments)[] effects =
        [
            (LightingSettingsFactory.Static(first, 50), [6, 1, 2, 3]),
            (LightingSettingsFactory.SpectrumCycling(50), [4]),
            (LightingSettingsFactory.Wave(LightingDirection.Leftward, 50), [1, 1]),
            (LightingSettingsFactory.Wave(LightingDirection.Rightward, 50), [1, 2]),
            (LightingSettingsFactory.BreathingRandom(50), [3, 3]),
            (LightingSettingsFactory.BreathingSingle(first, 50), [3, 1, 1, 2, 3]),
            (LightingSettingsFactory.BreathingDual(first, second, 50), [3, 2, 1, 2, 3, 4, 5, 6]),
        ];
        foreach (var (settings, arguments) in effects)
        {
            session.Commands.Clear();
            await port.SubmitKeyboardEffectAsync(
                settings with { ControlsKeyboardEffect = true }, static () => true, default);
            Assert.Null(await port.ReadStateAsync(default));
            Assert.Collection(session.Commands,
                command => AssertLightingCommand(command, 0x0A, arguments),
                command => AssertLightingCommand(command, 0x83, [1, 5, 0]));
        }

        session.Commands.Clear();
        await port.SubmitKeyboardEffectAsync(
            LightingSettingsFactory.Off() with { ControlsKeyboardEffect = true }, static () => true, default);
        Assert.Null(await port.ReadStateAsync(default));
        AssertLightingCommand(Assert.Single(session.Commands), 0x0A, [0]);
    }

    [Fact]
    public async Task Rz090409_UnadmittedRequestsNeverReachTheFirmware()
    {
        var session = new Session();
        await using var port = Create(0x0276, session);
        LightingSettings explicitEffect = LightingSettingsFactory.SpectrumCycling(50) with { ControlsKeyboardEffect = true };
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() =>
            port.SetLightingAsync(explicitEffect, default));
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() =>
            port.SubmitKeyboardEffectAsync(explicitEffect with { ControlsKeyboardEffect = false }, static () => true, default));
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() =>
            port.SubmitKeyboardEffectAsync(explicitEffect with { LogoMode = LogoLightingMode.Static }, static () => true, default));
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() =>
            port.SubmitKeyboardEffectAsync(explicitEffect with { IndependentControls = new(50, null) }, static () => true, default));
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() =>
            port.SubmitKeyboardEffectAsync(
                LightingSettingsFactory.Fire(50) with { ControlsKeyboardEffect = true }, static () => true, default));
        Assert.Empty(session.Commands);

        var siblingSession = new Session();
        await using var sibling = Create(0x0270, siblingSession);
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() =>
            sibling.SubmitKeyboardEffectAsync(explicitEffect, static () => true, default));
        Assert.Empty(siblingSession.Commands);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Rz090409_BrightnessIsConfirmedIndependentlyAfterAnEffectSubmission(bool ignoreWrites)
    {
        var session = new Session { IgnoreWrites = ignoreWrites };
        var policy = new ExperimentalFeaturesPolicy(Model(0x0276));
        await using var port = Create(0x0276, session, policy);
        LightingSettings effect = LightingSettingsFactory.SpectrumCycling(73) with { ControlsKeyboardEffect = true };
        if (ignoreWrites)
        {
            var failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
                port.SubmitKeyboardEffectAsync(effect, static () => true, default));
            Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
            Assert.False(policy.WritesAllowed);
            await Assert.ThrowsAsync<BladeWriteException>(() =>
                port.SubmitKeyboardEffectAsync(effect, static () => true, default));
        }
        else
        {
            await port.SubmitKeyboardEffectAsync(effect, static () => true, default);
            Assert.Equal(187, session.Brightness);
        }

        Assert.Null(await port.ReadStateAsync(default));
        Assert.Collection(session.Commands,
            command => AssertLightingCommand(command, 0x0A, [4]),
            command => AssertLightingCommand(command, 0x83, [1, 5, 0]),
            command => AssertLightingCommand(command, 0x03, [1, 5, 187]),
            command => AssertLightingCommand(command, 0x83, [1, 5, 0]));
    }

    [Theory]
    [InlineData(0x0A, WriteSubmissionState.KnownNotApplied)]
    [InlineData(0x03, WriteSubmissionState.Indeterminate)]
    public async Task Rz090409_RechecksRequestAuthorityAtEachNativeWrite(
        int revokeAtCommand, WriteSubmissionState expected)
    {
        bool writeAllowed = true;
        var session = new Session
        {
            BeforeSubmission = command =>
            {
                if (command.ClassId == 0x03 && command.CommandId == revokeAtCommand)
                {
                    writeAllowed = false;
                }
            },
        };
        var policy = new ExperimentalFeaturesPolicy(Model(0x0276));
        await using var port = Create(0x0276, session, policy);
        LightingSettings effect = LightingSettingsFactory.SpectrumCycling(73) with { ControlsKeyboardEffect = true };

        var failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SubmitKeyboardEffectAsync(effect, () => writeAllowed, default));
        Assert.Equal(expected, failure.SubmissionState);
        Assert.Equal(expected == WriteSubmissionState.KnownNotApplied, policy.WritesAllowed);
        if (revokeAtCommand == 0x0A)
        {
            Assert.Empty(session.Commands);
        }
        else
        {
            Assert.Collection(session.Commands,
                command => AssertLightingCommand(command, 0x0A, [4]),
                command => AssertLightingCommand(command, 0x83, [1, 5, 0]));
        }
    }

    private static void AssertLightingCommand(RazerCommandSpec command, byte commandId, byte[] arguments)
    {
        Assert.Equal(0x03, command.ClassId);
        Assert.Equal(commandId, command.CommandId);
        Assert.Equal(arguments, command.Arguments.ToArray());
    }

    [Theory]
    [MemberData(nameof(IndependentLightingProducts))]
    public async Task IndependentLighting_LogoUsesOwnReadbackOrIsRejectedBeforeAnyWrite(int product, bool hasLogo)
    {
        var session = new Session();
        await using var port = Create(product, session);
        if (!hasLogo)
        {
            await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetIndependentLightingAsync(
                new(73, LogoLightingMode.Breathing), default));
            Assert.Empty(session.Commands);
            return;
        }
        await port.SetIndependentLightingAsync(new(null, LogoLightingMode.Breathing), default);
        Assert.Equal(LogoLightingMode.Breathing, await port.ReadLogoStateAsync(default));
        Assert.Equal(128, session.Brightness);
        Assert.All(session.Commands, command =>
        {
            Assert.Equal(3, command.ClassId);
            Assert.Equal(new byte[] { 0, 4 }, command.Arguments.Span[..2].ToArray());
            Assert.Contains(command.CommandId, new byte[] { 0, 2, 0x80, 0x82 });
        });
        int effect = session.Commands.FindIndex(command => command.CommandId == 2);
        int state = session.Commands.FindIndex(command => command.CommandId == 0);
        Assert.True(effect >= 0 && state > effect);
        Assert.Contains(session.Commands.Skip(effect + 1).Take(state - effect - 1),
            command => command.CommandId == 0x82);
    }

    [Theory]
    [MemberData(nameof(IndependentLightingProducts))]
    public async Task IndependentLighting_UnconfirmedWriteStopsWithoutReplayAndRecoveryIsReadOnly(int product, bool hasLogo)
    {
        var session = new Session { IgnoreWrites = true, McuLighting = [0, 5, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0] };
        var policy = new ExperimentalFeaturesPolicy(Model(product));
        await using var port = Create(product, session, policy);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetIndependentLightingAsync(new(73, null), default));
        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        int before = session.Commands.Count;
        await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetIndependentLightingAsync(new(73, null), default));
        Assert.Equal(before, session.Commands.Count);
        ConfirmedDeviceState recovered = await port.ReadRecoveryStateAsync(default);
        Assert.Null(recovered.Lighting);
        Assert.Equal(new IndependentLightingSettings(50, hasLogo ? LogoLightingMode.Static : null),
            recovered.IndependentLighting);
        Assert.All(session.Commands.Skip(before), command => Assert.True(command.CommandId >= 0x80));
        Assert.DoesNotContain(session.Commands, command => command.ClassId == 0x0F || command.CommandId == 0x8A);
        Assert.False(policy.WritesAllowed);
    }
}
