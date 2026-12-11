using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// Issue #1069: a saved GPU tuning outlived the GPU's ability to take it (the
// reporter's RTX 5080 was refused by a since-removed GPU-name pin; a driver that
// answers "not supported" has the same effect). The device then reports the
// tuning as ObservedOnly. The saved tuning is an optional
// part of the HyperBoost intent: entry and exit still restore the saved
// performance and fans, and nothing is sent to the GPU.
public sealed partial class ServiceControlRuntimeTests
{
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task PadlessHyperBoost_UnwritableGpuTuningStillRestoresThePerformanceIntent(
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

    // The restore waiting in the reporter's journal. With or without a recorded
    // recovery baseline, the retry matches the HyperBoost landing without the GPU
    // offsets this GPU never reports, restores the saved performance and retires
    // the journal. Before, a journal without a baseline stayed blocked.
    [Theory]
    [InlineData(true, false)]
    [InlineData(true, true)]
    [InlineData(false, false)]
    [InlineData(false, true)]
    public async Task RecoverHyperBoostRestore_UnwritableGpuTuningRestoresTheSavedPerformance(
        bool withBaseline,
        bool tuningEnabled)
    {
        var journal = new RecordingHyperBoostOwnershipJournalStore
        {
            Journal = CreateRestorePendingJournal(
                FanControlSettings.Default,
                withBaseline
                    ? new HyperBoostRecoveryBaseline(
                        PerformancePreset.Balanced,
                        FanMode.Automatic,
                        HyperBoostActive: false)
                    : null) with
            {
                RestorePowerSource = PowerSource.PluggedIn,
                RestoreIntent = new HyperBoostRestoreIntent(
                    PerformancePreset.Performance,
                    CustomPerformance: null,
                    new GpuClockTuningSettings(
                        tuningEnabled,
                        new GpuClockOffsetSettings(100, 200)),
                    FanControlSettings.Default),
            },
            AllowsExplicitRecoveryBaselineCapture = !withBaseline,
        };
        TestContext context = CreateContext(
            true,
            initialPowerSource: PowerSource.PluggedIn,
            hyperBoostPadDiscoverySource: new FixedCoolingPadDiscoverySource(
                CoolingPadConnectionState.Absent),
            hyperBoostOwnershipJournalStore: journal);
        ConfigurePadlessHyperBoost(context);
        context.Device.Capabilities = context.Device.Capabilities with
        {
            GpuOverclock = StepLessGpuCapabilities().GpuOverclock! with
            {
                Access = DeviceFeatureAccess.ObservedOnly,
            },
        };
        await context.Runtime.ObserveAsync(CancellationToken.None);
        int gpuWrites = context.Device.GpuClockSetCalls;

        ControlOperationResult result = await context.Runtime.RecoverHyperBoostRestoreAsync(
            CancellationToken.None);

        Assert.True(result.Status == ControlOperationStatus.Applied, result.Message);
        Assert.Equal(PerformancePreset.Performance, context.Device.ConfirmedState.Performance);
        Assert.Equal(FanMode.Automatic, context.Device.ConfirmedState.Fans);
        Assert.Equal(gpuWrites, context.Device.GpuClockSetCalls);
        Assert.Null(journal.Journal);
        Assert.False(context.Runtime.GetStatus().WritesBlocked);
    }

    // Only a GPU the device publishes as non-writable drops the saved tuning
    // from the state match. With writable tuning, or with tuning withdrawn (an
    // experimental pause), the landing has none of the saved offsets, so the
    // baseline-less retry stays blocked and keeps its journal, as before.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task RecoverHyperBoostRestore_WritableOrWithdrawnGpuTuningStillNeedsItsOffsets(
        bool writable)
    {
        HyperBoostOwnershipJournal pending = CreateRestorePendingJournal(
            FanControlSettings.Default,
            recoveryBaseline: null) with
        {
            RestorePowerSource = PowerSource.PluggedIn,
            RestoreIntent = new HyperBoostRestoreIntent(
                PerformancePreset.Performance,
                CustomPerformance: null,
                new GpuClockTuningSettings(true, new GpuClockOffsetSettings(100, 200)),
                FanControlSettings.Default),
        };
        var journal = new RecordingHyperBoostOwnershipJournalStore
        {
            Journal = pending,
            AllowsExplicitRecoveryBaselineCapture = true,
        };
        TestContext context = CreateContext(
            true,
            initialPowerSource: PowerSource.PluggedIn,
            hyperBoostPadDiscoverySource: new FixedCoolingPadDiscoverySource(
                CoolingPadConnectionState.Absent),
            hyperBoostOwnershipJournalStore: journal);
        ConfigurePadlessHyperBoost(context);
        context.Device.Capabilities = context.Device.Capabilities with
        {
            GpuOverclock = writable ? StepLessGpuCapabilities().GpuOverclock : null,
        };
        await context.Runtime.ObserveAsync(CancellationToken.None);
        int gpuWrites = context.Device.GpuClockSetCalls;
        int performanceWrites = context.Device.PerformanceWrites.Count;

        ControlOperationResult result = await context.Runtime.RecoverHyperBoostRestoreAsync(
            CancellationToken.None);

        Assert.True(result.Status == ControlOperationStatus.Blocked, result.Message);
        Assert.Equal(performanceWrites, context.Device.PerformanceWrites.Count);
        Assert.Equal(gpuWrites, context.Device.GpuClockSetCalls);
        Assert.Equal(pending, journal.Journal);
    }
}
