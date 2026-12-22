using OpenBlade.Contracts;
using OpenBlade.Protocol;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

public sealed partial class ServiceControlRuntimeTests
{
    private static readonly DisplayModeReadout FirstDisplayModes = new(
        new GpuModeReadout(FirmwareGpuMode.AdvancedOptimus, ChangesInNvidiaControlPanel: true),
        new NativePanelModeReadout(3840, 2400, 240),
        Complete: true);

    private TestContext CreateDisplayModeContext()
    {
        TestContext context = CreateWritableContext();
        context.Device.Capabilities = context.Device.Capabilities with { GpuModeAccess = DeviceFeatureAccess.ReadOnly };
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

    [Fact]
    public async Task DisplayModes_AreNeverReadWithoutAccess()
    {
        TestContext context = CreateDisplayModeContext();
        context.Device.Capabilities = context.Device.Capabilities with { GpuModeAccess = null };
        using ServiceControlRuntime runtime = context.Runtime;

        await runtime.ObserveAsync(CancellationToken.None);

        Assert.Equal(0, context.Device.DisplayModeReadCalls);
        Assert.Null(runtime.GetStatus().GpuMode);
    }

    [Fact]
    public async Task DisplayModes_FailuresStopAfterThreeAttemptsAndOnlyLeaveTheValuesUnknown()
    {
        TestContext context = CreateDisplayModeContext();
        using ServiceControlRuntime runtime = context.Runtime;
        context.Device.DisplayModeFailure = new IOException("HID timeout");

        for (int pass = 0; pass < 5; pass++)
        {
            await runtime.ObserveAsync(CancellationToken.None);
        }

        Assert.Equal(3, context.Device.DisplayModeReadCalls);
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
        context.Device.DisplayModes = new(changed, null, Complete: true);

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
    public async Task DisplayModes_IncompleteReadAfterResumeReplacesOnlyWhatItRead()
    {
        TestContext context = CreateDisplayModeContext();
        using ServiceControlRuntime runtime = context.Runtime;
        await runtime.ObserveAsync(CancellationToken.None);
        await runtime.BeginResumeValidationAsync(CancellationToken.None);
        var changed = new GpuModeReadout(FirmwareGpuMode.DedicatedGpuOnly, ChangesInNvidiaControlPanel: false);
        context.Device.DisplayModes = new(changed, null, Complete: false);

        for (int pass = 0; pass < 10 && context.Device.DisplayModeReadCalls < 3; pass++)
        {
            await runtime.ObserveAsync(CancellationToken.None);
        }
        Assert.Equal(3, context.Device.DisplayModeReadCalls);
        Assert.Equal(changed, runtime.GetStatus().GpuMode);
        Assert.Equal(FirstDisplayModes.NativePanelMode, runtime.GetStatus().NativePanelMode);

        context.Device.DisplayModes = new(changed, null, Complete: true);
        await runtime.ObserveAsync(CancellationToken.None);
        await runtime.ObserveAsync(CancellationToken.None);
        Assert.Equal(4, context.Device.DisplayModeReadCalls);
        Assert.Equal(changed, runtime.GetStatus().GpuMode);
        Assert.Null(runtime.GetStatus().NativePanelMode);
    }

    [Theory]
    [InlineData(FirmwareGpuMode.AdvancedOptimus, true)]
    [InlineData(FirmwareGpuMode.DedicatedGpuOnly, false)]
    public async Task DisplayModes_UnreadNvidiaHintStaysWhileTheModeIsUnchangedAndAttemptsRemain(
        FirmwareGpuMode mode, bool hintStays)
    {
        TestContext context = CreateDisplayModeContext();
        using ServiceControlRuntime runtime = context.Runtime;
        await runtime.ObserveAsync(CancellationToken.None);
        await runtime.BeginResumeValidationAsync(CancellationToken.None);
        context.Device.DisplayModes = FirstDisplayModes with
        {
            GpuMode = new(mode, ChangesInNvidiaControlPanel: false),
            Complete = false,
        };

        for (int pass = 0; pass < 10 && context.Device.DisplayModeReadCalls < 3; pass++)
        {
            await runtime.ObserveAsync(CancellationToken.None);
        }
        Assert.Equal(3, context.Device.DisplayModeReadCalls);
        Assert.Equal(new GpuModeReadout(mode, hintStays), runtime.GetStatus().GpuMode);

        await runtime.ObserveAsync(CancellationToken.None);
        Assert.Equal(4, context.Device.DisplayModeReadCalls);
        Assert.Equal(new GpuModeReadout(mode, false), runtime.GetStatus().GpuMode);
    }

    [Fact]
    public async Task DisplayModes_KnownValuesBecomeUnknownOnceEveryRetryFailed()
    {
        TestContext context = CreateDisplayModeContext();
        using ServiceControlRuntime runtime = context.Runtime;
        await runtime.ObserveAsync(CancellationToken.None);
        await runtime.BeginResumeValidationAsync(CancellationToken.None);
        context.Device.DisplayModeFailure = new IOException("HID timeout");

        for (int pass = 0; pass < 10 && context.Device.DisplayModeReadCalls < 4; pass++)
        {
            Assert.Equal(FirstDisplayModes.GpuMode, runtime.GetStatus().GpuMode);
            await runtime.ObserveAsync(CancellationToken.None);
        }

        Assert.Equal(4, context.Device.DisplayModeReadCalls);
        Assert.Null(runtime.GetStatus().GpuMode);
        Assert.Null(runtime.GetStatus().NativePanelMode);
    }

    [Fact]
    public async Task DisplayModes_AreReadAgainWhenALostDeviceReturns()
    {
        TestContext context = CreateDisplayModeContext();
        using ServiceControlRuntime runtime = context.Runtime;
        await runtime.ObserveAsync(CancellationToken.None);
        Assert.Equal(FirstDisplayModes.GpuMode, runtime.GetStatus().GpuMode);

        context.Provider.Available = false;
        // One or two misses do not count as a lost device.
        for (int pass = 0; pass < 3; pass++)
        {
            await runtime.ObserveAsync(CancellationToken.None);
        }
        Assert.False(runtime.GetStatus().DeviceVerified);
        Assert.Null(runtime.GetStatus().GpuMode);

        context.Provider.Available = true;
        for (int pass = 0; pass < 4; pass++)
        {
            await runtime.ObserveAsync(CancellationToken.None);
        }
        Assert.Equal(2, context.Device.DisplayModeReadCalls);
        Assert.Equal(FirstDisplayModes.GpuMode, runtime.GetStatus().GpuMode);
    }

    [Fact]
    public async Task DisplayModes_IncompleteReadShowsItsValueAndIsRetried()
    {
        TestContext context = CreateDisplayModeContext();
        using ServiceControlRuntime runtime = context.Runtime;
        context.Device.DisplayModes = FirstDisplayModes with { NativePanelMode = null, Complete = false };

        await runtime.ObserveAsync(CancellationToken.None);
        Assert.Equal(FirstDisplayModes.GpuMode, runtime.GetStatus().GpuMode);
        Assert.Null(runtime.GetStatus().NativePanelMode);

        context.Device.DisplayModes = FirstDisplayModes;
        await runtime.ObserveAsync(CancellationToken.None);
        Assert.Equal(FirstDisplayModes.NativePanelMode, runtime.GetStatus().NativePanelMode);
        Assert.Equal(2, context.Device.DisplayModeReadCalls);
    }

    // A silent controller costs one bounded attempt and nothing else.
    [Fact]
    public async Task DisplayModes_SilentReadEndsWithItsBudget()
    {
        TestContext context = CreateDisplayModeContext();
        using ServiceControlRuntime runtime = context.Runtime;
        context.Device.SilentDisplayModeRead = true;

        await runtime.ObserveAsync(CancellationToken.None).WaitAsync(TimeSpan.FromSeconds(30));

        Assert.Equal(1, context.Device.DisplayModeReadCalls);
        Assert.Null(runtime.GetStatus().GpuMode);
        Assert.False(runtime.GetStatus().WritesBlocked);
    }

    [Fact]
    public async Task DisplayModes_LowPowerEndsTheReadWithoutUsingAnAttempt()
    {
        TestContext context = CreateDisplayModeContext();
        using ServiceControlRuntime runtime = context.Runtime;
        context.Device.DuringDisplayModeRead = () =>
        {
            Assert.True(context.Device.DisplayModeReadMayContinue!());
            context.LowPowerGate.Enter();
            Assert.False(context.Device.DisplayModeReadMayContinue());
        };
        for (int pass = 0; pass < 4; pass++)
        {
            await runtime.ObserveAsync(CancellationToken.None);
            Assert.Null(runtime.GetStatus().GpuMode);
            context.LowPowerGate.Exit();
        }

        context.Device.DuringDisplayModeRead = null;
        await runtime.ObserveAsync(CancellationToken.None);

        Assert.Equal(5, context.Device.DisplayModeReadCalls);
        Assert.Equal(FirstDisplayModes.GpuMode, runtime.GetStatus().GpuMode);
    }

    [Fact]
    public async Task DisplayModes_ShutdownStopsFurtherQueries()
    {
        TestContext context = CreateDisplayModeContext();
        using ServiceControlRuntime runtime = context.Runtime;
        await runtime.ObserveAsync(CancellationToken.None);
        Func<bool> mayContinue = context.Device.DisplayModeReadMayContinue!;
        Assert.True(mayContinue());

        await runtime.PrepareForShutdownAsync(CancellationToken.None);

        Assert.False(mayContinue());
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
