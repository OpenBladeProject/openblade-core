using OpenBlade.Contracts;
using OpenBlade.Protocol;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

public sealed partial class ExperimentalBladeBatteryIntegrationTests
{
    private static readonly byte[] DisplayModeGetters = [0x89, 0x8A, 0x8E];

    private static Io DisplayModeIo(byte mode = 2, byte support = 0x07, byte panel = 1, byte sku = 0x02) => new()
    {
        Raw = 0xD0,
        SkuHardwareConfiguration = sku,
        DisplayModeReplies =
        {
            [0x89] = [3, mode],
            [0x8A] = [0, support],
            [0x8E] = [panel],
        },
    };

    private static WindowsVerifiedBladeDeviceProvider DisplayModeProvider(Io io, int productId, Native? native = null) =>
        CreateProvider(io, native: native ?? new Native { ProductId = (ushort)productId }, productId: productId,
            power: () => PowerSource.PluggedIn);

    // Every command after the call, so ordinary status reads do not hide a new one.
    private static async Task<(DisplayModeReadout Readout, (byte Class, byte Id)[] Commands)> ReadDisplayModesAsync(
        IBladeDevice device, Io io, Func<bool>? mayContinue = null, CancellationToken cancellationToken = default)
    {
        int before = io.Commands.Count;
        DisplayModeReadout readout = await device.ReadDisplayModesAsync(mayContinue ?? (() => true), cancellationToken);
        return (readout, [.. io.Commands.Skip(before)]);
    }

    private static void AssertNoWrite(Io io, (byte Class, byte Id)[] commands)
    {
        Assert.All(commands, command => Assert.True(command.Id >= 0x80));
        Assert.DoesNotContain(io.Commands, command => command is (0x0D, 0x09) or (0x0D, 0x0E));
    }

    // The complete list per model. 0D/8A goes only where Synapse's own guidance reads
    // it, and 0D/8F only where the mini-LED bit admits the panel mode. RZ09-0509 reads
    // 0D/8F for local dimming when a session opens.
    [Theory]
    [InlineData(0x0253, "898A")]
    [InlineData(0x028A, "898A")]
    [InlineData(0x028B, "898A")]
    [InlineData(0x028C, "898A")]
    [InlineData(0x02A0, "898E8F")]
    [InlineData(0x02B6, "89")]
    [InlineData(0x02B7, "898E8F")]
    [InlineData(0x02B8, "898F")]
    [InlineData(0x02C7, "898A8E")]
    public async Task DisplayModes_ReviewedModelsReadOnlyTheirOwnQueries(int productId, string queries)
    {
        Io io = DisplayModeIo();
        using WindowsVerifiedBladeDeviceProvider provider = DisplayModeProvider(io, productId);
        Assert.True(provider.TryGetVerifiedDevice(out IBladeDevice device));
        DisplayModeContract contract = DisplayModeProtocol.Find(productId)!;

        (DisplayModeReadout readout, var commands) = await ReadDisplayModesAsync(device, io);

        Assert.Equal(new GpuModeReadout(FirmwareGpuMode.AdvancedOptimus, ChangesInNvidiaControlPanel: productId != 0x02B6),
            readout.GpuMode);
        Assert.Equal(contract.HighRefreshMode, readout.NativePanelMode);
        Assert.True(readout.Complete);
        Assert.Equal(queries, Convert.ToHexString([.. commands
            .Where(command => command is (0x0D, >= 0x89 and <= 0x8F)).Select(command => command.Id).Order()]));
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
        Assert.True(readout.Complete);
        Assert.Null((await device.ReadCapabilitiesAsync(CancellationToken.None)).NativePanelModeAccess);
    }

