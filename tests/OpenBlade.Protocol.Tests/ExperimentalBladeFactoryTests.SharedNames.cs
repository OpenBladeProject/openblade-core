using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

// Razer reused the names "Blade" and "Blade Stealth". Only 1532:0245 has a row
// so far; the second "Blade" row here is a test copy of another admitted model.
public sealed partial class ExperimentalBladeFactoryTests
{
    private const string SharedName = "Blade";
    private const ushort FirstProduct = 0x0245;
    private const ushort SecondProduct = 0x0233;

    private static readonly ExperimentalBladeModel[] SharedNameModels =
    [
        ExperimentalBladeModels.All.Single(model => model.ProductId == FirstProduct),
        ExperimentalBladeModels.All.Single(model => model.ProductId == 0x0246) with
        {
            ModelNumber = "RZ09-0238",
            ProductName = SharedName,
            ProductId = SecondProduct,
        },
    ];

    private static ExperimentalBladeFactory SharedNameFactory(Native native, Io io) =>
        new(SharedNameModels, new Identity(SharedName), native, new Guard(), io, () => PowerSource.PluggedIn);

    [Fact]
    public void FindHost_ReturnsEveryModelWithTheExactNameAndNoOther()
    {
        ExperimentalBladeModel[] models = [.. ExperimentalBladeModels.All, SharedNameModels[1]];
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All)
        {
            Assert.Same(model, Assert.Single(FindHost(ExperimentalBladeModels.All, model.ProductName)));
        }
        Assert.Equal(SharedNameModels, FindHost(models, SharedName));
        Assert.Empty(FindHost(models, "Blade Stealth"));
        // A name and USB product together identify one row.
        Assert.Equal(ExperimentalBladeModels.All.Count,
            ExperimentalBladeModels.All.DistinctBy(model => (model.ProductName, model.ProductId)).Count());
    }

    [Theory]
    [InlineData(0x0233)]
    [InlineData(0x023A)]
    [InlineData(0x023B)]
    [InlineData(0x0240)]
    [InlineData(0x020F)]
    [InlineData(0x0224)]
    public async Task OtherLaptopNamedBlade_IsNeverTakenForTheAdmittedOne(int product)
    {
        IReadOnlyList<ExperimentalBladeModel> host = FindHost(ExperimentalBladeModels.All, SharedName);
        var native = new Native(1) { PresentProducts = [(ushort)product] };
        var io = new Io();
        var factory = new ExperimentalBladeFactory(host, new Identity(SharedName), native, new Guard(), io,
            () => PowerSource.PluggedIn);

        await AssertNothingAdmittedAsync(factory, factory.CreateLightingFactory(), io);
        Assert.False(factory.IsModelSelected);

        native.PresentProducts = [FirstProduct];
        Assert.Equal(BatteryValidationProbeClassification.Ready, factory.Probe().Classification);
        Assert.Equal("RZ09-0301|1532:0245", factory.LaptopControlRecoveryIdentity);
    }

    [Fact]
    public void NameOwnedByOneLaptop_IsSelectedWithoutDiscovery()
    {
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All.Where(model => model.ProductName != SharedName))
        {
            var native = new Native(1) { FailEnumeration = true };
            var factory = new ExperimentalBladeFactory(FindHost(ExperimentalBladeModels.All, model.ProductName),
                new Identity(model.ProductName), native, new Guard(), new Io(), () => PowerSource.PluggedIn);
            Assert.True(factory.IsModelSelected);
            Assert.Equal($"{model.ModelNumber}|1532:{model.ProductId:X4}", factory.LaptopControlRecoveryIdentity);
        }
    }

    [Theory]
    [InlineData(FirstProduct)]
    [InlineData(SecondProduct)]
    public async Task SharedName_OffersNothingUntilTheExactProductArrives(ushort product)
    {
        var native = new Native(2) { PresentProducts = [] };
        var io = new Io();
        ExperimentalBladeFactory factory = SharedNameFactory(native, io);
        IProductionLightingPortFactory lighting = factory.CreateLightingFactory();

        await AssertNothingAdmittedAsync(factory, lighting, io);
        Assert.False(factory.IsModelSelected);
        Assert.Equal(2, factory.PossibleCapabilities.Count);

        // The laptop's own HID device appears after the service started.
        native.PresentProducts = [product];
        Assert.Equal(BatteryValidationProbeClassification.Ready, factory.Probe().Classification);

        ExperimentalBladeModel expected = SharedNameModels.Single(model => model.ProductId == product);
        Assert.Equal($"{expected.ModelNumber}|1532:{product:X4}", factory.LaptopControlRecoveryIdentity);
        Assert.Equal(expected.ModelNumber, factory.GetDiagnostics().ModelNumber);
        Assert.Equal(ExperimentalBladePort.CreateCapabilities(expected, true).PerformancePresets,
            Assert.Single(factory.PossibleCapabilities).PerformancePresets);
        Assert.Equal(factory.PotentialCapabilities.PerformancePresets, factory.Capabilities.PerformancePresets);
        HidSessionResult<IProductionBatteryPort> opened = await factory.OpenAsync(CancellationToken.None);
        Assert.Null(opened.Failure);
        await opened.Value!.DisposeAsync();
    }

    [Fact]
    public async Task SharedName_AdmitsNothingForAWrongProductOrSeveralProducts()
    {
        var native = new Native(2) { PresentProducts = [0x023A, 0x029F] };
        var io = new Io();
        ExperimentalBladeFactory factory = SharedNameFactory(native, io);
        IProductionLightingPortFactory lighting = factory.CreateLightingFactory();
        await AssertNothingAdmittedAsync(factory, lighting, io);

        native.PresentProducts = [FirstProduct, SecondProduct];
        await AssertNothingAdmittedAsync(factory, lighting, io);
        Assert.False(factory.IsModelSelected);

        // Several collections of one product still identify it.
        native.PresentProducts = [FirstProduct, FirstProduct];
        Assert.Equal(BatteryValidationProbeClassification.Ready, factory.Probe().Classification);

        // The selection is final: neither both products nor the other one admits a session.
        foreach (ushort[] present in new[] { new[] { FirstProduct, SecondProduct }, [SecondProduct] })
        {
            native.PresentProducts = present;
            Assert.Equal(BatteryValidationProbeClassification.NoExactHandle, factory.Probe().Classification);
            Assert.NotNull((await factory.OpenAsync(CancellationToken.None)).Failure);
            Assert.StartsWith("RZ09-0301|", factory.LaptopControlRecoveryIdentity, StringComparison.Ordinal);
        }
        Assert.Empty(io.Commands);
        Assert.Equal(native.OpenedCount, native.DisposeCounts.Sum());
    }

    [Fact]
    public async Task SharedName_EnumerationFailureIsNotAbsenceAndIsRetried()
    {
        var native = new Native(1) { PresentProducts = [SecondProduct], FailEnumeration = true };
        ExperimentalBladeFactory factory = SharedNameFactory(native, new Io());

        Assert.Equal(BatteryValidationProbeClassification.EnumerationFailed, factory.Probe().Classification);
        await Assert.ThrowsAsync<IOException>(() => factory.OpenAsync(CancellationToken.None));
        Assert.False(factory.IsModelSelected);

        native.FailEnumeration = false;
        Assert.Equal(BatteryValidationProbeClassification.Ready, factory.Probe().Classification);
        Assert.StartsWith("RZ09-0238|", factory.LaptopControlRecoveryIdentity, StringComparison.Ordinal);
    }

    private static async Task AssertNothingAdmittedAsync(ExperimentalBladeFactory factory,
        IProductionLightingPortFactory lighting, Io io)
    {
        Assert.Equal(BatteryValidationProbeClassification.NoExactHandle, factory.Probe().Classification);
        Assert.Equal(HidSessionFailureKind.IdentityBlocked, (await factory.OpenAsync(CancellationToken.None)).Failure);
        Assert.Equal(HidSessionFailureKind.IdentityBlocked, (await lighting.OpenAsync(CancellationToken.None)).Failure);
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() =>
            factory.ResumeWritesAsync(_ => true, () => true, CancellationToken.None));
        foreach (DeviceCapabilities capabilities in new[] { factory.Capabilities, factory.PotentialCapabilities, lighting.Capabilities })
        {
            Assert.Empty(capabilities.PerformancePresets);
            Assert.Empty(capabilities.FanModes);
            Assert.Empty(capabilities.LightingEffects);
            Assert.Empty(capabilities.ChargeLimits);
        }
        Assert.False(factory.IsWritesPaused);
        Assert.False(factory.GetDiagnostics().Detected);
        Assert.Empty(io.Commands);
    }

    private static IReadOnlyList<ExperimentalBladeModel> FindHost(
        IReadOnlyList<ExperimentalBladeModel> models, string productName) =>
        ExperimentalBladeModels.FindHost(models, new HostRegistry(productName), new HostPlatform());

    private sealed class HostRegistry(string productName) : IRegistryValueSource
    {
        public object? Read(Microsoft.Win32.RegistryHive hive, Microsoft.Win32.RegistryView view, string key, string valueName) =>
            valueName switch
            {
                "SystemManufacturer" => "Razer",
                "SystemProductName" => productName,
                _ => null,
            };
    }

    private sealed class HostPlatform : IWindowsPlatformEvidenceSource
    {
        public WindowsPlatformEvidence Read() =>
            new(true, true, new Version(10, 0, 26100), System.Runtime.InteropServices.Architecture.X64);
    }
}
