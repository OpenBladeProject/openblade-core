using OpenBlade.Contracts;
using OpenBlade.Protocol;
using OpenBlade.Service;
using static OpenBlade.Service.Tests.VerifiedBladeProviderFixture;

namespace OpenBlade.Service.Tests;

public sealed partial class ExperimentalBladeBatteryIntegrationTests
{
    [Fact]
    public async Task SharedProductName_BecomesControllableWhenItsExactDeviceArrivesWithoutARestart()
    {
        var native = new Native { ProductId = 0x02A0, Present = false };
        var io = new Io { Raw = 0xD0 };
        ExperimentalBladeFactory factory = SharedNameFactory(native, io);
        ProfileSetValidator validator = ServiceComposition.CreateProfileSetValidator(factory, factory.CreateLightingFactory());
        using var provider = new WindowsVerifiedBladeDeviceProvider(
            factory.Probe, factory, UnavailableFanRpmFactory(), factory.CreateLightingFactory());

        Assert.False(provider.TryGetVerifiedDevice(out _));
        Assert.False(provider.IsExperimentalDevice);
        Assert.Null(provider.LaptopControlRecoveryIdentity);
        Assert.Empty(io.Commands);

        // Settings saved for either laptop survive a start before the device arrives.
        void ValidatePreset(PerformancePreset preset) =>
            validator.ValidatePerformanceFanCombination(preset, FanMode.Automatic, PowerSource.PluggedIn);
        ProfileSet defaults = ProfileDefaults.CreateSafeDefaults();
        ProfileSet reactive = defaults with
        {
            PluggedIn = defaults.PluggedIn with
            {
                Lighting = LightingSettingsFactory.Reactive(new RgbColor(1, 2, 3), 50, ReactiveLightingDuration.Medium),
            },
        };
        ValidatePreset(PerformancePreset.Gaming);
        ValidatePreset(PerformancePreset.Silent);
        validator.ValidateStoredCustomIntent(reactive);
        Assert.Throws<InvalidDataException>(() => ValidatePreset(PerformancePreset.MaximumPower));

        native.Present = true;
        Assert.True(provider.TryGetVerifiedDevice(out IBladeDevice device));
        Assert.True(provider.IsExperimentalDevice);
        Assert.Equal("RZ09-0484|1532:02A0", provider.LaptopControlRecoveryIdentity);
        Assert.Equal(80, (await device.ReadStateAsync(CancellationToken.None)).Battery!.ChargeLimitPercent);
        Assert.Empty(io.Setters);

        // From here only this laptop's settings are accepted.
        ValidatePreset(PerformancePreset.Silent);
        validator.ValidateStoredCustomIntent(reactive);
        Assert.Throws<InvalidDataException>(() => ValidatePreset(PerformancePreset.Gaming));
    }

    private static ExperimentalBladeFactory SharedNameFactory(Native native, Io io) =>
        new([.. new ushort[] { 0x0246, 0x02A0 }.Select(product =>
                ExperimentalBladeModels.All.Single(model => model.ProductId == product) with { ProductName = "Blade" })],
            new Identity("Blade"), native, new Guard(), io, () => PowerSource.PluggedIn);
}
