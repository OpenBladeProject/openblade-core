using OpenBlade.Contracts;
using OpenBlade.Protocol;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

public sealed partial class ServiceControlRuntimeTests
{
    private static readonly DisplayModeReadout FirstDisplayModes = new(
        new GpuModeReadout(FirmwareGpuMode.AdvancedOptimus, ChangesInNvidiaControlPanel: true),
        new NativePanelModeReadout(3840, 2400, 240));

    private TestContext CreateDisplayModeContext(DeviceFeatureAccess? access = DeviceFeatureAccess.ReadOnly)
    {
        TestContext context = CreateWritableContext();
        context.Device.Capabilities = context.Device.Capabilities with { GpuModeAccess = access };
        context.Device.DisplayModes = FirstDisplayModes;
        return context;
    }

    [Fact]
    public async Task DisplayModes_AreReadOnceAfterAdmissionAndNotOnLaterObservations()
    {
        TestContext context = CreateDisplayModeContext();
        using ServiceControlRuntime runtime = context.Runtime;

        for (int pass = 0; pass < 4; pass++)
        {
            await runtime.ObserveAsync(CancellationToken.None);
        }

        Assert.Equal(1, context.Device.DisplayModeReadCalls);
        ServiceStatusSnapshot status = runtime.GetStatus();
        Assert.Equal(FirstDisplayModes.GpuMode, status.GpuMode);
        Assert.Equal(FirstDisplayModes.NativePanelMode, status.NativePanelMode);
        Assert.Equal(0, context.Device.TotalSetterCalls);
    }

    [Theory]
    [InlineData(null)]
    [InlineData(DeviceFeatureAccess.ObservedOnly)]
    public async Task DisplayModes_AreNeverReadWithoutReadOnlyAccess(DeviceFeatureAccess? access)
    {
        TestContext context = CreateDisplayModeContext(access);
        using ServiceControlRuntime runtime = context.Runtime;

        await runtime.ObserveAsync(CancellationToken.None);

        Assert.Equal(0, context.Device.DisplayModeReadCalls);
        Assert.Null(runtime.GetStatus().GpuMode);
    }

    [Fact]
    public async Task DisplayModes_FailureOnlyLeavesTheValuesUnknown()
    {
        TestContext context = CreateDisplayModeContext();
        using ServiceControlRuntime runtime = context.Runtime;
        context.Device.DisplayModeFailure = new IOException("HID timeout");

        await runtime.ObserveAsync(CancellationToken.None);
        await runtime.ObserveAsync(CancellationToken.None);

        Assert.Equal(1, context.Device.DisplayModeReadCalls);
        ServiceStatusSnapshot status = runtime.GetStatus();
        Assert.Null(status.GpuMode);
        Assert.Null(status.NativePanelMode);
        Assert.True(status.DeviceVerified);
        Assert.False(status.WritesBlocked);
        Assert.False(status.ExperimentalWritesPaused);
        Assert.NotNull(status.ConfirmedState);
    }

    [Fact]
    public async Task DisplayModes_AreReadAgainOnceAfterResume()
    {
        TestContext context = CreateDisplayModeContext();
        using ServiceControlRuntime runtime = context.Runtime;
        await runtime.ObserveAsync(CancellationToken.None);
        Assert.Equal(1, context.Device.DisplayModeReadCalls);
        var changed = new GpuModeReadout(FirmwareGpuMode.DedicatedGpuOnly, ChangesInNvidiaControlPanel: true);
        context.Device.DisplayModes = new(changed, null);

        await runtime.BeginResumeValidationAsync(CancellationToken.None);
        for (int pass = 0; pass < 4; pass++)
        {
            await runtime.ObserveAsync(CancellationToken.None);
        }

        Assert.Equal(2, context.Device.DisplayModeReadCalls);
        Assert.Equal(changed, runtime.GetStatus().GpuMode);
        Assert.Null(runtime.GetStatus().NativePanelMode);
    }

    [Fact]
    public async Task DisplayModes_CanceledReadStaysPending()
    {
        TestContext context = CreateDisplayModeContext();
        using ServiceControlRuntime runtime = context.Runtime;
        using var cancellation = new CancellationTokenSource();
        context.Device.DuringDisplayModeRead = cancellation.Cancel;

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => runtime.ObserveAsync(cancellation.Token));
        Assert.Null(runtime.GetStatus().GpuMode);
        context.Device.DuringDisplayModeRead = null;
        await runtime.ObserveAsync(CancellationToken.None);

        Assert.Equal(2, context.Device.DisplayModeReadCalls);
        Assert.Equal(FirstDisplayModes.GpuMode, runtime.GetStatus().GpuMode);
    }
}
