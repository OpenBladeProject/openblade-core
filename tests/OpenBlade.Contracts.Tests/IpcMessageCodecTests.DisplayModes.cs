using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;

namespace OpenBlade.Contracts.Tests;

public sealed partial class IpcMessageCodecTests
{
    private static ServiceStatusSnapshot CreateDisplayModeStatus() => CreateStatus() with
    {
        Capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            GpuModeAccess = DeviceFeatureAccess.ReadOnly,
            NativePanelModeAccess = DeviceFeatureAccess.ReadOnly,
        },
        GpuMode = new GpuModeReadout(FirmwareGpuMode.AdvancedOptimus, ChangesInNvidiaControlPanel: true),
        NativePanelMode = new NativePanelModeReadout(1920, 1200, 440),
    };

    [Fact]
    public async Task DisplayModes_RoundTripWithEveryField()
    {
        ServiceStatusSnapshot decoded = await RoundTripStatusAsync(CreateDisplayModeStatus());

        Assert.Equal(DeviceFeatureAccess.ReadOnly, decoded.Capabilities!.GpuModeAccess);
        Assert.Equal(DeviceFeatureAccess.ReadOnly, decoded.Capabilities.NativePanelModeAccess);
        Assert.Equal(new GpuModeReadout(FirmwareGpuMode.AdvancedOptimus, true), decoded.GpuMode);
        Assert.Equal(new NativePanelModeReadout(1920, 1200, 440), decoded.NativePanelMode);
    }

    [Fact]
    public async Task DisplayModes_AbsentFieldsStayAbsentOnTheWire()
    {
        ServiceStatusSnapshot status = CreateStatus() with { Capabilities = DeviceCapabilities.SafeTargetDefaults() };
        using MemoryStream stream = new();
        await IpcMessageCodec.WriteServerFrameAsync(stream,
            new ServiceStatusEvent(OpenBladeIpc.ProtocolVersion, status), CancellationToken.None);

        AssertNoDisplayModeFields(FramedJsonObject(stream)["status"]!.AsObject());
        ServiceStatusSnapshot decoded = await RoundTripStatusAsync(status);
        Assert.Null(decoded.Capabilities!.GpuModeAccess);
        Assert.Null(decoded.Capabilities.NativePanelModeAccess);
        Assert.Null(decoded.GpuMode);
        Assert.Null(decoded.NativePanelMode);
    }

    [Fact]
    public async Task DisplayModes_Protocol51ProjectionOmitsEveryNewField()
    {
        using MemoryStream stream = new();
        await IpcMessageCodec.WriteProtocol51ReadOnlyServerFrameAsync(stream,
            new ServiceStatusEvent(OpenBladeIpc.ProtocolVersion, CreateDisplayModeStatus()),
            CancellationToken.None);

        AssertNoDisplayModeFields(FramedJsonObject(stream)["status"]!.AsObject());
        Assert.True(ReadFrozenProtocol51Frame(stream).Status!.WritesBlocked);
    }

    // There is no setter, so a peer that claims one is malformed.
    [Fact]
    public async Task DisplayModes_WritableAccessIsRejectedOnBothSides()
    {
        ServiceStatusSnapshot status = CreateDisplayModeStatus();
        await AssertStatusWriteRejectedAsync(status with
        {
            Capabilities = status.Capabilities! with { GpuModeAccess = DeviceFeatureAccess.ReadWrite },
        });
        await AssertStatusWriteRejectedAsync(status with
        {
            Capabilities = status.Capabilities! with { NativePanelModeAccess = DeviceFeatureAccess.ReadWrite },
        });

        foreach (string name in (string[])[nameof(DeviceCapabilities.GpuModeAccess), nameof(DeviceCapabilities.NativePanelModeAccess)])
        {
            ServiceServerFrame frame = new ServiceStatusEvent(OpenBladeIpc.ProtocolVersion, status);
            JsonObject root = Assert.IsType<JsonObject>(JsonNode.Parse(JsonSerializer.Serialize<ServiceServerFrame>(frame)));
            root[nameof(ServiceStatusEvent.Status)]![nameof(ServiceStatusSnapshot.Capabilities)]![name] =
                (int)DeviceFeatureAccess.ReadWrite;
            using MemoryStream stream = FrameJson(root.ToJsonString());
            await Assert.ThrowsAsync<InvalidDataException>(() =>
                IpcMessageCodec.ReadServerFrameAsync(stream, CancellationToken.None));
        }
    }

    [Fact]
    public async Task DisplayModes_MalformedValuesAreRejected()
    {
        await AssertStatusWriteRejectedAsync(CreateDisplayModeStatus() with
        {
            GpuMode = new GpuModeReadout((FirmwareGpuMode)3, false),
        });
        foreach (NativePanelModeReadout panel in (NativePanelModeReadout[])[new(0, 1200, 240), new(1920, -1, 240), new(1920, 1200, 0)])
        {
            await AssertStatusWriteRejectedAsync(CreateDisplayModeStatus() with { NativePanelMode = panel });
        }
    }

    private static void AssertNoDisplayModeFields(JsonObject status)
    {
        Assert.False(status.ContainsKey("gpuMode"));
        Assert.False(status.ContainsKey("nativePanelMode"));
        JsonObject capabilities = status["capabilities"]!.AsObject();
        Assert.False(capabilities.ContainsKey("gpuModeAccess"));
        Assert.False(capabilities.ContainsKey("nativePanelModeAccess"));
    }
}
