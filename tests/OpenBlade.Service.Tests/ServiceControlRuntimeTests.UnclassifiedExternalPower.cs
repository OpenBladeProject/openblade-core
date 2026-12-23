using OpenBlade.Contracts;
using OpenBlade.Protocol;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

public sealed partial class ServiceControlRuntimeTests
{
    private async Task<TestContext> CreateUnclassifiedExternalContextAsync(bool ordinaryThermal = true,
        ApplicationProfileDefinition? application = null,
        IUserConfigurationRepository? userConfigurationRepository = null)
    {
        TestContext context = CreateContext(true, initialPowerSource: PowerSource.ExternalUnknown, initialize: false,
            userConfigurationRepository: userConfigurationRepository,
            profileValidator: userConfigurationRepository is null ? null
                : ProfileSetValidator.CreateForLightingCapabilities(DeviceCapabilities.SafeTargetDefaults() with
                {
                    LightingEffects = new HashSet<LightingEffect> { LightingEffect.Off, LightingEffect.Static },
                }));
        BatteryConfiguration configuration = await context.Store.LoadAsync(CancellationToken.None);
        if (application is not null)
        {
            await context.Store.SaveProfilesAsync(configuration.Profiles with { ApplicationProfiles = [application] }, CancellationToken.None);
            configuration = await context.Store.LoadAsync(CancellationToken.None);
        }
        context.Runtime.Initialize(configuration, PowerSource.ExternalUnknown, PersistentOverrideState.Empty);
        context.Device.Capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            PerformancePresets = new HashSet<PerformancePreset>
                { PerformancePreset.Balanced, PerformancePreset.Silent, PerformancePreset.Custom },
            FanModes = new HashSet<FanMode> { FanMode.Automatic, FanMode.Fixed, FanMode.ManualCurve },
            LightingEffects = new HashSet<LightingEffect> { LightingEffect.Off, LightingEffect.Static },
            ChargeLimits = new HashSet<int> { 80 },
            SupportsBatteryProtectionOff = true,
            SupportsTemporaryFullCharge = true,
            SupportsOrdinaryThermalControlOnUnclassifiedExternalPower = ordinaryThermal,
            SupportsDirectManualFanTransitions = true,
            ReportsPerformanceWithManualFans = true,
        };
        context.Device.AdapterPowerState = AdapterPowerState.Unknown;
        context.Device.ConfirmedState = new(PerformancePreset.Balanced, FanMode.Automatic,
            new ConfirmedBatteryState(false, null, false), LightingSettingsFactory.Off());
        await context.Runtime.ObserveAsync(CancellationToken.None);
        Assert.True(context.Runtime.GetStatus().ExternalPowerPresent);
        Assert.Equal(PowerSource.ExternalUnknown, context.Runtime.GetStatus().ActivePowerSource);
        return context;
    }

    [Fact]
    public async Task UnclassifiedExternal_ExplicitLightingUsesOriginalTemporaryProvenanceWithoutProfileMutation()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync(ordinaryThermal: false);
        ProfileSet profiles = context.Runtime.GetStatus().Profiles;
        LightingSettings requested = LightingSettingsFactory.Static(new RgbColor(12, 34, 56), 60);

        ControlOperationResult result = await context.Runtime.SetLightingOverrideAsync(
            new(requested, OverrideLifetime.UntilPowerSourceChange), CancellationToken.None);

        Assert.Equal(ControlOperationStatus.Applied, result.Status);
        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.Equal(requested, context.Device.ConfirmedState.Lighting);
        Assert.Equal(requested, status.DesiredState.Lighting.Value);
        Assert.Equal(SettingValueSource.TemporaryOverride, status.DesiredState.Lighting.Source);
        Assert.Equal(PowerSource.ExternalUnknown, status.ActivePowerSource);
        Assert.True(status.ExternalPowerPresent);
        Assert.Equal(profiles, status.Profiles);
        Assert.Equal(0, context.Device.PerformanceSetCalls);
        Assert.Equal(0, context.Device.FanSetCalls);
    }

    [Theory]
    [InlineData(false, ControlOperationStatus.Blocked)]
    [InlineData(true, ControlOperationStatus.Applied)]
    public async Task UnclassifiedExternal_OrdinaryPerformanceRequiresReviewedCapability(
        bool admitted, ControlOperationStatus expected)
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync(admitted);
        ControlOperationResult result = await context.Runtime.SetPerformanceOverrideAsync(
            new(PerformancePreset.Silent, OverrideLifetime.UntilPowerSourceChange), CancellationToken.None);
        Assert.Equal(expected, result.Status);
        Assert.Equal(admitted ? 1 : 0, context.Device.PerformanceSetCalls);
        Assert.Equal(PowerSource.ExternalUnknown, context.Runtime.GetStatus().ActivePowerSource);
        if (!admitted)
        {
            Assert.Null(context.Runtime.GetStatus().PerformanceOverride);
        }
    }

    [Fact]
    public async Task UnclassifiedExternal_ActiveHyperBoostRejectsOrdinaryRequestBeforeIntentOrSetter()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        context.Device.ConfirmedState = context.Device.ConfirmedState with { HyperBoostActive = true };
        await context.Runtime.ObserveAsync(CancellationToken.None);
        int writes = context.Device.TotalSetterCalls;
        ControlOperationResult result = await context.Runtime.SetPerformanceOverrideAsync(
            new(PerformancePreset.Silent, OverrideLifetime.Persistent), CancellationToken.None);
        Assert.Equal(ControlOperationStatus.Blocked, result.Status);
        Assert.Equal(writes, context.Device.TotalSetterCalls);
        Assert.Null(context.Runtime.GetStatus().PerformanceOverride);
        Assert.True(context.Device.ConfirmedState.HyperBoostActive);
    }

    [Fact]
    public async Task UnclassifiedExternal_ClearLightingDoesNotApplyAnUnclassifiedProfileSlot()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        LightingSettings requested = LightingSettingsFactory.Static(new RgbColor(32, 64, 128), 70);
        Assert.Equal(ControlOperationStatus.Applied, (await context.Runtime.SetLightingOverrideAsync(
            new(requested, OverrideLifetime.Persistent), CancellationToken.None)).Status);
        int setters = context.Device.TotalSetterCalls;
        ProfileSet profiles = context.Runtime.GetStatus().Profiles;
        ControlOperationResult result = await context.Runtime.SetLightingOverrideAsync(null, CancellationToken.None);
        Assert.Equal(ControlOperationStatus.Stored, result.Status);
        Assert.Equal(setters, context.Device.TotalSetterCalls);
        Assert.Null(context.Runtime.GetStatus().LightingOverride);
        Assert.Equal(profiles, context.Runtime.GetStatus().Profiles);
    }

    [Fact]
    public async Task UnclassifiedExternal_ClassificationRefinementPreservesExplicitLightingUntilActualBatteryBoundary()
    {
        LightingSettings conflicting = LightingSettingsFactory.Off();
        var application = new ApplicationProfileDefinition(Guid.NewGuid(), "Active app", @"C:\Games\game.exe",
            ApplicationActivationMode.Foreground, new ApplicationProfileOverrideSet
            {
                PluggedIn = new ApplicationPowerProfileOverride
                {
                    Performance = PerformancePreset.Silent,
                    Lighting = conflicting,
                },
            });
        TestContext context = await CreateUnclassifiedExternalContextAsync(application: application);
        Assert.Equal(ControlOperationStatus.Stored, (await context.Runtime.ReportApplicationContextAsync(
            new(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(), Guid.NewGuid(), 1, application.ExecutablePath),
            () => true, CancellationToken.None)).Status);
        Assert.Equal(ControlOperationStatus.Applied, (await context.Runtime.SetPerformanceOverrideAsync(
            new(PerformancePreset.Balanced, OverrideLifetime.UntilPowerSourceChange), CancellationToken.None)).Status);
        LightingSettings requested = LightingSettingsFactory.Static(new RgbColor(90, 40, 20), 70);
        Assert.Equal(ControlOperationStatus.Applied, (await context.Runtime.SetLightingOverrideAsync(
            new(requested, OverrideLifetime.UntilPowerSourceChange), CancellationToken.None)).Status);
        var appliedLighting = new List<LightingSettings>();
        context.Device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Lighting)
            {
                appliedLighting.Add(context.Device.ConfirmedState.Lighting!);
            }
        };
        context.Device.PerformanceWrites.Clear();
        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        Assert.Equal(PowerSource.PluggedIn, context.Runtime.GetStatus().ActivePowerSource);
        Assert.Equal(requested, context.Runtime.GetStatus().LightingOverride?.Value);
        Assert.Equal(SettingValueSource.TemporaryOverride, context.Runtime.GetStatus().DesiredState.Lighting.Source);
        Assert.Equal(application.Id, context.Runtime.GetStatus().ActiveApplicationProfileId);
        Assert.Equal(PerformancePreset.Balanced, context.Runtime.GetStatus().DesiredState.Performance.Value);
        Assert.Equal(requested, context.Device.ConfirmedState.Lighting);
        Assert.DoesNotContain(conflicting, appliedLighting);
        Assert.DoesNotContain(PerformancePreset.Silent, context.Device.PerformanceWrites);
        context.Telemetry.Current = CreateTelemetry(PowerSource.Battery);
        await context.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
        Assert.False(context.Runtime.GetStatus().ExternalPowerPresent);
        Assert.Null(context.Runtime.GetStatus().LightingOverride);
    }

    [Fact]
    public async Task UnclassifiedExternal_ChargeLimitDoesNotManufactureProtectionEnabled()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        ControlOperationResult result = await context.Runtime.SetBatteryPolicyAsync(
            BatteryPolicy.Create(80), CancellationToken.None);
        Assert.Equal(ControlOperationStatus.Blocked, result.Status);
        Assert.Equal(0, context.Device.BatterySetCalls);
        Assert.False(context.Device.ConfirmedState.Battery!.ProtectionEnabled);
        Assert.Equal(PowerSource.ExternalUnknown, context.Runtime.GetStatus().ActivePowerSource);
        ControlOperationResult fullCharge = await context.Runtime.SetFullChargeOverrideAsync(true, CancellationToken.None);
        Assert.Equal(ControlOperationStatus.Failed, fullCharge.Status);
        Assert.False(context.Device.ConfirmedState.Battery.TemporaryFullCharge);
    }

    [Fact]
    public async Task UnclassifiedExternal_UnknownBatteryOverrideReadbackDoesNotGrantDirectBatteryAuthority()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        context.Device.ConfirmedState = context.Device.ConfirmedState with
        {
            Battery = new ConfirmedBatteryState(true, 80, null),
        };
        await context.Runtime.ObserveAsync(CancellationToken.None);
        int setters = context.Device.TotalSetterCalls;
        ControlOperationResult result = await context.Runtime.SetBatteryProtectionAsync(false, CancellationToken.None);
        Assert.Equal(ControlOperationStatus.Blocked, result.Status);
        Assert.Equal(setters, context.Device.TotalSetterCalls);
    }

    // A limiter independent of the override accepts an unreadable flag, unless
    // OpenBlade itself turned the override on: that intent stands in for the
    // unreadable flag, so the limiter change is refused before any write.
    [Theory]
    [InlineData(false, false)]
    [InlineData(false, true)]
    [InlineData(true, false)]
    [InlineData(true, true)]
    public async Task UnclassifiedExternal_UnknownOverrideAdmitsIndependentLimiterUnlessOwnEnable(
        bool ownEnable, bool limitChange)
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        context.Device.Capabilities = context.Device.Capabilities with
        {
            ChargeLimits = new HashSet<int> { 70, 80 },
            ChargePolicyIndependentOfTemporaryFullCharge = true,
        };
        context.Device.ConfirmedState = context.Device.ConfirmedState with
        {
            Battery = new ConfirmedBatteryState(true, 80, false),
        };
        await context.Runtime.ObserveAsync(CancellationToken.None);
        if (ownEnable)
        {
            Assert.Equal(ControlOperationStatus.Applied,
                (await context.Runtime.SetFullChargeOverrideAsync(true, CancellationToken.None)).Status);
        }
        context.Device.ConfirmedState = context.Device.ConfirmedState with
        {
            Battery = new ConfirmedBatteryState(true, 80, null),
        };
        await context.Runtime.ObserveAsync(CancellationToken.None);
        int setters = context.Device.TotalSetterCalls;

        ControlOperationResult result = limitChange
            ? await context.Runtime.SetBatteryPolicyAsync(BatteryPolicy.Create(70), CancellationToken.None)
            : await context.Runtime.SetBatteryProtectionAsync(false, CancellationToken.None);

        Assert.Equal(ownEnable ? ControlOperationStatus.Blocked : ControlOperationStatus.Applied, result.Status);
        Assert.Equal(setters + (ownEnable ? 0 : 1), context.Device.TotalSetterCalls);
        Assert.Equal(ownEnable, context.Runtime.GetStatus().FullChargeOverride);
    }

    [Fact]
    public async Task UnclassifiedExternal_KnownFullToLimitedThroughUnknownExpiresTemporaryOverride()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        context.Device.AdapterPowerState = AdapterPowerState.Unknown;
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        LightingSettings requested = LightingSettingsFactory.Static(new RgbColor(90, 20, 80), 70);
        Assert.Equal(ControlOperationStatus.Applied, (await context.Runtime.SetLightingOverrideAsync(
            new(requested, OverrideLifetime.UntilPowerSourceChange), CancellationToken.None)).Status);
        context.Device.AdapterPowerState = AdapterPowerState.LimitedExternal;
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        Assert.Equal(PowerSource.UsbC, context.Runtime.GetStatus().ActivePowerSource);
        Assert.Null(context.Runtime.GetStatus().LightingOverride);
    }

    [Fact]
    public async Task UnclassifiedExternal_ExplicitOwnedCurveMaintainsWithExpectedPresetAndTruthfulSource()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        context.Device.FanTargetsAvailable = true;
        var settings = new FanControlSettings(FanMode.ManualCurve, 3700, ManualFanCurve.Default);
        Assert.Equal(ControlOperationStatus.Applied, (await context.Runtime.SetFanControlOverrideAsync(
            new(FanMode.ManualCurve, OverrideLifetime.UntilPowerSourceChange), settings,
            CancellationToken.None)).Status);
        int before = context.Device.TypedCurveTargetCalls;
        await context.Runtime.MaintainFanCurveAsync(CancellationToken.None);
        Assert.True(context.Device.TypedCurveTargetCalls > before);
        Assert.Equal(PerformancePreset.Balanced, context.Device.LastCurveExpectedPerformance);
        Assert.Equal(PowerSource.ExternalUnknown, context.Runtime.GetStatus().ActivePowerSource);
        Assert.Equal(FanMode.ManualCurve, context.Runtime.GetStatus().FanOverride?.Value);
    }


    [Fact]
    public async Task UnclassifiedExternal_PriorUsersMarkerCannotPreserveAnotherOwnersDormantLighting()
    {
        var firstSid = new System.Security.Principal.SecurityIdentifier("S-1-5-21-1-2-3-1001");
        var secondSid = new System.Security.Principal.SecurityIdentifier("S-1-5-21-1-2-3-1002");
        LightingSettings dormant = LightingSettingsFactory.Static(new RgbColor(0, 240, 0), 40);
        var first = new BatteryConfiguration(ProfileDefaults.CreateSafeDefaults(),
            new BatteryAutomationPreferences(), Recovered: false);
        var second = first with { Preferences = new BatteryAutomationPreferences { LastKnownLighting = dormant } };
        var repository = new MappedUserConfigurationRepository(new Dictionary<string, BatteryConfiguration>
        {
            [firstSid.Value] = first,
            [secondSid.Value] = second,
        }, directory);
        TestContext context = await CreateUnclassifiedExternalContextAsync(userConfigurationRepository: repository);
        await context.Runtime.ActivateUserAsync(firstSid, CancellationToken.None);
        LightingSettings explicitFirst = LightingSettingsFactory.Static(new RgbColor(200, 0, 0), 60);
        Assert.Equal(ControlOperationStatus.Applied, (await context.Runtime.SetLightingOverrideAsync(
            new(explicitFirst, OverrideLifetime.UntilPowerSourceChange), CancellationToken.None)).Status);
        await context.Runtime.ActivateUserAsync(secondSid, CancellationToken.None);
        Assert.Equal(dormant, context.Runtime.GetStatus().LightingOverride?.Value);
        var submitted = new List<LightingSettings>();
        context.Device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Lighting)
            {
                submitted.Add(context.Device.ConfirmedState.Lighting!);
            }
        };
        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        Assert.Null(context.Runtime.GetStatus().LightingOverride);
        Assert.DoesNotContain(dormant, submitted);
        Assert.Equal(second.Profiles, context.Runtime.GetStatus().Profiles);
    }


    [Theory]
    [InlineData(PerformancePreset.BatterySaver)]
    [InlineData(PerformancePreset.BatteryBalanced)]
    public async Task UnclassifiedExternal_AutomaticFansLeaveAnUnofferedBatteryMode(PerformancePreset leftover)
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        Assert.DoesNotContain(leftover, context.Device.Capabilities.PerformancePresets);
        context.Device.ConfirmedState = context.Device.ConfirmedState with { Performance = leftover, Fans = FanMode.Fixed };
        await context.Runtime.ObserveAsync(CancellationToken.None);
        context.Device.PerformanceWrites.Clear();

        ControlOperationResult refused = await context.Runtime.SetFanControlOverrideAsync(
            new(FanMode.Fixed, OverrideLifetime.UntilPowerSourceChange),
            new FanControlSettings(FanMode.Fixed, 3700, ManualFanCurve.Default), CancellationToken.None);
        Assert.Equal(ControlOperationStatus.Failed, refused.Status);
        Assert.Equal(0, context.Device.FanSetCalls);

        ControlOperationResult result = await context.Runtime.SetFanControlOverrideAsync(
            new(FanMode.Automatic, OverrideLifetime.UntilPowerSourceChange),
            FanControlSettings.FromLegacy(FanMode.Automatic), CancellationToken.None);

        Assert.Equal(ControlOperationStatus.Applied, result.Status);
        Assert.Equal(FanMode.Automatic, context.Device.ConfirmedState.Fans);
        Assert.Equal(leftover, context.Device.ConfirmedState.Performance);
        Assert.Empty(context.Device.PerformanceWrites);
    }

    // RZ09-0528 and RZ09-0581 return to Automatic through a preset write, which this
    // power refuses for a battery mode. There the fans must be handed back alone, also
    // when the service started on this charger or an explicit choice was made on it.
    [Theory]
    [InlineData(PerformancePreset.BatterySaver, false)]
    [InlineData(PerformancePreset.BatterySaver, true)]
    [InlineData(PerformancePreset.BatteryBalanced, false)]
    [InlineData(PerformancePreset.BatteryBalanced, true)]
    public async Task UnclassifiedExternal_DirectTransitionsHandBackOnlyFansInABatteryMode(
        PerformancePreset leftover, bool afterExplicitChoice)
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        UsePhysicalThermalShape(context, leftover);
        await context.Runtime.ObserveAsync(CancellationToken.None);
        if (afterExplicitChoice)
        {
            _ = await context.Runtime.SetPerformanceOverrideAsync(null, CancellationToken.None);
            Assert.Equal(FanMode.Maximum, context.Device.ConfirmedState.Fans);
        }
        context.Device.PerformanceWrites.Clear();
        context.Device.PerformanceFailure = new BladeWriteException(
            WriteSubmissionState.KnownNotApplied, "Battery presets are not selectable here.");

        ControlOperationResult result = await context.Runtime.SetFanControlOverrideAsync(
            new(FanMode.Automatic, OverrideLifetime.UntilPowerSourceChange),
            FanControlSettings.FromLegacy(FanMode.Automatic), CancellationToken.None);

        Assert.Equal(ControlOperationStatus.Applied, result.Status);
        Assert.Equal((leftover, FanMode.Automatic),
            (context.Device.ConfirmedState.Performance, context.Device.ConfirmedState.Fans));
        Assert.Empty(context.Device.PerformanceWrites);
        Assert.Equal(1, context.Device.FanSetCalls);
    }

    [Fact]
    public async Task UnclassifiedExternal_DirectTransitionsStillRestoreAnOrdinaryPreset()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        UsePhysicalThermalShape(context, PerformancePreset.Silent);
        await context.Runtime.ObserveAsync(CancellationToken.None);
        context.Device.PerformanceWrites.Clear();
        // A preset write carries the Automatic flag on these laptops.
        context.Device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Performance)
            {
                context.Device.ConfirmedState = context.Device.ConfirmedState with { Fans = FanMode.Automatic };
            }
        };

        ControlOperationResult result = await context.Runtime.SetFanControlOverrideAsync(
            new(FanMode.Automatic, OverrideLifetime.UntilPowerSourceChange),
            FanControlSettings.FromLegacy(FanMode.Automatic), CancellationToken.None);

        Assert.Equal(ControlOperationStatus.Applied, result.Status);
        Assert.Equal([PerformancePreset.Silent], context.Device.PerformanceWrites);
    }

    [Fact]
    public async Task UnclassifiedExternal_UnofferedPresetIsRefusedWithAutomaticFans()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        ControlOperationResult result = await context.Runtime.SetPerformanceOverrideAsync(
            new(PerformancePreset.Gaming, OverrideLifetime.Persistent), CancellationToken.None);
        Assert.Equal(ControlOperationStatus.Failed, result.Status);
        Assert.Null(context.Runtime.GetStatus().PerformanceOverride);
        Assert.Equal(0, context.Device.PerformanceSetCalls);
    }

    private static void UsePhysicalThermalShape(TestContext context, PerformancePreset current)
    {
        context.Device.Capabilities = context.Device.Capabilities with
        {
            PerformancePresets = new HashSet<PerformancePreset>
            {
                PerformancePreset.Balanced, PerformancePreset.Silent, PerformancePreset.Custom,
                PerformancePreset.BatterySaver, PerformancePreset.BatteryBalanced,
            },
            FanModes = new HashSet<FanMode> { FanMode.Automatic, FanMode.Fixed, FanMode.Maximum, FanMode.ManualCurve },
            SupportsDirectManualFanTransitions = true,
            ReportsPerformanceWithManualFans = false,
        };
        context.Device.ConfirmedState = context.Device.ConfirmedState with { Performance = current, Fans = FanMode.Maximum };
    }

    [Theory]
    [InlineData(FanMode.Fixed)]
    [InlineData(FanMode.Maximum)]
    public async Task UnclassifiedExternal_ClearOwnedManualFansHandsBackAutomaticWithoutPerformanceReset(FanMode mode)
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        context.Device.Capabilities = context.Device.Capabilities with
        {
            FanModes = new HashSet<FanMode> { FanMode.Automatic, FanMode.Fixed, FanMode.Maximum, FanMode.ManualCurve },
        };
        context.Device.FanTargetsAvailable = true;
        await context.Runtime.ObserveAsync(CancellationToken.None);
        var settings = new FanControlSettings(mode, mode == FanMode.Maximum ? 5400 : 3700, ManualFanCurve.Default);
        Assert.Equal(ControlOperationStatus.Applied, (await context.Runtime.SetFanControlOverrideAsync(
            new(mode, OverrideLifetime.UntilPowerSourceChange), settings, CancellationToken.None)).Status);
        ProfileSet saved = context.Runtime.GetStatus().Profiles;
        context.Device.PerformanceWrites.Clear();
        int fanWrites = context.Device.FanSetCalls;
        ControlOperationResult result = await context.Runtime.SetFanControlOverrideAsync(null, null, CancellationToken.None);
        Assert.Equal(ControlOperationStatus.Stored, result.Status);
        Assert.Equal(FanMode.Automatic, context.Device.ConfirmedState.Fans);
        Assert.True(context.Device.FanSetCalls > fanWrites);
        Assert.Empty(context.Device.PerformanceWrites);
        Assert.Null(context.Runtime.GetStatus().FanOverride);
        Assert.Equal(saved, context.Runtime.GetStatus().Profiles);
    }

    [Fact]
    public async Task UnclassifiedExternal_ClassifierPreservesIndependentBlockAcrossRepeatedTicks()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        typeof(ServiceControlRuntime).GetField("status", System.Reflection.BindingFlags.Instance
            | System.Reflection.BindingFlags.NonPublic)!.SetValue(context.Runtime,
                context.Runtime.GetStatus() with { WritesBlocked = true, ObservationReason = DeviceObservationReason.None });
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        Assert.True(context.Runtime.GetStatus().WritesBlocked);
        int writes = context.Device.TotalSetterCalls;
        Assert.Equal(ControlOperationStatus.Blocked, (await context.Runtime.SetLightingOverrideAsync(
            new(LightingSettingsFactory.Static(new RgbColor(1, 2, 3), 50), OverrideLifetime.Persistent),
            CancellationToken.None)).Status);
        Assert.Equal(writes, context.Device.TotalSetterCalls);
    }

    [Fact]
    public async Task UnclassifiedExternal_PendingAndCancelledClassificationRetainsLastConfirmedPresentation()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        ServiceStatusSnapshot baseline = context.Runtime.GetStatus();
        var entered = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var release = new TaskCompletionSource<AdapterPowerState>(TaskCreationOptions.RunContinuationsAsynchronously);
        context.Device.AdapterPowerReadOverride = token =>
        {
            entered.TrySetResult();
            return release.Task.WaitAsync(token);
        };
        using var cancellation = new CancellationTokenSource();
        Task refresh = context.Runtime.RefreshPowerSourceClassificationAsync(cancellation.Token);
        await entered.Task;
        Assert.Same(baseline, context.Runtime.GetStatus());
        cancellation.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => refresh);
        Assert.Same(baseline, context.Runtime.GetStatus());
        Assert.Equal(PowerSource.PluggedIn, context.Runtime.GetStatus().ActivePowerSource);
        release.TrySetResult(AdapterPowerState.FullPower280W);
    }

    [Fact]
    public async Task UnclassifiedExternal_WindowsCaptureFailureRevokesAdmissionWithoutPublishingOrWriting()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        ServiceStatusSnapshot before = context.Runtime.GetStatus();
        context.Telemetry.PowerCaptureFailure = new InvalidDataException("unknown Windows AC line status");
        int writes = context.Device.TotalSetterCalls;
        await Assert.ThrowsAsync<InvalidDataException>(() => context.Runtime.SetLightingOverrideAsync(
            new(LightingSettingsFactory.Static(new RgbColor(1, 2, 3), 50), OverrideLifetime.Persistent),
            CancellationToken.None));
        Assert.Equal(PowerSource.PluggedIn, context.Runtime.GetStatus().ActivePowerSource);
        Assert.Equal(DeviceObservationReason.None, context.Runtime.GetStatus().ObservationReason);
        // A rejected observation cannot mutate the published snapshot. The
        // cached public fact does not satisfy the next request's fresh capture.
        Assert.Same(before, context.Runtime.GetStatus());
        await Assert.ThrowsAsync<InvalidDataException>(() => context.Runtime.SetPerformanceOverrideAsync(
            new(PerformancePreset.Silent, OverrideLifetime.UntilPowerSourceChange), CancellationToken.None));
        Assert.Equal(writes, context.Device.TotalSetterCalls);
    }

    [Fact]
    public async Task UnclassifiedExternal_CompletedUnavailableReadRetainsKnownPresentationAndAdmitsOnlyExplicitOrdinaryIntent()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        context.Device.AdapterPowerState = AdapterPowerState.FullPower280W;
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        DesiredDeviceState prior = context.Runtime.GetStatus().DesiredState;
        context.Device.AdapterPowerState = AdapterPowerState.Unknown;
        await context.Runtime.RefreshPowerSourceClassificationAsync(CancellationToken.None);
        ServiceStatusSnapshot retained = context.Runtime.GetStatus();
        Assert.Equal(PowerSource.PluggedIn, retained.ActivePowerSource);
        Assert.Equal(DeviceObservationReason.RetainedPowerSource, retained.ObservationReason);
        Assert.Equal(prior, retained.DesiredState);
        Assert.True(retained.ExternalPowerPresent);
        Assert.False(retained.WritesBlocked);
        Assert.Equal(ControlOperationStatus.Applied, (await context.Runtime.SetPerformanceOverrideAsync(
            new(PerformancePreset.Silent, OverrideLifetime.UntilPowerSourceChange), CancellationToken.None)).Status);
        Assert.Equal(PerformancePreset.Silent, context.Device.ConfirmedState.Performance);
        Assert.Equal(PowerSource.PluggedIn, context.Runtime.GetStatus().ActivePowerSource);
        Assert.Equal(DeviceObservationReason.RetainedPowerSource, context.Runtime.GetStatus().ObservationReason);
    }


    [Fact]
    public async Task UnclassifiedExternal_PerformanceShortcutUsesAdvertisedOrdinaryCycleWithoutSelectingProfileSlot()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        ProfileSet profiles = context.Runtime.GetStatus().Profiles;
        Assert.Equal(ControlOperationStatus.Applied, (await context.Runtime.CyclePerformanceShortcutAsync(
            PerformanceShortcutSource.FunctionP, CancellationToken.None)).Status);
        Assert.Equal(PerformancePreset.Silent, context.Device.ConfirmedState.Performance);
        Assert.Equal(SettingValueSource.TemporaryOverride, context.Runtime.GetStatus().DesiredState.Performance.Source);
        Assert.Equal(profiles, context.Runtime.GetStatus().Profiles);
        Assert.Equal(PowerSource.ExternalUnknown, context.Runtime.GetStatus().ActivePowerSource);
        Assert.Equal(0, context.Device.GpuClockSetCalls);
    }

    [Fact]
    public async Task UnclassifiedExternal_PerformanceShortcutCustomUsesValidatedProductIntentWithoutProfileOrNativeTuning()
    {
        TestContext context = await CreateUnclassifiedExternalContextAsync();
        context.Device.Capabilities = context.Device.Capabilities with
        {
            PerformancePresets = new HashSet<PerformancePreset> { PerformancePreset.Balanced, PerformancePreset.Custom },
            CustomPerformance = new CustomPerformanceCapabilities(new HashSet<CustomPerformanceCombination>
            {
                new(CustomPerformanceSettings.Default.Cpu, CustomPerformanceSettings.Default.Gpu),
            }),
        };
        await context.Runtime.ObserveAsync(CancellationToken.None);
        Assert.Equal(ControlOperationStatus.Applied, (await context.Runtime.CyclePerformanceShortcutAsync(
            PerformanceShortcutSource.DedicatedButton, CancellationToken.None)).Status);
        Assert.Equal(PerformancePreset.Custom, context.Device.ConfirmedState.Performance);
        Assert.Equal(CustomPerformanceSettings.Default, context.Device.ConfirmedState.CustomPerformance);
        Assert.Equal(SettingValueSource.TemporaryOverride, context.Runtime.GetStatus().DesiredState.Performance.Source);
        Assert.Null(context.Runtime.GetStatus().DesiredState.GpuClockTuning);
        Assert.Equal(0, context.Device.GpuClockSetCalls);
    }


    [Fact]
    public async Task UnclassifiedExternal_CapturedOwnedLightingRestoresWithoutClassifiedProfileFallback()
    {
        TestContext context = await CreateOwnedStaticLightingContextAsync();
        LightingSettings owned = context.Device.ConfirmedState.Lighting!;
        context.LowPowerGate.Enter();
        await context.Runtime.PrepareForLowPowerAsync(CancellationToken.None);
        context.LowPowerGate.Exit();
        await context.Runtime.InvalidateLightingRendererForLowPowerAsync(CancellationToken.None);
        context.Telemetry.Current = CreateTelemetry(PowerSource.ExternalUnknown);
        context.Device.AdapterPowerState = AdapterPowerState.Unknown;
        int writes = context.Device.LightingSetCalls;
        await context.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
        await context.Runtime.RestoreLightingRendererAsync(CancellationToken.None);
        Assert.Equal(writes + 1, context.Device.LightingSetCalls);
        Assert.Equal(owned, context.Device.ConfirmedState.Lighting);
        Assert.Equal(PowerSource.PluggedIn, context.Runtime.GetStatus().ActivePowerSource);
        Assert.Equal(DeviceObservationReason.RetainedPowerSource, context.Runtime.GetStatus().ObservationReason);
    }

}
