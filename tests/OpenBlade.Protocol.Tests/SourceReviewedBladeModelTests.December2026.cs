using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

// The 15 laptops admitted from the 2026-12-22 reviews in evidence/source-reviewed-blades.
// Expectations are transcribed from those reviews. Fan ranges are in the dynamic fan
// theory, lighting in the shared lighting theories.
public sealed partial class SourceReviewedBladeModelTests
{
    public sealed record December2026Model(int Product, string Number, string Name, PerformancePreset[] Presets,
        int CustomCombinations, bool Logo, bool Battery);

    private static readonly December2026Model[] December2026 =
    [
        new(0x0233, "RZ09-0238", "Blade",
            [PerformancePreset.Balanced, PerformancePreset.Gaming],
            CustomCombinations: 0, Logo: true, Battery: false),
        new(0x0239, "RZ09-0281", "Blade Stealth",
            [PerformancePreset.Balanced, PerformancePreset.Gaming],
            CustomCombinations: 0, Logo: false, Battery: false),
        new(0x023A, "RZ09-0288", "Blade",
            [PerformancePreset.Balanced, PerformancePreset.Gaming, PerformancePreset.Creator],
            CustomCombinations: 0, Logo: true, Battery: false),
        new(0x023B, "RZ09-0270", "Blade",
            [PerformancePreset.Balanced, PerformancePreset.Gaming],
            CustomCombinations: 0, Logo: false, Battery: false),
        new(0x0240, "RZ09-0238", "Blade",
            [PerformancePreset.Balanced, PerformancePreset.Gaming],
            CustomCombinations: 0, Logo: false, Battery: false),
        new(0x024A, "RZ09-0310", "Razer Blade Stealth 13 Late 2019",
            [PerformancePreset.Balanced, PerformancePreset.Gaming],
            CustomCombinations: 0, Logo: false, Battery: false),
        new(0x024D, "RZ09-03135", "Blade 15 Studio Edition - Late 2019",
            [PerformancePreset.Balanced, PerformancePreset.Custom],
            CustomCombinations: 9, Logo: false, Battery: false),
        new(0x0252, "RZ09-03102", "Blade Stealth 13 (Early 2020) - RZ09-0310",
            [PerformancePreset.Balanced, PerformancePreset.Gaming],
            CustomCombinations: 0, Logo: false, Battery: false),
        new(0x0256, "RZ09-0329", "Blade Pro 17 (Early 2020) - RZ09-0329",
            [PerformancePreset.Balanced, PerformancePreset.Custom],
            CustomCombinations: 9, Logo: true, Battery: false),
        new(0x0259, "RZ09-0327", "Blade Stealth 13 (Late 2020) - RZ09-0327",
            [PerformancePreset.Balanced, PerformancePreset.Gaming],
            CustomCombinations: 0, Logo: false, Battery: false),
        new(0x026D, "RZ09-0367", "Blade 15 Advanced Model (Early 2021) - RZ09-036",
            [PerformancePreset.Balanced, PerformancePreset.Custom],
            CustomCombinations: 12, Logo: true, Battery: false),
        new(0x026E, "RZ09-0368", "Blade Pro 17 (Early 2021) - RZ09-0368",
            [PerformancePreset.Balanced, PerformancePreset.Custom],
            CustomCombinations: 12, Logo: true, Battery: false),
        new(0x027A, "RZ09-0410", "Blade 15 Base Model (Mid 2021) - RZ09-0410",
            [PerformancePreset.Balanced, PerformancePreset.Gaming, PerformancePreset.Creator],
            CustomCombinations: 0, Logo: false, Battery: false),
        new(0x029E, "RZ09-0485", "Blade 15 - RZ09-0485",
            [PerformancePreset.Balanced, PerformancePreset.Silent, PerformancePreset.BatteryBalanced, PerformancePreset.Custom],
            CustomCombinations: 12, Logo: false, Battery: true),
        new(0x02E1, "RZ09-0582", "Blade 18 - RZ09-0582",
            [PerformancePreset.Balanced, PerformancePreset.Silent, PerformancePreset.Turbo, PerformancePreset.MaximumPower, PerformancePreset.BatteryBalanced, PerformancePreset.BatterySaver, PerformancePreset.Custom],
            CustomCombinations: 16, Logo: true, Battery: true),
    ];

    public static TheoryData<int> December2026Products => [.. December2026.Select(model => model.Product)];

    // Raw firmware modes, transcribed again rather than read from production code.
    private static byte RawMode(PerformancePreset preset) => preset switch
    {
        PerformancePreset.Balanced => 0,
        PerformancePreset.Gaming or PerformancePreset.Turbo => 1,
        PerformancePreset.Creator or PerformancePreset.MaximumPower => 2,
        PerformancePreset.BatterySaver => 3,
        PerformancePreset.Custom => 4,
        PerformancePreset.Silent => 5,
        PerformancePreset.BatteryBalanced => 6,
        _ => throw new InvalidOperationException(),
    };

