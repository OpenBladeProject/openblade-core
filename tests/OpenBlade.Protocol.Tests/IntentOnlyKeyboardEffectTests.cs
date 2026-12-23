using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

// Built-in keyboard effects without effect readback. RZ09-0370 (1532:0270): the
// exact 03/0A setters come from Synapse product 624, pinned OpenRazer and OpenRGB.
// RZ09-0409 (1532:0276): Synapse product 630's wired LED-matrix encoder; RZ09-0406
// (1532:0279) and RZ09-0313 (1532:024B): products 633 and 587, each with its own
// catalog and the same normalized encoder; RZ09-0313's review adds pinned OpenRazer
// as corroboration. The products added on 2026-12-22 each have their own review. All
// reviews give the same arguments and no wired effect getter, so OpenBlade applies
// its own selection without effect readback, admitted for each exact product only.
public sealed class IntentOnlyKeyboardEffectTests
{
    // One lighting zone: Synapse offers Static, Breathing and Spectrum there, but no Wave.
    private static readonly int[] ProductsWithoutWave = [0x0239, 0x023B, 0x024A, 0x0252, 0x0259, 0x027A];
    private static readonly int[] IntentOnlyProducts =
    [
        0x0270, 0x0276, 0x0279, 0x024B, 0x0233, 0x023A, 0x0240, 0x024D, 0x0256, 0x026D, 0x026E, 0x029E,
        0x02E1,
        .. ProductsWithoutWave,
    ];

    public static TheoryData<int> Products => [.. IntentOnlyProducts];
    public static TheoryData<int> WithoutWave => [.. ProductsWithoutWave];

    private static ExperimentalBladeModel Model(int product) =>
        ExperimentalBladeModels.All.Single(model => model.ProductId == product);

    private static ExperimentalBladePort Create(Session session, ExperimentalFeaturesPolicy? policy = null,
        int product = 0x0270) =>
        new(session, new(), Model(product), policy ?? new(Model(product)), () => true,
            () => PowerSource.PluggedIn, (_, _) => Task.CompletedTask);

    [Theory]
    [MemberData(nameof(Products))]
    public void Capabilities_AdmitBuiltInEffectsWithoutEffectReadback(int product)
    {
        DeviceCapabilities capabilities = ExperimentalBladePort.CreateCapabilities(Model(product), true);
        bool wave = !ProductsWithoutWave.Contains(product);

        LightingEffect[] expected =
        [
            LightingEffect.Off, LightingEffect.Static, LightingEffect.Breathing, LightingEffect.Spectrum,
            .. wave ? new[] { LightingEffect.Wave } : [],
        ];
        Assert.Equal(expected.Order(), capabilities.LightingEffects.Order());
        Assert.True(capabilities.KeyboardEffectReadbackUnavailable);
        Assert.True(capabilities.SupportsIndependentLightingControls);
        Assert.Equal(wave, capabilities.SupportsWaveDirectionSelection);
        Assert.Equal(wave, capabilities.ObservedLightingEffects.Contains(LightingEffect.Wave));
        Assert.Equal(Enum.GetValues<BreathingColorMode>(), capabilities.SupportedBreathingColorModes!.Order());
        Assert.False(capabilities.SupportsUniformLightingFrames);
        Assert.Null(capabilities.KeyboardLightingLayoutId);
        // No reviewed source admits a firmware Fn toggle for any of these exact models.
        Assert.Empty(capabilities.OneShotLaptopControls);
        // Host-managed Gaming Mode is reviewed per product; it is not a lighting control.
        Assert.Equal(product is not (0x0270 or 0x0276 or 0x0279 or 0x02E1) ? [OneShotLaptopControl.GamingMode] : Array.Empty<OneShotLaptopControl>(),
            capabilities.HostManagedLaptopControls.ToArray());
        // Host-drawn effects stay observed: they need a restore destination.
        Assert.Contains(wave ? LightingEffect.Fire : LightingEffect.AudioMeter, capabilities.ObservedLightingEffects);
        Assert.DoesNotContain(LightingEffect.Fire, capabilities.LightingEffects);

        DeviceCapabilities disabled = ExperimentalBladePort.CreateCapabilities(Model(product), false);
        Assert.Empty(disabled.LightingEffects);
        Assert.False(disabled.KeyboardEffectReadbackUnavailable);
    }

    [Theory]
    [MemberData(nameof(Products))]
    public void EffectEvidence_NamesOnlyTheExactProductsOwnReview(int product)
    {
        ExperimentalFeatureEvidence evidence = Assert.Single(ExperimentalBladeModels.FeatureEvidenceFor(Model(product)),
            feature => feature.Feature == "KeyboardBuiltInEffectsWithoutEffectReadback");
        // Laptops that share a Razer number have the USB product in the file name.
        string modelNumber = Model(product).ModelNumber.ToLowerInvariant()[..9];
        Assert.Matches($@"^evidence/source-reviewed-blades/2026-12-\d{{2}}-{modelNumber}(-{product:x4})?-keyboard-effects\.json$",
            evidence.Sources[0]);
        Assert.All(evidence.Sources.Skip(1), source =>
            Assert.StartsWith($"https://apps.razer.com/synapse/products/{product}/", source));
    }

