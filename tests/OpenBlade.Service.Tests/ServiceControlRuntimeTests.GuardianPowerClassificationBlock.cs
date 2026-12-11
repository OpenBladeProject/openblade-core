using OpenBlade.Contracts;
using OpenBlade.Protocol;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

public sealed partial class ServiceControlRuntimeTests
{
    // Issue #1052, plug-in variant: an unresolved adapter classification
    // publishes a power-only write block. Fan Stop maintenance used to read that
    // block as an unresolved Guardian transaction and fence Fan Stop for the
    // service lifetime. The fence then made the power boundary return before
    // classifying, so no later pass could end the block and writes stayed
    // blocked until the service restarted.
    [Fact]
    public async Task GuardianPowerOnlyClassificationBlock_DoesNotFenceFanStopAndClearsOnNextClassification()
    {
        TestContext context = await CreateGuardianPowerClassificationContextAsync(PowerSource.PluggedIn);
        EnqueueConflictingAdapterReplies(context);
        await context.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
        Assert.True(context.Runtime.GetStatus().WritesBlocked);

        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);

        ServiceStatusSnapshot maintained = context.Runtime.GetStatus();
        Assert.NotEqual(FanStopState.RecoveryRequired, maintained.FanStopStatus.State);
        Assert.False(maintained.FanStopStatus.CanStop);

