using Microsoft.Extensions.Logging.Abstractions;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

public sealed partial class ServiceControlRuntimeTests
{
    // Issue #1052: after a Modern Standby resume, the first adapter
    // classification conflicts and publishes a power-only block. A display-on
    // that arrives while classification is still unresolved used to be refused
    // without recording that the display is on, so DisplayOff stayed latched and
    // the keyboard stayed off until the service restarted. The policy state is
    // now recorded, the next clean classifier pass releases the block, and the
    // renderer restoration step replays the policy write for the current intent.
    [Theory]
    [InlineData(true, false)]
    [InlineData(true, true)]
    [InlineData(false, false)]
    public async Task ResumeLightingPolicy_DisplayOnDuringConflict_RestoresAfterCleanClassification(
        bool standby,
        bool displayOnClassifies)
    {
        var gate = new LowPowerGate();
        TestContext context = await CreateConflictingResumeLightingPolicyContextAsync(gate, standby);
        int writes = context.Device.LightingSetCalls;
        if (!displayOnClassifies)
        {
            EnqueueConflictingAdapterReplies(context);
        }

        ControlOperationResult displayOn = await context.Runtime.SetLightingSuppressionAsync(
            LightingSuppressionReason.DisplayOff, suppressed: false, default);

        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.Empty(status.LightingSuppressions ?? []);
        if (displayOnClassifies)
        {
            // A fresh classification to the same PluggedIn source releases the
            // power-only block without a source change.
            Assert.Equal(ControlOperationStatus.Applied, displayOn.Status);
            Assert.False(status.WritesBlocked);
        }
        else
        {
            Assert.Equal(ControlOperationStatus.Blocked, displayOn.Status);
            Assert.True(status.WritesBlocked);
            Assert.Equal(writes, context.Device.LightingSetCalls);

            await context.Runtime.RefreshPowerSourceClassificationAsync(default);
            await context.Runtime.RestoreLightingRendererAsync(default);
            await context.Runtime.ObserveAsync(CancellationToken.None);
            status = context.Runtime.GetStatus();
        }

        Assert.False(status.WritesBlocked);
        Assert.Equal(PowerSource.PluggedIn, status.ActivePowerSource);
        Assert.Equal(writes + 1, context.Device.LightingSetCalls);
        Assert.Equal(status.DesiredState.Lighting.Value.Effect, status.ConfirmedState?.Lighting?.Effect);
        Assert.Equal(status.DesiredState.Lighting.Value.Brightness, status.ConfirmedState?.Lighting?.Brightness);
        Assert.Equal(LightingEffect.Static, status.ConfirmedState?.Lighting?.Effect);
        Assert.Equal(LightingRendererOwnershipState.Static, status.LightingRendererOwnership);
        Assert.DoesNotContain(DeviceSubsystem.Lighting, status.ExternalChanges);
    }

    // The clean classifier pass ends only the power-only block. A block another
    // owner holds stays in place, and the deferred policy write waits.
    [Fact]
    public async Task ResumeLightingPolicy_DisplayOnDuringConflict_KeepsNonPowerBlock()
    {
        var gate = new LowPowerGate();
        TestContext context = await CreateConflictingResumeLightingPolicyContextAsync(gate, standby: true);
        int writes = context.Device.LightingSetCalls;
        EnqueueConflictingAdapterReplies(context);
        Assert.Equal(ControlOperationStatus.Blocked, (await context.Runtime.SetLightingSuppressionAsync(
            LightingSuppressionReason.DisplayOff, suppressed: false, default)).Status);
        context.Provider.IsExperimentalWritesPaused = true;

        await context.Runtime.RefreshPowerSourceClassificationAsync(default);
        await context.Runtime.RestoreLightingRendererAsync(default);

        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.True(status.WritesBlocked);
        Assert.Equal(writes, context.Device.LightingSetCalls);
        Assert.Empty(status.LightingSuppressions ?? []);
    }

    private async Task<TestContext> CreateConflictingResumeLightingPolicyContextAsync(
        LowPowerGate gate,
        bool standby)
    {
        TestContext context = await CreateOwnedStaticLightingContextAsync(lowPowerGate: gate);
        context.Provider.SupportsLowPowerLightingOff = true;
        context.Telemetry.Current = CreateTelemetry(PowerSource.ExternalUnknown);
        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await context.Runtime.ObserveAsync(CancellationToken.None);
        ProfileSet profiles = context.Runtime.GetStatus().Profiles;
        await context.Runtime.UpdateProfilesAsync(profiles with
        {
            PluggedIn = profiles.PluggedIn with { LightingPowerPolicy = new(true, null) },
        }, default);
        Assert.Equal(ControlOperationStatus.Applied, (await context.Runtime.SetLightingSuppressionAsync(
            LightingSuppressionReason.DisplayOff, suppressed: true, default)).Status);

        if (standby)
        {
            gate.Enter();
            await context.Runtime.PrepareForLowPowerAsync(CancellationToken.None);
            gate.Exit();
            EnqueueConflictingAdapterReplies(context);
            var loop = new ServiceLifecycleRefreshLoop(context.Runtime,
                new SingleLifecycleEventSource(gate, ServiceLifecycleTrigger.Resumed), gate,
                NullLogger<ServiceLifecycleRefreshLoop>.Instance);
            await loop.RunAsync(CancellationToken.None);
        }
        else
        {
            EnqueueConflictingAdapterReplies(context);
            await context.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
        }

        ServiceStatusSnapshot blocked = context.Runtime.GetStatus();
        Assert.True(blocked.WritesBlocked);
        Assert.Empty(blocked.UnconfirmedWrites);
        Assert.Equal(PowerSource.PluggedIn, blocked.ActivePowerSource);
        Assert.Equal(DeviceObservationReason.RetainedPowerSource, blocked.ObservationReason);
        Assert.Equal([LightingSuppressionReason.DisplayOff], blocked.LightingSuppressions);
        Assert.NotEqual(LightingEffect.Static, blocked.ConfirmedState?.Lighting?.Effect);
        return context;
    }

    private static void EnqueueConflictingAdapterReplies(TestContext context)
    {
        context.Device.AdapterPowerStates.Enqueue(AdapterPowerState.FullPower280W);
        context.Device.AdapterPowerStates.Enqueue(AdapterPowerState.UsbCPower100W);
    }
}
