using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// Issue #1069: an RTX 5080 RZ09-0528 saved GPU tuning while the model policy
// published it as writable, but the NVML controller refuses that GPU. The
// device now reports the tuning as ObservedOnly. The saved tuning is an optional
// part of the HyperBoost intent: entry and exit still restore the saved
// performance and fans, and nothing is sent to the GPU.
public sealed partial class ServiceControlRuntimeTests
{
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task PadlessHyperBoost_UnadmittedGpuTuningStillRestoresThePerformanceIntent(
        bool tuningEnabled)
    {
        var journal = new RecordingHyperBoostOwnershipJournalStore();
        TestContext context = CreateContext(
            providerAvailable: true,
            hyperBoostPadDiscoverySource: new FixedCoolingPadDiscoverySource(
                CoolingPadConnectionState.Absent),
            hyperBoostOwnershipJournalStore: journal);
        ConfigurePadlessHyperBoost(context);
        GpuOverclockCapabilities policy = StepLessGpuCapabilities().GpuOverclock!;
        context.Device.Capabilities = context.Device.Capabilities with
        {
            GpuOverclock = policy,
        };
        await context.Runtime.ObserveAsync(CancellationToken.None);
        var tuning = new GpuClockTuningSettings(
            tuningEnabled,
            new GpuClockOffsetSettings(100, 200));
        ControlOperationResult saved =
            await context.Runtime.SetPerformanceConfigurationOverrideAsync(
                new PerformanceOverride(
                    PerformancePreset.Performance,
                    OverrideLifetime.UntilPowerSourceChange)
                {
                    GpuClockTuning = tuning,
                },
                CancellationToken.None);
        Assert.True(
            saved.Status is ControlOperationStatus.Applied or ControlOperationStatus.Stored,
            saved.Message);

        context.Device.Capabilities = context.Device.Capabilities with
        {
            GpuOverclock = policy with { Access = DeviceFeatureAccess.ObservedOnly },
        };
        int gpuWrites = context.Device.GpuClockSetCalls;

        ControlOperationResult enabled = await context.Runtime.SetHyperBoostAsync(
            true,
            CancellationToken.None);
        await context.Runtime.ObserveAsync(CancellationToken.None);
        ControlOperationResult disabled = await context.Runtime.SetHyperBoostAsync(
            false,
            CancellationToken.None);
        await context.Runtime.ObserveAsync(CancellationToken.None);

        Assert.True(enabled.Status == ControlOperationStatus.Applied, enabled.Message);
        Assert.True(disabled.Status == ControlOperationStatus.Applied, disabled.Message);
        Assert.Equal(PerformancePreset.Performance, disabled.HyperBoostRestoredPerformance);
        Assert.False(context.Device.ConfirmedState.HyperBoostActive);
        Assert.Equal(PerformancePreset.Performance, context.Device.ConfirmedState.Performance);
        Assert.Equal(FanMode.Automatic, context.Device.ConfirmedState.Fans);
        Assert.Equal(gpuWrites, context.Device.GpuClockSetCalls);
        Assert.Null(journal.Journal);
        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.False(status.WritesBlocked);
        Assert.Empty(status.UnconfirmedWrites);
    }
}
