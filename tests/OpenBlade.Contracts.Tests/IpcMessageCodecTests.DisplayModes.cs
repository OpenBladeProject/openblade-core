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

    // There is no setter, so a peer that claims one is malformed. Nothing reports the
    // features as known but unread, so that state is malformed too.
    [Theory]
    [InlineData(DeviceFeatureAccess.ReadWrite)]
    [InlineData(DeviceFeatureAccess.ObservedOnly)]
    public async Task DisplayModes_AnyOtherAccessIsRejectedOnBothSides(DeviceFeatureAccess access)
    {
        ServiceStatusSnapshot status = CreateDisplayModeStatus();
        await AssertStatusWriteRejectedAsync(status with
        {
            Capabilities = status.Capabilities! with { GpuModeAccess = access },
        });
        await AssertStatusWriteRejectedAsync(status with
        {
            Capabilities = status.Capabilities! with { NativePanelModeAccess = access },
        });

        await AssertChangedCapabilityIsRejectedOnReadAsync(status,
            capabilities => ReplaceAccess(capabilities, "gpuModeAccess", access));
        await AssertChangedCapabilityIsRejectedOnReadAsync(status,
            capabilities => ReplaceAccess(capabilities, "nativePanelModeAccess", access));
    }

    // GetValue fails unless the codec wrote the property as the number replaced here.
    private static void ReplaceAccess(JsonObject parent, string name, DeviceFeatureAccess access)
    {
        Assert.NotEqual((int)access, parent[name]!.GetValue<int>());
        parent[name] = (int)access;
    }

    // The unmodified frame must be accepted, so only the change can cause the rejection.
    private static async Task AssertChangedCapabilityIsRejectedOnReadAsync(
        ServiceStatusSnapshot status, Action<JsonObject> change)
    {
        using MemoryStream written = new();
        await IpcMessageCodec.WriteServerFrameAsync(written,
            new ServiceStatusEvent(OpenBladeIpc.ProtocolVersion, status), CancellationToken.None);
        JsonObject root = FramedJsonObject(written);
        using (MemoryStream unmodified = FrameJson(root.ToJsonString()))
        {
            Assert.IsType<ServiceStatusEvent>(
                await IpcMessageCodec.ReadServerFrameAsync(unmodified, CancellationToken.None));
        }

        change(root["status"]!["capabilities"]!.AsObject());
        using MemoryStream changed = FrameJson(root.ToJsonString());
        await Assert.ThrowsAsync<InvalidDataException>(() =>
            IpcMessageCodec.ReadServerFrameAsync(changed, CancellationToken.None));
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
