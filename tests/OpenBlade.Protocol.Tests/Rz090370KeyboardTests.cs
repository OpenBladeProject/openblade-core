using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

// RZ09-0370 (1532:0270) built-in keyboard effects. The exact 03/0A setters come
// from Synapse product 624, pinned OpenRazer and OpenRGB; none has an effect
// getter, so OpenBlade applies its own selection without effect readback.
public sealed class Rz090370KeyboardTests
{
    private static ExperimentalBladeModel Model(int product) =>
        ExperimentalBladeModels.All.Single(model => model.ProductId == product);

    private static ExperimentalBladePort Create(Session session, ExperimentalFeaturesPolicy? policy = null,
        int product = 0x0270) =>
        new(session, new(), Model(product), policy ?? new(Model(product)), () => true,
            () => PowerSource.PluggedIn, (_, _) => Task.CompletedTask);

    [Fact]
    public void Capabilities_AdmitBuiltInEffectsWithoutEffectReadback()
    {
        DeviceCapabilities capabilities = ExperimentalBladePort.CreateCapabilities(Model(0x0270), true);

        Assert.Equal(
            new HashSet<LightingEffect>
            {
                LightingEffect.Off, LightingEffect.Static, LightingEffect.Breathing,
                LightingEffect.Spectrum, LightingEffect.Wave,
            },
            capabilities.LightingEffects);
        Assert.True(capabilities.KeyboardEffectReadbackUnavailable);
        Assert.True(capabilities.SupportsIndependentLightingControls);
        Assert.True(capabilities.SupportsWaveDirectionSelection);
        Assert.Equal(Enum.GetValues<BreathingColorMode>(), capabilities.SupportedBreathingColorModes!.Order());
        Assert.False(capabilities.SupportsUniformLightingFrames);
        Assert.Null(capabilities.KeyboardLightingLayoutId);
        // No reviewed source admits a firmware Fn toggle for this exact model.
        Assert.Empty(capabilities.OneShotLaptopControls);
        Assert.Empty(capabilities.HostManagedLaptopControls);
        // Host-drawn effects stay observed: they need a restore destination.
        Assert.Contains(LightingEffect.Fire, capabilities.ObservedLightingEffects);
        Assert.DoesNotContain(LightingEffect.Fire, capabilities.LightingEffects);

        DeviceCapabilities disabled = ExperimentalBladePort.CreateCapabilities(Model(0x0270), false);
        Assert.Empty(disabled.LightingEffects);
        Assert.False(disabled.KeyboardEffectReadbackUnavailable);
    }

