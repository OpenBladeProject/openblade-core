using OpenBlade.Contracts;
using OpenBlade.Protocol;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

// Custom can be active at a CPU/GPU pair OpenBlade does not offer, for example one
// Synapse set. CustomPerformance is then null, so two different pairs must not be
// taken for the same state.
public sealed partial class ServiceControlRuntimeTests
{
    private static readonly UnofferedCustomPerformance UnofferedBoost = new(
        CustomPerformanceLevel.Boost, CustomPerformanceLevel.High);

    private static readonly UnofferedCustomPerformance UnofferedHigh = new(
        CustomPerformanceLevel.High, CustomPerformanceLevel.High);

    private static ConfirmedDeviceState AtLevels(ConfirmedDeviceState state,
        CustomPerformanceSettings? offered, UnofferedCustomPerformance? unoffered) => state with
        {
            Performance = PerformancePreset.Custom,
            CustomPerformance = offered,
            UnofferedCustomPerformance = unoffered,
        };

    // RZ09-0528 and RZ09-0581 write the CPU level and then the GPU level. If only
    // the first lands, the laptop moves from one such pair to another.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task UnofferedLevels_PartlyAppliedChangeIsNotReportedAsUnchanged(bool levelsMoved)
    {
        TestContext context = CreateContext(providerAvailable: true);
        ConfigurePadlessHyperBoost(context);
        context.Device.ConfirmedState = AtLevels(context.Device.ConfirmedState, null, UnofferedBoost);
        await context.Runtime.ObserveAsync(CancellationToken.None);
        context.Device.PerformanceFailures.Enqueue(new BladeWriteException(
            WriteSubmissionState.Indeterminate, "Injected lost acknowledgement."));
        context.Device.BeforeQueuedPerformanceFailure = () => context.Device.ConfirmedState = AtLevels(
            context.Device.ConfirmedState, null, levelsMoved ? UnofferedHigh : UnofferedBoost);

        ControlOperationResult result = await context.Runtime.SetPerformanceConfigurationOverrideAsync(
            new(PerformancePreset.Custom, OverrideLifetime.UntilPowerSourceChange, CustomPerformanceSettings.Default),
            CancellationToken.None);

        Assert.Equal(ControlOperationStatus.Failed, result.Status);
        Assert.Contains(levelsMoved ? "did not match the requested or prior" : "state remained active",
            result.Message, StringComparison.Ordinal);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task UnofferedLevels_ChangeAfterDeferredChoiceIsKeptOnExit(bool startsUnoffered)
    {
        (TestContext context, List<string> writes) = await EnterExactFanModeAsync(0x02B6);
        CustomPerformanceCombination offered = context.Device.Capabilities.CustomPerformance!
            .AllowedCombinations.OrderBy(item => item.Cpu).ThenBy(item => item.Gpu).First();
        context.Device.ConfirmedState = startsUnoffered
            ? AtLevels(context.Device.ConfirmedState, null, UnofferedBoost)
            : AtLevels(context.Device.ConfirmedState, new(offered.Cpu, offered.Gpu), null);
        await context.Runtime.ObserveAsync(default);
        Assert.Equal(ControlOperationStatus.Stored, (await ChooseAsync(context, PerformancePreset.Silent)).Status);
        context.Device.ConfirmedState = AtLevels(context.Device.ConfirmedState, null, UnofferedHigh);
        await context.Runtime.ObserveAsync(default);

        ControlOperationResult automatic = await ReturnFansToAutomaticAsync(context);

        Assert.Contains(ControlCoordinator.ExternalPerformanceKeptMessage, automatic.Message, StringComparison.Ordinal);
        Assert.Equal(["Fans:Automatic"], writes);
        Assert.Equal(PerformancePreset.Custom, context.Device.ConfirmedState.Performance);
    }

    [Fact]
    public async Task UnofferedLevels_UnchangedPairStillAppliesDeferredChoice()
    {
        (TestContext context, List<string> writes) = await EnterExactFanModeAsync(0x02B6);
        context.Device.ConfirmedState = AtLevels(context.Device.ConfirmedState, null, UnofferedBoost);
        await context.Runtime.ObserveAsync(default);
        Assert.Equal(ControlOperationStatus.Stored, (await ChooseAsync(context, PerformancePreset.Silent)).Status);
        await context.Runtime.ObserveAsync(default);

        ControlOperationResult automatic = await ReturnFansToAutomaticAsync(context);

        Assert.True(automatic.Status == ControlOperationStatus.Applied, automatic.Message);
        Assert.Equal(["Fans:Automatic", "Performance:Silent"], writes);
    }

    // Maintain desired state corrects the pair once. If another app sets it again,
    // the existing one-attempt limit stops there instead of fighting it.
    [Fact]
    public async Task UnofferedLevels_MaintainRestoresSavedLevelsOnce()
    {
        CustomPerformanceSettings saved = CustomPerformanceSettings.Default;
        ThermalConvergenceTestContext thermal = await CreateThermalConvergenceContextAsync(
            "unoffered-levels",
            configuration => configuration with
            {
                Profiles = configuration.Profiles with
                {
                    PluggedIn = configuration.Profiles.PluggedIn with
                    {
                        Performance = PerformancePreset.Custom,
                        CustomPerformance = saved,
                    },
                },
            },
            configuration => new ConfirmedDeviceState(PerformancePreset.Custom,
                configuration.Profiles.PluggedIn.Fans, ConfirmedBattery(80), configuration.Profiles.PluggedIn.Lighting)
            {
                CustomPerformance = saved,
            });
        CountingBladeDevice device = thermal.Context.Device;
        ServiceControlRuntime runtime = thermal.Context.Runtime;
        using var cancellation = new CancellationTokenSource();
        Task consumer = runtime.RunThermalConvergenceAsync(cancellation.Token);
        int before = device.TotalSetterCalls;

        device.ConfirmedState = AtLevels(device.ConfirmedState, null, UnofferedBoost);
        await runtime.ObserveAsync(CancellationToken.None);
        Assert.Contains(DeviceSubsystem.Performance, runtime.GetStatus().ExternalChanges);
        await WaitForAsync(() => device.TotalSetterCalls > before
            && runtime.GetStatus().ThermalConvergence?.State == ThermalConvergenceState.Matched);
        Assert.Equal(before + 1, device.TotalSetterCalls);
        Assert.Equal(saved, device.ConfirmedState.CustomPerformance);

        device.ConfirmedState = AtLevels(device.ConfirmedState, null, UnofferedBoost);
        await runtime.ObserveAsync(CancellationToken.None);
        await WaitForAsync(() => runtime.GetStatus().ThermalConvergence?.State == ThermalConvergenceState.Suppressed);
        Assert.True(runtime.GetStatus().ThermalConvergence!.ExplicitReapplyRequired);
        Assert.Equal(before + 1, device.TotalSetterCalls);
        cancellation.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => consumer);
    }