    private static bool BatteryPreset(PerformancePreset preset) =>
        preset is PerformancePreset.BatteryBalanced or PerformancePreset.BatterySaver;

    [Fact]
    public void December2026_ListsEveryNewModelOnce()
    {
        Assert.Equal(15, December2026.Length);
        Assert.Equal(15, December2026.Select(model => model.Product).Distinct().Count());
    }

    [Theory]
    [MemberData(nameof(December2026Products))]
    public void December2026_IdentityAndCapabilitiesMatchTheReview(int product)
    {
        December2026Model expected = December2026.Single(model => model.Product == product);
        ExperimentalBladeModel model = Model(product);
        Assert.Equal((expected.Number, expected.Name), (model.ModelNumber, model.ProductName));
        DeviceCapabilities capabilities = ExperimentalBladePort.CreateCapabilities(model, true);
        Assert.Equal(expected.Presets.Order(), capabilities.PerformancePresets.Order());
        Assert.Equal(new[] { FanMode.Automatic, FanMode.Fixed, FanMode.ManualCurve }.Order(), capabilities.FanModes.Order());
        Assert.Equal(expected.CustomCombinations, capabilities.CustomPerformance?.AllowedCombinations.Count ?? 0);
        Assert.NotEqual(true, capabilities.CustomPerformance?.SupportsMaximumFans);
        Assert.Equal(expected.Logo ? 3 : 0, capabilities.LogoLightingModes.Count);
        Assert.True(capabilities.SupportsKeyboardBrightness);
        Assert.Equal(expected.Battery ? [50, 55, 60, 65, 70, 75, 80, 100] : Array.Empty<int>(), capabilities.ChargeLimits.Order());
        Assert.False(capabilities.SupportsUniformLightingFrames);
        Assert.False(capabilities.HasFanStopSourceEvidence);
        Assert.Null(capabilities.HyperBoostAccess);
        Assert.Null(capabilities.ThxAudio);
        Assert.Empty(capabilities.OneShotLaptopControls);
        Assert.Contains(ExperimentalBladeModels.FeatureEvidenceFor(model),
            item => item.Feature == OrdinaryThermalPowerAdmission.FeatureName);
    }

    [Theory]
    [MemberData(nameof(December2026Products))]
    public async Task December2026_EveryPresetWritesItsOwnRawModeToBothZones(int product)
    {
        PerformancePreset[] presets = [.. December2026.Single(model => model.Product == product).Presets
            .Where(preset => preset != PerformancePreset.Custom)];
        foreach (PerformancePreset preset in presets)
        {
            bool battery = BatteryPreset(preset);
            byte raw = RawMode(preset);
            // Start from every other admitted mode of the same power source, or Balanced.
            foreach (byte initial in presets.Where(other => other != preset && BatteryPreset(other) == battery)
                .Select(RawMode).Append((byte)0).Where(mode => mode != raw).Distinct())
            {
                var session = new Session { Mode = initial, Adapter = battery ? [0, 0x11] : [0x11, 0x11] };
                await using var port = Create(product, session, power: () => battery ? PowerSource.Battery : PowerSource.PluggedIn);
                await port.SetPerformanceAsync(preset, default);
                Assert.Equal(raw, session.Mode);
                Assert.Equal(preset, (await port.QueryPerformanceFanStateAsync(default)).Performance);
                RazerCommandSpec[] setters = [.. session.Commands.Where(command => command.CommandId == 0x02)];
                Assert.Equal(2, setters.Length);
                Assert.Equal(new byte[] { 1, 1, raw, 0 }, setters[0].Arguments.ToArray());
                Assert.Equal(new byte[] { 1, 2, raw, 0 }, setters[1].Arguments.ToArray());
                Assert.All(setters, command => Assert.Equal(0x0D, command.ClassId));
                AssertFreshAdapterBeforeSetters(session);
            }
        }
    }