        await AssertCleanClassificationReleasesBlockAsync(context);
    }

    // The reported path: plug in from battery, and the adapter is still
    // unresolved when the admission classifies again at the next Fan Stop
    // tick. That classification republishes the block, so admission must judge
    // the block it leaves behind, not the snapshot taken before it.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task GuardianBatteryReplug_UnresolvedAtMaintenance_DoesNotFenceFanStop(bool batteryReply)
    {
        TestContext context = await CreateGuardianPowerClassificationContextAsync(PowerSource.Battery);
        context.Telemetry.Current = CreateTelemetry(PowerSource.ExternalUnknown);
        if (batteryReply)
        {
            context.Device.AdapterPowerState = AdapterPowerState.Battery;
        }
        else
        {
            context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
            EnqueueConflictingAdapterReplies(context);
        }
        await context.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
        Assert.True(context.Runtime.GetStatus().WritesBlocked);

        if (!batteryReply)
        {
            EnqueueConflictingAdapterReplies(context);
        }
        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);
        Assert.NotEqual(FanStopState.RecoveryRequired, context.Runtime.GetStatus().FanStopStatus.State);

        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await AssertCleanClassificationReleasesBlockAsync(context);
    }

    // A full observation published the block last, with its own message, so
    // the admission's republish is not equivalent and moves the revision.
    [Fact]
    public async Task GuardianBatteryReplug_ObservationPublishedLast_DoesNotFenceFanStop()
    {
        TestContext context = await CreateGuardianPowerClassificationContextAsync(PowerSource.Battery);
        context.Telemetry.Current = CreateTelemetry(PowerSource.ExternalUnknown);
        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        EnqueueConflictingAdapterReplies(context);
        await context.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
        EnqueueConflictingAdapterReplies(context);
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        EnqueueConflictingAdapterReplies(context);
        await context.Runtime.ObserveAsync(CancellationToken.None);
        Assert.True(context.Runtime.GetStatus().WritesBlocked);

        EnqueueConflictingAdapterReplies(context);
        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);
        Assert.NotEqual(FanStopState.RecoveryRequired, context.Runtime.GetStatus().FanStopStatus.State);

        await AssertCleanClassificationReleasesBlockAsync(context);
    }

    // A failed read relabels the power-only block, then the admission's own
    // classification completes unavailable. That classification adds a block
    // only because the read label is transient, so it must stay tracked as
    // power-only rather than read as another owner's block.
    [Fact]
    public async Task GuardianTransientReadLabel_ThenUnavailableClassification_DoesNotFenceFanStop()
    {
        TestContext context = await CreateGuardianPowerClassificationContextAsync(PowerSource.PluggedIn);
        EnqueueConflictingAdapterReplies(context);
        await context.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
        context.Device.ReadStateFailure = new IOException("Injected transient read failure.");
        await context.Runtime.ObserveAsync(CancellationToken.None);
        context.Device.ReadStateFailure = null;
        ServiceStatusSnapshot relabeled = context.Runtime.GetStatus();
        Assert.True(relabeled.WritesBlocked);
        Assert.Equal(DeviceObservationReason.RefreshingControls, relabeled.ObservationReason);

        context.Device.AdapterPowerState = AdapterPowerState.Unknown;
        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);
        Assert.NotEqual(FanStopState.RecoveryRequired, context.Runtime.GetStatus().FanStopStatus.State);

        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        await context.Runtime.ObserveAsync(CancellationToken.None);
        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.False(status.WritesBlocked);
        Assert.Equal(PowerSource.PluggedIn, status.ActivePowerSource);
        Assert.NotEqual(FanStopState.RecoveryRequired, status.FanStopStatus.State);
    }

    // The same from an unblocked state: the transient label alone blocks
    // nothing until the admission's unavailable classification adds a block.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task GuardianTransientReadLabelOnUnblockedState_UnavailableClassification_DoesNotFenceFanStop(
        bool observeBetween)
    {
        TestContext context = await CreateGuardianPowerClassificationContextAsync(PowerSource.PluggedIn);
        context.Device.ReadStateFailure = new IOException("Injected transient read failure.");
        await context.Runtime.ObserveAsync(CancellationToken.None);
        context.Device.ReadStateFailure = null;
        ServiceStatusSnapshot labeled = context.Runtime.GetStatus();
        Assert.False(labeled.WritesBlocked);
        Assert.Equal(DeviceObservationReason.RefreshingControls, labeled.ObservationReason);

        context.Device.AdapterPowerState = AdapterPowerState.Unknown;
        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);
        if (observeBetween)
        {
            await context.Runtime.ObserveAsync(CancellationToken.None);
        }
        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);

        Assert.NotEqual(FanStopState.RecoveryRequired, context.Runtime.GetStatus().FanStopStatus.State);
    }

    // The periodic classifier republishes after its own unavailable
    // classification. With an unblocked transient read label, that republish
    // must keep the block tracked, or the next Fan Stop tick fences.
    [Fact]
    public async Task GuardianTransientReadLabel_PeriodicUnavailableClassification_DoesNotFenceFanStop()
    {
        TestContext context = await CreateGuardianPowerClassificationContextAsync(PowerSource.PluggedIn);
        context.Device.ReadStateFailure = new IOException("Injected transient read failure.");
        await context.Runtime.ObserveAsync(CancellationToken.None);
        context.Device.ReadStateFailure = null;
        Assert.False(context.Runtime.GetStatus().WritesBlocked);
        Assert.Equal(DeviceObservationReason.RefreshingControls, context.Runtime.GetStatus().ObservationReason);

        context.Device.AdapterPowerState = AdapterPowerState.Unknown;
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        Assert.True(context.Runtime.GetStatus().WritesBlocked);
        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);
        Assert.NotEqual(FanStopState.RecoveryRequired, context.Runtime.GetStatus().FanStopStatus.State);

        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        await context.Runtime.ObserveAsync(CancellationToken.None);
        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.False(status.WritesBlocked);
        Assert.Equal(PowerSource.PluggedIn, status.ActivePowerSource);
        Assert.NotEqual(FanStopState.RecoveryRequired, status.FanStopStatus.State);
    }

    // Service start on AC before any successful classification.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task GuardianNeverClassifiedStartOnAc_DoesNotFenceFanStop(bool batteryReply)
    {
        var client = new GuardianFanStopBackendTests.Client();
        TestContext context = CreateContext(true,
            initialPowerSource: PowerSource.ExternalUnknown,
            fanStopBackend: new GuardianFanStopBackend(client));
        client.AdmissionSource = context.Runtime.ReadFanStopServiceAdmissionAsync;
        context.Device.Capabilities = DeviceCapabilities.SafeTargetDefaults() with { HasFanStopTrialEvidence = true };
        context.Device.ConfirmedState = context.Device.ConfirmedState with { Performance = PerformancePreset.Balanced };
        context.Telemetry.Current = CreateTelemetry(PowerSource.ExternalUnknown);
        if (batteryReply)
        {
            context.Device.AdapterPowerState = AdapterPowerState.Battery;
        }
        else
        {
            context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
            EnqueueConflictingAdapterReplies(context);
        }
        await context.Runtime.ObserveAsync(CancellationToken.None);
        Assert.True(context.Runtime.GetStatus().WritesBlocked);
        Assert.Equal(PowerSource.ExternalUnknown, context.Runtime.GetStatus().ActivePowerSource);

        if (!batteryReply)
        {
            EnqueueConflictingAdapterReplies(context);
        }
        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);
        Assert.NotEqual(FanStopState.RecoveryRequired, context.Runtime.GetStatus().FanStopStatus.State);

        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await AssertCleanClassificationReleasesBlockAsync(context);
    }

    // Under a power-only block the admission is not an unresolved transaction,
    // but it still refuses entry, even when the adapter now reads as USB-C.
    [Fact]
    public async Task GuardianPowerOnlyClassificationBlock_AdmissionRefusesEntryWithoutFencing()
    {
        TestContext context = await CreateGuardianPowerClassificationContextAsync(PowerSource.Battery);
        context.Telemetry.Current = CreateTelemetry(PowerSource.ExternalUnknown);
        context.Device.AdapterPowerState = AdapterPowerState.UsbCPower100W;
        EnqueueConflictingAdapterReplies(context);
        await context.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
        Assert.True(context.Runtime.GetStatus().WritesBlocked);

        FanStopAdmission admission = await context.Runtime.ReadFanStopServiceAdmissionAsync(CancellationToken.None);

        Assert.True(context.Runtime.GetStatus().WritesBlocked);
        Assert.Equal(PowerSource.UsbC, admission.ObservedPowerSource);
        Assert.False(admission.WritesOpen);
        Assert.False(admission.CanStop);
        Assert.True(admission.TransactionResolved);
    }

    [Fact]
    public async Task GuardianPowerOnlyClassificationBlock_RefusesExplicitStop()
    {
        var client = new GuardianFanStopBackendTests.Client();
        TestContext context = await CreateGuardianPowerClassificationContextAsync(PowerSource.Battery, client);
        context.Telemetry.Current = CreateTelemetry(PowerSource.ExternalUnknown);
        context.Device.AdapterPowerState = AdapterPowerState.UsbCPower100W;
        EnqueueConflictingAdapterReplies(context);
        await context.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
        Assert.True(context.Runtime.GetStatus().WritesBlocked);

        ControlOperationResult result = await context.Runtime.SetFanStopModeAsync(
            FanStopMode.Stop, () => true, CancellationToken.None);
        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);

        Assert.Equal(ControlOperationStatus.Blocked, result.Status);
        Assert.Equal(0, client.StartCalls);
        Assert.NotEqual(FanStopState.RecoveryRequired, context.Runtime.GetStatus().FanStopStatus.State);
    }

    // A block that stands for a possibly unresolved write is still an
    // unresolved transaction for Fan Stop admission, so it still fences.
    [Fact]
    public async Task GuardianNonPowerWriteBlock_StillFencesFanStop()
    {
        TestContext context = await CreateGuardianPowerClassificationContextAsync(PowerSource.PluggedIn);
        EnqueueConflictingAdapterReplies(context);
        await context.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
        context.Provider.IsExperimentalWritesPaused = true;

        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);

        Assert.Equal(FanStopState.RecoveryRequired, context.Runtime.GetStatus().FanStopStatus.State);
    }

    // The same owner fences without any adapter uncertainty.
    [Fact]
    public async Task GuardianExperimentalWritePause_FencesFanStop()
    {
        TestContext context = await CreateGuardianPowerClassificationContextAsync(PowerSource.PluggedIn);
        context.Provider.IsExperimentalWritesPaused = true;

        FanStopAdmission admission = await context.Runtime.ReadFanStopServiceAdmissionAsync(CancellationToken.None);
        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);

        Assert.False(admission.TransactionResolved);
        Assert.Equal(FanStopState.RecoveryRequired, context.Runtime.GetStatus().FanStopStatus.State);
    }

    // Repeated failed reads block writes, but no write is pending. Fan Stop
    // refuses entry without fencing, so the next successful read ends the
    // block instead of the service restart.
    [Fact]
    public async Task GuardianFailedReads_RefuseEntryWithoutFencingAndRecover()
    {
        TestContext context = await CreateGuardianPowerClassificationContextAsync(PowerSource.PluggedIn);
        context.Device.ReadStateFailure = new IOException("Injected read failure.");
        for (int i = 0; i < 3; i++)
        {
            await context.Runtime.ObserveAsync(CancellationToken.None);
        }
        context.Device.ReadStateFailure = null;
        Assert.True(context.Runtime.GetStatus().WritesBlocked);

        FanStopAdmission admission = await context.Runtime.ReadFanStopServiceAdmissionAsync(CancellationToken.None);
        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);

        Assert.True(admission.TransactionResolved);
        Assert.False(admission.WritesOpen);
        Assert.False(admission.CanStop);
        Assert.NotEqual(FanStopState.RecoveryRequired, context.Runtime.GetStatus().FanStopStatus.State);

        await context.Runtime.ObserveAsync(CancellationToken.None);
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.False(status.WritesBlocked);
        Assert.NotEqual(FanStopState.RecoveryRequired, status.FanStopStatus.State);
    }

    // Owned HyperBoost is not write uncertainty. Failed reads while it is
    // owned must not fence, or the HyperBoost exit stays blocked too.
    [Fact]
    public async Task GuardianFailedReadsWhileHyperBoostOwned_DoNotFenceAndExitApplies()
    {
        var client = new GuardianFanStopBackendTests.Client();
        TestContext context = CreateContext(true,
            initialPowerSource: PowerSource.PluggedIn,
            fanStopBackend: new GuardianFanStopBackend(client),
            hyperBoostPadDiscoverySource: new FixedCoolingPadDiscoverySource(CoolingPadConnectionState.Absent),
            hyperBoostOwnershipJournalStore: new RecordingHyperBoostOwnershipJournalStore());
        client.AdmissionSource = context.Runtime.ReadFanStopServiceAdmissionAsync;
        ConfigurePadlessHyperBoost(context);
        context.Device.Capabilities = context.Device.Capabilities with { HasFanStopTrialEvidence = true };
        context.Telemetry.Current = CreateTelemetry(PowerSource.ExternalUnknown);
        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await context.Runtime.ObserveAsync(CancellationToken.None);
        Assert.Equal(ControlOperationStatus.Applied,
            (await context.Runtime.SetHyperBoostAsync(true, CancellationToken.None)).Status);

        context.Device.ReadStateFailure = new IOException("Injected read failure.");
        for (int i = 0; i < 3; i++)
        {
            await context.Runtime.ObserveAsync(CancellationToken.None);
        }
        context.Device.ReadStateFailure = null;
        Assert.True(context.Runtime.GetStatus().WritesBlocked);

        FanStopAdmission admission = await context.Runtime.ReadFanStopServiceAdmissionAsync(CancellationToken.None);
        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);
        Assert.True(admission.TransactionResolved);
        Assert.False(admission.WritesOpen);
        Assert.NotEqual(FanStopState.RecoveryRequired, context.Runtime.GetStatus().FanStopStatus.State);

        await context.Runtime.ObserveAsync(CancellationToken.None);
        Assert.False(context.Runtime.GetStatus().WritesBlocked);
        Assert.Equal(ControlOperationStatus.Applied,
            (await context.Runtime.SetHyperBoostAsync(false, CancellationToken.None)).Status);
    }

    // A failed write leaves the device unverified. A clean classification on
    // the unchanged source must keep the block until a verified read.
    [Fact]
    public async Task GuardianFailedWrite_CleanClassificationKeepsBlockUntilVerifiedRead()
    {
        TestContext context = await CreateGuardianPowerClassificationContextAsync(PowerSource.PluggedIn);
        context.Device.PerformanceFailures.Enqueue(new IOException("Injected write failure."));
        await context.Runtime.SetPerformanceOverrideAsync(
            new ManualOverride<PerformancePreset>(PerformancePreset.Silent, OverrideLifetime.Persistent),
            CancellationToken.None);
        Assert.False(context.Runtime.GetStatus().DeviceVerified);
        EnqueueConflictingAdapterReplies(context);
        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);

        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        ServiceStatusSnapshot classified = context.Runtime.GetStatus();
        Assert.False(classified.DeviceVerified);
        Assert.True(classified.WritesBlocked);

        await context.Runtime.ObserveAsync(CancellationToken.None);
        ServiceStatusSnapshot observed = context.Runtime.GetStatus();
        Assert.True(observed.DeviceVerified);
        Assert.False(observed.WritesBlocked);
        Assert.NotEqual(FanStopState.RecoveryRequired, observed.FanStopStatus.State);
    }

    // The laptop control device disappears, a maintenance tick runs, then the
    // device returns: it is verified again and writes reopen.
    [Theory]
    [InlineData(PowerSource.PluggedIn)]
    [InlineData(PowerSource.Battery)]
    public async Task GuardianDeviceLoss_DoesNotFenceFanStopAndRecovers(PowerSource initial)
    {
        TestContext context = await CreateGuardianPowerClassificationContextAsync(initial);
        context.Provider.Available = false;
        for (int i = 0; i < 3; i++)
        {
            await context.Runtime.ObserveAsync(CancellationToken.None);
        }
        Assert.True(context.Runtime.GetStatus().WritesBlocked);
        Assert.False(context.Runtime.GetStatus().DeviceVerified);

        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);
        Assert.NotEqual(FanStopState.RecoveryRequired, context.Runtime.GetStatus().FanStopStatus.State);

        context.Provider.Available = true;
        await context.Runtime.ObserveAsync(CancellationToken.None);
        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);
        await context.Runtime.ObserveAsync(CancellationToken.None);
        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.True(status.DeviceVerified);
        Assert.False(status.WritesBlocked);
        Assert.NotEqual(FanStopState.RecoveryRequired, status.FanStopStatus.State);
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
    public async Task ExternalPower_KnownBatteryReplyRecordsClassificationDiagnosticOnce()
    {
        TestContext context = CreateContext(
            providerAvailable: true,
            initialPowerSource: PowerSource.ExternalUnknown);
        context.Device.AdapterPowerState = AdapterPowerState.Battery;

        for (int pass = 0; pass < 3; pass++)
        {
            await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        }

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

    private async Task<TestContext> CreateGuardianPowerClassificationContextAsync(
        PowerSource initial,
        GuardianFanStopBackendTests.Client? client = null)
    {
        client ??= new GuardianFanStopBackendTests.Client();
        TestContext context = CreateContext(true,
            initialPowerSource: initial,
            fanStopBackend: new GuardianFanStopBackend(client));
        client.AdmissionSource = context.Runtime.ReadFanStopServiceAdmissionAsync;
        context.Device.Capabilities = DeviceCapabilities.SafeTargetDefaults() with { HasFanStopTrialEvidence = true };
        context.Device.ConfirmedState = context.Device.ConfirmedState with { Performance = PerformancePreset.Balanced };
        context.Telemetry.Current = CreateTelemetry(
            initial == PowerSource.Battery ? PowerSource.Battery : PowerSource.ExternalUnknown);
        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await context.Runtime.ObserveAsync(CancellationToken.None);
        ServiceStatusSnapshot ready = context.Runtime.GetStatus();
        Assert.Equal(initial, ready.ActivePowerSource);
        Assert.False(ready.WritesBlocked);
        Assert.NotEqual(FanStopState.RecoveryRequired, ready.FanStopStatus.State);
        return context;
    }

    private static async Task AssertCleanClassificationReleasesBlockAsync(TestContext context)
    {
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);

        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.False(status.WritesBlocked);
        Assert.Equal(PowerSource.PluggedIn, status.ActivePowerSource);
        Assert.NotEqual(FanStopState.RecoveryRequired, status.FanStopStatus.State);
    }
}