    // A journal from before the pair was recorded cannot prove the state is
    // unchanged. The user's own retry may still run; the automatic restore below may not.
    [Theory]
    [InlineData("same", ControlOperationStatus.Applied)]
    [InlineData("changed", ControlOperationStatus.Blocked)]
    [InlineData("unrecorded", ControlOperationStatus.Applied)]
    public async Task UnofferedLevels_HyperBoostRetryNeedsTheRecordedPair(string recorded, ControlOperationStatus expected)
    {
        var journal = new RecordingHyperBoostOwnershipJournalStore
        {
            Journal = new HyperBoostOwnershipJournal(HyperBoostOwnershipJournalState.RestorePending,
                PerformancePreset.Balanced, RequiresCoolingPad: false, DateTimeOffset.UtcNow)
            {
                RestoreIntent = new HyperBoostRestoreIntent(PerformancePreset.Silent, CustomPerformance: null,
                    GpuClockTuning: null, FanControlSettings.FromLegacy(FanMode.Automatic)),
                RecoveryBaseline = new HyperBoostRecoveryBaseline(PerformancePreset.Custom, FanMode.Automatic,
                    HyperBoostActive: false, UnofferedCustomPerformance: recorded switch
                    {
                        "same" => UnofferedHigh,
                        "changed" => UnofferedBoost,
                        _ => null,
                    }),
            },
        };
        TestContext context = CreateContext(providerAvailable: true,
            hyperBoostPadDiscoverySource: new FixedCoolingPadDiscoverySource(CoolingPadConnectionState.Absent),
            hyperBoostOwnershipJournalStore: journal);
        ConfigurePadlessHyperBoost(context);
        context.Device.ConfirmedState = AtLevels(context.Device.ConfirmedState, null, UnofferedHigh);
        await context.Runtime.ObserveAsync(CancellationToken.None);
        int before = context.Device.TotalSetterCalls;

        ControlOperationResult result = await context.Runtime.RecoverHyperBoostRestoreAsync(CancellationToken.None);

        Assert.True(result.Status == expected, result.Message);
        if (expected == ControlOperationStatus.Blocked)
        {
            Assert.Equal(before, context.Device.TotalSetterCalls);
            Assert.NotNull(journal.Journal);
        }
        else
        {
            Assert.Equal(PerformancePreset.Silent, context.Device.ConfirmedState.Performance);
            Assert.Null(journal.Journal);
        }
    }