    [Theory]
    [MemberData(nameof(December2026Products))]
    public async Task December2026_CustomLevelsStopAtTheReviewedLimit(int product)
    {
        int combinations = December2026.Single(model => model.Product == product).CustomCombinations;
        var session = new Session();
        await using var port = Create(product, session);
        async Task<bool> Accepts(CustomPerformanceSettings settings)
        {
            session.Commands.Clear();
            try
            {
                await port.SetCustomPerformanceAsync(settings, default);
            }
            catch (CapabilityUnavailableException)
            {
                Assert.Empty(session.Commands);
                return false;
            }
            Assert.Equal((4, (byte)settings.Cpu, (byte)settings.Gpu), (session.Mode, session.Cpu, session.Gpu));
            Assert.Equal(settings, (await port.QueryPerformanceFanStateAsync(default)).CustomPerformance);
            return true;
        }

        Assert.Equal(combinations > 0, await Accepts(new(CustomPerformanceLevel.High, CustomPerformanceLevel.High)));
        Assert.Equal(combinations > 0, await Accepts(new(CustomPerformanceLevel.Low, CustomPerformanceLevel.Medium)));
        // Level 3 only where the product's own page offers it with this contract.
        Assert.Equal(combinations >= 12, await Accepts(new(CustomPerformanceLevel.Boost, CustomPerformanceLevel.High)));
        Assert.Equal(combinations == 16, await Accepts(new(CustomPerformanceLevel.High, CustomPerformanceLevel.Boost)));
        // RZ09-0485 has Maximum Fans in Synapse only with CPU Boost and GPU High; no row admits it.
        Assert.False(await Accepts(new(CustomPerformanceLevel.High, CustomPerformanceLevel.High) { MaximumFans = true }));
        Assert.False(await Accepts(new(CustomPerformanceLevel.Boost, CustomPerformanceLevel.High) { MaximumFans = true }));
    }