    [Theory]
    [InlineData(0x0234)]
    [InlineData(0x0253)]
    [InlineData(0x0276)]
    [InlineData(0x02B6)]
    public async Task OtherIndependentModels_DoNotInheritTheExactModelSetters(int product)
    {
        DeviceCapabilities capabilities = ExperimentalBladePort.CreateCapabilities(Model(product), true);
        Assert.Empty(capabilities.LightingEffects);
        Assert.False(capabilities.KeyboardEffectReadbackUnavailable);

        var session = new Session();
        await using ExperimentalBladePort port = Create(session, product: product);
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetLightingAsync(
            LightingSettingsFactory.Static(new RgbColor(1, 2, 3), 50), default));
        Assert.Empty(session.Commands);
    }

    public static TheoryData<LightingSettings, byte[]> EffectArguments => new()
    {
        { LightingSettingsFactory.Static(new RgbColor(0x10, 0x20, 0x30), 50), [6, 0x10, 0x20, 0x30] },
        { LightingSettingsFactory.SpectrumCycling(50), [4] },
        { LightingSettingsFactory.BreathingRandom(50), [3, 3] },
        {
            LightingSettingsFactory.BreathingSingle(new RgbColor(1, 2, 3), 50),
            [3, 1, 1, 2, 3]
        },
        {
            LightingSettingsFactory.BreathingDual(new RgbColor(1, 2, 3), new RgbColor(4, 5, 6), 50),
            [3, 2, 1, 2, 3, 4, 5, 6]
        },
        { LightingSettingsFactory.Wave(LightingDirection.Leftward, 50), [1, 1] },
        { LightingSettingsFactory.Wave(LightingDirection.Rightward, 50), [1, 2] },
    };

    [Theory]
    [MemberData(nameof(EffectArguments))]
    public async Task VisibleEffect_SetsConfirmedBrightnessThenExactMatrixEffectWithoutEffectQueries(
        LightingSettings settings, byte[] expected)
    {
        var session = new Session { Brightness = 200 };
        await using ExperimentalBladePort port = Create(session);

        await port.SetLightingAsync(settings, default);

        Assert.Equal([
            (0x03, 0x83), // brightness baseline
            (0x03, 0x03), // requested brightness
            (0x03, 0x83), // brightness readback
            (0x03, 0x0A), // effect
        ], session.Commands.Select(command => ((int)command.ClassId, (int)command.CommandId)));
        Assert.Equal(new byte[] { 1, 5, 128 }, session.Commands[1].Arguments.ToArray());
        Assert.Equal(expected, session.Commands[3].Arguments.ToArray());
        Assert.Equal(128, session.Brightness);
        // The effect cannot be read back; it is never reported as confirmed.
        Assert.Null(await port.ReadStateAsync(default));
        Assert.Equal(4, session.Commands.Count);
    }

    [Fact]
    public async Task Off_IsStagedBeforeDarkeningAndUnchangedBrightnessIsNotRewritten()
    {
        var session = new Session { Brightness = 128 };
        await using ExperimentalBladePort port = Create(session);

        await port.SetLightingAsync(LightingSettingsFactory.Off(), default);

        Assert.Equal([(0x03, 0x83), (0x03, 0x0A), (0x03, 0x03), (0x03, 0x83)],
            session.Commands.Select(command => ((int)command.ClassId, (int)command.CommandId)));
        Assert.Equal(new byte[] { 0 }, session.Commands[1].Arguments.ToArray());
        Assert.Equal(0, session.Brightness);

        session.Commands.Clear();
        session.Brightness = 128;
        await port.SetLightingAsync(LightingSettingsFactory.SpectrumCycling(50), default);
        Assert.Equal([(0x03, 0x83), (0x03, 0x0A)],
            session.Commands.Select(command => ((int)command.ClassId, (int)command.CommandId)));
    }

    [Fact]
    public async Task LitEffectFromDark_StagesTheEffectBeforeRestoringBrightness()
    {
        var session = new Session { Brightness = 0 };
        await using ExperimentalBladePort port = Create(session);

        await port.SetLightingAsync(LightingSettingsFactory.SpectrumCycling(50), default);

        Assert.Equal([(0x03, 0x83), (0x03, 0x0A), (0x03, 0x03), (0x03, 0x83)],
            session.Commands.Select(command => ((int)command.ClassId, (int)command.CommandId)));
        Assert.Equal(128, session.Brightness);
    }

    [Fact]
    public async Task UnconfirmedBrightness_StopsAsIndeterminateWithoutReplay()
    {
        var session = new Session { Brightness = 0, IgnoreWrites = true };
        var policy = new ExperimentalFeaturesPolicy(Model(0x0270));
        await using ExperimentalBladePort port = Create(session, policy);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetLightingAsync(LightingSettingsFactory.SpectrumCycling(50), default));

        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        int before = session.Commands.Count;
        await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetLightingAsync(LightingSettingsFactory.SpectrumCycling(50), default));
        Assert.Equal(before, session.Commands.Count);
    }

    [Fact]
    public async Task RejectedEffectWrite_IsReportedWithoutAnotherSequence()
    {
        var session = new Session { FailEffectWrite = true };
        var policy = new ExperimentalFeaturesPolicy(Model(0x0270));
        await using ExperimentalBladePort port = Create(session, policy);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetLightingAsync(LightingSettingsFactory.SpectrumCycling(50), default));

        // A submitted effect without a getter cannot be reconciled: the port stops
        // and pauses writes instead of replaying the sequence.
        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        Assert.Single(session.Commands, command => command.ClassId == 0x03 && command.CommandId == 0x0A);
        Assert.DoesNotContain(session.Commands, command => command.ClassId == 0x0F);
        int before = session.Commands.Count;
        await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetLightingAsync(LightingSettingsFactory.SpectrumCycling(50), default));
        Assert.Equal(before, session.Commands.Count);
    }

    [Theory]
    [InlineData(33, 85)]
    [InlineData(51, 131)]
    public async Task CombinedRequest_RoundsBrightnessUpLikeTheFieldPathAndWritesItOnce(int percent, int expectedRaw)
    {
        // Half-up rounding would send 84 and 130; every other path uses ceiling.
        var session = new Session { Brightness = 10 };
        await using ExperimentalBladePort port = Create(session);

        await port.SetLightingAsync(LightingSettingsFactory.SpectrumCycling((byte)percent), default);
        await port.SetIndependentLightingAsync(new IndependentLightingSettings(Brightness: (byte)percent), default);

        RazerCommandSpec[] writes = [.. session.Commands.Where(command => command.ClassId == 0x03
            && command.CommandId == 0x03)];
        Assert.Single(writes);
        Assert.Equal(new byte[] { 1, 5, (byte)expectedRaw }, writes[0].Arguments.ToArray());
        Assert.Equal(expectedRaw, session.Brightness);
    }

    [Fact]
    public async Task FunctionKeyToggle_IsNotAdmittedAndSendsNothing()
    {
        // OpenRazer creates fn_toggle (02/06) only for older Blade Stealth and
        // Late 2016 models, and Synapse 624 enables no firmware Fn swap.
        var session = new Session();
        await using ExperimentalBladePort port = Create(session);

        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.ApplyOneShotLaptopControlAsync(
            new(OneShotLaptopControl.FunctionKeyPrimary, FunctionKeyMode: FunctionKeyPrimaryMode.MultimediaKeys),
            default));
        Assert.Empty(session.Commands);
    }

    private sealed class Session : IRazerCommandSession
    {
        internal byte Brightness = 128;
        internal bool IgnoreWrites;
        internal bool FailEffectWrite;
        internal List<RazerCommandSpec> Commands { get; } = [];
        public RazerCommandSessionDisposition Disposition => RazerCommandSessionDisposition.Healthy;

        public Task<HidSessionResult<ReadOnlyMemory<byte>>> ExecuteAsync(RazerCommandSpec command,
            Func<TransactionIdAssignment> assignTransactionId, TimeSpan exchangeTimeout,
            CancellationToken cancellationToken)
        {
            if (command.SubmissionAllowed?.Invoke() == false)
            {
                return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(default,
                    HidSessionFailureKind.IdentityBlocked)
                {
                    Diagnostic = new(HidSessionFailurePhase.Guard, HidSessionFailureKind.IdentityBlocked, null, null),
                });
            }
            Commands.Add(command);
            _ = assignTransactionId();
            byte[] arguments = command.Arguments.ToArray();
            if (FailEffectWrite && command.ClassId == 0x03 && command.CommandId == 0x0A)
            {
                return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(default, HidSessionFailureKind.Timeout)
                {
                    Diagnostic = new(HidSessionFailurePhase.GetCompletion, HidSessionFailureKind.Timeout, null, null),
                });
            }
            byte[] payload = (command.ClassId, command.CommandId) switch
            {
                (0x03, 0x83) => [arguments[0], 5, Brightness],
                (0x03, 0x03) => arguments,
                (0x03, 0x0A) => arguments,
                _ => throw new InvalidOperationException(
                    $"Unexpected command {command.ClassId:X2}/{command.CommandId:X2}"),
            };
            if (!IgnoreWrites && command.ClassId == 0x03 && command.CommandId == 0x03)
            {
                Brightness = arguments[2];
            }
            return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(payload, null));
        }

        public ValueTask DisposeAsync() => ValueTask.CompletedTask;
    }
}
