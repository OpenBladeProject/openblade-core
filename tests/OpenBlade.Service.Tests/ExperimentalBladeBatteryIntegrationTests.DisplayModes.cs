using OpenBlade.Contracts;
using OpenBlade.Protocol;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

public sealed partial class ExperimentalBladeBatteryIntegrationTests
{
    private static readonly byte[] DisplayModeGetters = [0x89, 0x8A, 0x8B, 0x8E];

    private static Io DisplayModeIo(byte mode = 2, byte support = 0x07, byte panel = 1, byte sku = 0x02) => new()
    {
        Raw = 0xD0,
        SkuHardwareConfiguration = sku,
        DisplayModeReplies =
        {
            [0x89] = [3, mode],
            [0x8A] = [0, support],
            [0x8B] = [0, 1],
            [0x8E] = [panel],
        },
    };

    private static WindowsVerifiedBladeDeviceProvider DisplayModeProvider(Io io, int productId, Native? native = null) =>
        CreateProvider(io, native: native ?? new Native { ProductId = (ushort)productId }, productId: productId,
            power: () => PowerSource.PluggedIn);

    // Every command after the call, so ordinary status reads do not hide a new one.
    private static async Task<(DisplayModeReadout Readout, (byte Class, byte Id)[] Commands)> ReadDisplayModesAsync(
        IBladeDevice device, Io io)
    {
        int before = io.Commands.Count;
        DisplayModeReadout readout = await device.ReadDisplayModesAsync(CancellationToken.None);
        return (readout, [.. io.Commands.Skip(before)]);
    }

    private static void AssertNoWrite(Io io, (byte Class, byte Id)[] commands)
    {
        Assert.All(commands, command => Assert.True(command.Id >= 0x80));
        Assert.DoesNotContain(io.Commands, command => command is (0x0D, 0x09) or (0x0D, 0x0E));
    }

    [Theory]
    [InlineData(0x0253)]
    [InlineData(0x028A)]
    [InlineData(0x028B)]
    [InlineData(0x028C)]
    [InlineData(0x02A0)]
    [InlineData(0x02B6)]
    [InlineData(0x02B7)]
    [InlineData(0x02B8)]
    [InlineData(0x02C7)]
    public async Task DisplayModes_ReviewedModelsReadWithoutAnyWrite(int productId)
    {
        Io io = DisplayModeIo();
        using WindowsVerifiedBladeDeviceProvider provider = DisplayModeProvider(io, productId);
        Assert.True(provider.TryGetVerifiedDevice(out IBladeDevice device));
        DisplayModeContract contract = DisplayModeProtocol.Find(productId)!;

        (DisplayModeReadout readout, var commands) = await ReadDisplayModesAsync(device, io);

        Assert.Equal(new GpuModeReadout(FirmwareGpuMode.AdvancedOptimus, ChangesInNvidiaControlPanel: productId != 0x02B6),
            readout.GpuMode);
        Assert.Equal(contract.HighRefreshMode, readout.NativePanelMode);
        Assert.Equal(contract.HighResolutionMode is not null, commands.Any(command => command is (0x0D, 0x8E)));
        AssertNoWrite(io, commands);
        Assert.False(provider.IsExperimentalWritesPaused);
        DeviceCapabilities capabilities = await device.ReadCapabilitiesAsync(CancellationToken.None);
        Assert.Equal(DeviceFeatureAccess.ReadOnly, capabilities.GpuModeAccess);
        Assert.Equal(contract.HighResolutionMode is not null ? DeviceFeatureAccess.ReadOnly : null,
            capabilities.NativePanelModeAccess);
    }

