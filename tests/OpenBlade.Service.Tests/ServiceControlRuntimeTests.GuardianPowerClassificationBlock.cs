using OpenBlade.Contracts;
using OpenBlade.Protocol;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

public sealed partial class ServiceControlRuntimeTests
{
    // Issue #1052, cold-boot variant: after a plug-in, an unresolved adapter
    // classification publishes a power-only write block. Fan Stop maintenance
    // used to read that block as an unresolved Guardian transaction and fence
    // Fan Stop for the service lifetime. The fence then made the power boundary
    // return before classifying, so no later pass could end the block and
    // writes stayed blocked until the service restarted.
    [Fact]
    public async Task GuardianPowerOnlyClassificationBlock_DoesNotFenceFanStopAndClearsOnNextClassification()
    {
        TestContext context = await CreateGuardianPowerClassificationContextAsync();
        EnqueueConflictingAdapterReplies(context);
        await context.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
        Assert.True(context.Runtime.GetStatus().WritesBlocked);

        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);

        ServiceStatusSnapshot maintained = context.Runtime.GetStatus();
        Assert.NotEqual(FanStopState.RecoveryRequired, maintained.FanStopStatus.State);
        Assert.False(maintained.FanStopStatus.CanStop);

        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);

        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.False(status.WritesBlocked);
        Assert.Equal(PowerSource.PluggedIn, status.ActivePowerSource);
        Assert.NotEqual(FanStopState.RecoveryRequired, status.FanStopStatus.State);
    }

    // Only the power-only block is exempt. A block another owner holds is still
    // an unresolved transaction for Fan Stop admission.
    [Fact]
    public async Task GuardianNonPowerWriteBlock_StillFencesFanStop()
    {
        TestContext context = await CreateGuardianPowerClassificationContextAsync();
        EnqueueConflictingAdapterReplies(context);
        await context.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
        context.Provider.IsExperimentalWritesPaused = true;

        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);

        Assert.Equal(FanStopState.RecoveryRequired, context.Runtime.GetStatus().FanStopStatus.State);
    }

    [Fact]
    public async Task ExternalPower_UnverifiedDeviceRecordsClassificationDiagnostic()
    {
        TestContext context = CreateContext(
            providerAvailable: true,
            initialPowerSource: PowerSource.ExternalUnknown);
        context.Provider.Available = false;

        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);

        DiagnosticCommandResult diagnostic = Assert.Single(
            context.History.Snapshot().CommandResults,
            result => result.Detail?.Contains(
                "laptop control device is not verified",
                StringComparison.OrdinalIgnoreCase) == true);
        Assert.Equal("Blocked", diagnostic.Status);
        Assert.Equal(0, context.Device.AdapterPowerReadCalls);
    }

    [Fact]
    public async Task ExternalPower_KnownBatteryReplyRecordsClassificationDiagnostic()
    {
        TestContext context = CreateContext(
            providerAvailable: true,
            initialPowerSource: PowerSource.ExternalUnknown);
        context.Device.AdapterPowerState = AdapterPowerState.Battery;

        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);

        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.True(status.WritesBlocked);
        Assert.Equal(PowerSource.ExternalUnknown, status.ActivePowerSource);
        DiagnosticCommandResult diagnostic = Assert.Single(
            context.History.Snapshot().CommandResults,
            result => result.Detail?.Contains(
                "classification read Battery",
                StringComparison.OrdinalIgnoreCase) == true);
        Assert.Equal("Blocked", diagnostic.Status);
    }

    private async Task<TestContext> CreateGuardianPowerClassificationContextAsync()
    {
        var client = new GuardianFanStopBackendTests.Client();
        TestContext context = CreateContext(true,
            fanStopBackend: new GuardianFanStopBackend(client));
        client.AdmissionSource = context.Runtime.ReadFanStopServiceAdmissionAsync;
        context.Device.Capabilities = DeviceCapabilities.SafeTargetDefaults() with { HasFanStopTrialEvidence = true };
        context.Device.ConfirmedState = context.Device.ConfirmedState with { Performance = PerformancePreset.Balanced };
        context.Telemetry.Current = CreateTelemetry(PowerSource.ExternalUnknown);
        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await context.Runtime.ObserveAsync(CancellationToken.None);
        ServiceStatusSnapshot ready = context.Runtime.GetStatus();
        Assert.Equal(PowerSource.PluggedIn, ready.ActivePowerSource);
        Assert.False(ready.WritesBlocked);
        Assert.NotEqual(FanStopState.RecoveryRequired, ready.FanStopStatus.State);
        return context;
    }
}