    [Theory]
    [MemberData(nameof(December2026Products))]
    public async Task December2026_EverythingElseIsRefusedBeforeAnyCommand(int product)
    {
        December2026Model expected = December2026.Single(model => model.Product == product);
        var session = new Session();
        await using var port = Create(product, session);
        foreach (PerformancePreset preset in Enum.GetValues<PerformancePreset>().Except(expected.Presets))
        {
            await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetPerformanceAsync(preset, default));
        }
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetFanModeAsync(FanMode.Maximum, default));
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetFanTargetsAsync(1000, 1000, default));
        if (!expected.Battery)
        {
            await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.QueryProtectionAsync(default));
            await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetChargeLimitAsync(80, default));
            await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetProtectionOffAsync(default));
        }
        if (!expected.Logo)
        {
            await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetIndependentLightingAsync(
                new(null, LogoLightingMode.Static), default));
        }
        Assert.Empty(session.Commands);
    }

    // Synapse has Battery Saver (raw 3) on these four. OpenBlade could enter it on battery
    // but not leave it, so it is read and recorded, not offered.
    [Theory]
    [InlineData(0x0239)]
    [InlineData(0x024A)]
    [InlineData(0x0252)]
    [InlineData(0x0259)]
    public async Task December2026_StealthBatterySaver_IsReadButNotOffered(int product)
    {
        var session = new Session { Mode = 3, Adapter = [0, 0x11] };
        await using var port = Create(product, session, power: () => PowerSource.Battery);
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetPerformanceAsync(PerformancePreset.BatterySaver, default));
        Assert.Empty(session.Commands);
        Assert.Equal(PerformancePreset.BatterySaver, (await port.QueryPerformanceFanStateAsync(default)).Performance);
        Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);
        Assert.Contains(ExperimentalBladeModels.All.Single(model => model.ProductId == product).ThermalPolicy!.ObservedFeatures,
            feature => feature.Feature == SourceReviewedBladeModels.BatterySaverPreset);
    }

    public static TheoryData<int, byte, PerformancePreset> UnofferedBatteryModes()
    {
        var data = new TheoryData<int, byte, PerformancePreset>();
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All.Where(model => model.ProductId != 0x02C5))
        {
            if (model.ThermalPolicy?.SupportsBatterySaver != true)
            {
                data.Add(model.ProductId, 3, PerformancePreset.BatterySaver);
            }
            // 029F and 029D offer raw 6 on battery as their DC Balanced.
            if (model.ThermalPolicy?.SupportsBalancedDc != true && model.ProductId is not (0x029F or 0x029D))
            {
                data.Add(model.ProductId, 6, PerformancePreset.BatteryBalanced);
            }
        }
        return data;
    }

    // Synapse leaves raw 6 when it exits on battery, on nearly every product. Rejecting that
    // reading would block every preset and fan change after the charger returns.
    [Theory]
    [MemberData(nameof(UnofferedBatteryModes))]
    public async Task UnofferedBatteryMode_IsReadAndLeftByAnAcPreset(int product, byte mode, PerformancePreset reported)
    {
        var battery = new Session { Mode = mode, Adapter = [0, 0x11] };
        await using (var port = Create(product, battery, power: () => PowerSource.Battery))
        {
            Assert.Equal(reported, (await port.QueryPerformanceFanStateAsync(default)).Performance);
            await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetPerformanceAsync(reported, default));
            Assert.DoesNotContain(battery.Commands, command => command.CommandId < 0x80);
        }

        var charger = new Session { Mode = mode, EchoThermalAck = product == 0x029D };
        await using (var port = Create(product, charger))
        {
            await port.SetPerformanceAsync(PerformancePreset.Balanced, default);
            Assert.Equal((byte)0, charger.Mode);
            Assert.Equal(PerformancePreset.Balanced, (await port.QueryPerformanceFanStateAsync(default)).Performance);
        }
    }

    // Manual fans can still be set in a leftover battery mode. Presets then require
    // Automatic first, so Automatic must work there and keep the mode it found.
    [Theory]
    [MemberData(nameof(UnofferedBatteryModes))]
    public async Task UnofferedBatteryMode_ManualFansReturnToAutomatic(int product, byte mode, PerformancePreset reported)
    {
        foreach (PowerSource source in new[] { PowerSource.Battery, PowerSource.PluggedIn, PowerSource.ExternalUnknown })
        {
            var session = new Session { Mode = mode, Manual = 1, EchoThermalAck = product == 0x029D };
            if (source == PowerSource.Battery)
            {
                session.Adapter = [0, 0x11];
            }
            await using var port = Create(product, session, power: () => source);
            await Assert.ThrowsAnyAsync<Exception>(() => port.SetFanTargetsAsync(4000, 4000, default));
            Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);

            await port.SetFanModeAsync(FanMode.Automatic, default);
            Assert.Equal(new byte[][] { [1, 1, mode, 0], [1, 2, mode, 0] }, session.Commands
                .Where(command => command.CommandId < 0x80).Select(command => command.Arguments.ToArray()).ToArray());
            ProductionPerformanceFanState state = await port.QueryPerformanceFanStateAsync(default);
            Assert.Equal((reported, FanMode.Automatic), (state.Performance, state.Fans));

            if (source != PowerSource.Battery)
            {
                await port.SetPerformanceAsync(PerformancePreset.Balanced, default);
                Assert.Equal((byte)0, session.Mode);
            }
        }
    }

    // Raw 6 is DC Balanced on these two, and a leftover mode once the charger is connected.
    [Theory]
    [InlineData(0x029F)]
    [InlineData(0x029D)]
    public async Task BatteryBalancedOnTheCharger_ManualFansReturnToAutomatic(int product)
    {
        var session = new Session { Mode = 6, Manual = 1, EchoThermalAck = product == 0x029D };
        await using var port = Create(product, session, power: () => PowerSource.ExternalUnknown);

        await Assert.ThrowsAnyAsync<Exception>(() => port.SetFanTargetsAsync(4000, 4000, default));
        Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);

        await port.SetFanModeAsync(FanMode.Automatic, default);

        Assert.Equal(new byte[][] { [1, 1, 6, 0], [1, 2, 6, 0] }, session.Commands
            .Where(command => command.CommandId < 0x80).Select(command => command.Arguments.ToArray()).ToArray());
        Assert.Equal(PerformancePreset.BatteryBalanced, (await port.QueryPerformanceFanStateAsync(default)).Performance);

        await port.SetPerformanceAsync(PerformancePreset.Balanced, default);
        Assert.Equal((byte)0, session.Mode);
    }

    public static TheoryData<int, byte> CustomFromBatteryModes()
    {
        var data = new TheoryData<int, byte>();
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All.Where(ExperimentalBladePort.SupportsExperimentalCustom))
        {
            data.Add(model.ProductId, 3);
            data.Add(model.ProductId, 6);
        }
        return data;
    }

    // Synapse enters Custom without leaving the current mode first, so a saved Custom
    // profile must apply when the charger returns.
    [Theory]
    [MemberData(nameof(CustomFromBatteryModes))]
    public async Task BatteryMode_IsLeftByCustomOnlyOnTheCharger(int product, byte mode)
    {
        CustomPerformanceCombination levels = ExperimentalBladePort.CreateCapabilities(Model(product), true)
            .CustomPerformance!.AllowedCombinations.OrderBy(item => item.Cpu).ThenBy(item => item.Gpu).First();
        var custom = new CustomPerformanceSettings(levels.Cpu, levels.Gpu);
        var battery = new Session { Mode = mode, Adapter = [0, 0x11] };
        await using (var port = Create(product, battery, power: () => PowerSource.Battery))
        {
            await Assert.ThrowsAsync<BladeWriteException>(() => port.SetCustomPerformanceAsync(custom, default));
            Assert.DoesNotContain(battery.Commands, command => command.CommandId < 0x80);
        }

        var charger = new Session { Mode = mode, EchoThermalAck = product == 0x029D };
        await using (var port = Create(product, charger))
        {
            await port.SetCustomPerformanceAsync(custom, default);
            Assert.Equal(new byte[][] { [1, 1, 4, 0], [1, 2, 4, 0] }, charger.Commands
                .Where(command => command.ClassId == 0x0D && command.CommandId == 0x02)
                .Select(command => command.Arguments.ToArray()).ToArray());
            Assert.Equal(PerformancePreset.Custom, (await port.QueryPerformanceFanStateAsync(default)).Performance);
        }
    }
}