    [Fact]
    public async Task DisplayModes_OtherModelsSendNoQueryAndOfferNoReadout()
    {
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All.Where(
            item => DisplayModeProtocol.Find(item.ProductId) is null))
        {
            Io io = DisplayModeIo();
            using WindowsVerifiedBladeDeviceProvider provider = DisplayModeProvider(io, model.ProductId);
            Assert.True(provider.TryGetVerifiedDevice(out IBladeDevice device));

            (DisplayModeReadout readout, var commands) = await ReadDisplayModesAsync(device, io);

            Assert.Equal(default, readout);
            Assert.Empty(commands);
            DeviceCapabilities capabilities = await device.ReadCapabilitiesAsync(CancellationToken.None);
            Assert.Null(capabilities.GpuModeAccess);
            Assert.Null(capabilities.NativePanelModeAccess);
        }
    }

    [Theory]
    [InlineData(0x02A0, 0x01)]
    [InlineData(0x02B7, 0x05)]
    public async Task DisplayModes_PanelWithoutMiniLedBitIsNeverQueried(int productId, byte sku)
    {
        Io io = DisplayModeIo(sku: sku);
        using WindowsVerifiedBladeDeviceProvider provider = DisplayModeProvider(io, productId);
        Assert.True(provider.TryGetVerifiedDevice(out IBladeDevice device));

        (DisplayModeReadout readout, _) = await ReadDisplayModesAsync(device, io);

        Assert.NotNull(readout.GpuMode);
        Assert.Null(readout.NativePanelMode);
        Assert.Contains(((byte)0x0D, (byte)0x8F), io.Commands);
        Assert.DoesNotContain(((byte)0x0D, (byte)0x8E), io.Commands);
        Assert.Null((await device.ReadCapabilitiesAsync(CancellationToken.None)).NativePanelModeAccess);
    }

    // Kinds: 0 error status, 1 bad checksum, 2 transport failure, 3 timeout.
    [Theory]
    [InlineData(0x89, 0)]
    [InlineData(0x89, 1)]
    [InlineData(0x89, 2)]
    [InlineData(0x8A, 0)]
    [InlineData(0x8A, 3)]
    [InlineData(0x8B, 0)]
    [InlineData(0x8E, 0)]
    [InlineData(0x8E, 2)]
    public async Task DisplayModes_OneFailedQueryLeavesOnlyItsOwnValueUnknown(byte failed, int kind)
    {
        Io io = DisplayModeIo();
        io.RejectedGetter = (0x0D, failed);
        io.GetterFailureKind = kind;
        using WindowsVerifiedBladeDeviceProvider provider = DisplayModeProvider(io, 0x02C7);
        Assert.True(provider.TryGetVerifiedDevice(out IBladeDevice device));

        (DisplayModeReadout readout, var commands) = await ReadDisplayModesAsync(device, io);

        Assert.Equal(failed == 0x89 ? null : new GpuModeReadout(FirmwareGpuMode.AdvancedOptimus,
            ChangesInNvidiaControlPanel: failed != 0x8A), readout.GpuMode);
        Assert.Equal(failed == 0x8E ? null : new NativePanelModeReadout(1920, 1200, 440), readout.NativePanelMode);
        // One attempt each: a failed optional read is never replayed.
        Assert.All(DisplayModeGetters, id => Assert.Equal(1, commands.Count(command => command == (0x0D, id))));
        AssertNoWrite(io, commands);
        Assert.False(provider.IsExperimentalWritesPaused);

        await device.SetChargeLimitAsync(BatteryPolicy.Create(70), CancellationToken.None);
        Assert.Single(io.Setters);
    }

    [Fact]
    public async Task DisplayModes_SpentBudgetStartsNoFurtherQuery()
    {
        Io io = DisplayModeIo();
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == 0x02C7);
        var factory = new ExperimentalBladeFactory(model, new Identity(model.ProductName),
            new Native { ProductId = model.ProductId }, new Guard(), io, () => PowerSource.PluggedIn)
        {
            DisplayModeReadBudget = TimeSpan.Zero,
        };

        Assert.Equal(default, await factory.ReadDisplayModesAsync(CancellationToken.None));

        Assert.Empty(io.Commands);
    }

    [Theory]
    [InlineData(0x89, 7)]
    [InlineData(0x8A, 0x20)]
    [InlineData(0x8E, 9)]
    public async Task DisplayModes_UnexpectedValueStaysUnknownAndIsExportedRaw(byte command, byte value)
    {
        Io io = DisplayModeIo();
        io.DisplayModeReplies[command] = command == 0x8E ? [value] : [0, value];
        using WindowsVerifiedBladeDeviceProvider provider = DisplayModeProvider(io, 0x02C7);
        Assert.True(provider.TryGetVerifiedDevice(out IBladeDevice device));

        (DisplayModeReadout readout, _) = await ReadDisplayModesAsync(device, io);

        Assert.Equal(command == 0x89, readout.GpuMode is null);
        Assert.Equal(command == 0x8E, readout.NativePanelMode is null);
        Assert.Contains(provider.GetExperimentalSupportDiagnostics().Observations, item =>
            item.FailureCategory == "OutsideReviewedContract"
            && item.ConfirmedValue?.Contains($"{value:X2}", StringComparison.Ordinal) == true);
        Assert.False(provider.IsExperimentalWritesPaused);
    }

    [Fact]
    public async Task DisplayModes_CancellationStopsBeforeTheNextQuery()
    {
        Io io = DisplayModeIo();
        using WindowsVerifiedBladeDeviceProvider provider = DisplayModeProvider(io, 0x02C7);
        Assert.True(provider.TryGetVerifiedDevice(out IBladeDevice device));
        using var cancellation = new CancellationTokenSource();
        await cancellation.CancelAsync();

        await Assert.ThrowsAnyAsync<OperationCanceledException>(
            () => device.ReadDisplayModesAsync(cancellation.Token));

        Assert.DoesNotContain(io.Commands, command => command.Class == 0x0D && DisplayModeGetters.Contains(command.Id));
        Assert.False(provider.IsExperimentalWritesPaused);
    }
}
