using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

// Razer reused the names "Blade" and "Blade Stealth". Several laptops with those
// names have rows; 1532:020F, 1532:0224 and 1532:0205 do not.
public sealed partial class ExperimentalBladeFactoryTests
{
    private const string SharedName = "Blade";
    private const ushort FirstProduct = 0x0245;
    private const ushort SecondProduct = 0x0233;

    private static readonly ExperimentalBladeModel[] SharedNameModels =
    [
        ExperimentalBladeModels.All.Single(model => model.ProductId == FirstProduct),
        ExperimentalBladeModels.All.Single(model => model.ProductId == SecondProduct),
    ];

    private static ExperimentalBladeFactory SharedNameFactory(Native native, Io io) =>
        new(SharedNameModels, new Identity(SharedName), native, new Guard(), io, () => PowerSource.PluggedIn);

    [Fact]
    public void FindHost_ReturnsEveryModelWithTheExactNameAndNoOther()
    {
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All.Where(model => model.ProductName != SharedName))
        {
            Assert.Same(model, Assert.Single(FindHost(ExperimentalBladeModels.All, model.ProductName)));
        }
        Assert.Equal([0x0233, 0x023A, 0x023B, 0x0240, 0x0245],
            FindHost(ExperimentalBladeModels.All, SharedName).Select(model => (int)model.ProductId).Order());
        Assert.Equal(0x0239, Assert.Single(FindHost(ExperimentalBladeModels.All, "Blade Stealth")).ProductId);
        Assert.Empty(FindHost(ExperimentalBladeModels.All, "Blade Stealth 13"));
        // A name and USB product together identify one row.
        Assert.Equal(ExperimentalBladeModels.All.Count,
            ExperimentalBladeModels.All.DistinctBy(model => (model.ProductName, model.ProductId)).Count());
    }

    [Theory]
    [InlineData(SharedName, 0x020F, 0x0245, "RZ09-0301|1532:0245")]
    [InlineData(SharedName, 0x0224, 0x0245, "RZ09-0301|1532:0245")]
    [InlineData("Blade Stealth", 0x0205, 0x0239, "RZ09-0281|1532:0239")]
    public async Task OtherLaptopWithASharedName_IsNeverTakenForAnAdmittedOne(
        string name, int product, int admitted, string identity)
    {
        IReadOnlyList<ExperimentalBladeModel> host = FindHost(ExperimentalBladeModels.All, name);
        var native = new Native(1) { PresentProducts = [(ushort)product] };
        var io = new Io();
        var factory = new ExperimentalBladeFactory(host, new Identity(name), native, new Guard(), io,
            () => PowerSource.PluggedIn);

        await AssertNothingAdmittedAsync(factory, factory.CreateLightingFactory(), io);
        Assert.False(factory.IsModelSelected);

        native.PresentProducts = [(ushort)admitted];
        Assert.Equal(BatteryValidationProbeClassification.Ready, factory.Probe().Classification);
        Assert.Equal(identity, factory.LaptopControlRecoveryIdentity);
    }

    // Every laptop named "Blade" is chosen by its own USB product, including the two
    // that also share the number RZ09-0238.
    [Theory]
    [InlineData(0x0233, "RZ09-0238|1532:0233")]
    [InlineData(0x0240, "RZ09-0238|1532:0240")]
    [InlineData(0x023A, "RZ09-0288|1532:023A")]
    [InlineData(0x023B, "RZ09-0270|1532:023B")]
    [InlineData(0x0245, "RZ09-0301|1532:0245")]
    public void SharedNameAndUsbProduct_SelectExactlyOneRow(int product, string identity)
    {
        var factory = new ExperimentalBladeFactory(FindHost(ExperimentalBladeModels.All, SharedName),
            new Identity(SharedName), new Native(1) { PresentProducts = [(ushort)product] }, new Guard(), new Io(),
            () => PowerSource.PluggedIn);
        Assert.Equal(BatteryValidationProbeClassification.Ready, factory.Probe().Classification);
        Assert.Equal(identity, factory.LaptopControlRecoveryIdentity);
    }

    [Fact]
    public void NameOwnedByOneLaptop_IsSelectedWithoutDiscovery()
    {
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All.Where(
            model => !ExperimentalBladeModels.NamesSharedByOtherLaptops.Contains(model.ProductName)))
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