    [Theory]
    [InlineData("same", true)]
    [InlineData("changed", false)]
    [InlineData("unrecorded", false)]
    public async Task UnofferedLevels_AutomaticHyperBoostRestoreNeedsTheRecordedPair(string recorded, bool restores)
    {
        var journal = new RecordingHyperBoostOwnershipJournalStore();
        TestContext context = CreateContext(providerAvailable: true, initialPowerSource: PowerSource.Battery,
            hyperBoostPadDiscoverySource: new FixedCoolingPadDiscoverySource(CoolingPadConnectionState.Absent),
            hyperBoostOwnershipJournalStore: journal);
        ConfigurePadlessHyperBoost(context);
        context.Device.UseScopedPerformanceFanRead = true;
        context.Device.ConfirmedState = AtLevels(context.Device.ConfirmedState, null, UnofferedHigh);
        await context.Runtime.ObserveAsync(CancellationToken.None);
        journal.Journal = new HyperBoostOwnershipJournal(HyperBoostOwnershipJournalState.RestorePending,
            PerformancePreset.Balanced, RequiresCoolingPad: false, DateTimeOffset.UtcNow)
        {
            RestoreIntent = new HyperBoostRestoreIntent(PerformancePreset.BatterySaver, CustomPerformance: null,
                GpuClockTuning: null, FanControlSettings.FromLegacy(FanMode.Automatic)),
            RecoveryBaseline = new HyperBoostRecoveryBaseline(PerformancePreset.Custom, FanMode.Automatic,
                HyperBoostActive: false, UnofferedCustomPerformance: recorded switch
                {
                    "same" => UnofferedHigh,
                    "changed" => UnofferedBoost,
                    _ => null,
                }),
            RestoreRetryDisposition = HyperBoostRestoreRetryDisposition.DeferredPreSubmission,
            RestoreRetryTarget = HyperBoostRestoreRetryTarget.CurrentPowerDestination,
        };
        int before = context.Device.TotalSetterCalls;

        await context.Runtime.ObserveAsync(CancellationToken.None);

        Assert.Equal(restores, context.Device.TotalSetterCalls > before);
        Assert.Equal(restores, journal.Journal is null);
        Assert.Equal(!restores, context.Runtime.GetStatus().WritesBlocked);
    }
}