    [Theory]
    [InlineData(0x0234)]
    [InlineData(0x0253)]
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

    public static TheoryData<int, LightingSettings, byte[]> EffectArguments
    {
        get
        {
            (LightingSettings Settings, byte[] Arguments)[] effects =
            [
                (LightingSettingsFactory.Static(new RgbColor(0x10, 0x20, 0x30), 50), [6, 0x10, 0x20, 0x30]),
                (LightingSettingsFactory.SpectrumCycling(50), [4]),
                (LightingSettingsFactory.BreathingRandom(50), [3, 3]),
                (LightingSettingsFactory.BreathingSingle(new RgbColor(1, 2, 3), 50), [3, 1, 1, 2, 3]),
                (LightingSettingsFactory.BreathingDual(new RgbColor(1, 2, 3), new RgbColor(4, 5, 6), 50),
                    [3, 2, 1, 2, 3, 4, 5, 6]),
                (LightingSettingsFactory.Wave(LightingDirection.Leftward, 50), [1, 1]),
                (LightingSettingsFactory.Wave(LightingDirection.Rightward, 50), [1, 2]),
            ];
            TheoryData<int, LightingSettings, byte[]> data = [];
            foreach (int product in IntentOnlyProducts)
            {
                foreach ((LightingSettings settings, byte[] arguments) in effects)
                {
                    if (settings.Effect != LightingEffect.Wave || !ProductsWithoutWave.Contains(product))
                    {
                        data.Add(product, settings, arguments);
                    }
                }
            }
            return data;
        }
    }

    [Theory]
    [MemberData(nameof(EffectArguments))]
    public async Task VisibleEffect_SetsConfirmedBrightnessThenExactMatrixEffectWithoutEffectQueries(
        int product, LightingSettings settings, byte[] expected)
    {
        var session = new Session { Brightness = 200 };
        await using ExperimentalBladePort port = Create(session, product: product);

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

    [Theory]
    [MemberData(nameof(Products))]
    public async Task Off_IsStagedBeforeDarkeningAndUnchangedBrightnessIsNotRewritten(int product)
    {
        var session = new Session { Brightness = 128 };
        await using ExperimentalBladePort port = Create(session, product: product);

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

    [Theory]
    [MemberData(nameof(Products))]
    public async Task LitEffectFromDark_StagesTheEffectBeforeRestoringBrightness(int product)
    {
        var session = new Session { Brightness = 0 };
        await using ExperimentalBladePort port = Create(session, product: product);

        await port.SetLightingAsync(LightingSettingsFactory.SpectrumCycling(50), default);

        Assert.Equal([(0x03, 0x83), (0x03, 0x0A), (0x03, 0x03), (0x03, 0x83)],
            session.Commands.Select(command => ((int)command.ClassId, (int)command.CommandId)));
        Assert.Equal(128, session.Brightness);
    }

    [Theory]
    [MemberData(nameof(Products))]
    public async Task UnconfirmedBrightness_StopsAsIndeterminateWithoutReplay(int product)
    {
        var session = new Session { Brightness = 0, IgnoreWrites = true };
        var policy = new ExperimentalFeaturesPolicy(Model(product));
        await using ExperimentalBladePort port = Create(session, policy, product);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetLightingAsync(LightingSettingsFactory.SpectrumCycling(50), default));

        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        int before = session.Commands.Count;
        await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetLightingAsync(LightingSettingsFactory.SpectrumCycling(50), default));
        Assert.Equal(before, session.Commands.Count);
    }

    [Theory]
    [MemberData(nameof(Products))]
    public async Task RejectedEffectWrite_IsReportedWithoutAnotherSequence(int product)
    {
        var session = new Session { FailEffectWrite = true };
        var policy = new ExperimentalFeaturesPolicy(Model(product));
        await using ExperimentalBladePort port = Create(session, policy, product);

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
    [MemberData(nameof(Products))]
    public async Task UnadmittedHostDrawnEffect_NeverReachesTheFirmware(int product)
    {
        var session = new Session();
        await using ExperimentalBladePort port = Create(session, product: product);

        await Assert.ThrowsAsync<CapabilityUnavailableException>(() =>
            port.SetLightingAsync(LightingSettingsFactory.Fire(50), default));
        Assert.Empty(session.Commands);
    }

    [Theory]
    [MemberData(nameof(WithoutWave))]
    public async Task Wave_IsRefusedBeforeAnyCommandWhereTheProductHasNone(int product)
    {
        var session = new Session();
        var policy = new ExperimentalFeaturesPolicy(Model(product));
        await using ExperimentalBladePort port = Create(session, policy, product);

        foreach (LightingDirection direction in new[] { LightingDirection.Leftward, LightingDirection.Rightward })
        {
            await Assert.ThrowsAsync<CapabilityUnavailableException>(() =>
                port.SetLightingAsync(LightingSettingsFactory.Wave(direction, 50), default));
        }
        Assert.Empty(session.Commands);
        Assert.True(policy.WritesAllowed);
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
