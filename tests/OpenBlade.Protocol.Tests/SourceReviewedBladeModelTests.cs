using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

public sealed partial class SourceReviewedBladeModelTests
{
    public static TheoryData<int> Products => new() { 0x02B6, 0x02B7, 0x02B8, 0x02C7 };

    [Fact]
    public void ThermalCommandEvidence_IsIncludedInTheModelSourcePins()
    {
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All.Where(model => model.ThermalPolicy is not null))
        {
            SourceReviewedThermalPolicy policy = model.ThermalPolicy!;
            Assert.Contains(policy.CommandEvidenceSource, policy.EvidenceSources);
        }
    }

    [Fact]
    public void Rows_ListEachPresetOnceAndPinEverySourceByHash()
    {
        foreach (ExperimentalBladeModel model in SourceReviewedBladeModels.All)
        {
            SourceReviewedThermalPolicy policy = model.ThermalPolicy!;
            PerformancePreset[] presets = [.. policy.Presets.Select(item => item.Preset)];
            Assert.Contains(PerformancePreset.Balanced, presets);
            Assert.Equal(presets.Distinct(), presets);
            Assert.All(policy.Presets, item => Assert.True(item.ManualFans?.IsWellFormed ?? true));
            Assert.All(policy.EvidenceSources, source => Assert.Matches(
                $"^https://apps\\.razer\\.com/synapse/products/{model.ProductId}/(mw|ui/static/js)/[^/;]+;SHA256=[0-9A-F]{{64}}$", source));
        }
    }

    private static ExperimentalBladeModel Model(int product) =>
        ExperimentalBladeModels.All.Single(model => model.ProductId == product);

    [Theory]
    [MemberData(nameof(Products))]
    public void Capabilities_AreExactAndBounded(int product)
    {
        ExperimentalBladeModel model = Model(product);
        DeviceCapabilities capabilities = ExperimentalBladePort.CreateCapabilities(model, true);
        Assert.Contains(PerformancePreset.Turbo, capabilities.PerformancePresets);
        Assert.Contains(PerformancePreset.BatteryBalanced, capabilities.PerformancePresets);
        Assert.Equal(product == 0x02C7, capabilities.PerformancePresets.Contains(PerformancePreset.MaximumPower));
        Assert.Equal(product == 0x02C7, capabilities.PerformancePresets.Contains(PerformancePreset.BatterySaver));
        Assert.DoesNotContain(PerformancePreset.Performance, capabilities.PerformancePresets);
        Assert.Equal(new[] { FanMode.Automatic, FanMode.Fixed, FanMode.ManualCurve }.Order(), capabilities.FanModes.Order());
        Assert.NotNull(capabilities.FanSpeedRange);
        Assert.Equal(product == 0x02B7, capabilities.HasFanStopSourceEvidence);
        Assert.False(capabilities.HasFanStopTrialEvidence);
        Assert.False(capabilities.SupportsFanStop); // The live guardian projects fresh availability.
        if (product == 0x02B6)
        {
            Assert.Empty(capabilities.LightingEffects);
        }
        else
        {
            LightingEffect[] effects = product == 0x02C7
                ? Enum.GetValues<LightingEffect>()
                : product == 0x02B7
                ? [LightingEffect.Off, LightingEffect.Breathing, LightingEffect.Wave]
                : [LightingEffect.Off, LightingEffect.Static, LightingEffect.Breathing, LightingEffect.Wave];
            Assert.Equal(effects.Order(),
                capabilities.LightingEffects.Order());
        }
        Assert.Equal(3, capabilities.LogoLightingModes.Count);
        Assert.True(capabilities.SupportsKeyboardBrightness);
        Assert.True(capabilities.SupportsIndependentLightingControls);
        Assert.Equal(product == 0x02C7, capabilities.SupportsUniformLightingFrames);
        // Product 695 admits HyperBoost on 02B7; the others do not declare it.
        Assert.Equal(product == 0x02B7 ? DeviceFeatureAccess.ReadWrite : null, capabilities.HyperBoostAccess);
        Assert.Null(capabilities.ThxAudio);
        Assert.Empty(capabilities.OneShotLaptopControls);
        Assert.Equal(new[] { 50, 55, 60, 65, 70, 75, 80, 100 }, capabilities.ChargeLimits.Order());
        CustomPerformanceCapabilities custom = Assert.IsType<CustomPerformanceCapabilities>(capabilities.CustomPerformance);
        bool cpuBoost = product is 0x02B6 or 0x02B7 or 0x02C7;
        bool gpuBoost = product == 0x02C7;
        Assert.Equal(gpuBoost ? 16 : cpuBoost ? 12 : 9, custom.AllowedCombinations.Count);
        Assert.All(custom.AllowedCombinations, pair =>
        {
            Assert.InRange((int)pair.Cpu, 0, cpuBoost ? 3 : 2);
            Assert.InRange((int)pair.Gpu, 0, gpuBoost ? 3 : 2);
        });
        Assert.Equal(product != 0x02C7, custom.SupportsMaximumFans);
        Assert.Contains(ExperimentalBladeModels.FeatureEvidenceFor(model),
            item => item.Basis.Contains("DynamicFanRanges", StringComparison.Ordinal));
    }

    [Theory]
    [MemberData(nameof(Products))]
    public async Task Turbo_UsesOwnProfileBothZonesFreshAdapterAndIndependentReadback(int product)
    {
        var session = new Session { Mode = 5 };
        var policy = new ExperimentalFeaturesPolicy(Model(product));
        await using var port = Create(product, session, policy);
        await port.SetPerformanceAsync(PerformancePreset.Turbo, default);
        Assert.Equal((byte)1, session.Mode);
        RazerCommandSpec[] setters = session.Commands.Where(command => command.CommandId == 0x02).ToArray();
        Assert.Equal(2, setters.Length);
        Assert.Equal(new byte[] { 1, 1, 1, 0 }, setters[0].Arguments.ToArray());
        Assert.Equal(new byte[] { 1, 2, 1, 0 }, setters[1].Arguments.ToArray());
        AssertFreshAdapterBeforeSetters(session);
        Assert.All(session.Commands.Where(command => command.CommandId == 0x82),
            command => Assert.Equal(1, command.Arguments.Span[0]));
        Assert.Equal(PerformancePreset.Turbo, (await port.QueryPerformanceFanStateAsync(default)).Performance);
        Assert.Equal(product != 0x02C7, session.Commands.Any(command => command.CommandId == 0x8F));
    }

    [Theory]
    [MemberData(nameof(Products))]
    public async Task Custom_HighHighEntersDirectlyAndChangesOnlyNeededLevels(int product)
    {
        var session = new Session { Mode = 1, Cpu = 0, Gpu = 1 };
        var policy = new ExperimentalFeaturesPolicy(Model(product));
        await using var port = Create(product, session, policy);
        await port.SetCustomPerformanceAsync(new(CustomPerformanceLevel.High, CustomPerformanceLevel.High), default);
        Assert.Equal((byte)4, session.Mode);
        Assert.Equal((byte)2, session.Cpu);
        Assert.Equal((byte)2, session.Gpu);
        Assert.All(session.Commands.Where(command => command.CommandId == 0x02),
            command => Assert.Equal(4, command.Arguments.Span[2]));
        Assert.Equal(2, session.Commands.Count(command => command.CommandId == 0x07));
        Assert.All(session.Commands.Where(command => command.CommandId is 0x87 or 0x07),
            command => Assert.Equal(1, command.Arguments.Span[0]));
        AssertFreshAdapterBeforeSetters(session);
        if (product == 0x02C7)
        {
            Assert.DoesNotContain(session.Commands, command => command.CommandId is 0x8F or 0x0F);
        }
    }

    [Fact]
    public async Task MaximumPowerAndTurbo_AreDistinctReadbackStates()
    {
        var session = new Session { Mode = 1 };
        await using var port = Create(0x02C7, session);
        await port.SetPerformanceAsync(PerformancePreset.MaximumPower, default);
        Assert.Equal((byte)2, session.Mode);
        Assert.Equal(PerformancePreset.MaximumPower, (await port.QueryPerformanceFanStateAsync(default)).Performance);
        await port.SetPerformanceAsync(PerformancePreset.Turbo, default);
        Assert.Equal((byte)1, session.Mode);
    }

    [Theory]
    [MemberData(nameof(Products))]
    public async Task CpuBoost_UsesExactModelAdmissionAndIndependentLevelReadback(int product)
    {
        var session = new Session { Mode = 4, Cpu = 2, Gpu = 2 };
        await using var port = Create(product, session);
        var requested = new CustomPerformanceSettings(CustomPerformanceLevel.Boost, CustomPerformanceLevel.High);
        if (product is 0x02B6 or 0x02B7 or 0x02C7)
        {
            await port.SetCustomPerformanceAsync(requested, default);
            RazerCommandSpec setter = Assert.Single(session.Commands, command => command.CommandId == 0x07);
            Assert.Equal(new byte[] { 1, 1, 3 }, setter.Arguments.ToArray());
            Assert.Equal(requested, (await port.QueryPerformanceFanStateAsync(default)).CustomPerformance);
        }
        else
        {
            await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetCustomPerformanceAsync(requested, default));
            Assert.Empty(session.Commands);
        }
    }

    [Theory]
    [MemberData(nameof(Products))]
    [MemberData(nameof(EarlyBatteryProducts))]
    public async Task Battery_StatusOnlyAckStillRequiresIndependentStateChange(int product)
    {
        var session = new Session { EmptyBatteryAck = true };
        var policy = new ExperimentalFeaturesPolicy(Model(product));
        await using var port = Create(product, session, policy);
        await port.SetChargeLimitAsync(75, default);
        Assert.Equal((byte)0xCB, session.Battery);
        Assert.Equal(BatteryCommands(product, 0x92, 0x12, 0x92), session.Commands.Select(command => command.CommandId));
        session.IgnoreWrites = true;
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() => port.SetChargeLimitAsync(80, default));
        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        Assert.Equal(2, session.Commands.Count(command => command.CommandId == 0x12));
    }

    [Theory]
    [MemberData(nameof(Products))]
    [MemberData(nameof(EarlyBatteryProducts))]
    public async Task BatteryBalanced_UsesRawSixWithFreshBatteryAdapter(int product)
    {
        var session = new Session { Mode = 0, Adapter = [0, 0x11] };
        await using var port = Create(product, session, power: () => PowerSource.Battery);
        await port.SetPerformanceAsync(PerformancePreset.BatteryBalanced, default);
        Assert.Equal((byte)6, session.Mode);
        Assert.Equal(PerformancePreset.BatteryBalanced, (await port.QueryPerformanceFanStateAsync(default)).Performance);
        AssertFreshAdapterBeforeSetters(session);
    }

    [Theory]
    [InlineData(0x02B6)]
    [InlineData(0x02B7)]
    [InlineData(0x02B8)]
    public async Task BatteryBalanced_ClearsMaximumFansAfterAcDisconnectBeforeEitherPresetSetter(int product)
    {
        var session = new Session { Mode = 4 };
        PowerSource power = PowerSource.PluggedIn;
        var policy = new ExperimentalFeaturesPolicy(Model(product));
        await using var port = Create(product, session, policy, power: () => power);
        await port.SetCustomPerformanceAsync(
            new(CustomPerformanceLevel.Low, CustomPerformanceLevel.Low) { MaximumFans = true }, default);
        Assert.Equal(TemporaryFullChargeProtocol.MaximumFanSpeedBit, session.Flags);

        power = PowerSource.Battery;
        session.Adapter = [0, 0x11];
        session.Commands.Clear();
        await port.SetPerformanceAsync(PerformancePreset.BatteryBalanced, default);

        // Each exact vendor non-Custom transition disables Maximum Fans before
        // its DC-Balanced branch. Confirm cleanup before issuing either mode SET.
        RazerCommandSpec[] setters = session.Commands.Where(command => command.CommandId < 0x80).ToArray();
        Assert.Collection(setters,
            command =>
            {
                Assert.Equal((byte)0x07, command.ClassId);
                Assert.Equal((byte)0x0F, command.CommandId);
                Assert.Equal(new byte[] { 0 }, command.Arguments.ToArray());
            },
            command => Assert.Equal(new byte[] { 1, 1, 6, 0 }, command.Arguments.ToArray()),
            command => Assert.Equal(new byte[] { 1, 2, 6, 0 }, command.Arguments.ToArray()));
        int cleanupIndex = session.Commands.IndexOf(setters[0]);
        Assert.Equal((byte)0x8F, session.Commands[cleanupIndex + 1].CommandId);
        Assert.Equal((byte)0, session.Flags);
        Assert.Equal((byte)6, session.Mode);
        Assert.Equal(PerformancePreset.BatteryBalanced, (await port.QueryPerformanceFanStateAsync(default)).Performance);
        Assert.True(policy.WritesAllowed);
        AssertFreshAdapterBeforeSetters(session);
    }

    [Fact]
    public async Task BatteryMaximumFansCleanup_RequiresMatchingFirmwareBatteryAdapter()
    {
        var session = new Session { Mode = 4, Flags = TemporaryFullChargeProtocol.MaximumFanSpeedBit };
        var policy = new ExperimentalFeaturesPolicy(Model(0x02B6));
        await using var port = Create(0x02B6, session, policy, power: () => PowerSource.Battery);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetPerformanceAsync(PerformancePreset.BatteryBalanced, default));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.True(policy.WritesAllowed);
        Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);
    }

    [Fact]
    public async Task BatteryMaximumFansCleanup_RechecksPowerAtNativeSubmission()
    {
        var session = new Session { Mode = 4, Flags = TemporaryFullChargeProtocol.MaximumFanSpeedBit, Adapter = [0, 0x11] };
        PowerSource power = PowerSource.Battery;
        session.BeforeSubmission = command =>
        {
            if (command.ClassId == 0x07 && command.CommandId == 0x0F)
            {
                power = PowerSource.UsbC;
            }
        };
        var policy = new ExperimentalFeaturesPolicy(Model(0x02B6));
        await using var port = Create(0x02B6, session, policy, power: () => power);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetPerformanceAsync(PerformancePreset.BatteryBalanced, default));

        Assert.Equal(PowerSource.UsbC, power);
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.True(policy.WritesAllowed);
        Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);
    }

    [Fact]
    public async Task BatteryMaximumFansCleanup_UnconfirmedClearPausesBeforePresetWithoutReplay()
    {
        var session = new Session
        {
            Mode = 4,
            Flags = TemporaryFullChargeProtocol.MaximumFanSpeedBit,
            Adapter = [0, 0x11],
            IgnoreWrites = true,
        };
        var policy = new ExperimentalFeaturesPolicy(Model(0x02B6));
        await using var port = Create(0x02B6, session, policy, power: () => PowerSource.Battery);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetPerformanceAsync(PerformancePreset.BatteryBalanced, default));

        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        Assert.Single(session.Commands, command => command.CommandId == 0x0F);
        Assert.DoesNotContain(session.Commands, command => command.CommandId == 0x02);
        int before = session.Commands.Count;
        await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetPerformanceAsync(PerformancePreset.BatteryBalanced, default));
        Assert.Equal(before, session.Commands.Count);
    }

    [Theory]
    [MemberData(nameof(Products))]
    public async Task AutomaticHandback_PreservesPresetAndNeverQueriesOrWritesTargets(int product)
    {
        var session = new Session { Mode = 1, Manual = 1 };
        await using var port = Create(product, session);
        await port.SetFanModeAsync(FanMode.Automatic, default);
        Assert.Equal((byte)1, session.Mode);
        Assert.Equal((byte)0, session.Manual);
        Assert.All(session.Commands.Where(command => command.CommandId == 0x02),
            command => Assert.Equal(new byte[] { 1, command.Arguments.Span[1], 1, 0 }, command.Arguments.ToArray()));
        Assert.DoesNotContain(session.Commands, command => command.CommandId is 0x81 or 0x01 or 0x83);
        AssertFreshAdapterBeforeSetters(session);
    }

    [Theory]
    [MemberData(nameof(Products))]
    public async Task BatteryAutomaticHandback_PreservesConfirmedRawAcBalanced(int product)
    {
        var session = new Session { Mode = 0, Manual = 1, Adapter = [0, 0x11] };
        var policy = new ExperimentalFeaturesPolicy(Model(product));
        await using var port = Create(product, session, policy, power: () => PowerSource.Battery);
        await port.SetFanModeAsync(FanMode.Automatic, default);
        Assert.True(policy.WritesAllowed);
        Assert.Equal((byte)0, session.Mode);
        Assert.Equal((byte)0, session.Manual);
        Assert.All(session.Commands.Where(command => command.CommandId == 0x02),
            command => Assert.Equal(0, command.Arguments.Span[2]));
        Assert.DoesNotContain(session.Commands, command => command.CommandId is 0x81 or 0x01 or 0x83);
    }

    [Theory]
    [MemberData(nameof(Products))]
    public async Task ManualBaseline_BlocksPresetAndCustomUntilExplicitHandback(int product)
    {
        var session = new Session { Mode = 0, Manual = 1 };
        await using var port = Create(product, session);
        BladeWriteException preset = await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetPerformanceAsync(PerformancePreset.Turbo, default));
        Assert.Contains("fresh range", preset.Message);
        Assert.Equal(WriteSubmissionState.KnownNotApplied, preset.SubmissionState);
        await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetCustomPerformanceAsync(new(CustomPerformanceLevel.High, CustomPerformanceLevel.High), default));
        Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetFanTargetsAsync(1000, 1000, default));
    }

    [Theory]
    [MemberData(nameof(Products))]
    [MemberData(nameof(EarlyBatteryProducts))]
    public async Task Battery_DisableRetainsThresholdAndRequiresExactReadback(int product)
    {
        var session = new Session { Battery = 0xB7 };
        await using var port = Create(product, session);
        await port.SetProtectionOffAsync(default);
        Assert.Equal((byte)55, session.Battery);
        Assert.Equal(BatteryCommands(product, 0x92, 0x12, 0x92), session.Commands.Select(command => command.CommandId));
        await port.SetChargeLimitAsync(75, default);
        Assert.Equal((byte)0xCB, session.Battery);
        int before = session.Commands.Count;
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetChargeLimitAsync(77, default));
        Assert.Equal(before, session.Commands.Count);
    }

    [Theory]
    [MemberData(nameof(Products))]
    public async Task ReadbackMismatch_PausesAllFutureWritesWithoutReplay(int product)
    {
        var session = new Session { Mode = 0, IgnoreWrites = true };
        var policy = new ExperimentalFeaturesPolicy(Model(product));
        await using var port = Create(product, session, policy);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetPerformanceAsync(PerformancePreset.Turbo, default));
        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        Assert.Equal(2, session.Commands.Count(command => command.CommandId == 0x02));
        int before = session.Commands.Count;
        await Assert.ThrowsAsync<BladeWriteException>(() => port.SetChargeLimitAsync(80, default));
        Assert.Equal(before, session.Commands.Count);
    }

    [Theory]
    [MemberData(nameof(Products))]
    public async Task Recovery_QueriesOnlyAdmittedFeaturesAndReadsFullChargeOnlyWhereAdmitted(int product)
    {
        var session = new Session { Mode = 4 };
        await using var port = Create(product, session);
        ConfirmedDeviceState recovered = await port.ReadRecoveryStateAsync(default);
        Assert.Null(recovered.Lighting);
        if (product == 0x02B6)
        {
            Assert.Null(recovered.LogoLighting);
            Assert.Equal(new IndependentLightingSettings(50, LogoLightingMode.Static), recovered.IndependentLighting);
        }
        else
        {
            Assert.Equal(LogoLightingMode.Static, recovered.LogoLighting);
        }
        Assert.NotNull(recovered.Battery);
        // Every model here admits temporary full charge.
        Assert.False(recovered.Battery.TemporaryFullCharge);
        Assert.All(session.Commands, command =>
            Assert.True(command.ClassId == 0x0D && command.CommandId is 0x82 or 0x87
                || command.ClassId == 0x07 && command.CommandId is 0x92 or 0x8F
                || command.ClassId == 0x03 && command.CommandId is 0x80 or 0x82 or 0x83
                || product == 0x02C7 && command.ClassId == 0 && command.CommandId == 0xD9
                || command.ClassId == 0x0F && command.CommandId == 0x82));
        if (product == 0x02C7)
        {
            Assert.Single(session.Commands, command => command.ClassId == 0x07 && command.CommandId == 0x8F);
            Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);
        }
    }

    [Theory]
    [MemberData(nameof(Products))]
    public async Task LostIdentityAndContradictoryBatteryAdapter_BlockBeforeSubmission(int product)
    {
        var session = new Session { Mode = 0 };
        await using (var port = Create(product, session, identity: () => false))
        {
            await Assert.ThrowsAsync<BladeWriteException>(() => port.SetPerformanceAsync(PerformancePreset.Turbo, default));
            Assert.Empty(session.Commands);
        }
        session.Adapter = [0, 0x11];
        await using var second = Create(product, session);
        await Assert.ThrowsAsync<BladeWriteException>(() => second.SetPerformanceAsync(PerformancePreset.Turbo, default));
        Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);
    }

    [Theory]
    [MemberData(nameof(Products))]
    [MemberData(nameof(EarlyBatteryProducts))]
    public async Task BatteryPreset_RejectsContradictoryFullPowerAdapter(int product)
    {
        var session = new Session();
        var policy = new ExperimentalFeaturesPolicy(Model(product));
        await using var port = Create(product, session, policy, power: () => PowerSource.Battery);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetPerformanceAsync(PerformancePreset.BatteryBalanced, default));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.True(policy.WritesAllowed);
        Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);
    }

    [Fact]
    public async Task PowerChangesAtNativeBoundary_BlockWithoutSubmissionOrPause()
    {
        var session = new Session();
        PowerSource power = PowerSource.PluggedIn;
        session.BeforeSubmission = command =>
        {
            if (command.CommandId == 0x02)
            {
                power = PowerSource.UsbC;
            }
        };
        var policy = new ExperimentalFeaturesPolicy(Model(0x02C7));
        await using var port = Create(0x02C7, session, policy, power: () => power);
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetPerformanceAsync(PerformancePreset.Turbo, default));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.True(policy.WritesAllowed);
        Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);
    }

    [Fact]
    public async Task SharedPowerControl_RefusesOtherBitsBeforeAnyCustomWrites()
    {
        var session = new Session { Flags = 0x04 };
        await using var port = Create(0x02B8, session);
        await Assert.ThrowsAsync<BladeWriteException>(() => port.SetCustomPerformanceAsync(
            new(CustomPerformanceLevel.High, CustomPerformanceLevel.High) { MaximumFans = true }, default));
        Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);
    }

    [Theory]
    [MemberData(nameof(Products))]
    [MemberData(nameof(EarlyProducts))]
    [MemberData(nameof(LegacyProducts))]
    [MemberData(nameof(December2026Products))]
    public async Task Transactions_StayWithinExactVendorRange(int product)
    {
        var session = new Session();
        await using var port = Create(product, session);
        for (int index = 0; index < 20; index++)
        {
            await port.QueryPerformanceFanStateAsync(default);
        }
        Assert.All(session.Transactions, transaction => Assert.InRange(transaction, 1, 31));
        Assert.Equal(1, session.Transactions[31]);
    }

    private static ExperimentalBladePort Create(int product, Session session,
        ExperimentalFeaturesPolicy? policy = null, Func<bool>? identity = null, Func<PowerSource>? power = null,
        Func<TimeSpan, CancellationToken, Task>? confirmationDelay = null) =>
        new(session, new(), Model(product), policy ?? new(Model(product)), identity ?? (() => true),
            power ?? (() => PowerSource.PluggedIn), confirmationDelay ?? ((_, _) => Task.CompletedTask));

    private static void AssertFreshAdapterBeforeSetters(Session session)
    {
        for (int index = 0; index < session.Commands.Count; index++)
        {
            if (session.Commands[index].CommandId < 0x80
                && (session.Commands[index].ClassId == 0x0D
                    || session.Commands[index].ClassId == 0x07 && session.Commands[index].CommandId == 0x0F))
            {
                Assert.Equal(0x8C, session.Commands[index - 1].CommandId);
            }
        }
    }

    private sealed class Session : IRazerCommandSession
    {
        internal byte Mode;
        internal byte Manual;
        internal byte SecondManual;
        internal bool IndependentFanModeFlags;
        internal byte Cpu;
        internal byte Gpu;
        internal byte Flags;
        internal byte Brightness = 128;
        internal byte LogoOn = 1;
        internal byte LogoEffect;
        internal byte[] McuLighting = [0, 5, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        // LED38 defaults to unrestorable Spectrum, so frames stay keyboard-only.
        internal byte[] McuVaporChamber = [0, 38, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        internal bool EchoLightingAck;
        internal bool EchoThermalAck;
        internal byte SavedBrightness = 128;
        internal bool McuCustomOverlay;
        internal bool McuStaticEqualityShortcut;
        internal bool RejectLightingQuery;
        internal bool RetireOnQueryFailure;
        private RazerCommandSessionDisposition disposition;
        internal bool RejectLogoQuery;
        internal bool RejectVaporChamberQuery;
        // Rejects the LED38 effect GET (0F/82 region 38), not the 03/80 enabled GET.
        internal bool RejectVaporChamberEffectQuery;
        // Acknowledges LED38 effect SETs without changing the record.
        internal bool IgnoreVaporChamberWrites;
        // Returned for the LED38 effect GET before it is recorded, like a refusal
        // that never reaches the device.
        internal HidSessionResult<ReadOnlyMemory<byte>>? VaporChamberEffectQueryRefusal;
        // Replaces the zone byte of 0D/81 replies, like a malformed target GET.
        internal byte? TargetZoneOverride;
        internal byte Fan1 = 45;
        internal byte Fan2 = 45;
        internal byte[] DynamicFanRange = [0, 0, 0, 0, 0, 0, 37, 0, 45, 0, 53, 0];
        internal bool RejectDynamicFanRange;
        internal byte Battery = 0xD0;
        internal byte[] Adapter = [0x11, 0x11];
        internal bool IgnoreWrites;
        internal bool EmptyBatteryAck;
        internal byte[]? BatteryAck;
        internal Queue<byte[]> BatteryReadbacks = new();
        internal bool RejectBatteryQuery;
        internal bool RejectAdapterQuery;
        internal HidSessionResult<ReadOnlyMemory<byte>>? AdapterResult;
        internal bool AdapterResponseAvailable;
        internal Action<RazerCommandSpec>? BeforeSubmission;
        // One-shot failures of the next keyboard 0F/82 read.
        internal HidSessionFailureKind? McuSelectionReadFailure;
        internal Exception? McuSelectionReadException;
        internal List<(byte ClassId, byte CommandId, FirmwareQueryOutcome Outcome)> RetainedQueryFailures { get; } = [];
        public void RetainQueryFailure(byte classId, byte commandId, FirmwareQueryOutcome outcome) =>
            RetainedQueryFailures.Add((classId, commandId, outcome));
        internal List<RazerCommandSpec> Commands { get; } = [];
        internal List<int> Transactions { get; } = [];
        public RazerCommandSessionDisposition Disposition => disposition;

        public Task<HidSessionResult<ReadOnlyMemory<byte>>> ExecuteAsync(RazerCommandSpec command,
            Func<TransactionIdAssignment> assignTransactionId, TimeSpan exchangeTimeout, CancellationToken cancellationToken)
        {
            BeforeSubmission?.Invoke(command);
            if (command.SubmissionAllowed?.Invoke() == false)
            {
                return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(default, HidSessionFailureKind.IdentityBlocked)
                {
                    Diagnostic = new(HidSessionFailurePhase.Guard, HidSessionFailureKind.IdentityBlocked, null, null),
                });
            }
            if (VaporChamberEffectQueryRefusal is { } refusal && command.ClassId == 0x0F
                && command.CommandId == 0x82 && command.Arguments.Span[1] == 38)
            {
                return Task.FromResult(refusal);
            }
            Commands.Add(command);
            Transactions.Add(assignTransactionId().TransactionId);
            if (command.ClassId == 0x0F && command.CommandId == 0x82 && command.Arguments.Span[1] == 5)
            {
                if (McuSelectionReadException is { } thrown)
                {
                    McuSelectionReadException = null;
                    throw thrown;
                }
                if (McuSelectionReadFailure is { } kind)
                {
                    McuSelectionReadFailure = null;
                    return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(default, kind));
                }
            }
            if (command.ClassId == 0x07 && command.CommandId == 0x8C && AdapterResult is { } adapterResult)
            {
                return Task.FromResult(adapterResult);
            }
            if (RejectBatteryQuery && command.ClassId == 0x07 && command.CommandId == 0x92
                || RejectAdapterQuery && command.ClassId == 0x07 && command.CommandId == 0x8C
                || RejectDynamicFanRange && command.ClassId == 0x0D && command.CommandId == 0x83
                || RejectLightingQuery && command.ClassId == 0x03 && command.CommandId >= 0x80
                || RejectLogoQuery && command.ClassId == 0x03 && command.CommandId is 0x80 or 0x82
                || RejectVaporChamberQuery && command.ClassId == 0x03 && command.CommandId == 0x80
                    && command.Arguments.Span[1] == 38
                || RejectVaporChamberEffectQuery && command.ClassId == 0x0F && command.CommandId == 0x82
                    && command.Arguments.Span[1] == 38)
            {
                if (RetireOnQueryFailure)
                {
                    disposition = RazerCommandSessionDisposition.RecoveryRequired;
                }
                return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(default, HidSessionFailureKind.ProtocolFailure));
            }
            byte[] arguments = command.Arguments.ToArray();
            byte[] payload = (command.ClassId, command.CommandId) switch
            {
                (0x03, 0x83) => [arguments[0], 5, Brightness],
                (0x03, 0x80) => arguments[1] == 38 ? [0, 38, 1] : [arguments[0], 4, LogoOn],
                (0x00, 0xD9) => [0, 1, 1],
                (0x03, 0x82) => [arguments[0], 4, LogoEffect],
                (0x03, 0x00) or (0x03, 0x02) or (0x03, 0x03) => EchoLightingAck ? arguments : [],
                (0x0F, 0x82) => arguments[1] == 38 ? McuVaporChamber.ToArray() : McuLighting.ToArray(),
                (0x0F, 0x02) => arguments,
                (0x03, 0x0A) or (0x03, 0x0B) => [],
                (0x07, 0x8C) => Adapter,
                (0x07, 0x8F) => [Flags],
                (0x07, 0x92) => BatteryReadbacks.TryDequeue(out byte[]? readback) ? readback : [Battery],
                (0x07, 0x12) => BatteryAck ?? arguments,
                (0x0D, 0x82) => [arguments[0], arguments[1], Mode, IndependentFanModeFlags && arguments[1] == 2 ? SecondManual : Manual],
                (0x0D, 0x87) => [arguments[0], arguments[1], arguments[1] == 1 ? Cpu : Gpu],
                (0x0D, 0x81) => [arguments[0], TargetZoneOverride ?? arguments[1], arguments[1] == 1 ? Fan1 : Fan2],
                (0x0D, 0x83) => DynamicFanRange,
                (0x07, 0x0F) or (0x0D, 0x02) or (0x0D, 0x07) or (0x0D, 0x01) => arguments,
                _ => throw new InvalidOperationException($"Unexpected command {command.ClassId:X2}/{command.CommandId:X2}"),
            };
            if (!IgnoreWrites)
            {
                switch (command.ClassId, command.CommandId)
                {
                    case (0x03, 0x03): Brightness = arguments[2]; break;
                    case (0x03, 0x02): LogoEffect = arguments[2]; break;
                    case (0x03, 0x00): LogoOn = arguments[2]; break;
                    case (0x03, 0x0A):
                        byte mode = arguments[0] switch { 0 => 0, 6 => 1, 4 => 3, 3 => 2, 1 => 4, _ => throw new InvalidOperationException() };
                        McuLighting = [0, 5, mode, 0, 0, 0, 0, 0, 0, 0, 0, 0];
                        if (mode == 1)
                        {
                            McuLighting[5] = 1;
                            arguments.AsSpan(1, 3).CopyTo(McuLighting.AsSpan(6));
                        }
                        if (mode == 2 && arguments[1] is 1 or 2)
                        {
                            McuLighting[5] = arguments[1];
                            arguments.AsSpan(2).CopyTo(McuLighting.AsSpan(6));
                        }
                        if (mode == 4)
                        {
                            McuLighting[3] = arguments[1];
                            McuLighting[4] = 40;
                        }
                        Brightness = SavedBrightness;
                        McuCustomOverlay = false;
                        break;
                    case (0x0F, 0x02) when arguments[1] == 38 && IgnoreVaporChamberWrites:
                        break;
                    case (0x0F, 0x02) when arguments[1] == 38:
                        // KI8110 LED38 setter shortcuts: same Off, same-count
                        // Breathing and same-direction Wave keep the record.
                        if (arguments[2] == McuVaporChamber[2] && (arguments[2] == 0
                            || arguments[2] == 2 && arguments[5] == McuVaporChamber[5]
                            || arguments[2] == 4 && arguments[3] == McuVaporChamber[3]))
                        {
                            break;
                        }
                        McuVaporChamber = [0, 38, arguments[2], 0, 0, 0, 0, 0, 0, 0, 0, 0];
                        if (arguments[2] is 1 or 2)
                        {
                            arguments.AsSpan(3).CopyTo(McuVaporChamber.AsSpan(3));
                        }
                        if (arguments[2] == 4)
                        {
                            McuVaporChamber[3] = arguments[3];
                            McuVaporChamber[4] = 40;
                        }
                        break;
                    case (0x0F, 0x02):
                        if (arguments[2] == 0 && McuLighting[2] == 0)
                        {
                            break; // Exact newer MCU shortcut precedes overlay cleanup.
                        }
                        McuCustomOverlay = arguments[2] == 8;
                        if (McuStaticEqualityShortcut && arguments[2] == 1 && McuLighting[2] == 1
                            || arguments[2] == 2 && McuLighting[2] == 2 && McuLighting[5] == arguments[5])
                        {
                            break; // RGB is not copied by these firmware equality branches.
                        }
                        McuLighting = [arguments[0], 5, arguments[2], 0, 0, 0, 0, 0, 0, 0, 0, 0];
                        if (arguments[2] is 1 or 2)
                        {
                            arguments.AsSpan(3).CopyTo(McuLighting.AsSpan(3));
                        }
                        if (arguments[2] == 4)
                        {
                            McuLighting[3] = arguments[3];
                            McuLighting[4] = 40;
                        }
                        break;
                    case (0x07, 0x12): Battery = arguments[0]; break;
                    case (0x07, 0x0F): Flags = arguments[0]; break;
                    case (0x0D, 0x02):
                        Mode = arguments[2];
                        if (IndependentFanModeFlags && arguments[1] == 2) { SecondManual = arguments[3]; }
                        else { Manual = arguments[3]; }
                        break;
                    case (0x0D, 0x01):
                        if (arguments[1] == 1) { Fan1 = arguments[2]; }
                        else { Fan2 = arguments[2]; }
                        break;
                    case (0x0D, 0x07):
                        if (arguments[1] == 1)
                        {
                            Cpu = arguments[2];
                        }
                        else
                        {
                            Gpu = arguments[2];
                        }
                        break;
                }
            }
            // Exact Synapse thermal helpers accept successful status-only ACKs.
            if (!EchoThermalAck && command.ClassId == 0x0D && command.CommandId < 0x80
                || EmptyBatteryAck && command.ClassId == 0x07 && command.CommandId == 0x12)
            {
                payload = [];
            }
            return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(payload, null)
            {
                UnclassifiedAdapterResponseAvailable = command.ClassId == 0x07 && command.CommandId == 0x8C && AdapterResponseAvailable,
            });
        }

        public ValueTask DisposeAsync() => ValueTask.CompletedTask;
    }
    [Theory]
    [MemberData(nameof(Products))]
    public async Task LimitedExternal_TurboAndCustomKeepRequestedModesAndFreshAdapterChecks(int product)
    {
        var session = new Session { Adapter = [2, 17] };
        await using var port = Create(product, session, power: () => PowerSource.UsbC);
        await port.SetPerformanceAsync(PerformancePreset.Turbo, default);
        Assert.Equal((byte)1, session.Mode);
        await port.SetCustomPerformanceAsync(new(CustomPerformanceLevel.High, CustomPerformanceLevel.High), default);
        Assert.Equal((byte)4, session.Mode);
        Assert.Equal((byte)2, session.Cpu);
        Assert.Equal((byte)2, session.Gpu);
        AssertFreshAdapterBeforeSetters(session);
        Assert.Equal(AdapterPowerState.UsbCPower45W, await port.QueryAdapterPowerStateAsync(default));
    }

    [Theory]
    [MemberData(nameof(Products))]
    [MemberData(nameof(EarlyBatteryProducts))]
    public async Task LimitedExternal_AdmitsModelSupportedBatteryBalanced(int product)
    {
        var session = new Session { Adapter = [7, 17] };
        await using var port = Create(product, session, power: () => PowerSource.UsbC);
        await port.SetPerformanceAsync(PerformancePreset.BatteryBalanced, default);
        Assert.Equal((byte)6, session.Mode);
        Assert.Equal(PerformancePreset.BatteryBalanced, (await port.QueryPerformanceFanStateAsync(default)).Performance);
        AssertFreshAdapterBeforeSetters(session);
    }
}