    [Fact]
    public async Task DisplayModes_PortRefusesEveryQueryItsModelTableDoesNotList()
    {
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All)
        {
            // Without the mini-LED bit, so the panel mode of RZ09-0484 and RZ09-0510 stays closed.
            Io io = DisplayModeIo(sku: 0);
            ExperimentalBladeFactory factory = DisplayModeFactory(io, model);
            await using var port = Assert.IsType<ExperimentalBladePort>(
                (await factory.OpenAsync(CancellationToken.None)).Value);
            DisplayModeContract? contract = DisplayModeProtocol.Find(model.ProductId);

            await AssertQueryAsync(contract is not null, 0x89, port.QueryGpuModeAsync);
            await AssertQueryAsync(contract?.ReadsDynamicSwitch == true, 0x8A, port.QueryGpuDynamicSwitchAsync);
            await AssertQueryAsync(contract?.RequiresMiniLedPanel == true, 0x8F, port.QueryMiniLedPanelAsync);
            await AssertQueryAsync(model.ProductId == 0x02C7, 0x8E, port.QueryNativePanelModeAsync);

            async Task AssertQueryAsync<T>(bool listed, byte id, Func<CancellationToken, Task<T>> query)
            {
                int before = io.Commands.Count;
                if (listed)
                {
                    await query(CancellationToken.None);
                    Assert.Equal([((byte)0x0D, id)], io.Commands.Skip(before));
                }
                else
                {
                    await Assert.ThrowsAsync<CapabilityUnavailableException>(() => query(CancellationToken.None));
                    Assert.Equal(before, io.Commands.Count);
                }
            }
        }
    }

    private static ExperimentalBladeFactory DisplayModeFactory(
        Io io, ExperimentalBladeModel model, Identity? identity = null) =>
        new(model, identity ?? new Identity(model.ProductName), new Native { ProductId = model.ProductId },
            new Guard(), io, () => PowerSource.PluggedIn);

    // Kinds: 0 error status, 1 bad checksum, 2 transport failure, 3 timeout.
    [Theory]
    [InlineData(0x89, 0)]
    [InlineData(0x89, 1)]
    [InlineData(0x89, 2)]
    [InlineData(0x8A, 0)]
    [InlineData(0x8A, 3)]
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
        Assert.False(readout.Complete);
        // Once each: the service, not the device, decides whether to read again.
        Assert.All(DisplayModeGetters, id => Assert.Equal(1, commands.Count(command => command == (0x0D, id))));
        AssertNoWrite(io, commands);
        Assert.False(provider.IsExperimentalWritesPaused);

        await device.SetChargeLimitAsync(BatteryPolicy.Create(70), CancellationToken.None);
        Assert.Single(io.Setters);
    }

    [Fact]
    public async Task DisplayModes_FailedSessionOpenIsNotComplete()
    {
        Io io = DisplayModeIo();
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == 0x02C7);
        var identity = new Identity(model.ProductName) { Present = false };

        DisplayModeReadout readout = await DisplayModeFactory(io, model, identity)
            .ReadDisplayModesAsync(() => true, CancellationToken.None);

        Assert.Equal(new DisplayModeReadout(null, null, Complete: false), readout);
        Assert.Empty(io.Commands);
    }

    // The caller's budget ends a silent exchange well before its own three seconds.
    [Fact]
    public async Task DisplayModes_CancellationEndsASilentExchangeAndKeepsWhatWasRead()
    {
        Io io = DisplayModeIo();
        io.SilentGetter = (0x0D, 0x8A);
        using WindowsVerifiedBladeDeviceProvider provider = DisplayModeProvider(io, 0x02C7);
        Assert.True(provider.TryGetVerifiedDevice(out IBladeDevice device));
        using var budget = new CancellationTokenSource();
        var sinceCancel = new System.Diagnostics.Stopwatch();
        bool CancelOnceSilent()
        {
            if (io.Commands.Contains((0x0D, 0x89)))
            {
                budget.CancelAfter(TimeSpan.FromMilliseconds(100));
                sinceCancel.Start();
            }
            return true;
        }

        (DisplayModeReadout readout, var commands) = await ReadDisplayModesAsync(
            device, io, CancelOnceSilent, budget.Token);
        TimeSpan waited = sinceCancel.Elapsed;

        // Without the token, the exchange would last its own three seconds.
        Assert.InRange(waited, TimeSpan.Zero, TimeSpan.FromSeconds(2.5));
        Assert.Equal(new DisplayModeReadout(
            new GpuModeReadout(FirmwareGpuMode.AdvancedOptimus, ChangesInNvidiaControlPanel: false), null, false), readout);
        Assert.Equal((0x0D, 0x8A), commands[^1]);
        AssertNoWrite(io, commands);
        Assert.False(provider.IsExperimentalWritesPaused);

        await device.SetChargeLimitAsync(BatteryPolicy.Create(70), CancellationToken.None);
        Assert.Single(io.Setters);
    }

    [Fact]
    public async Task DisplayModes_StopBetweenQueriesWhenTheCallerMayNotContinue()
    {
        Io io = DisplayModeIo();
        using WindowsVerifiedBladeDeviceProvider provider = DisplayModeProvider(io, 0x02C7);
        Assert.True(provider.TryGetVerifiedDevice(out IBladeDevice device));

        (DisplayModeReadout readout, var commands) = await ReadDisplayModesAsync(
            device, io, () => !io.Commands.Contains((0x0D, 0x89)));

        Assert.NotNull(readout.GpuMode);
        Assert.False(readout.Complete);
        Assert.Equal((0x0D, 0x89), commands[^1]);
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
        // The laptop answered, so reading again would not help.
        Assert.True(readout.Complete);
        Assert.Contains(provider.GetExperimentalSupportDiagnostics().Observations, item =>
            item.FailureCategory == "OutsideReviewedContract"
            && item.ConfirmedValue?.Contains($"{value:X2}", StringComparison.Ordinal) == true);
        Assert.False(provider.IsExperimentalWritesPaused);
    }

    [Fact]
    public async Task DisplayModes_CanceledCallSendsNothing()
    {
        Io io = DisplayModeIo();
        using WindowsVerifiedBladeDeviceProvider provider = DisplayModeProvider(io, 0x02C7);
        Assert.True(provider.TryGetVerifiedDevice(out IBladeDevice device));
        using var cancellation = new CancellationTokenSource();
        await cancellation.CancelAsync();

        await Assert.ThrowsAnyAsync<OperationCanceledException>(
            () => device.ReadDisplayModesAsync(() => true, cancellation.Token));

        Assert.DoesNotContain(io.Commands, command => command.Class == 0x0D && DisplayModeGetters.Contains(command.Id));
        Assert.False(provider.IsExperimentalWritesPaused);
    }
}
