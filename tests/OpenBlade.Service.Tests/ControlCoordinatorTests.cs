using OpenBlade.Contracts;
using OpenBlade.Protocol;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

public sealed class ControlCoordinatorTests
{
    [Fact]
    public async Task Lighting_NativeSuccessWithoutEffectReadback_IsAppliedButUnconfirmed()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.SuppressConfirmationFor = DeviceSubsystem.Lighting;
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyLightingOutcomeAsync(
            TargetLighting,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Contains("does not report the resulting state", outcome.Result.Message);
        Assert.True(outcome.WriteAttempted);
        Assert.False(outcome.ReadbackMatched);
        Assert.Equal(1, device.LightingSetCalls);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task LightingOff_WithoutEffectGetter_IsAppliedOnlyWhenTheModelHasNoEffectReadback(
        bool readbackUnavailable)
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            KeyboardEffectReadbackUnavailable = readbackUnavailable,
        };
        device.State = device.State with { Lighting = null };
        device.SuppressConfirmationFor = DeviceSubsystem.Lighting;
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyLightingOutcomeAsync(
            new LightingSettings(LightingEffect.Off, default, 0),
            CancellationToken.None);

        Assert.Equal(1, device.LightingSetCalls);
        Assert.False(outcome.ReadbackMatched);
        if (readbackUnavailable)
        {
            Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
            Assert.Contains("does not report the resulting state", outcome.Result.Message);
        }
        else
        {
            Assert.NotEqual(ControlResultStatus.Applied, outcome.Result.Status);
        }
    }

    // Some laptops offer built-in effects without Wave. A saved Wave must not reach them.
    [Fact]
    public async Task SavedWave_IsNotSubmittedWhereTheModelHasNoWave()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            KeyboardEffectReadbackUnavailable = true,
            LightingEffects = new HashSet<LightingEffect>
            {
                LightingEffect.Off, LightingEffect.Static, LightingEffect.Breathing, LightingEffect.Spectrum,
            },
        };

        ScopedApplyOutcome outcome = await new ControlCoordinator(device).ApplyLightingOutcomeAsync(
            LightingSettingsFactory.Wave(LightingDirection.Rightward, 50), CancellationToken.None);

        Assert.Equal(0, device.LightingSetCalls);
        Assert.False(outcome.WriteAttempted);
        Assert.NotEqual(ControlResultStatus.Applied, outcome.Result.Status);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task FullReconcile_LightingOffWithoutEffectGetter_IsAppliedOnlyWhenTheModelHasNoEffectReadback(
        bool readbackUnavailable)
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            KeyboardEffectReadbackUnavailable = readbackUnavailable,
        };
        device.State = device.State with { Lighting = null };
        device.SuppressConfirmationFor = DeviceSubsystem.Lighting;
        DesiredDeviceState desired = CreateDesiredState() with
        {
            Lighting = new ResolvedSetting<LightingSettings>(
                new LightingSettings(LightingEffect.Off, default, 0),
                SettingValueSource.PowerProfile),
        };

        FullTransitionApplyOutcome outcome = await new ControlCoordinator(device)
            .ApplyDesiredStateOutcomeAsync(desired, CancellationToken.None);

        if (readbackUnavailable)
        {
            Assert.Equal(1, device.LightingSetCalls);
            Assert.Equal(ControlResultStatus.Applied, outcome.Results.Lighting.Status);
            Assert.DoesNotContain(DeviceSubsystem.Lighting, outcome.ReadbackMatched);
        }
        else
        {
            Assert.NotEqual(ControlResultStatus.Applied, outcome.Results.Lighting.Status);
        }
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task CombinedLighting_FieldsConfirmWithoutEffectReadback_OnlyWhenTheModelHasNoEffectReadback(
        bool readbackUnavailable)
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsIndependentLightingControls = true,
            SupportsKeyboardBrightness = true,
            KeyboardEffectReadbackUnavailable = readbackUnavailable,
            LightingEffects = new HashSet<LightingEffect> { LightingEffect.Off, LightingEffect.Spectrum },
        };
        device.State = device.State with
        {
            Lighting = null,
            IndependentLighting = new(50, null),
        };
        device.LeaveKeyboardEffectUnconfirmed = true;
        device.HostRendersEffects = false;
        LightingSettings requested = LightingSettingsFactory.SpectrumCycling(70) with
        {
            ControlsKeyboardEffect = true,
            IndependentControls = new(70, null),
        };

        ScopedApplyOutcome outcome = await new ControlCoordinator(device)
            .ApplyLightingOutcomeAsync(requested, CancellationToken.None);

        Assert.Equal(1, device.LightingSetCalls);
        Assert.Equal<byte?>(70, device.State.IndependentLighting!.Brightness);
        if (readbackUnavailable)
        {
            Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        }
        else
        {
            Assert.NotEqual(ControlResultStatus.Applied, outcome.Result.Status);
        }
    }

    [Fact]
    public async Task FullReconcile_EffectWithoutReadback_IsReappliedOnEveryTransition()
    {
        // With no effect getter the confirmed lighting is never known, so a profile
        // that controls the effect writes it again on each full transition.
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            KeyboardEffectReadbackUnavailable = true,
            LightingEffects = new HashSet<LightingEffect> { LightingEffect.Off, LightingEffect.Spectrum },
        };
        device.State = device.State with { Lighting = null };
        device.LeaveKeyboardEffectUnconfirmed = true;
        device.HostRendersEffects = false;
        DesiredDeviceState desired = CreateDesiredState() with
        {
            Lighting = new ResolvedSetting<LightingSettings>(
                LightingSettingsFactory.SpectrumCycling(50), SettingValueSource.PowerProfile),
        };
        var coordinator = new ControlCoordinator(device);

        await coordinator.ApplyDesiredStateOutcomeAsync(desired, CancellationToken.None);
        await coordinator.ApplyDesiredStateOutcomeAsync(desired, CancellationToken.None);

        Assert.Equal(2, device.LightingSetCalls);
    }

    [Fact]
    public async Task Lighting_PostSetterReadFailure_KeepsValidatedWriteApplied()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.ReadLightingStateFailureOnCall = 2;
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyLightingOutcomeAsync(
            TargetLighting,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.True(outcome.WriteAttempted);
        Assert.False(outcome.ReadbackMatched);
        Assert.False(outcome.DeviceAccessFailed);
        Assert.Equal(1, device.LightingSetCalls);
    }

    [Fact]
    public async Task Lighting_BatteryStateFailureDoesNotBlockIndependentLightingWrite()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.ReadStateFailureOnCall = 1;
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyLightingOutcomeAsync(
            TargetLighting,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.True(outcome.WriteAttempted);
        Assert.True(outcome.ReadbackMatched);
        Assert.Equal(0, device.StateReadCalls);
        Assert.Equal(2, device.LightingStateReadCalls);
        Assert.Equal(1, device.LightingSetCalls);
    }

    [Fact]
    public async Task Lighting_IndependentPreWriteReadFailureBlocksSetter()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.ReadLightingStateFailureOnCall = 1;
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyLightingOutcomeAsync(
            TargetLighting,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, outcome.Result.Status);
        Assert.False(outcome.WriteAttempted);
        Assert.False(outcome.ReadbackMatched);
        Assert.Equal(1, device.LightingStateReadCalls);
        Assert.Equal(0, device.LightingSetCalls);
    }

    [Fact]
    public async Task DesiredStateAppliesExplicitKeyboardEffectBeforeIndependentFields()
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsIndependentLightingControls = true,
            SupportsKeyboardBrightness = true,
            SupportsVaporChamberLighting = true,
            LightingEffects = new HashSet<LightingEffect>
            {
                LightingEffect.Off,
                LightingEffect.Static,
                LightingEffect.Spectrum,
            },
        };
        device.State = device.State with
        {
            IndependentLighting = new(50, null, VaporChamberLightingEnabled: false),
        };
        LightingSettings requested = LightingSettingsFactory.SpectrumCycling(70) with
        {
            ControlsKeyboardEffect = true,
            IndependentControls = new(65, null, VaporChamberLightingEnabled: true),
        };
        DesiredDeviceState desired = CreateDesiredState() with
        {
            Lighting = new ResolvedSetting<LightingSettings>(requested, SettingValueSource.PowerProfile),
        };

        FullTransitionApplyOutcome outcome = await new ControlCoordinator(device)
            .ApplyDesiredStateOutcomeAsync(desired, default);

        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Lighting.Status);
        Assert.Contains("SetLighting", device.Calls);
        Assert.Contains("SetIndependentLighting", device.Calls);
        Assert.True(device.Calls.IndexOf("SetLighting") < device.Calls.IndexOf("SetIndependentLighting"));
        Assert.Equal(requested.Effect, device.State.Lighting!.Effect);
        Assert.Equal<byte?>(65, device.State.IndependentLighting!.Brightness);
        Assert.True(device.State.IndependentLighting.VaporChamberLightingEnabled);
    }

    [Fact]
    public async Task FixedFans_PostSetterReadFailure_KeepsValidatedWriteApplied()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with { Performance = PerformancePreset.Balanced };
        device.ReadStateFailureOnCall = 2;
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlOutcomeAsync(
            new FanControlSettings(FanMode.Fixed, 2800, ManualFanCurve.Default),
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.True(outcome.WriteAttempted);
        Assert.False(outcome.ReadbackMatched);
        Assert.False(outcome.DeviceAccessFailed);
        Assert.Equal(1, device.FanSetCalls);
    }

    [Theory]
    [InlineData(DeviceSubsystem.Performance, "SetPerformance")]
    [InlineData(DeviceSubsystem.Fans, "SetFans")]
    [InlineData(DeviceSubsystem.Battery, "SetChargeLimit")]
    [InlineData(DeviceSubsystem.Lighting, "SetLighting")]
    public async Task ScopedApply_UsesOneNamedSetterAndOneMatchingReadback(
        DeviceSubsystem subsystem,
        string setterCall)
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        if (subsystem == DeviceSubsystem.Fans)
        {
            device.State = device.State with { Performance = PerformancePreset.Balanced };
        }
        var coordinator = new ControlCoordinator(device);

        ControlResult result = await ApplyScopedAsync(coordinator, subsystem);

        Assert.Equal(ControlResultStatus.Applied, result.Status);
        string stateCall = subsystem == DeviceSubsystem.Lighting
            ? "LightingState"
            : "State";
        Assert.Equal(["Capabilities", stateCall, setterCall, stateCall], device.Calls);
        Assert.Equal(1, device.TotalSetterCalls);
    }

    [Theory]
    [InlineData(DeviceSubsystem.Performance)]
    [InlineData(DeviceSubsystem.Battery)]
    [InlineData(DeviceSubsystem.Lighting)]
    public async Task ScopedApply_WhenAlreadyMatching_PerformsNoSetterOrSecondRead(
        DeviceSubsystem subsystem)
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        var coordinator = new ControlCoordinator(device);

        ControlResult result = await ApplyScopedAsync(coordinator, subsystem);

        Assert.Equal(ControlResultStatus.Unchanged, result.Status);
        Assert.Equal(
            [
                "Capabilities",
                subsystem == DeviceSubsystem.Lighting ? "LightingState" : "State",
            ],
            device.Calls);
        Assert.Equal(0, device.TotalSetterCalls);
    }

    [Fact]
    public async Task ScopedApply_UnsupportedNamedValue_BlocksOnlyBeforeSetterAndReadback()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            FanModes = new HashSet<FanMode> { FanMode.Automatic },
        };
        var coordinator = new ControlCoordinator(device);

        ControlResult result = await coordinator.ApplyFanAsync(
            FanMode.Maximum,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Blocked, result.Status);
        Assert.Equal(["Capabilities"], device.Calls);
        Assert.Equal(0, device.TotalSetterCalls);
    }

    [Fact]
    public async Task ScopedPerformance_IsBlockedWhileMaximumFansAreConfirmed()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Maximum,
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyPerformancePreservingGpuClockManagementOutcomeAsync(
            PerformancePreset.Performance,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Blocked, outcome.Result.Status);
        Assert.False(outcome.WriteAttempted);
        Assert.Equal(["Capabilities", "State"], device.Calls);
        Assert.Equal(0, device.PerformanceSetCalls);
    }

    [Fact]
    public async Task ScopedPerformance_SingleAttemptModeFailsClosedWithoutDeviceSeam()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var coordinator = new ControlCoordinator(
            device,
            device.ReadStateAsync,
            singleAttemptPerformanceWrites: true);
        DesiredDeviceState desired = CreateDesiredState() with
        {
            Performance = new ResolvedSetting<PerformancePreset>(
                PerformancePreset.Performance,
                SettingValueSource.PowerProfile),
        };

        ScopedApplyOutcome outcome = await coordinator.ApplyPerformanceOutcomeAsync(
            desired,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Blocked, outcome.Result.Status);
        Assert.Contains("single-attempt thermal writes", outcome.Result.Message);
        Assert.False(outcome.WriteAttempted);
        Assert.Equal(0, device.PerformanceSetCalls);
    }

    [Fact]
    public async Task ScopedCustomPerformance_AppliesAndConfirmsBothComponentLevels()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var levels = new CustomPerformanceSettings(
            CustomPerformanceLevel.High,
            CustomPerformanceLevel.Medium);
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyPerformancePreservingGpuClockManagementOutcomeAsync(
            PerformancePreset.Custom,
            levels,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.True(outcome.ReadbackMatched);
        Assert.Equal(PerformancePreset.Custom, device.State.Performance);
        Assert.Equal(levels, device.State.CustomPerformance);
        Assert.Equal(["Capabilities", "State", "SetPerformance", "State"], device.Calls);
    }

    [Fact]
    public async Task ScopedCustomPerformance_ClockOnlyChangeSkipsFirmwareWrite()
    {
        var currentLevels = new CustomPerformanceSettings(
            CustomPerformanceLevel.High,
            CustomPerformanceLevel.Medium)
        {
            GpuClockOffsets = new GpuClockOffsetSettings(0, 0),
        };
        var requestedLevels = currentLevels with
        {
            GpuClockOffsets = new GpuClockOffsetSettings(5, 0),
        };
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            GpuOverclock = WritableGpuOverclockCapabilities,
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Custom,
            Fans = FanMode.Automatic,
            CustomPerformance = currentLevels,
            GpuClockOffsets = new GpuClockOffsetCapabilities(
                "Test NVIDIA GPU",
                new GpuClockOffsetRange(-1000, 1000, 0),
                new GpuClockOffsetRange(-2000, 6000, 0)),
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyPerformancePreservingGpuClockManagementOutcomeAsync(
            PerformancePreset.Custom,
            requestedLevels,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.True(outcome.ReadbackMatched);
        Assert.Equal(0, device.PerformanceSetCalls);
        Assert.Equal(1, device.GpuClockSetCalls);
        Assert.Equal(
            ["Capabilities", "State", "SetGpuClockOffsets", "State"],
            device.Calls);
    }

    [Fact]
    public async Task OmittedStandaloneGpuTuning_PreservesManagedGpuClockOffsets()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            GpuOverclock = WritableGpuOverclockCapabilities,
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Silent,
            Fans = FanMode.Automatic,
            GpuClockOffsets = new GpuClockOffsetCapabilities(
                "Test NVIDIA GPU",
                new GpuClockOffsetRange(-1000, 1000, 125),
                new GpuClockOffsetRange(-2000, 6000, 500)),
        };
        await device.SetGpuClockOffsetsAsync(
            new GpuClockOffsetSettings(125, 500),
            retainManagement: true,
            default);
        device.Calls.Clear();
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyPerformancePreservingGpuClockManagementOutcomeAsync(
                PerformancePreset.Balanced,
                customPerformance: null,
                default);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Equal(0, device.GpuClockRelinquishCalls);
        Assert.Equal(
            GpuClockOffsetManagementState.Managed,
            device.GpuClockOffsetManagementState);
        Assert.Equal(
            new GpuClockOffsetSettings(125, 500),
            device.State.GpuClockOffsets?.Current);
        Assert.DoesNotContain("RelinquishGpuClockOffsets", device.Calls);
    }

    [Fact]
    public async Task AuthoritativeNullGpuTuning_RelinquishesBeforeStateRead()
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            GpuOverclock = WritableGpuOverclockCapabilities,
        };
        device.State = device.State with
        {
            GpuClockOffsets = new GpuClockOffsetCapabilities(
                "Test NVIDIA GPU",
                new GpuClockOffsetRange(-1000, 1000, 125),
                new GpuClockOffsetRange(-2000, 6000, 500)),
        };
        await device.SetGpuClockOffsetsAsync(
            new GpuClockOffsetSettings(125, 500),
            retainManagement: true,
            default);
        device.Calls.Clear();
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyPerformanceOutcomeAsync(
            PerformancePreset.Balanced,
            customPerformance: null,
            gpuClockTuning: null,
            default);

        Assert.Equal(ControlResultStatus.Unchanged, outcome.Result.Status);
        Assert.Equal(1, device.GpuClockRelinquishCalls);
        Assert.Equal(
            ["Capabilities", "RelinquishGpuClockOffsets", "State"],
            device.Calls);
        Assert.Equal(
            GpuClockOffsetManagementState.Relinquished,
            device.GpuClockOffsetManagementState);
    }

    [Fact]
    public async Task ScopedPerformance_UnsupportedGpuTuningDropsOnlyGpuComponent()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyPerformanceOutcomeAsync(
            PerformancePreset.Balanced,
            customPerformance: null,
            new GpuClockTuningSettings(
                Enabled: true,
                new GpuClockOffsetSettings(5, 10)),
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.True(outcome.WriteAttempted);
        Assert.True(outcome.ReadbackMatched);
        Assert.Equal(1, device.PerformanceSetCalls);
        Assert.Equal(0, device.GpuClockSetCalls);
        Assert.Equal(PerformancePreset.Balanced, device.State.Performance);
        Assert.Equal(
            ["Capabilities", "State", "SetPerformance", "State"],
            device.Calls);
    }

    [Fact]
    public async Task FullReconcile_BalancedClockOnlyChangeSkipsFirmwareWrite()
    {
        var requestedOffsets = new GpuClockOffsetSettings(5, 0);
        RecordingBladeDevice device = CreateMatchingDevice();
        device.State = device.State with
        {
            Performance = PerformancePreset.Balanced,
            Fans = FanMode.Automatic,
            CustomPerformance = null,
            GpuClockOffsets = new GpuClockOffsetCapabilities(
                "Test NVIDIA GPU",
                new GpuClockOffsetRange(-1000, 1000, 0),
                new GpuClockOffsetRange(-2000, 6000, 0)),
        };
        device.Capabilities = device.Capabilities with
        {
            PerformancePresets = new HashSet<PerformancePreset>
            {
                PerformancePreset.Balanced,
            },
            FanModes = new HashSet<FanMode> { FanMode.Automatic },
            GpuOverclock = WritableGpuOverclockCapabilities,
        };
        var desired = new DesiredDeviceState(
            new ResolvedSetting<PerformancePreset>(
                PerformancePreset.Balanced,
                SettingValueSource.PowerProfile),
            new ResolvedSetting<FanMode>(
                FanMode.Automatic,
                SettingValueSource.PowerProfile),
            new ResolvedSetting<LightingSettings>(
                TargetLighting,
                SettingValueSource.PowerProfile),
            new DesiredBatteryState(BatteryPolicy.Create(75), true, false))
        {
            GpuClockTuning = new GpuClockTuningSettings(
                Enabled: true,
                requestedOffsets),
        };
        var coordinator = new ControlCoordinator(device);

        FullTransitionApplyOutcome outcome =
            await coordinator.ApplyDesiredStateOutcomeAsync(desired, default);

        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Performance.Status);
        Assert.Equal(0, device.PerformanceSetCalls);
        Assert.Equal(1, device.GpuClockSetCalls);
        Assert.Equal(requestedOffsets, device.State.GpuClockOffsets?.Current);
    }

    [Fact]
    public async Task FullReconcile_ManualTopologyGpuDriftSkipsFirmwareAndFanWrites()
    {
        var requestedOffsets = new GpuClockOffsetSettings(75, 150);
        RecordingBladeDevice device = CreateMatchingDevice();
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Fixed,
            GpuClockOffsets = new GpuClockOffsetCapabilities(
                "Test NVIDIA GPU",
                new GpuClockOffsetRange(-1000, 1000, 0),
                new GpuClockOffsetRange(-2000, 6000, 0)),
        };
        device.Capabilities = device.Capabilities with
        {
            PerformancePresets = new HashSet<PerformancePreset>
            {
                PerformancePreset.Balanced,
            },
            FanModes = new HashSet<FanMode> { FanMode.Fixed },
            GpuOverclock = WritableGpuOverclockCapabilities,
        };
        DesiredDeviceState desired = CreateDesiredState() with
        {
            Fans = new ResolvedSetting<FanMode>(
                FanMode.Fixed,
                SettingValueSource.PowerProfile),
            GpuClockTuning = new GpuClockTuningSettings(
                Enabled: true,
                requestedOffsets),
        };
        var coordinator = new ControlCoordinator(device);

        FullTransitionApplyOutcome outcome =
            await coordinator.ApplyDesiredStateOutcomeAsync(desired, default);

        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Performance.Status);
        Assert.Equal(0, device.PerformanceSetCalls);
        Assert.Equal(0, device.FanSetCalls);
        Assert.Equal(1, device.GpuClockSetCalls);
        Assert.Equal(requestedOffsets, device.State.GpuClockOffsets?.Current);
    }

    [Fact]
    public async Task ScopedPerformance_DisablingManagedDefaultOffsetsRelinquishesPolling()
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.State = device.State with
        {
            Performance = PerformancePreset.Balanced,
            Fans = FanMode.Automatic,
            CustomPerformance = null,
            GpuClockOffsets = new GpuClockOffsetCapabilities(
                "Test NVIDIA GPU",
                new GpuClockOffsetRange(-1000, 1000, 0),
                new GpuClockOffsetRange(-2000, 6000, 0)),
        };
        device.Capabilities = device.Capabilities with
        {
            PerformancePresets = new HashSet<PerformancePreset>
            {
                PerformancePreset.Balanced,
            },
            FanModes = new HashSet<FanMode> { FanMode.Automatic },
            GpuOverclock = WritableGpuOverclockCapabilities,
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyPerformanceOutcomeAsync(
            PerformancePreset.Balanced,
            customPerformance: null,
            GpuClockTuningSettings.Disabled,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Equal(0, device.PerformanceSetCalls);
        Assert.Equal(1, device.GpuClockSetCalls);
        Assert.False(device.LastGpuClockRetainManagement);
        Assert.Null(device.State.GpuClockOffsets);
    }

    [Fact]
    public async Task ScopedPerformance_EnabledDefaultOffsetsRemainManaged()
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.State = device.State with
        {
            Performance = PerformancePreset.Balanced,
            Fans = FanMode.Automatic,
            CustomPerformance = null,
            GpuClockOffsets = new GpuClockOffsetCapabilities(
                "Test NVIDIA GPU",
                new GpuClockOffsetRange(-1000, 1000, 125),
                new GpuClockOffsetRange(-2000, 6000, 500)),
        };
        device.Capabilities = device.Capabilities with
        {
            PerformancePresets = new HashSet<PerformancePreset>
            {
                PerformancePreset.Balanced,
            },
            FanModes = new HashSet<FanMode> { FanMode.Automatic },
            GpuOverclock = WritableGpuOverclockCapabilities,
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyPerformanceOutcomeAsync(
            PerformancePreset.Balanced,
            customPerformance: null,
            new GpuClockTuningSettings(
                Enabled: true,
                GpuClockOffsetSettings.Default),
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.True(outcome.ReadbackMatched);
        Assert.True(device.LastGpuClockRetainManagement);
        Assert.Equal(GpuClockOffsetSettings.Default, device.State.GpuClockOffsets?.Current);
    }

    [Fact]
    public async Task ScopedPerformance_DisabledUnknownTuningResetsOnlyOnce()
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.State = device.State with
        {
            Performance = PerformancePreset.Balanced,
            Fans = FanMode.Automatic,
            CustomPerformance = null,
            GpuClockOffsets = null,
        };
        device.Capabilities = device.Capabilities with
        {
            PerformancePresets = new HashSet<PerformancePreset>
            {
                PerformancePreset.Balanced,
            },
            FanModes = new HashSet<FanMode> { FanMode.Automatic },
            GpuOverclock = WritableGpuOverclockCapabilities,
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome first = await coordinator.ApplyPerformanceOutcomeAsync(
            PerformancePreset.Balanced,
            customPerformance: null,
            GpuClockTuningSettings.Disabled,
            CancellationToken.None);
        ScopedApplyOutcome second = await coordinator.ApplyPerformanceOutcomeAsync(
            PerformancePreset.Balanced,
            customPerformance: null,
            GpuClockTuningSettings.Disabled,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, first.Result.Status);
        Assert.Equal(ControlResultStatus.Unchanged, second.Result.Status);
        Assert.Equal(0, device.PerformanceSetCalls);
        Assert.Equal(1, device.GpuClockSetCalls);
        Assert.Equal(
            GpuClockOffsetManagementState.ResetConfirmed,
            device.GpuClockOffsetManagementState);
    }

    [Fact]
    public async Task FullReconcile_UnconfiguredGpuTuningRelinquishesBeforeStateRead()
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.State = device.State with
        {
            GpuClockOffsets = new GpuClockOffsetCapabilities(
                "Test NVIDIA GPU",
                new GpuClockOffsetRange(-1000, 1000, 125),
                new GpuClockOffsetRange(-2000, 6000, 500)),
        };
        var coordinator = new ControlCoordinator(device);

        FullTransitionApplyOutcome outcome = await coordinator.ApplyDesiredStateOutcomeAsync(
            CreateDesiredState(),
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Unchanged, outcome.Results.Performance.Status);
        Assert.Equal(1, device.GpuClockRelinquishCalls);
        Assert.Equal(["Capabilities", "RelinquishGpuClockOffsets", "State"], device.Calls);
        Assert.Null(device.State.GpuClockOffsets);
        Assert.Equal(0, device.TotalSetterCalls);
    }

    [Fact]
    public async Task FullReconcile_UnavailableLightingConfirmationSkipsOnlyLighting()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var coordinator = new ControlCoordinator(device);
        int transitionReads = 0;

        FullTransitionApplyOutcome outcome =
            await coordinator.ApplyDesiredStateOutcomeAsync(
                CreateDesiredState(),
                CancellationToken.None,
                stateReader: _ =>
                {
                    transitionReads++;
                    return Task.FromResult(new PowerTransitionDeviceStateReadResult(
                        transitionReads == 1
                            ? device.State with { Lighting = null }
                            : device.State,
                        LightingOffConfirmationUnavailable: transitionReads == 1));
                });

        Assert.Equal(2, transitionReads);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Performance.Status);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Fans.Status);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Battery.Status);
        Assert.Equal(ControlResultStatus.Blocked, outcome.Results.Lighting.Status);
        Assert.Contains(
            "could not be confirmed during the power-source transition",
            outcome.Results.Lighting.Message,
            StringComparison.OrdinalIgnoreCase);
        Assert.Equal(1, device.PerformanceSetCalls);
        Assert.Equal(1, device.FanSetCalls);
        Assert.Equal(1, device.BatterySetCalls);
        Assert.Equal(0, device.LightingSetCalls);
        Assert.False(outcome.DeviceAccessFailed);
    }

    [Fact]
    public async Task FullReconcile_FinalLightingConfirmationUnavailableAcceptsCompletedWrite()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var coordinator = new ControlCoordinator(device);
        int transitionReads = 0;

        FullTransitionApplyOutcome outcome =
            await coordinator.ApplyDesiredStateOutcomeAsync(
                CreateDesiredState(),
                CancellationToken.None,
                stateReader: _ =>
                {
                    transitionReads++;
                    return Task.FromResult(new PowerTransitionDeviceStateReadResult(
                        transitionReads == 1
                            ? device.State
                            : device.State with { Lighting = null },
                        LightingOffConfirmationUnavailable: transitionReads > 1));
                });

        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Performance.Status);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Fans.Status);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Battery.Status);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Lighting.Status);
        Assert.Contains(
            "does not report the resulting state",
            outcome.Results.Lighting.Message,
            StringComparison.OrdinalIgnoreCase);
        Assert.Null(outcome.ConfirmationUnavailable);
        Assert.Null(outcome.PreWriteState);
        Assert.False(outcome.DeviceAccessFailed);
    }

    [Fact]
    public async Task FullReconcile_FinalLightingUnavailableTreatsLogoMismatchAsContradiction()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            LogoLightingModes = new HashSet<LogoLightingMode>
            {
                LogoLightingMode.Off,
                LogoLightingMode.Static,
            },
        };
        device.State = device.State with { LogoLighting = LogoLightingMode.Off };
        DesiredDeviceState desired = CreateDesiredState() with
        {
            Lighting = new ResolvedSetting<LightingSettings>(
                TargetLighting with { LogoMode = LogoLightingMode.Static },
                SettingValueSource.PowerProfile),
        };
        var coordinator = new ControlCoordinator(device);
        int transitionReads = 0;

        FullTransitionApplyOutcome outcome =
            await coordinator.ApplyDesiredStateOutcomeAsync(
                desired,
                CancellationToken.None,
                stateReader: _ =>
                {
                    transitionReads++;
                    return Task.FromResult(new PowerTransitionDeviceStateReadResult(
                        transitionReads == 1
                            ? device.State
                            : device.State with { Lighting = null },
                        LightingOffConfirmationUnavailable: transitionReads > 1));
                });

        Assert.Equal(ControlResultStatus.Failed, outcome.Results.Lighting.Status);
        Assert.Null(outcome.ConfirmationUnavailable);
        Assert.Null(outcome.PreWriteState);
    }

    [Fact]
    public async Task FullReconcile_FinalLightingUnavailableAcceptsMissingLogoEvidence()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            LogoLightingModes = new HashSet<LogoLightingMode>
            {
                LogoLightingMode.Off,
                LogoLightingMode.Static,
            },
        };
        device.State = device.State with { LogoLighting = LogoLightingMode.Off };
        DesiredDeviceState desired = CreateDesiredState() with
        {
            Lighting = new ResolvedSetting<LightingSettings>(
                TargetLighting with { LogoMode = LogoLightingMode.Static },
                SettingValueSource.PowerProfile),
        };
        var coordinator = new ControlCoordinator(device);
        int transitionReads = 0;

        FullTransitionApplyOutcome outcome =
            await coordinator.ApplyDesiredStateOutcomeAsync(
                desired,
                CancellationToken.None,
                stateReader: _ =>
                {
                    transitionReads++;
                    return Task.FromResult(new PowerTransitionDeviceStateReadResult(
                        transitionReads == 1
                            ? device.State
                            : device.State with
                            {
                                Lighting = null,
                                LogoLighting = null,
                            },
                        LightingOffConfirmationUnavailable: transitionReads > 1));
                });

        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Lighting.Status);
        Assert.Contains(
            "does not report the resulting state",
            outcome.Results.Lighting.Message,
            StringComparison.OrdinalIgnoreCase);
        Assert.Null(outcome.ConfirmationUnavailable);
        Assert.Null(outcome.PreWriteState);
    }

    [Fact]
    public async Task FullReconcile_FinalLightingUnavailableDoesNotAcceptFailedSetter()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.LightingFailure = new IOException("lighting write failed");
        var coordinator = new ControlCoordinator(device);
        int transitionReads = 0;

        FullTransitionApplyOutcome outcome =
            await coordinator.ApplyDesiredStateOutcomeAsync(
                CreateDesiredState(),
                CancellationToken.None,
                stateReader: _ =>
                {
                    transitionReads++;
                    return Task.FromResult(new PowerTransitionDeviceStateReadResult(
                        transitionReads == 1
                            ? device.State
                            : device.State with { Lighting = null },
                        LightingOffConfirmationUnavailable: transitionReads > 1));
                });

        Assert.Equal(ControlResultStatus.Failed, outcome.Results.Lighting.Status);
        Assert.Contains(
            DeviceSubsystem.Lighting,
            Assert.IsAssignableFrom<IReadOnlySet<DeviceSubsystem>>(
                outcome.ConfirmationUnavailable));
        Assert.NotNull(outcome.PreWriteState);
    }

    [Fact]
    public async Task FullReconcile_FinalReadFailureKeepsAcceptedLightingSetterApplied()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.ReadStateFailureOnCall = 2;
        var coordinator = new ControlCoordinator(device);

        FullTransitionApplyOutcome outcome =
            await coordinator.ApplyDesiredStateOutcomeAsync(
                CreateDesiredState(),
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Lighting.Status);
        Assert.Equal(
            "Lighting command completed, but this laptop does not report the resulting state.",
            outcome.Results.Lighting.Message);
        Assert.True(outcome.DeviceAccessFailed);
        Assert.Contains(DeviceSubsystem.Lighting, outcome.WriteAttempted);
        Assert.DoesNotContain(DeviceSubsystem.Lighting, outcome.ReadbackMatched);
        IReadOnlySet<DeviceSubsystem> confirmationUnavailable =
            Assert.IsAssignableFrom<IReadOnlySet<DeviceSubsystem>>(
                outcome.ConfirmationUnavailable);
        Assert.DoesNotContain(DeviceSubsystem.Lighting, confirmationUnavailable);
        Assert.Contains(DeviceSubsystem.Performance, confirmationUnavailable);
        Assert.Contains(DeviceSubsystem.Fans, confirmationUnavailable);
        Assert.Equal(ControlResultStatus.Failed, outcome.Results.Performance.Status);
        Assert.Contains(
            "indeterminate",
            outcome.Results.Performance.Message,
            StringComparison.OrdinalIgnoreCase);
        Assert.Equal(1, device.LightingSetCalls);
    }

    [Fact]
    public async Task FullReconcile_FinalReadFailureKeepsAcceptedManualFanSetterApplied()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.ReadStateFailureOnCall = 2;
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateDesiredState() with
        {
            Fans = new ResolvedSetting<FanMode>(
                FanMode.Fixed,
                SettingValueSource.PowerProfile),
        };

        FullTransitionApplyOutcome outcome =
            await coordinator.ApplyDesiredStateOutcomeAsync(
                desired,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Fans.Status);
        Assert.Equal(
            "Fans command completed, but this laptop does not report the resulting state.",
            outcome.Results.Fans.Message);
        Assert.True(outcome.DeviceAccessFailed);
        Assert.Contains(DeviceSubsystem.Fans, outcome.WriteAttempted);
        Assert.DoesNotContain(DeviceSubsystem.Fans, outcome.ReadbackMatched);
        IReadOnlySet<DeviceSubsystem> confirmationUnavailable =
            Assert.IsAssignableFrom<IReadOnlySet<DeviceSubsystem>>(
                outcome.ConfirmationUnavailable);
        Assert.DoesNotContain(DeviceSubsystem.Fans, confirmationUnavailable);
        Assert.Contains(DeviceSubsystem.Performance, confirmationUnavailable);
        Assert.Equal(ControlResultStatus.Failed, outcome.Results.Performance.Status);
        Assert.Contains(
            "indeterminate",
            outcome.Results.Performance.Message,
            StringComparison.OrdinalIgnoreCase);
        Assert.Equal(1, device.FanSetCalls);
    }

    [Fact]
    public async Task FullReconcile_FinalReadFailureKeepsOffLightingIndeterminate()
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.ReadStateFailureOnCall = 2;
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateDesiredState() with
        {
            Lighting = new ResolvedSetting<LightingSettings>(
                new LightingSettings(LightingEffect.Off, default, 0),
                SettingValueSource.PowerProfile),
        };

        FullTransitionApplyOutcome outcome =
            await coordinator.ApplyDesiredStateOutcomeAsync(
                desired,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, outcome.Results.Lighting.Status);
        Assert.Contains(
            "indeterminate",
            outcome.Results.Lighting.Message,
            StringComparison.OrdinalIgnoreCase);
        Assert.Contains(
            DeviceSubsystem.Lighting,
            Assert.IsAssignableFrom<IReadOnlySet<DeviceSubsystem>>(
                outcome.ConfirmationUnavailable));
    }

    [Fact]
    public async Task FullReconcile_FinalLightingConfirmationUnavailableDoesNotUndoOtherWrites()
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.State = device.State with
        {
            Battery = new ConfirmedBatteryState(true, 80, false),
        };
        var coordinator = new ControlCoordinator(device);
        int transitionReads = 0;

        FullTransitionApplyOutcome outcome =
            await coordinator.ApplyDesiredStateOutcomeAsync(
                CreateDesiredState(),
                CancellationToken.None,
                stateReader: _ =>
                {
                    transitionReads++;
                    return Task.FromResult(new PowerTransitionDeviceStateReadResult(
                        transitionReads == 1
                            ? device.State
                            : device.State with { Lighting = null },
                        LightingOffConfirmationUnavailable: transitionReads > 1));
                });

        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Battery.Status);
        Assert.Equal(ControlResultStatus.Blocked, outcome.Results.Lighting.Status);
        Assert.Equal(1, device.BatterySetCalls);
        Assert.Equal(0, device.LightingSetCalls);
        Assert.Null(outcome.ConfirmationUnavailable);
        Assert.False(outcome.DeviceAccessFailed);
    }

    [Fact]
    public async Task FullReconcile_CanceledTransitionStateReadPropagatesBeforeWrites()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var coordinator = new ControlCoordinator(device);
        using var cancellation = new CancellationTokenSource();

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() =>
            coordinator.ApplyDesiredStateOutcomeAsync(
                CreateDesiredState(),
                cancellation.Token,
                stateReader: _ =>
                {
                    cancellation.Cancel();
                    return Task.FromCanceled<PowerTransitionDeviceStateReadResult>(
                        cancellation.Token);
                }));

        Assert.Equal(0, device.TotalSetterCalls);
    }

    [Fact]
    public async Task FullReconcile_WritableGpuWithoutManagementContractFailsClosed()
    {
        var device = new NonManagingWritableGpuDevice();
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateDesiredState() with
        {
            GpuClockTuning = GpuClockTuningSettings.Disabled,
        };

        FullTransitionApplyOutcome outcome =
            await coordinator.ApplyDesiredStateOutcomeAsync(desired, default);

        Assert.True(outcome.DeviceAccessFailed);
        Assert.Null(outcome.Readback);
        Assert.Equal(0, device.StateReadCalls);
        Assert.Equal(0, device.SetterCalls);
        Assert.All(
            new[]
            {
                outcome.Results.Performance,
                outcome.Results.Fans,
                outcome.Results.Battery,
                outcome.Results.Lighting,
            },
            result => Assert.Equal(ControlResultStatus.Failed, result.Status));
    }

    [Fact]
    public async Task FullReconcile_UnsupportedGpuTuningDropsOnlyGpuComponent()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        DesiredDeviceState desired = CreateDesiredState() with
        {
            GpuClockTuning = new GpuClockTuningSettings(
                Enabled: true,
                new GpuClockOffsetSettings(5, 10)),
        };
        var coordinator = new ControlCoordinator(device);

        SubsystemApplyResults results = await coordinator.ApplyDesiredStateAsync(
            desired,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, results.Performance.Status);
        Assert.Equal(ControlResultStatus.Applied, results.Fans.Status);
        Assert.Equal(1, device.PerformanceSetCalls);
        Assert.Equal(1, device.FanSetCalls);
        Assert.Equal(0, device.GpuClockSetCalls);
        Assert.Equal(PerformancePreset.Balanced, device.State.Performance);
        Assert.Equal(FanMode.Maximum, device.State.Fans);
    }

    [Fact]
    public async Task ScopedMaximumFans_RequireConfirmedBalancedAutomaticState()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyFanOutcomeAsync(
            FanMode.Maximum,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Blocked, outcome.Result.Status);
        Assert.False(outcome.WriteAttempted);
        Assert.Equal(["Capabilities", "State"], device.Calls);
        Assert.Equal(0, device.FanSetCalls);
    }

    [Fact]
    public async Task ScopedAutomaticFans_AreAllowedFromMaximumState()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Maximum,
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyFanOutcomeAsync(
            FanMode.Automatic,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.True(outcome.ReadbackMatched);
        Assert.Equal(["Capabilities", "State", "SetFans", "State"], device.Calls);
    }

    [Fact]
    public async Task ScopedFixedFans_ResubmitTargetFromProductionGenericManualReadback()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Maximum,
        };
        device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Fans)
            {
                device.State = device.State with
                {
                    Performance = null,
                    Fans = FanMode.Maximum,
                };
            }
        };
        var coordinator = new ControlCoordinator(device);
        var requested = new FanControlSettings(
            FanMode.Fixed,
            2800,
            ManualFanCurve.Default);

        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlOutcomeAsync(
            requested,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.True(outcome.WriteAttempted);
        Assert.Equal(1, device.FanSetCalls);
        Assert.Equal(["Capabilities", "State", "SetFans", "State"], device.Calls);
    }

    [Fact]
    public async Task ScopedManualFans_RequireBalancedWhenFirmwareIsAutomatic()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var coordinator = new ControlCoordinator(device);
        var requested = new FanControlSettings(
            FanMode.ManualCurve,
            2800,
            ManualFanCurve.Default);

        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlOutcomeAsync(
            requested,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Blocked, outcome.Result.Status);
        Assert.False(outcome.WriteAttempted);
        Assert.Empty(device.FanControlWrites);
        Assert.Equal(["Capabilities", "State"], device.Calls);
    }

    [Fact]
    public async Task PresetRangedFixedFans_KeepSilentAndAcceptItsMaximum()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            FanSpeedRange = new FanSpeedRange(2200, 3800, 100),
            FanSpeedRangesByPerformancePreset = Blade18FanRanges(),
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Silent,
            Fans = FanMode.Automatic,
            HyperBoostActive = false,
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlOutcomeAsync(
            new FanControlSettings(FanMode.Fixed, 5300, ManualFanCurve.Default),
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Equal(PerformancePreset.Silent, device.State.Performance);
        Assert.Equal([FanMode.Fixed], device.FanControlWrites);
        Assert.Empty(device.PerformanceWrites);
    }

    [Theory]
    [InlineData(PerformancePreset.Custom, FanMode.Fixed)]
    [InlineData(PerformancePreset.Custom, FanMode.ManualCurve)]
    public async Task PresetRangedFans_RejectUnadmittedPerformanceModePair(
        PerformancePreset performance,
        FanMode mode)
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            FanSpeedRange = new FanSpeedRange(2200, 3800, 100),
            FanSpeedRangesByPerformancePreset = Blade18FanRanges(),
        };
        device.State = device.State with
        {
            Performance = performance,
            Fans = FanMode.Automatic,
            HyperBoostActive = false,
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlOutcomeAsync(
            new FanControlSettings(mode, 3800, ManualFanCurve.Default),
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Blocked, outcome.Result.Status);
        Assert.Empty(device.FanControlWrites);
    }

    [Theory]
    [InlineData(PerformancePreset.Silent, FanMode.Automatic)]
    [InlineData(PerformancePreset.Silent, FanMode.Fixed)]
    [InlineData(PerformancePreset.Custom, FanMode.Automatic)]
    [InlineData(PerformancePreset.Custom, FanMode.Fixed)]
    public async Task PresetRangedCurveEntry_PreservesConfirmedPresetWithoutDefaultWrites(
        PerformancePreset performance, FanMode previous)
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            ReportsPerformanceWithManualFans = true,
            SupportsDirectManualFanTransitions = false,
            FanSpeedRange = new(2200, 3800, 100),
            FanSpeedRangesByPerformancePreset = new Dictionary<PerformancePreset, FanSpeedRange>
            {
                [PerformancePreset.Balanced] = new(2200, 3800, 100),
                [performance] = new(3700, 5300, 100),
            },
        };
        device.State = device.State with
        {
            Performance = performance,
            Fans = previous,
            HyperBoostActive = false,
        };
        var coordinator = new ControlCoordinator(device);
        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlTransitionOutcomeAsync(
            new(previous, 5300, ManualFanCurve.Default),
            new(FanMode.ManualCurve, 5300, ManualFanCurve.Default),
            performance, null, default);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Equal([FanMode.ManualCurve], device.FanControlWrites);
        Assert.Empty(device.PerformanceWrites);
        Assert.Equal(performance, device.State.Performance);
    }

    [Theory]
    [InlineData(0x029D, PerformancePreset.Balanced)]
    [InlineData(0x029D, PerformancePreset.Silent)]
    [InlineData(0x029D, PerformancePreset.Custom)]
    [InlineData(0x029F, PerformancePreset.Balanced)]
    [InlineData(0x029F, PerformancePreset.Silent)]
    [InlineData(0x029F, PerformancePreset.Custom)]
    [InlineData(0x029F, PerformancePreset.Performance)]
    public async Task GlobalSourceCurveEntryKeepsExistingFixedPresets(int productId, PerformancePreset performance)
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == productId);
        device.Capabilities = ExperimentalBladePort.CreateCapabilities(model, enabled: true);
        device.State = device.State with
        {
            Performance = performance,
            Fans = FanMode.Automatic,
            HyperBoostActive = false,
        };
        device.State = device.State with
        {
            CustomPerformance = performance == PerformancePreset.Custom ? CustomPerformanceSettings.Default : null,
        };
        var coordinator = new ControlCoordinator(device);
        ScopedApplyOutcome curve = await coordinator.ApplyFanControlTransitionOutcomeAsync(
            FanControlSettings.FromLegacy(FanMode.Automatic),
            new(FanMode.ManualCurve, 5000, ManualFanCurve.Default), performance,
            device.State.CustomPerformance, default);
        Assert.Equal(ControlResultStatus.Applied, curve.Result.Status);
        Assert.Empty(device.PerformanceWrites);
        Assert.Equal(performance == PerformancePreset.Custom ? CustomPerformanceSettings.Default : null,
            device.State.CustomPerformance);
        Assert.Equal([FanMode.ManualCurve], device.FanControlWrites);
        device.State = device.State with { Fans = FanMode.Automatic };
        ScopedApplyOutcome fixedResult = await coordinator.ApplyFanControlOutcomeAsync(
            new(FanMode.Fixed, 5000, ManualFanCurve.Default), default);
        Assert.Equal(ControlResultStatus.Applied, fixedResult.Result.Status);
        Assert.Equal(performance, device.State.Performance);
    }

    [Theory]
    [InlineData(0x029D)]
    [InlineData(0x029F)]
    public async Task GlobalSourceCurveEntryRejectsRequestedPresetDriftBeforeAnyWrite(int productId)
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = ExperimentalBladePort.CreateCapabilities(
            ExperimentalBladeModels.All.Single(item => item.ProductId == productId), enabled: true);
        device.State = device.State with
        {
            Performance = PerformancePreset.Silent,
            Fans = FanMode.Automatic,
            HyperBoostActive = false,
        };
        ScopedApplyOutcome outcome = await new ControlCoordinator(device).ApplyFanControlTransitionOutcomeAsync(
            FanControlSettings.FromLegacy(FanMode.Automatic),
            new(FanMode.ManualCurve, 5000, ManualFanCurve.Default),
            PerformancePreset.Balanced, null, default);
        Assert.Equal(ControlResultStatus.Blocked, outcome.Result.Status);
        Assert.False(outcome.WriteAttempted);
        Assert.Empty(device.FanControlWrites);
        Assert.Empty(device.PerformanceWrites);
        Assert.Equal(PerformancePreset.Silent, device.State.Performance);
    }

    [Theory]
    [InlineData(0x029D)]
    [InlineData(0x029F)]
    public async Task GlobalSourceCurveMaintenanceRejectsFreshUnexpectedPreset(int productId)
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == productId);
        device.Capabilities = ExperimentalBladePort.CreateCapabilities(model, enabled: true);
        device.State = device.State with
        {
            Performance = PerformancePreset.Silent,
            Fans = FanMode.Fixed,
            HyperBoostActive = false,
        };
        ScopedApplyOutcome outcome = await new ControlCoordinator(device).ApplyFanTargetsOutcomeAsync(
            PerformancePreset.Balanced, 4000, 4000, default);
        Assert.Equal(ControlResultStatus.Blocked, outcome.Result.Status);
        Assert.False(outcome.WriteAttempted);
        Assert.Empty(device.FanControlWrites);
    }

    [Fact]
    public async Task PresetRangedFans_KeepBalancedManualCurveAdmission()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            FanSpeedRange = new FanSpeedRange(2200, 3800, 100),
            FanSpeedRangesByPerformancePreset = Blade18FanRanges(),
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Balanced,
            Fans = FanMode.Automatic,
            HyperBoostActive = false,
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlOutcomeAsync(
            new FanControlSettings(FanMode.ManualCurve, 3800, ManualFanCurve.Default),
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Equal([FanMode.ManualCurve], device.FanControlWrites);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task DirectManualFanEntry_FromPerformanceUsesOnlyRequestedFanWrite(bool rz090528)
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = rz090528
            ? BatteryValidationFactory.CreateWindowsRz090528ProductionBattery().Capabilities
            : device.Capabilities with { SupportsDirectManualFanTransitions = true };
        device.State = device.State with
        {
            Performance = PerformancePreset.Performance,
            Fans = FanMode.Automatic,
            HyperBoostActive = false,
        };
        device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Fans)
            {
                device.State = device.State with { Performance = null };
            }
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyFanControlTransitionOutcomeAsync(
                FanControlSettings.FromLegacy(FanMode.Automatic),
                FanControlSettings.FromLegacy(FanMode.Fixed),
                PerformancePreset.Performance,
                customPerformanceIntent: null,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Equal([FanMode.Fixed], device.FanControlWrites);
        Assert.Empty(device.PerformanceWrites);
        Assert.Null(device.State.Performance);
        Assert.Equal(FanMode.Fixed, device.State.Fans);
    }

    [Theory]
    [InlineData(3700, 5300, FanMode.Fixed, FanMode.ManualCurve)]
    [InlineData(3700, 5300, FanMode.ManualCurve, FanMode.Fixed)]
    [InlineData(2200, 3800, FanMode.Fixed, FanMode.ManualCurve)]
    [InlineData(2200, 3800, FanMode.ManualCurve, FanMode.Fixed)]
    public async Task PresetRangedManualSubtypeTransition_ChangesTargetsWithoutAutomaticOrBalanced(
        int minimum, int maximum, FanMode previous, FanMode requested)
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var range = new FanSpeedRange(minimum, maximum, 100);
        device.Capabilities = device.Capabilities with
        {
            ReportsPerformanceWithManualFans = true,
            SupportsDirectManualFanTransitions = false,
            FanSpeedRange = range,
            FanSpeedRangesByPerformancePreset = new Dictionary<PerformancePreset, FanSpeedRange>
            {
                [PerformancePreset.Balanced] = range,
            },
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Balanced,
            Fans = FanMode.Fixed,
            HyperBoostActive = false,
        };
        var coordinator = new ControlCoordinator(device);
        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlTransitionOutcomeAsync(
            new(previous, maximum, ManualFanCurve.Default),
            new(requested, maximum, ManualFanCurve.Default),
            PerformancePreset.Balanced, null, default);
        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Equal([requested], device.FanControlWrites);
        Assert.Empty(device.PerformanceWrites);
        Assert.Equal(PerformancePreset.Balanced, device.State.Performance);
    }

    [Theory]
    [InlineData(PerformancePreset.Silent, false)]
    [InlineData(PerformancePreset.Balanced, null)]
    public async Task PresetRangedManualSubtypeTransition_UnconfirmedBaselineBlocksWithoutBridge(
        PerformancePreset reported, bool? hyperBoost)
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var range = new FanSpeedRange(3700, 5300, 100);
        device.Capabilities = device.Capabilities with
        {
            ReportsPerformanceWithManualFans = true,
            FanSpeedRange = range,
            FanSpeedRangesByPerformancePreset = new Dictionary<PerformancePreset, FanSpeedRange>
            {
                [PerformancePreset.Balanced] = range,
            },
        };
        device.State = device.State with { Performance = reported, Fans = FanMode.Fixed, HyperBoostActive = hyperBoost };
        var coordinator = new ControlCoordinator(device);
        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlTransitionOutcomeAsync(
            new(FanMode.Fixed, 4500, ManualFanCurve.Default),
            new(FanMode.ManualCurve, 4500, ManualFanCurve.Default),
            PerformancePreset.Balanced, null, default);
        Assert.Equal(ControlResultStatus.Blocked, outcome.Result.Status);
        Assert.Empty(device.FanControlWrites);
        Assert.Empty(device.PerformanceWrites);
    }

    [Fact]
    public async Task PresetRangedManualSubtypeTransition_IndeterminateTargetStopsWithoutBridgeOrReplay()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var range = new FanSpeedRange(3700, 5300, 100);
        device.Capabilities = device.Capabilities with
        {
            ReportsPerformanceWithManualFans = true,
            FanSpeedRange = range,
            FanSpeedRangesByPerformancePreset = new Dictionary<PerformancePreset, FanSpeedRange>
            {
                [PerformancePreset.Balanced] = range,
            },
        };
        device.State = device.State with { Performance = PerformancePreset.Balanced, Fans = FanMode.Fixed, HyperBoostActive = false };
        device.FanFailure = new BladeWriteException(WriteSubmissionState.Indeterminate, "uncertain target");
        var coordinator = new ControlCoordinator(device);
        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlTransitionOutcomeAsync(
            new(FanMode.Fixed, 4500, ManualFanCurve.Default),
            new(FanMode.ManualCurve, 4500, ManualFanCurve.Default),
            PerformancePreset.Balanced, null, default);
        Assert.Equal(ControlResultStatus.Failed, outcome.Result.Status);
        Assert.Equal(WriteSubmissionState.Indeterminate, outcome.WriteSubmissionState);
        Assert.Equal([FanMode.ManualCurve], device.FanControlWrites);
        Assert.Empty(device.PerformanceWrites);
    }

    [Theory]
    [InlineData(3700, 4300, 4500)]
    [InlineData(2200, 3800, 4500)]
    public async Task PresetRangedCurveToFixed_OutOfRangeTargetRejectsWithoutAutomaticOrBalanced(
        int minimum, int maximum, int requestedRpm)
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var confirmedRange = new FanSpeedRange(minimum, maximum, 100);
        device.Capabilities = device.Capabilities with
        {
            ReportsPerformanceWithManualFans = true,
            SupportsDirectManualFanTransitions = false,
            FanSpeedRange = confirmedRange,
            FanSpeedRangesByPerformancePreset = new Dictionary<PerformancePreset, FanSpeedRange>
            {
                [PerformancePreset.Balanced] = confirmedRange,
            },
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Balanced,
            Fans = FanMode.Fixed,
            HyperBoostActive = false,
        };
        var coordinator = new ControlCoordinator(device);
        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlTransitionOutcomeAsync(
            new(FanMode.ManualCurve, maximum, ManualFanCurve.Default),
            new(FanMode.Fixed, requestedRpm, ManualFanCurve.Default),
            PerformancePreset.Balanced, null, default);
        Assert.Equal(ControlResultStatus.Blocked, outcome.Result.Status);
        Assert.False(outcome.WriteAttempted);
        Assert.Empty(device.FanControlWrites);
        Assert.Empty(device.PerformanceWrites);
        Assert.Equal(FanMode.Fixed, device.State.Fans);
        Assert.Equal(PerformancePreset.Balanced, device.State.Performance);
    }

    [Fact]
    public async Task DirectManualSubtypeTransition_DoesNotWriteAutomaticOrBalanced()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Fixed,
            HyperBoostActive = false,
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyFanControlTransitionOutcomeAsync(
                FanControlSettings.FromLegacy(FanMode.Fixed),
                FanControlSettings.FromLegacy(FanMode.ManualCurve),
                PerformancePreset.Performance,
                customPerformanceIntent: null,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Equal([FanMode.ManualCurve], device.FanControlWrites);
        Assert.Empty(device.PerformanceWrites);
    }

    [Fact]
    public async Task DirectManualTransition_UnavailableRecipeCapabilitiesDoNotSelectLegacyBridge()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.CapabilityReads.Enqueue(DeviceCapabilities.Unavailable());
        device.CapabilityReads.Enqueue(device.Capabilities);
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Fixed,
            HyperBoostActive = false,
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyFanControlTransitionOutcomeAsync(
                FanControlSettings.FromLegacy(FanMode.Fixed),
                FanControlSettings.FromLegacy(FanMode.ManualCurve),
                PerformancePreset.Performance,
                customPerformanceIntent: null,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Blocked, outcome.Result.Status);
        Assert.False(outcome.WriteAttempted);
        Assert.Equal(["Capabilities"], device.Calls);
        Assert.Empty(device.FanControlWrites);
        Assert.Empty(device.PerformanceWrites);
    }

    [Fact]
    public async Task DirectManualSubtypeTransition_UnknownHyperBoostBlocksWithoutWrite()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Fixed,
            HyperBoostActive = null,
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlOutcomeAsync(
            FanControlSettings.FromLegacy(FanMode.ManualCurve),
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Blocked, outcome.Result.Status);
        Assert.Contains("refreshed", outcome.Result.Message, StringComparison.OrdinalIgnoreCase);
        Assert.Contains("HyperBoost off", outcome.Result.Message, StringComparison.Ordinal);
        Assert.False(outcome.WriteAttempted);
        Assert.Empty(device.FanControlWrites);
        Assert.Empty(device.PerformanceWrites);
    }

    [Fact]
    public async Task ManualFanSubtypeTransition_BridgesThroughAutomatic()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Maximum,
        };
        device.AfterSetter = subsystem =>
        {
            if (subsystem != DeviceSubsystem.Fans)
            {
                return;
            }

            device.State = device.State.Fans == FanMode.Automatic
                ? device.State with { Performance = PerformancePreset.Balanced }
                : device.State with
                {
                    Performance = null,
                    Fans = FanMode.Maximum,
                };
        };
        var coordinator = new ControlCoordinator(device);
        var previous = new FanControlSettings(FanMode.Fixed, 2800, ManualFanCurve.Default);
        var requested = new FanControlSettings(
            FanMode.ManualCurve,
            2800,
            ManualFanCurve.Default);

        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlTransitionOutcomeAsync(
            previous,
            requested,
            PerformancePreset.Balanced,
            customPerformanceIntent: null,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Equal([FanMode.Automatic, FanMode.ManualCurve], device.FanControlWrites);
    }

    [Fact]
    public async Task SameManualFanSubtypeUpdate_DoesNotBridgeThroughAutomatic()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Maximum,
        };
        var coordinator = new ControlCoordinator(device);
        var previous = new FanControlSettings(FanMode.Fixed, 2800, ManualFanCurve.Default);
        var requested = new FanControlSettings(
            FanMode.Fixed,
            3200,
            ManualFanCurve.Default);

        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlTransitionOutcomeAsync(
            previous,
            requested,
            PerformancePreset.Balanced,
            customPerformanceIntent: null,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Equal([FanMode.Fixed], device.FanControlWrites);
    }

    [Fact]
    public async Task ManualSubtypeTransition_BalancedRejectionRetainsAutomaticWriteEvidence()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Fixed,
        };
        device.PerformanceFailure = new BladeWriteException(
            WriteSubmissionState.KnownNotApplied,
            "firmware rejected performance mode");
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlTransitionOutcomeAsync(
            FanControlSettings.FromLegacy(FanMode.Fixed),
            FanControlSettings.FromLegacy(FanMode.ManualCurve),
            PerformancePreset.Performance,
            customPerformanceIntent: null,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, outcome.Result.Status);
        Assert.True(outcome.WriteAttempted);
        Assert.Equal([FanMode.Automatic], device.FanControlWrites);
        Assert.Equal([PerformancePreset.Balanced], device.PerformanceWrites);
        Assert.Equal(FanMode.Automatic, device.State.Fans);
    }

    [Fact]
    public async Task ManualFanEntry_FromPerformanceBridgesThroughBalancedAutomatic()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with
        {
            Performance = PerformancePreset.Performance,
            Fans = FanMode.Automatic,
        };
        device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Fans)
            {
                device.State = device.State with { Performance = null };
            }
        };
        var coordinator = new ControlCoordinator(device);
        var requested = new FanControlSettings(
            FanMode.Fixed,
            3200,
            ManualFanCurve.Default);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyFanControlTransitionOutcomeAsync(
                FanControlSettings.FromLegacy(FanMode.Automatic),
                requested,
                PerformancePreset.Performance,
                customPerformanceIntent: null,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Equal([PerformancePreset.Balanced], device.PerformanceWrites);
        Assert.Equal([FanMode.Fixed], device.FanControlWrites);
        Assert.True(
            device.Calls.IndexOf("SetPerformance") < device.Calls.IndexOf("SetFans"));
        Assert.Null(device.State.Performance);
        Assert.Equal(FanMode.Fixed, device.State.Fans);
    }

    [Fact]
    public async Task AutomaticFanEntry_FromManualRestoresSavedPerformanceIntent()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Maximum,
        };
        device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Fans
                && device.State.Fans == FanMode.Automatic)
            {
                device.State = device.State with
                {
                    Performance = PerformancePreset.Balanced,
                };
            }
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyFanControlTransitionOutcomeAsync(
                FanControlSettings.FromLegacy(FanMode.Fixed),
                FanControlSettings.FromLegacy(FanMode.Automatic),
                PerformancePreset.Performance,
                customPerformanceIntent: null,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Equal([FanMode.Automatic], device.FanControlWrites);
        Assert.Equal([PerformancePreset.Performance], device.PerformanceWrites);
        Assert.True(
            device.Calls.IndexOf("SetFans") < device.Calls.IndexOf("SetPerformance"));
        Assert.Equal(PerformancePreset.Performance, device.State.Performance);
        Assert.Equal(FanMode.Automatic, device.State.Fans);
    }

    [Fact]
    public async Task DirectAutomaticFanEntry_UsesSelectedPerformancePairOnly()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Fixed,
            HyperBoostActive = false,
        };
        device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Performance)
            {
                device.State = device.State with { Fans = FanMode.Automatic };
            }
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyFanControlTransitionOutcomeAsync(
                FanControlSettings.FromLegacy(FanMode.Fixed),
                FanControlSettings.FromLegacy(FanMode.Automatic),
                PerformancePreset.Performance,
                customPerformanceIntent: null,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Empty(device.FanControlWrites);
        Assert.Equal([PerformancePreset.Performance], device.PerformanceWrites);
        Assert.Contains(DeviceSubsystem.Performance, outcome.ConfirmedCoupledWrites!);
        Assert.Equal(PerformancePreset.Performance, device.State.Performance);
        Assert.Equal(FanMode.Automatic, device.State.Fans);
    }

    [Fact]
    public async Task DirectAutomaticFanEntry_ZeroWriteDoesNotConfirmCoupledPerformance()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Performance,
            Fans = FanMode.Automatic,
            HyperBoostActive = false,
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyFanControlTransitionOutcomeAsync(
                FanControlSettings.FromLegacy(FanMode.Fixed),
                FanControlSettings.FromLegacy(FanMode.Automatic),
                PerformancePreset.Performance,
                customPerformanceIntent: null,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Unchanged, outcome.Result.Status);
        Assert.False(outcome.WriteAttempted);
        Assert.Empty(device.FanControlWrites);
        Assert.Empty(device.PerformanceWrites);
        Assert.Empty(outcome.ConfirmedCoupledWrites!);
    }

    [Fact]
    public async Task DirectPerformanceTransition_UnknownFansCannotConfirmCombinedState()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Performance,
            Fans = null,
            HyperBoostActive = false,
        };
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyPerformancePreservingGpuClockManagementOutcomeAsync(
                PerformancePreset.Performance,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Blocked, outcome.Result.Status);
        Assert.False(outcome.ReadbackMatched);
        Assert.False(outcome.WriteAttempted);
        Assert.Empty(device.PerformanceWrites);
    }

    [Fact]
    public async Task DirectManualFanEntry_IndeterminateFailureDoesNotWriteDefaultsOrReplay()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Performance,
            Fans = FanMode.Automatic,
            HyperBoostActive = false,
        };
        device.FanFailure = new BladeWriteException(
            WriteSubmissionState.Indeterminate,
            "fan acknowledgement was lost");
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyFanControlTransitionOutcomeAsync(
                FanControlSettings.FromLegacy(FanMode.Automatic),
                FanControlSettings.FromLegacy(FanMode.Fixed),
                PerformancePreset.Performance,
                customPerformanceIntent: null,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, outcome.Result.Status);
        Assert.True(outcome.WriteAttempted);
        Assert.Equal([FanMode.Fixed], device.FanControlWrites);
        Assert.Empty(device.PerformanceWrites);
    }

    [Fact]
    public async Task DirectManualFanEntry_CancellationReportsOnlyRequestedFanWrite()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Performance,
            Fans = FanMode.Automatic,
            HyperBoostActive = false,
        };
        using var cancellation = new CancellationTokenSource();
        device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Fans)
            {
                cancellation.Cancel();
            }
        };
        var coordinator = new ControlCoordinator(device);

        IntentionalWriteCanceledException exception = await Assert.ThrowsAsync<
            IntentionalWriteCanceledException>(
            () => coordinator.ApplyFanControlTransitionOutcomeAsync(
                FanControlSettings.FromLegacy(FanMode.Automatic),
                FanControlSettings.FromLegacy(FanMode.Fixed),
                PerformancePreset.Performance,
                customPerformanceIntent: null,
                cancellation.Token));

        Assert.Equal([DeviceSubsystem.Fans], exception.WriteAttempted);
        Assert.Equal([FanMode.Fixed], device.FanControlWrites);
        Assert.Empty(device.PerformanceWrites);
    }

    [Fact]
    public async Task ManualFanEntry_KnownNotAppliedRestoresPerformanceWithoutFanRetry()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with
        {
            Performance = PerformancePreset.Performance,
            Fans = FanMode.Automatic,
        };
        device.FanFailure = new BladeWriteException(
            WriteSubmissionState.KnownNotApplied,
            "firmware rejected fan mode");
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyFanControlTransitionOutcomeAsync(
                FanControlSettings.FromLegacy(FanMode.Automatic),
                FanControlSettings.FromLegacy(FanMode.Fixed),
                PerformancePreset.Performance,
                customPerformanceIntent: null,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, outcome.Result.Status);
        Assert.Contains("restored", outcome.Result.Message, StringComparison.OrdinalIgnoreCase);
        Assert.Equal(
            [PerformancePreset.Balanced, PerformancePreset.Performance],
            device.PerformanceWrites);
        Assert.Equal(1, device.FanSetCalls);
        Assert.Equal(PerformancePreset.Performance, device.State.Performance);
        Assert.Equal(FanMode.Automatic, device.State.Fans);
    }

    [Fact]
    public async Task ManualFanEntry_IndeterminateWriteDoesNotRestoreOrRetry()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with
        {
            Performance = PerformancePreset.Performance,
            Fans = FanMode.Automatic,
        };
        device.FanFailure = new BladeWriteException(
            WriteSubmissionState.Indeterminate,
            "fan acknowledgement was lost");
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyFanControlTransitionOutcomeAsync(
                FanControlSettings.FromLegacy(FanMode.Automatic),
                FanControlSettings.FromLegacy(FanMode.Fixed),
                PerformancePreset.Performance,
                customPerformanceIntent: null,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, outcome.Result.Status);
        Assert.True(outcome.WriteAttempted);
        Assert.Equal([PerformancePreset.Balanced], device.PerformanceWrites);
        Assert.Equal(1, device.FanSetCalls);
        Assert.Equal(PerformancePreset.Balanced, device.State.Performance);
        Assert.Equal(FanMode.Automatic, device.State.Fans);
    }

    [Fact]
    public async Task ManualFanEntry_CanceledAfterBalancedWriteReportsPerformanceAttempt()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with
        {
            Performance = PerformancePreset.Performance,
            Fans = FanMode.Automatic,
        };
        using var cancellation = new CancellationTokenSource();
        device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Performance)
            {
                cancellation.Cancel();
            }
        };
        var coordinator = new ControlCoordinator(device);

        IntentionalWriteCanceledException exception = await Assert.ThrowsAsync<
            IntentionalWriteCanceledException>(
            () => coordinator.ApplyFanControlTransitionOutcomeAsync(
                FanControlSettings.FromLegacy(FanMode.Automatic),
                FanControlSettings.FromLegacy(FanMode.Fixed),
                PerformancePreset.Performance,
                customPerformanceIntent: null,
                cancellation.Token));

        Assert.Equal([DeviceSubsystem.Performance], exception.WriteAttempted);
        Assert.Equal([PerformancePreset.Balanced], device.PerformanceWrites);
        Assert.Equal(0, device.FanSetCalls);
    }

    [Fact]
    public async Task ScopedKnownNotApplied_IsRejectedWithoutAttemptedOrIndeterminateState()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.PerformanceFailure = new BladeWriteException(
            WriteSubmissionState.KnownNotApplied,
            "firmware rejected setter");
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyPerformancePreservingGpuClockManagementOutcomeAsync(
            PerformancePreset.Balanced,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, outcome.Result.Status);
        Assert.Contains("not applied", outcome.Result.Message, StringComparison.OrdinalIgnoreCase);
        Assert.False(outcome.WriteAttempted);
        Assert.False(outcome.DeviceAccessFailed);
        Assert.Same(device.State, outcome.Readback);
        Assert.DoesNotContain("indeterminate", outcome.Result.Message, StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public async Task ScopedCapabilityRefusal_IsBlockedWithoutAttemptingReadback()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.PerformanceFailure =
            new CapabilityUnavailableException("performance capability changed");
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyPerformancePreservingGpuClockManagementOutcomeAsync(
            PerformancePreset.Balanced,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Blocked, outcome.Result.Status);
        Assert.Contains("unavailable", outcome.Result.Message, StringComparison.OrdinalIgnoreCase);
        Assert.False(outcome.WriteAttempted);
        Assert.False(outcome.DeviceAccessFailed);
        Assert.Same(device.State, outcome.Readback);
        Assert.Equal(["Capabilities", "State", "SetPerformance"], device.Calls);
    }

    [Fact]
    public async Task ScopedApply_InvalidLighting_IsBlockedBeforeDeviceAccess()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var coordinator = new ControlCoordinator(device);

        ControlResult result = await coordinator.ApplyLightingAsync(
            new LightingSettings(LightingEffect.Spectrum, new RgbColor(1, 2, 3), 20),
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Blocked, result.Status);
        Assert.Empty(device.Calls);
    }

    [Fact]
    public async Task ScopedApply_MismatchedReadbackFailsWithoutRetry()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.AutoConfirmWrites = false;
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyPerformancePreservingGpuClockManagementOutcomeAsync(
            PerformancePreset.Balanced,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, outcome.Result.Status);
        Assert.Contains("indeterminate", outcome.Result.Message, StringComparison.OrdinalIgnoreCase);
        Assert.Same(device.State, outcome.Readback);
        Assert.False(outcome.ReadbackMatched);
        Assert.False(outcome.ConfirmationUnavailable);
        Assert.Equal(["Capabilities", "State", "SetPerformance", "State"], device.Calls);
        Assert.Equal(1, device.PerformanceSetCalls);
    }

    [Fact]
    public async Task ScopedApply_PostWriteReadbackFailureConfirmsTargetWithoutRetry()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.ReadStateFailureOnCall = 2;
        var coordinator = new ControlCoordinator(
            device,
            device.ReadStateAsync,
            resolveIndeterminatePerformanceWrites: true);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyPerformancePreservingGpuClockManagementOutcomeAsync(
                PerformancePreset.Balanced,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Contains(
            "fresh readback",
            outcome.Result.Message,
            StringComparison.OrdinalIgnoreCase);
        Assert.True(outcome.ReadbackMatched);
        Assert.False(outcome.ConfirmationUnavailable);
        Assert.Equal(WriteSubmissionState.Indeterminate, outcome.WriteSubmissionState);
        Assert.Equal(
            ["Capabilities", "State", "SetPerformance", "State", "State"],
            device.Calls);
        Assert.Equal(1, device.PerformanceSetCalls);
    }

    [Fact]
    public async Task ScopedApply_PostWriteReadbackFailureConfirmsPriorWithoutRetry()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.AutoConfirmWrites = false;
        device.ReadStateFailureOnCall = 2;
        var coordinator = new ControlCoordinator(
            device,
            device.ReadStateAsync,
            resolveIndeterminatePerformanceWrites: true);

        ScopedApplyOutcome outcome = await coordinator
            .ApplyPerformancePreservingGpuClockManagementOutcomeAsync(
                PerformancePreset.Balanced,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, outcome.Result.Status);
        Assert.Contains(
            "prior performance state remained active",
            outcome.Result.Message,
            StringComparison.OrdinalIgnoreCase);
        Assert.False(outcome.WriteAttempted);
        Assert.False(outcome.ConfirmationUnavailable);
        Assert.Equal(WriteSubmissionState.Indeterminate, outcome.WriteSubmissionState);
        Assert.Equal(
            ["Capabilities", "State", "SetPerformance", "State", "State"],
            device.Calls);
        Assert.Equal(1, device.PerformanceSetCalls);
    }

    [Fact]
    public async Task ScopedApply_PostWriteAndFreshReadFailuresRemainIndeterminate()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.ReadStateFailureCalls.UnionWith([2, 3]);
        var coordinator = new ControlCoordinator(
            device,
            device.ReadStateAsync,
            resolveIndeterminatePerformanceWrites: true);

        ConfirmedDeviceState before = device.State;
        ScopedApplyOutcome outcome = await coordinator
            .ApplyPerformancePreservingGpuClockManagementOutcomeAsync(
                PerformancePreset.Balanced,
                CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, outcome.Result.Status);
        Assert.Contains(
            "indeterminate",
            outcome.Result.Message,
            StringComparison.OrdinalIgnoreCase);
        Assert.True(outcome.WriteAttempted);
        Assert.True(outcome.ConfirmationUnavailable);
        Assert.Same(before, outcome.PreWriteState);
        Assert.Null(outcome.Readback);
        Assert.Equal(WriteSubmissionState.Indeterminate, outcome.WriteSubmissionState);
        Assert.Equal(
            ["Capabilities", "State", "SetPerformance", "State", "State"],
            device.Calls);
        Assert.Equal(1, device.PerformanceSetCalls);
    }

    [Fact]
    public async Task ScopedApply_CancellationBeforeSetterPropagatesWithoutWrite()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        using var cancellation = new CancellationTokenSource();
        device.AfterReadState = call =>
        {
            if (call == 1)
            {
                cancellation.Cancel();
            }
        };
        var coordinator = new ControlCoordinator(device);

        await Assert.ThrowsAnyAsync<OperationCanceledException>(
            () => coordinator.ApplyPerformanceAsync(
                PerformancePreset.Balanced,
                cancellation.Token));

        Assert.Equal(["Capabilities", "State"], device.Calls);
        Assert.Equal(0, device.TotalSetterCalls);
    }

    [Fact]
    public async Task ScopedApply_CancellationAfterSetterPropagatesWithoutReadbackOrRetry()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        using var cancellation = new CancellationTokenSource();
        device.AfterSetter = _ => cancellation.Cancel();
        var coordinator = new ControlCoordinator(device);

        await Assert.ThrowsAnyAsync<OperationCanceledException>(
            () => coordinator.ApplyPerformanceAsync(
                PerformancePreset.Balanced,
                cancellation.Token));

        Assert.Equal(["Capabilities", "State", "SetPerformance"], device.Calls);
        Assert.Equal(1, device.PerformanceSetCalls);
    }

    [Fact]
    public async Task AutomaticBatteryApply_NeverPlansTemporaryFullChargeEnable()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with { SupportsTemporaryFullCharge = true };
        var coordinator = new ControlCoordinator(device);
        var temporary = new DesiredBatteryState(
            BatteryPolicy.Create(80),
            protectionEnabled: true,
            temporaryFullCharge: true);

        ScopedApplyOutcome outcome = await coordinator.ApplyBatteryOutcomeAsync(
            temporary,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Unchanged, outcome.Result.Status);
        Assert.Equal(0, device.BatterySetCalls);
    }

    [Fact]
    public async Task ApplyDesiredState_UsesOneInitialAndOneFinalAggregateRead()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var coordinator = new ControlCoordinator(device);

        SubsystemApplyResults results = await coordinator.ApplyDesiredStateAsync(
            CreateDesiredState(),
            CancellationToken.None);

        Assert.All(
            [results.Performance, results.Fans, results.Battery, results.Lighting],
            result => Assert.Equal(ControlResultStatus.Applied, result.Status));
        Assert.Equal(
            [
                "Capabilities",
                "State",
                "SetPerformance",
                "SetFans",
                "SetChargeLimit",
                "SetLighting",
                "State",
            ],
            device.Calls);
        Assert.Equal(4, device.TotalSetterCalls);
    }

    [Theory]
    [InlineData(PerformancePreset.BatterySaver)]
    [InlineData(PerformancePreset.BatteryBalanced)]
    public async Task ApplyDesiredState_AcceptsBatteryThermalPairOnlyWithExplicitCapability(
        PerformancePreset performance)
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with
        {
            Performance = PerformancePreset.Balanced,
            Fans = FanMode.Automatic,
        };
        device.Capabilities = device.Capabilities with
        {
            PerformancePresets = new HashSet<PerformancePreset> { performance },
            FanModes = new HashSet<FanMode> { FanMode.Automatic },
        };
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(
            device.State,
            performance,
            FanMode.Automatic);

        SubsystemApplyResults results = await coordinator.ApplyDesiredStateAsync(
            desired,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, results.Performance.Status);
        Assert.Equal(ControlResultStatus.Unchanged, results.Fans.Status);
        Assert.Equal(1, device.PerformanceSetCalls);
        Assert.Equal(0, device.FanSetCalls);
    }

    [Fact]
    public async Task ApplyDesiredState_MaximumToAutomatic_WritesFansBeforePerformance()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Maximum,
        };
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(
            device.State,
            PerformancePreset.Silent,
            FanMode.Automatic);

        SubsystemApplyResults results = await coordinator.ApplyDesiredStateAsync(
            desired,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, results.Fans.Status);
        Assert.Equal(ControlResultStatus.Applied, results.Performance.Status);
        Assert.True(device.Calls.IndexOf("SetFans") < device.Calls.IndexOf("SetPerformance"));
    }

    [Fact]
    public async Task ApplyDesiredState_AutomaticToMaximum_WritesPerformanceBeforeFans()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(
            device.State,
            PerformancePreset.Balanced,
            FanMode.Maximum);

        SubsystemApplyResults results = await coordinator.ApplyDesiredStateAsync(
            desired,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, results.Performance.Status);
        Assert.Equal(ControlResultStatus.Applied, results.Fans.Status);
        Assert.True(device.Calls.IndexOf("SetPerformance") < device.Calls.IndexOf("SetFans"));
    }

    [Fact]
    public async Task ApplyDesiredState_AutomaticToMaximum_RejectedPerformanceBlocksFans()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.PerformanceFailure = new BladeWriteException(
            WriteSubmissionState.KnownNotApplied,
            "performance setter rejected");
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(
            device.State,
            PerformancePreset.Balanced,
            FanMode.Maximum);

        SubsystemApplyResults results = await coordinator.ApplyDesiredStateAsync(
            desired,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, results.Performance.Status);
        Assert.Equal(ControlResultStatus.Blocked, results.Fans.Status);
        Assert.Equal(1, device.PerformanceSetCalls);
        Assert.Equal(0, device.FanSetCalls);
    }

    [Fact]
    public async Task ApplyDesiredState_MaximumToAutomatic_RejectedFansBlockPerformance()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Maximum,
        };
        device.FanFailure = new BladeWriteException(
            WriteSubmissionState.KnownNotApplied,
            "fan setter rejected");
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(
            device.State,
            PerformancePreset.Silent,
            FanMode.Automatic);

        SubsystemApplyResults results = await coordinator.ApplyDesiredStateAsync(
            desired,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, results.Fans.Status);
        Assert.Equal(ControlResultStatus.Blocked, results.Performance.Status);
        Assert.Equal(1, device.FanSetCalls);
        Assert.Equal(0, device.PerformanceSetCalls);
    }

    [Fact]
    public async Task ApplyDesiredState_FinalMismatchFailsOnlyMismatchedAttempt()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.SuppressConfirmationFor = DeviceSubsystem.Fans;
        var coordinator = new ControlCoordinator(device);

        SubsystemApplyResults results = await coordinator.ApplyDesiredStateAsync(
            CreateDesiredState(),
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, results.Performance.Status);
        Assert.Equal(ControlResultStatus.Failed, results.Fans.Status);
        Assert.Equal(ControlResultStatus.Applied, results.Battery.Status);
        Assert.Equal(ControlResultStatus.Applied, results.Lighting.Status);
        Assert.Equal(1, device.FanSetCalls);
        Assert.Equal(2, device.StateReadCalls);
    }

    [Fact]
    public async Task ApplyDesiredState_ManualFansKeepPerformanceAsLatentIntent()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.State = device.State with { Fans = FanMode.Maximum };
        var coordinator = new ControlCoordinator(device);

        SubsystemApplyResults results = await coordinator.ApplyDesiredStateAsync(
            CreateDesiredState(),
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Unchanged, results.Performance.Status);
        Assert.Equal(ControlResultStatus.Unchanged, results.Fans.Status);
        Assert.Equal(0, device.PerformanceSetCalls);
        Assert.Equal(0, device.FanSetCalls);
        Assert.Equal(FanMode.Maximum, device.State.Fans);
        Assert.Equal(2, device.StateReadCalls);
    }

    [Fact]
    public async Task ApplyDesiredState_ManualFansBridgeAutomaticPerformanceThroughBalanced()
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.State = device.State with
        {
            Performance = PerformancePreset.Performance,
            Fans = FanMode.Automatic,
        };
        device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Fans)
            {
                device.State = device.State with { Performance = null };
            }
        };
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(
            device.State,
            PerformancePreset.Balanced,
            FanMode.Maximum);

        SubsystemApplyResults results = await coordinator.ApplyDesiredStateAsync(
            desired,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, results.Performance.Status);
        Assert.Equal(ControlResultStatus.Applied, results.Fans.Status);
        Assert.Equal([PerformancePreset.Balanced], device.PerformanceWrites);
        Assert.Equal([FanMode.Maximum], device.FanControlWrites);
        Assert.True(
            device.Calls.IndexOf("SetPerformance") < device.Calls.IndexOf("SetFans"));
        Assert.Null(device.State.Performance);
        Assert.Equal(FanMode.Maximum, device.State.Fans);
    }

    [Fact]
    public async Task ApplyDesiredState_DirectManualEntryPreservesLatentPerformanceIntent()
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Performance,
            Fans = FanMode.Automatic,
            HyperBoostActive = false,
        };
        device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Fans)
            {
                device.State = device.State with { Performance = null };
            }
        };
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(
            device.State,
            PerformancePreset.Performance,
            FanMode.Maximum);

        FullTransitionApplyOutcome outcome = await coordinator
            .ApplyDesiredStateOutcomeAsync(desired, CancellationToken.None);

        Assert.Equal(ControlResultStatus.Unchanged, outcome.Results.Performance.Status);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Fans.Status);
        Assert.Empty(device.PerformanceWrites);
        Assert.Equal([FanMode.Maximum], device.FanControlWrites);
        Assert.DoesNotContain(DeviceSubsystem.Performance, outcome.ReadbackMatched);
        Assert.Contains(DeviceSubsystem.Fans, outcome.ReadbackMatched);
        Assert.Null(device.State.Performance);
        Assert.Equal(FanMode.Maximum, device.State.Fans);
    }

    [Fact]
    public async Task ScopedCustom_ReportedManualPerformanceConfirmsWithoutAutomaticWrite()
    {
        RecordingBladeDevice device = CreateReportedManualPerformanceDevice();
        var coordinator = new ControlCoordinator(device);
        ScopedApplyOutcome outcome = await coordinator.ApplyPerformanceOutcomeAsync(
            PerformancePreset.Custom, CustomPerformanceSettings.Default, null, CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.True(outcome.ReadbackMatched);
        Assert.Equal(CustomPerformanceSettings.Default, device.State.CustomPerformance);
        Assert.Equal(FanMode.Fixed, device.State.Fans);
        Assert.Empty(device.FanControlWrites);
    }

    [Theory]
    [InlineData(PerformancePreset.Balanced)]
    [InlineData(PerformancePreset.Silent)]
    [InlineData(PerformancePreset.Performance)]
    public async Task ScopedPreset_ReportedManualPerformanceConfirmsWithoutAutomaticWrite(PerformancePreset preset)
    {
        RecordingBladeDevice device = CreateReportedManualPerformanceDevice();
        var coordinator = new ControlCoordinator(device);
        ScopedApplyOutcome outcome = await coordinator.ApplyPerformanceOutcomeAsync(preset, null, null, CancellationToken.None);
        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.True(outcome.ReadbackMatched);
        Assert.Equal(preset, device.State.Performance);
        Assert.Equal(FanMode.Fixed, device.State.Fans);
        Assert.Empty(device.FanControlWrites);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ApplyDesiredState_ReportedManualPerformanceAppliesAndConfirmsRealCustomLevels(bool exitManual)
    {
        RecordingBladeDevice device = CreateReportedManualPerformanceDevice();
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(device.State,
            PerformancePreset.Custom, exitManual ? FanMode.Automatic : FanMode.Fixed) with
        {
            CustomPerformance = CustomPerformanceSettings.Default,
        };
        FullTransitionApplyOutcome outcome = await coordinator.ApplyDesiredStateOutcomeAsync(desired, CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Performance.Status);
        Assert.Contains(DeviceSubsystem.Performance, outcome.ReadbackMatched);
        Assert.Equal(CustomPerformanceSettings.Default, device.State.CustomPerformance);
        Assert.Equal(desired.Fans.Value, device.State.Fans);
        Assert.Equal(exitManual ? new[] { FanMode.Automatic } : Array.Empty<FanMode>(), device.FanControlWrites);
        if (exitManual)
        {
            Assert.True(device.Calls.IndexOf("SetFans") < device.Calls.IndexOf("SetPerformance"));
        }
    }

    [Fact]
    public async Task FanExit_ReportedManualPerformanceUsesOnlyFanSetter()
    {
        RecordingBladeDevice device = CreateReportedManualPerformanceDevice();
        CustomPerformanceSettings baseline = device.State.CustomPerformance!;
        var coordinator = new ControlCoordinator(device);
        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlTransitionOutcomeAsync(
            FanControlSettings.FromLegacy(FanMode.Fixed), FanControlSettings.Default,
            PerformancePreset.Custom, baseline, CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.Empty(device.PerformanceWrites);
        Assert.Equal(new[] { FanMode.Automatic }, device.FanControlWrites);
        Assert.Equal(baseline, device.State.CustomPerformance);
    }

    // Maximum Fans is a separate Custom firmware flag (029F, 029D, 02A0, 02B6,
    // 02B7, 02B8: every profile with SupportsMaximumFans). The
    // matcher compares Cpu/Gpu individually so the legacy GpuClockOffsets field
    // cannot cause false mismatches; it must still compare the confirmed flag.
    private static RecordingBladeDevice CreateMaximumFansCustomDevice(
        CustomPerformanceSettings confirmed,
        bool supportsMaximumFans = true)
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
            ReportsPerformanceWithManualFans = true,
            PerformancePresets = new HashSet<PerformancePreset>
            {
                PerformancePreset.Balanced, PerformancePreset.Silent, PerformancePreset.Custom,
            },
            CustomPerformance = new CustomPerformanceCapabilities(
                new HashSet<CustomPerformanceCombination> { new(confirmed.Cpu, confirmed.Gpu) })
            {
                SupportsMaximumFans = supportsMaximumFans,
            },
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Custom,
            CustomPerformance = confirmed,
            Fans = FanMode.Automatic,
            HyperBoostActive = false,
        };
        return device;
    }

    [Theory]
    [InlineData(false, true)]
    [InlineData(true, false)]
    public async Task ScopedCustom_MaximumFansOnlyDeltaReachesDevice(bool confirmedFlag, bool requestedFlag)
    {
        var levels = new CustomPerformanceSettings(CustomPerformanceLevel.Low, CustomPerformanceLevel.Low);
        RecordingBladeDevice device = CreateMaximumFansCustomDevice(levels with { MaximumFans = confirmedFlag });
        var coordinator = new ControlCoordinator(device);
        CustomPerformanceSettings requested = levels with { MaximumFans = requestedFlag };

        ScopedApplyOutcome outcome = await coordinator.ApplyPerformanceOutcomeAsync(
            PerformancePreset.Custom, requested, null, CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Result.Status);
        Assert.True(outcome.WriteAttempted);
        Assert.Equal(requested, device.State.CustomPerformance);
    }

    [Theory]
    [InlineData(false, true)]
    [InlineData(true, false)]
    public async Task FullTransition_MaximumFansOnlyDeltaReachesDevice(bool confirmedFlag, bool requestedFlag)
    {
        var levels = new CustomPerformanceSettings(CustomPerformanceLevel.Low, CustomPerformanceLevel.Low);
        RecordingBladeDevice device = CreateMaximumFansCustomDevice(levels with { MaximumFans = confirmedFlag });
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(device.State,
            PerformancePreset.Custom, FanMode.Automatic) with
        {
            CustomPerformance = levels with { MaximumFans = requestedFlag },
        };

        FullTransitionApplyOutcome outcome = await coordinator.ApplyDesiredStateOutcomeAsync(desired, CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Performance.Status);
        Assert.Contains(DeviceSubsystem.Performance, outcome.ReadbackMatched);
        Assert.Single(device.PerformanceWrites);
        Assert.Equal(requestedFlag, device.State.CustomPerformance!.MaximumFans);
    }

    [Fact]
    public async Task ScopedCustom_MatchingMaximumFansStaysUnchanged()
    {
        var confirmed = new CustomPerformanceSettings(CustomPerformanceLevel.Low, CustomPerformanceLevel.Low)
        {
            MaximumFans = true,
        };
        RecordingBladeDevice device = CreateMaximumFansCustomDevice(confirmed);
        var coordinator = new ControlCoordinator(device);

        ScopedApplyOutcome outcome = await coordinator.ApplyPerformanceOutcomeAsync(
            PerformancePreset.Custom, confirmed, null, CancellationToken.None);

        Assert.Equal(ControlResultStatus.Unchanged, outcome.Result.Status);
        Assert.Empty(device.PerformanceWrites);
    }

    private static RecordingBladeDevice CreateReportedManualPerformanceDevice()
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
            ReportsPerformanceWithManualFans = true,
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Custom,
            CustomPerformance = new(CustomPerformanceLevel.Low, CustomPerformanceLevel.Low),
            Fans = FanMode.Fixed,
            HyperBoostActive = false,
        };
        return device;
    }

    [Theory]
    [InlineData(PerformancePreset.BatterySaver)]
    [InlineData(PerformancePreset.BatteryBalanced)]
    public async Task ApplyDesiredState_DirectManualEntryFromKnownBatteryAutomaticUsesFanWriteOnly(
        PerformancePreset batteryPreset)
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.State = device.State with
        {
            Performance = batteryPreset,
            Fans = FanMode.Automatic,
            HyperBoostActive = false,
        };
        device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Fans)
            {
                device.State = device.State with { Performance = null };
            }
        };
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(
            device.State,
            PerformancePreset.Performance,
            FanMode.Fixed);

        FullTransitionApplyOutcome outcome = await coordinator
            .ApplyDesiredStateOutcomeAsync(desired, CancellationToken.None);

        Assert.Equal(ControlResultStatus.Unchanged, outcome.Results.Performance.Status);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Fans.Status);
        Assert.Empty(device.PerformanceWrites);
        Assert.Equal([FanMode.Fixed], device.FanControlWrites);
        Assert.DoesNotContain(DeviceSubsystem.Performance, outcome.ReadbackMatched);
        Assert.Contains(DeviceSubsystem.Fans, outcome.ReadbackMatched);
        Assert.Null(device.State.Performance);
        Assert.Equal(FanMode.Fixed, device.State.Fans);
    }

    [Theory]
    [InlineData(PerformancePreset.BatterySaver)]
    [InlineData(PerformancePreset.BatteryBalanced)]
    public async Task ApplyDesiredState_BatteryFixedPreservesBatteryPerformanceIntent(
        PerformancePreset batteryPreset)
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.State = device.State with
        {
            Performance = batteryPreset,
            Fans = FanMode.Automatic,
            HyperBoostActive = false,
        };
        device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Fans)
            {
                device.State = device.State with { Performance = null };
            }
        };
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(
            device.State,
            batteryPreset,
            FanMode.Fixed);

        FullTransitionApplyOutcome outcome = await coordinator
            .ApplyDesiredStateOutcomeAsync(desired, CancellationToken.None);

        Assert.Equal(ControlResultStatus.Unchanged, outcome.Results.Performance.Status);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Fans.Status);
        Assert.Empty(device.PerformanceWrites);
        Assert.Equal([FanMode.Fixed], device.FanControlWrites);
        Assert.DoesNotContain(DeviceSubsystem.Performance, outcome.ReadbackMatched);
        Assert.Contains(DeviceSubsystem.Fans, outcome.ReadbackMatched);
        Assert.Null(device.State.Performance);
        Assert.Equal(FanMode.Fixed, device.State.Fans);
    }

    [Fact]
    public async Task ApplyDesiredState_FailedDirectManualEntryDoesNotMatchLatentPerformance()
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Silent,
            Fans = FanMode.Automatic,
            HyperBoostActive = false,
        };
        device.FanFailure = new BladeWriteException(
            WriteSubmissionState.KnownNotApplied,
            "firmware rejected fan mode");
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(
            device.State,
            PerformancePreset.Performance,
            FanMode.Maximum) with
        {
            Battery = new DesiredBatteryState(BatteryPolicy.Create(80), true, false),
        };

        FullTransitionApplyOutcome outcome = await coordinator
            .ApplyDesiredStateOutcomeAsync(desired, CancellationToken.None);

        Assert.Equal(ControlResultStatus.Unchanged, outcome.Results.Performance.Status);
        Assert.Equal(ControlResultStatus.Failed, outcome.Results.Fans.Status);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Battery.Status);
        Assert.DoesNotContain(DeviceSubsystem.Performance, outcome.ReadbackMatched);
        Assert.DoesNotContain(DeviceSubsystem.Performance, outcome.WriteAttempted);
        Assert.Empty(device.PerformanceWrites);
        Assert.Equal([FanMode.Maximum], device.FanControlWrites);
        Assert.Equal(["SetChargeLimit"], device.BatterySetterCalls);
        Assert.Equal(PerformancePreset.Silent, outcome.Readback!.Performance);
        Assert.Equal(FanMode.Automatic, outcome.Readback.Fans);
    }

    [Fact]
    public async Task ApplyDesiredState_DirectManualExitAppliesCustomAutomaticPairOnce()
    {
        var custom = new CustomPerformanceSettings(
            CustomPerformanceLevel.High,
            CustomPerformanceLevel.Medium);
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
            CustomPerformance = new CustomPerformanceCapabilities(
                new HashSet<CustomPerformanceCombination>
                {
                    new(custom.Cpu, custom.Gpu),
                }),
        };
        device.State = device.State with
        {
            Performance = null,
            CustomPerformance = null,
            Fans = FanMode.Maximum,
            HyperBoostActive = false,
        };
        device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Performance)
            {
                device.State = device.State with { Fans = FanMode.Automatic };
            }
        };
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(
            device.State,
            PerformancePreset.Custom,
            FanMode.Automatic) with
        {
            CustomPerformance = custom,
        };

        FullTransitionApplyOutcome outcome = await coordinator
            .ApplyDesiredStateOutcomeAsync(desired, CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Performance.Status);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Fans.Status);
        Assert.Equal(2, outcome.WriteAttempted.Count);
        Assert.Contains(DeviceSubsystem.Performance, outcome.WriteAttempted);
        Assert.Contains(DeviceSubsystem.Fans, outcome.WriteAttempted);
        Assert.Contains(DeviceSubsystem.Performance, outcome.ReadbackMatched);
        Assert.Contains(DeviceSubsystem.Fans, outcome.ReadbackMatched);
        Assert.Equal([PerformancePreset.Custom], device.PerformanceWrites);
        Assert.Empty(device.FanControlWrites);
        Assert.Equal(PerformancePreset.Custom, device.State.Performance);
        Assert.Equal(custom, device.State.CustomPerformance);
        Assert.Equal(FanMode.Automatic, device.State.Fans);
    }

    [Fact]
    public async Task ApplyDesiredState_DirectManualExitIndeterminateTracksBothComponents()
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Maximum,
            HyperBoostActive = false,
        };
        device.PerformanceFailure = new BladeWriteException(
            WriteSubmissionState.Indeterminate,
            "performance acknowledgement was lost");
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(
            device.State,
            PerformancePreset.Performance,
            FanMode.Automatic);

        FullTransitionApplyOutcome outcome = await coordinator
            .ApplyDesiredStateOutcomeAsync(desired, CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, outcome.Results.Performance.Status);
        Assert.Equal(ControlResultStatus.Failed, outcome.Results.Fans.Status);
        Assert.Contains(DeviceSubsystem.Performance, outcome.WriteAttempted);
        Assert.Contains(DeviceSubsystem.Fans, outcome.WriteAttempted);
        Assert.Contains(DeviceSubsystem.Performance, outcome.ConfirmationUnavailable!);
        Assert.Contains(DeviceSubsystem.Fans, outcome.ConfirmationUnavailable!);
        Assert.Equal([PerformancePreset.Performance], device.PerformanceWrites);
        Assert.Empty(device.FanControlWrites);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task ApplyDesiredState_RunnerDirectManualExitIndeterminateTracksBothComponents(
        bool typedFailure)
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Maximum,
            HyperBoostActive = false,
        };
        device.PerformanceFailure = typedFailure
            ? new BladeWriteException(
                WriteSubmissionState.Indeterminate,
                "performance acknowledgement was lost")
            : new IOException("performance transport failed after submission");
        var runner = new ThermalTransitionStepRunner(
            Guid.NewGuid(),
            [DeviceSubsystem.Performance, DeviceSubsystem.Fans],
            device,
            (attemptDevice, currentRunner) => new ControlCoordinator(
                attemptDevice,
                scopedStateReader: null,
                thermalStepRunner: currentRunner),
            (_, _) => Task.FromResult(
                ThermalRetryAdmission.Block("Unexpected thermal retry.")));
        var coordinator = new ControlCoordinator(
            device,
            scopedStateReader: null,
            thermalStepRunner: runner);
        DesiredDeviceState desired = CreateThermalDesired(
            device.State,
            PerformancePreset.Performance,
            FanMode.Automatic);

        FullTransitionApplyOutcome outcome = await coordinator
            .ApplyDesiredStateOutcomeAsync(desired, CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, outcome.Results.Performance.Status);
        Assert.Equal(ControlResultStatus.Failed, outcome.Results.Fans.Status);
        Assert.Contains(DeviceSubsystem.Performance, outcome.WriteAttempted);
        Assert.Contains(DeviceSubsystem.Fans, outcome.WriteAttempted);
        Assert.Contains(DeviceSubsystem.Performance, outcome.ConfirmationUnavailable!);
        Assert.Contains(DeviceSubsystem.Fans, outcome.ConfirmationUnavailable!);
        Assert.Equal([PerformancePreset.Performance], device.PerformanceWrites);
        Assert.Empty(device.FanControlWrites);
    }

    [Theory]
    [InlineData(PerformancePreset.BatterySaver)]
    [InlineData(PerformancePreset.BatteryBalanced)]
    public async Task ApplyDesiredState_DirectCapabilityBatteryBoundaryUsesRequestedAutomaticPair(
        PerformancePreset batteryPreset)
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsDirectManualFanTransitions = true,
        };
        device.State = device.State with
        {
            Performance = null,
            Fans = FanMode.Maximum,
            HyperBoostActive = false,
        };
        device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Performance)
            {
                device.State = device.State with { Fans = FanMode.Automatic };
            }
        };
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateThermalDesired(
            device.State,
            batteryPreset,
            FanMode.Automatic);

        FullTransitionApplyOutcome outcome = await coordinator
            .ApplyDesiredStateOutcomeAsync(desired, CancellationToken.None);

        Assert.True(outcome.Results.Performance.Status == ControlResultStatus.Applied, outcome.Results.Performance.Message);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Fans.Status);
        Assert.Empty(device.FanControlWrites);
        Assert.Equal([batteryPreset], device.PerformanceWrites);
        Assert.Equal(batteryPreset, device.State.Performance);
        Assert.Equal(FanMode.Automatic, device.State.Fans);
    }

    [Fact]
    public async Task ApplyDesiredState_TerminalSetterFailureStopsLaterWritesButStillReadsBackOnce()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.PerformanceFailure = new IOException("device disconnected");
        var coordinator = new ControlCoordinator(device);

        SubsystemApplyResults results = await coordinator.ApplyDesiredStateAsync(
            CreateDesiredState(),
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, results.Performance.Status);
        Assert.Equal(ControlResultStatus.Blocked, results.Fans.Status);
        Assert.Equal(ControlResultStatus.Blocked, results.Battery.Status);
        Assert.Equal(ControlResultStatus.Blocked, results.Lighting.Status);
        Assert.Equal(["Capabilities", "State", "SetPerformance", "State"], device.Calls);
        Assert.Equal(1, device.PerformanceSetCalls);
        Assert.Equal(0, device.FanSetCalls);
        Assert.Equal(0, device.BatterySetCalls);
        Assert.Equal(0, device.LightingSetCalls);
    }

    private static Task<ControlResult> ApplyScopedAsync(
        ControlCoordinator coordinator,
        DeviceSubsystem subsystem) => subsystem switch
        {
            DeviceSubsystem.Performance => coordinator.ApplyPerformanceAsync(
                PerformancePreset.Balanced,
                CancellationToken.None),
            DeviceSubsystem.Fans => coordinator.ApplyFanAsync(
                FanMode.Maximum,
                CancellationToken.None),
            DeviceSubsystem.Battery => coordinator.ApplyChargeLimitAsync(
                BatteryPolicy.Create(75),
                CancellationToken.None),
            DeviceSubsystem.Lighting => coordinator.ApplyLightingAsync(
                TargetLighting,
                CancellationToken.None),
            _ => throw new ArgumentOutOfRangeException(nameof(subsystem)),
        };

    private const string RejectedTemporaryFullChargeMessage =
        "Temporary full charge query (07/8F) returned unrecognized payload 05 (PayloadValidator).";

    [Fact]
    public async Task FullApply_ContentRejectedBatteryGetterFailsOnlyBattery()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.ReadStateException = BatteryContentRejection;
        var coordinator = new ControlCoordinator(device);
        DesiredDeviceState desired = CreateDesiredState() with
        {
            Fans = new ResolvedSetting<FanMode>(
                FanMode.Automatic,
                SettingValueSource.PowerProfile),
        };

        FullTransitionApplyOutcome outcome = await coordinator.ApplyDesiredStateOutcomeAsync(
            desired,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, outcome.Results.Battery.Status);
        Assert.Equal(
            $"Battery could not be read before writing: {RejectedTemporaryFullChargeMessage}",
            outcome.Results.Battery.Message);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Performance.Status);
        Assert.Equal(ControlResultStatus.Unchanged, outcome.Results.Fans.Status);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Lighting.Status);
        Assert.False(outcome.DeviceAccessFailed);
        Assert.DoesNotContain(DeviceSubsystem.Battery, outcome.WriteAttempted);
        Assert.Equal(0, device.BatterySetCalls);
        Assert.Equal(1, device.PerformanceSetCalls);
        Assert.Equal(1, device.LightingSetCalls);
        Assert.NotNull(outcome.Readback);
        Assert.Null(outcome.Readback.Battery);
        Assert.Equal(PerformancePreset.Balanced, outcome.Readback.Performance);
    }

    [Fact]
    public async Task FullApply_ContentRejectedThermalGetterSkipsOnlyThermalSetters()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        const string thermalMessage =
            "Thermal channel 2 query (0D/82) returned unrecognized payload 01 02 09 00 (PayloadValidator).";
        device.ReadStateException = state => new RazerProtocolException(
            thermalMessage,
            HidProtocolValidationFailure.PayloadValidator)
        {
            StateQuery = DeviceStateQuery.ThermalChannelTwo,
            PartialState = new PartialDeviceStateRead(
                state with
                {
                    Performance = null,
                    Fans = null,
                    HyperBoostActive = null,
                },
                lightingOffConfirmationUnavailable: false,
                [
                    new DeviceStateReadFailure(
                        DeviceStateQuery.ThermalChannelTwo,
                        new HashSet<DeviceSubsystem>
                        {
                            DeviceSubsystem.Performance,
                            DeviceSubsystem.Fans,
                        },
                        thermalMessage),
                ]),
        };
        var coordinator = new ControlCoordinator(device);

        FullTransitionApplyOutcome outcome = await coordinator.ApplyDesiredStateOutcomeAsync(
            CreateDesiredState(),
            CancellationToken.None);

        Assert.Equal(
            $"Performance could not be read before writing: {thermalMessage}",
            outcome.Results.Performance.Message);
        Assert.Equal(
            $"Fans could not be read before writing: {thermalMessage}",
            outcome.Results.Fans.Message);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Battery.Status);
        Assert.Equal(ControlResultStatus.Applied, outcome.Results.Lighting.Status);
        Assert.False(outcome.DeviceAccessFailed);
        Assert.Equal(0, device.PerformanceSetCalls + device.FanSetCalls + device.GpuClockSetCalls);
        Assert.Equal(1, device.BatterySetCalls);
        Assert.Equal(1, device.LightingSetCalls);
        Assert.NotNull(outcome.Readback);
        Assert.Null(outcome.Readback.HyperBoostActive);
        Assert.Equal(75, outcome.Readback.Battery?.ChargeLimitPercent);
    }

    [Fact]
    public async Task FullApply_ChannelReadFailureStillFailsEverySubsystem()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.ReadStateException = _ => new TimeoutException("Battery state query timed out.");
        var coordinator = new ControlCoordinator(device);

        FullTransitionApplyOutcome outcome = await coordinator.ApplyDesiredStateOutcomeAsync(
            CreateDesiredState(),
            CancellationToken.None);

        foreach (ControlResult result in new[]
        {
            outcome.Results.Performance,
            outcome.Results.Fans,
            outcome.Results.Battery,
            outcome.Results.Lighting,
        })
        {
            Assert.Equal(ControlResultStatus.Failed, result.Status);
            Assert.StartsWith("Device state could not be read before writing:", result.Message);
        }
        Assert.True(outcome.DeviceAccessFailed);
        Assert.Null(outcome.Readback);
        Assert.Equal(0, device.TotalSetterCalls);
    }

    [Fact]
    public async Task ScopedPerformance_ProceedsWhenOnlyBatteryGetterWasRejected()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.ReadStateException = BatteryContentRejection;
        var coordinator = new ControlCoordinator(device);

        ControlResult result = await coordinator.ApplyPerformanceAsync(
            PerformancePreset.Balanced,
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Applied, result.Status);
        Assert.Equal(1, device.PerformanceSetCalls);
        Assert.Equal(0, device.BatterySetCalls);
    }

    [Fact]
    public async Task ScopedBattery_StopsBeforeSetterWhenItsGetterWasRejected()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.ReadStateException = BatteryContentRejection;
        var coordinator = new ControlCoordinator(device);

        ControlResult result = await coordinator.ApplyChargeLimitAsync(
            BatteryPolicy.Create(75),
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, result.Status);
        Assert.Equal(
            $"Battery could not be read before writing: {RejectedTemporaryFullChargeMessage}",
            result.Message);
        Assert.Equal(0, device.TotalSetterCalls);
    }

    [Fact]
    public async Task ScopedFans_StopBeforeSetterWhenThermalGetterIsUnavailable()
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        const string thermalMessage =
            "Thermal channel 1 query (0D/82) returned unrecognized payload 01 07 00 00 (PayloadValidator).";
        device.ReadStateException = state => new RazerProtocolException(
            thermalMessage,
            HidProtocolValidationFailure.PayloadValidator)
        {
            StateQuery = DeviceStateQuery.ThermalChannelOne,
            PartialState = new PartialDeviceStateRead(
                state with { Performance = null, Fans = null },
                lightingOffConfirmationUnavailable: false,
                [
                    new DeviceStateReadFailure(
                        DeviceStateQuery.ThermalChannelOne,
                        new HashSet<DeviceSubsystem>
                        {
                            DeviceSubsystem.Performance,
                            DeviceSubsystem.Fans,
                        },
                        thermalMessage),
                ]),
        };
        var coordinator = new ControlCoordinator(device);

        ControlResult fans = await coordinator.ApplyFanAsync(
            FanMode.Maximum,
            CancellationToken.None);
        ControlResult battery = await coordinator.ApplyChargeLimitAsync(
            BatteryPolicy.Create(75),
            CancellationToken.None);

        Assert.Equal(ControlResultStatus.Failed, fans.Status);
        Assert.Equal($"Fans could not be read before writing: {thermalMessage}", fans.Message);
        Assert.Equal(0, device.FanSetCalls + device.PerformanceSetCalls);
        Assert.Equal(ControlResultStatus.Applied, battery.Status);
        Assert.Equal(1, device.BatterySetCalls);
    }

    private static RazerProtocolException BatteryContentRejection(ConfirmedDeviceState state) =>
        new(RejectedTemporaryFullChargeMessage, HidProtocolValidationFailure.PayloadValidator)
        {
            StateQuery = DeviceStateQuery.TemporaryFullCharge,
            PartialState = new PartialDeviceStateRead(
                state with { Battery = null },
                lightingOffConfirmationUnavailable: false,
                [
                    new DeviceStateReadFailure(
                        DeviceStateQuery.TemporaryFullCharge,
                        new HashSet<DeviceSubsystem> { DeviceSubsystem.Battery },
                        RejectedTemporaryFullChargeMessage),
                ]),
        };

    // Pins the declaration defense on the fan path: a fresh decision that
    // needs a Performance step the request did not declare stops before any
    // write with a known-not-applied block, for the exit restore and for the
    // entry bridge alike. The same decision runs when Performance is declared.
    [Theory]
    [InlineData(FanMode.Fixed, FanMode.Automatic, false)]
    [InlineData(FanMode.Fixed, FanMode.Automatic, true)]
    [InlineData(FanMode.Automatic, FanMode.Fixed, false)]
    [InlineData(FanMode.Automatic, FanMode.Fixed, true)]
    public async Task FanTransition_UndeclaredPerformanceStepIsKnownNotAppliedBlock(
        FanMode previous,
        FanMode requested,
        bool performanceDeclared)
    {
        RecordingBladeDevice device = CreateMismatchedDevice();
        device.Capabilities = device.Capabilities with
        {
            ReportsPerformanceWithManualFans = false,
            SupportsDirectManualFanTransitions = false,
        };
        device.State = device.State with
        {
            Performance = PerformancePreset.Silent,
            Fans = previous,
            HyperBoostActive = false,
        };
        IReadOnlyList<DeviceSubsystem> declared = performanceDeclared
            ? [DeviceSubsystem.Fans, DeviceSubsystem.Performance]
            : [DeviceSubsystem.Fans];
        var coordinator = new ControlCoordinator(device, null, declaredThermalComponents: declared);

        ScopedApplyOutcome outcome = await coordinator.ApplyFanControlTransitionOutcomeAsync(
            new(previous, 3700, ManualFanCurve.Default),
            new(requested, 3700, ManualFanCurve.Default),
            PerformancePreset.Balanced, null, default);

        if (performanceDeclared)
        {
            Assert.True(outcome.Result.Status == ControlResultStatus.Applied, outcome.Result.Message);
            Assert.NotEmpty(device.PerformanceWrites);
            return;
        }
        Assert.Equal(ControlResultStatus.Blocked, outcome.Result.Status);
        Assert.Equal(ControlCoordinator.UndeclaredThermalComponentMessage, outcome.Result.Message);
        Assert.Equal(WriteSubmissionState.KnownNotApplied, outcome.WriteSubmissionState);
        Assert.False(outcome.WriteAttempted);
        Assert.Equal(0, device.TotalSetterCalls);
        Assert.Equal(previous, device.State.Fans);
    }

    // Absent capabilities declare the wider shape for both directions.
    [Theory]
    [InlineData(FanMode.Fixed, FanMode.Automatic)]
    [InlineData(FanMode.ManualCurve, FanMode.Automatic)]
    [InlineData(FanMode.Automatic, FanMode.Fixed)]
    [InlineData(FanMode.Automatic, FanMode.ManualCurve)]
    public void FanControlTransitionComponents_NullCapabilitiesDeclarePerformance(
        FanMode previous,
        FanMode requested)
    {
        Assert.True(ControlCoordinator.DefersPerformanceUnderManualFans(null));
        Assert.Equal(
            [DeviceSubsystem.Fans, DeviceSubsystem.Performance],
            ControlCoordinator.FanControlTransitionComponents(null, previous, requested));
    }

    public static TheoryData<string, DeviceCapabilities?> FanCapabilityShapes()
    {
        var data = new TheoryData<string, DeviceCapabilities?> { { "null", null } };
        DeviceCapabilities baseline = DeviceCapabilities.SafeTargetDefaults();
        foreach (bool reports in new[] { false, true })
        {
            foreach (bool direct in new[] { false, true })
            {
                data.Add($"reports={reports},direct={direct}", baseline with
                {
                    ReportsPerformanceWithManualFans = reports,
                    SupportsDirectManualFanTransitions = direct,
                });
            }
        }
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All)
        {
            data.Add($"0x{model.ProductId:X4}", ExperimentalBladePort.CreateCapabilities(model, enabled: true));
        }
        return data;
    }

    // Any backend that needs the Balanced bridge to enter manual fans also
    // blocks performance writes while they are manual, so a preset chosen there
    // is only applied by the exit restore. Every such shape must restore and
    // declare Performance on the way back to Automatic.
    [Theory]
    [MemberData(nameof(FanCapabilityShapes))]
    public void FanEntryBridge_ImpliesExitRestoreAndDeclaration(string shape, DeviceCapabilities? capabilities)
    {
        FanMode[] manualModes = [FanMode.Maximum, FanMode.Fixed, FanMode.ManualCurve, FanMode.Stop];
        bool supportsDirect = capabilities?.SupportsDirectManualFanTransitions == true;
        foreach (FanMode entered in manualModes)
        {
            if (!ControlCoordinator.FanEntryRequiresAutomaticBridge(supportsDirect, FanMode.Automatic, entered))
            {
                continue;
            }
            Assert.True(
                ControlCoordinator.FanExitRestoresPerformance(capabilities, entered, FanMode.Automatic),
                $"{shape}: {entered} -> Automatic");
            Assert.Contains(
                DeviceSubsystem.Performance,
                ControlCoordinator.FanControlTransitionComponents(capabilities, entered, FanMode.Automatic));
            Assert.True(ControlCoordinator.DefersPerformanceUnderManualFans(capabilities), shape);
        }
    }

    private static IReadOnlyDictionary<PerformancePreset, FanSpeedRange> Blade18FanRanges() =>
        new Dictionary<PerformancePreset, FanSpeedRange>
        {
            [PerformancePreset.Balanced] = new(2200, 3800, 100),
            [PerformancePreset.Silent] = new(3700, 5300, 100),
        };

    private static RecordingBladeDevice CreateMismatchedDevice() => new()
    {
        State = new ConfirmedDeviceState(
            PerformancePreset.Silent,
            FanMode.Automatic,
            new ConfirmedBatteryState(true, 80, false),
            new LightingSettings(LightingEffect.Off, default, 0)),
    };

    // The transition confirms battery with the same unknown-override rule as
    // its plan: only a limiter independent of the override accepts an
    // unreadable flag in the final read.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task FullReconcile_UnknownOverrideReadbackMatchesOnlyIndependentLimiter(bool independent)
    {
        RecordingBladeDevice device = CreateMatchingDevice();
        device.Capabilities = device.Capabilities with
        {
            SupportsTemporaryFullCharge = true,
            ChargePolicyIndependentOfTemporaryFullCharge = independent,
        };
        device.State = device.State with { Battery = new ConfirmedBatteryState(true, 80, false) };
        device.AfterSetter = subsystem =>
        {
            if (subsystem == DeviceSubsystem.Battery)
            {
                device.State = device.State with { Battery = new ConfirmedBatteryState(true, 75, null) };
            }
        };

        FullTransitionApplyOutcome outcome = await new ControlCoordinator(device)
            .ApplyDesiredStateOutcomeAsync(CreateDesiredState(), CancellationToken.None);

        Assert.Equal(["SetChargeLimit"], device.BatterySetterCalls);
        Assert.Equal(independent, outcome.ReadbackMatched.Contains(DeviceSubsystem.Battery));
        Assert.Equal(independent, outcome.Results.Battery.Status == ControlResultStatus.Applied);
    }

    private static RecordingBladeDevice CreateMatchingDevice() => new()
    {
        State = new ConfirmedDeviceState(
            PerformancePreset.Balanced,
            FanMode.Maximum,
            new ConfirmedBatteryState(true, 75, false),
            TargetLighting),
    };

    private static DesiredDeviceState CreateDesiredState() => new(
        new ResolvedSetting<PerformancePreset>(
            PerformancePreset.Balanced,
            SettingValueSource.PowerProfile),
        new ResolvedSetting<FanMode>(FanMode.Maximum, SettingValueSource.PowerProfile),
        new ResolvedSetting<LightingSettings>(
            TargetLighting,
            SettingValueSource.PowerProfile),
        new DesiredBatteryState(BatteryPolicy.Create(75), true, false));

    private static DesiredDeviceState CreateThermalDesired(
        ConfirmedDeviceState current,
        PerformancePreset performance,
        FanMode fans) => new(
        new ResolvedSetting<PerformancePreset>(
            performance,
            SettingValueSource.PowerProfile),
        new ResolvedSetting<FanMode>(fans, SettingValueSource.PowerProfile),
        new ResolvedSetting<LightingSettings>(
            current.Lighting!,
            SettingValueSource.PowerProfile),
        new DesiredBatteryState(
            BatteryPolicy.Create(current.Battery!.ChargeLimitPercent!.Value),
            current.Battery.ProtectionEnabled,
            current.Battery.TemporaryFullCharge ?? false));

    private static LightingSettings TargetLighting { get; } = new(
        LightingEffect.Static,
        new RgbColor(10, 20, 30),
        40);

    private static GpuOverclockCapabilities WritableGpuOverclockCapabilities { get; } =
        new(
            new DeviceNumericRange(-1000, 400, null),
            new DeviceNumericRange(-1000, 3000, null),
            DeviceFeatureAccess.ReadWrite);

    private sealed class NonManagingWritableGpuDevice : IBladeDevice
    {
        public int StateReadCalls { get; private set; }
        public int SetterCalls { get; private set; }

        public Task<DeviceCapabilities> ReadCapabilitiesAsync(
            CancellationToken cancellationToken) => Task.FromResult(
            DeviceCapabilities.SafeTargetDefaults() with
            {
                GpuOverclock = WritableGpuOverclockCapabilities,
            });

        public Task<ConfirmedDeviceState> ReadStateAsync(
            CancellationToken cancellationToken)
        {
            StateReadCalls++;
            return Task.FromResult(new ConfirmedDeviceState(null, null, null, null));
        }

        public async Task<PowerTransitionDeviceStateReadResult>
            ReadStateForPowerTransitionAsync(CancellationToken cancellationToken) =>
            new(
                await ReadStateAsync(cancellationToken),
                LightingOffConfirmationUnavailable: false);

        public Task<FanRpmReadings?> ReadFanRpmAsync(
            CancellationToken cancellationToken) => Task.FromResult<FanRpmReadings?>(null);

        public Task<AdapterPowerState> ReadAdapterPowerStateAsync(
            CancellationToken cancellationToken) =>
            Task.FromResult(AdapterPowerState.FullPower280W);

        public Task SetPerformanceAsync(
            PerformancePreset value,
            CancellationToken cancellationToken) => UnexpectedSetter();

        public Task SetPerformanceAsync(
            PerformancePreset value,
            CustomPerformanceSettings? customPerformance,
            CancellationToken cancellationToken) => UnexpectedSetter();

        public Task SetPerformanceAsync(
            PerformancePreset value,
            CustomPerformanceSettings? customPerformance,
            GpuClockOffsetSettings? gpuClockOffsets,
            CancellationToken cancellationToken) => UnexpectedSetter();

        public Task SetGpuClockOffsetsAsync(
            GpuClockOffsetSettings value,
            CancellationToken cancellationToken) => UnexpectedSetter();

        public Task SetFanModeAsync(
            FanMode value,
            CancellationToken cancellationToken) => UnexpectedSetter();

        public Task SetFanControlAsync(
            FanControlSettings value,
            CancellationToken cancellationToken) => UnexpectedSetter();

        public Task SetFanTargetsAsync(
            int fan1Rpm,
            int fan2Rpm,
            CancellationToken cancellationToken) => UnexpectedSetter();

        public Task SetChargeLimitAsync(
            BatteryPolicy value,
            CancellationToken cancellationToken) => UnexpectedSetter();

        public Task SetBatteryProtectionOffAsync(
            CancellationToken cancellationToken) => UnexpectedSetter();

        public Task SetTemporaryFullChargeAsync(
            bool enabled,
            CancellationToken cancellationToken) => UnexpectedSetter();

        public Task SetLightingAsync(
            LightingSettings value,
            CancellationToken cancellationToken) => UnexpectedSetter();

        public Task<byte> StepKeyboardBrightnessAsync(
            KeyboardBrightnessDirection direction,
            CancellationToken cancellationToken) => Task.FromResult((byte)0);

        public Task ApplyOneShotLaptopControlAsync(
            ApplyOneShotLaptopControl value,
            CancellationToken cancellationToken) => UnexpectedSetter();

        public Task PulseReactiveKeyAsync(
            ReactiveKeyPulse pulse,
            CancellationToken cancellationToken) => UnexpectedSetter();

        public Task PushAmbientLightingFrameAsync(
            AmbientLightingFrame frame,
            CancellationToken cancellationToken) => UnexpectedSetter();

        public Task SetPlaybackMuteIndicatorAsync(
            bool muted,
            CancellationToken cancellationToken) => UnexpectedSetter();

        private Task UnexpectedSetter()
        {
            SetterCalls++;
            return Task.CompletedTask;
        }
    }

    private sealed class RecordingBladeDevice :
        IBladeDevice,
        IGpuClockOffsetManagementDevice
    {
        public List<string> Calls { get; } = [];

        public List<string> BatterySetterCalls { get; } = [];

        public List<PerformancePreset> PerformanceWrites { get; } = [];

        public List<FanMode> FanControlWrites { get; } = [];

        public Queue<DeviceCapabilities> CapabilityReads { get; } = [];

        public DeviceCapabilities Capabilities { get; set; } =
            DeviceCapabilities.SafeTargetDefaults() with
            {
                ChargeLimits = new HashSet<int> { 50, 55, 60, 65, 70, 75, 80 },
                LightingEffects = new HashSet<LightingEffect>
                {
                    LightingEffect.Off,
                    LightingEffect.Static,
                },
            };

        public ConfirmedDeviceState State { get; set; } = new(null, null, null, null);

        public bool AutoConfirmWrites { get; set; } = true;

        public DeviceSubsystem? SuppressConfirmationFor { get; set; }

        public int? ReadStateFailureOnCall { get; set; }

        public HashSet<int> ReadStateFailureCalls { get; } = [];

        public int? ReadLightingStateFailureOnCall { get; set; }

        public Exception? PerformanceFailure { get; set; }

        public Exception? FanFailure { get; set; }

        public Exception? BatteryWriteFailure { get; set; }

        public Exception? LightingFailure { get; set; }

        public Func<ConfirmedDeviceState, Exception?>? ReadStateException { get; set; }

        public Action<int>? AfterReadState { get; set; }

        public Action<DeviceSubsystem>? AfterSetter { get; set; }

        public int PerformanceSetCalls { get; private set; }

        public int GpuClockSetCalls { get; private set; }

        public int GpuClockRelinquishCalls { get; private set; }

        public bool? LastGpuClockRetainManagement { get; private set; }

        public GpuClockOffsetManagementState GpuClockOffsetManagementState
        {
            get;
            private set;
        }

        public int FanSetCalls { get; private set; }

        public int BatterySetCalls { get; private set; }

        public int LightingSetCalls { get; private set; }

        public int IndependentLightingSetCalls { get; private set; }
        public bool LeaveKeyboardEffectUnconfirmed { get; set; }
        public bool HostRendersEffects { get; set; } = true;

        public bool RequiresLightingRendererOwnership(LightingSettings settings) =>
            HostRendersEffects && settings.Effect != LightingEffect.Off;

        public int StateReadCalls { get; private set; }

        public int LightingStateReadCalls { get; private set; }

        public int TotalSetterCalls => PerformanceSetCalls
            + GpuClockSetCalls
            + FanSetCalls
            + BatterySetCalls
            + LightingSetCalls;

        public Task<DeviceCapabilities> ReadCapabilitiesAsync(CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            Calls.Add("Capabilities");
            return Task.FromResult(
                CapabilityReads.Count > 0
                    ? CapabilityReads.Dequeue()
                    : Capabilities);
        }

        public Task<ConfirmedDeviceState> ReadStateAsync(CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            Calls.Add("State");
            StateReadCalls++;
            if (ReadStateFailureOnCall == StateReadCalls
                || ReadStateFailureCalls.Contains(StateReadCalls))
            {
                throw new IOException("readback failed");
            }

            if (ReadStateException?.Invoke(State) is { } readException)
            {
                throw readException;
            }

            AfterReadState?.Invoke(StateReadCalls);
            return Task.FromResult(State);
        }

        public Task<ConfirmedDeviceState> ReadLightingStateAsync(
            CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            Calls.Add("LightingState");
            LightingStateReadCalls++;
            if (ReadLightingStateFailureOnCall == LightingStateReadCalls)
            {
                throw new IOException("lighting readback failed");
            }

            return Task.FromResult(State);
        }

        public async Task<PowerTransitionDeviceStateReadResult>
            ReadStateForPowerTransitionAsync(CancellationToken cancellationToken) =>
            new(
                await ReadStateAsync(cancellationToken),
                LightingOffConfirmationUnavailable: false);

        public Task<FanRpmReadings?> ReadFanRpmAsync(CancellationToken cancellationToken) =>
            Task.FromResult<FanRpmReadings?>(null);

        public Task<AdapterPowerState> ReadAdapterPowerStateAsync(
            CancellationToken cancellationToken) =>
            Task.FromResult(AdapterPowerState.FullPower280W);

        public Task SetPerformanceAsync(
            PerformancePreset value,
            CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            Calls.Add("SetPerformance");
            PerformanceSetCalls++;
            PerformanceWrites.Add(value);
            if (PerformanceFailure is not null)
            {
                throw PerformanceFailure;
            }

            if (ShouldConfirm(DeviceSubsystem.Performance))
            {
                State = State with { Performance = value };
            }

            AfterSetter?.Invoke(DeviceSubsystem.Performance);
            return Task.CompletedTask;
        }

        public Task SetPerformanceAsync(
            PerformancePreset value,
            CustomPerformanceSettings? customPerformance,
            CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            Calls.Add("SetPerformance");
            PerformanceSetCalls++;
            PerformanceWrites.Add(value);
            if (PerformanceFailure is not null)
            {
                throw PerformanceFailure;
            }

            if (ShouldConfirm(DeviceSubsystem.Performance))
            {
                State = State with
                {
                    Performance = value,
                    CustomPerformance = value == PerformancePreset.Custom
                        ? customPerformance
                        : null,
                };
            }

            AfterSetter?.Invoke(DeviceSubsystem.Performance);
            return Task.CompletedTask;
        }

        public async Task SetPerformanceAsync(
            PerformancePreset value,
            CustomPerformanceSettings? customPerformance,
            GpuClockOffsetSettings? gpuClockOffsets,
            CancellationToken cancellationToken)
        {
            await SetPerformanceAsync(
                value,
                customPerformance,
                gpuClockOffsets,
                retainGpuClockOffsetManagement: true,
                cancellationToken);
        }

        public async Task SetPerformanceAsync(
            PerformancePreset value,
            CustomPerformanceSettings? customPerformance,
            GpuClockOffsetSettings? gpuClockOffsets,
            bool retainGpuClockOffsetManagement,
            CancellationToken cancellationToken)
        {
            await SetPerformanceAsync(
                value,
                customPerformance,
                cancellationToken);
            if (gpuClockOffsets is not null)
            {
                await SetGpuClockOffsetsAsync(
                    gpuClockOffsets,
                    retainGpuClockOffsetManagement,
                    cancellationToken);
            }
        }

        public Task SetGpuClockOffsetsAsync(
            GpuClockOffsetSettings value,
            CancellationToken cancellationToken) => SetGpuClockOffsetsAsync(
                value,
                retainManagement: true,
                cancellationToken);

        public Task SetGpuClockOffsetsAsync(
            GpuClockOffsetSettings value,
            bool retainManagement,
            CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            Calls.Add("SetGpuClockOffsets");
            GpuClockSetCalls++;
            LastGpuClockRetainManagement = retainManagement;
            GpuClockOffsetManagementState = retainManagement
                ? GpuClockOffsetManagementState.Managed
                : GpuClockOffsetManagementState.ResetConfirmed;
            if (PerformanceFailure is not null)
            {
                throw PerformanceFailure;
            }

            if (ShouldConfirm(DeviceSubsystem.Performance)
                && State.GpuClockOffsets is { } capabilities)
            {
                State = State with
                {
                    CustomPerformance = State.CustomPerformance is { } custom
                        ? custom with { GpuClockOffsets = value }
                        : null,
                    GpuClockOffsets = retainManagement
                        ? capabilities with
                        {
                            Core = capabilities.Core with
                            {
                                CurrentMegahertz = value.CoreMegahertz,
                            },
                            Memory = capabilities.Memory with
                            {
                                CurrentMegahertz = value.MemoryMegahertz,
                            },
                        }
                        : null,
                };
            }

            AfterSetter?.Invoke(DeviceSubsystem.Performance);
            return Task.CompletedTask;
        }

        public Task RelinquishGpuClockOffsetManagementAsync(
            CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            if (State.GpuClockOffsets is not null)
            {
                Calls.Add("RelinquishGpuClockOffsets");
                GpuClockRelinquishCalls++;
                State = State with { GpuClockOffsets = null };
            }
            GpuClockOffsetManagementState = GpuClockOffsetManagementState is
                GpuClockOffsetManagementState.ResetConfirmed
                or GpuClockOffsetManagementState.RelinquishedDefaultConfirmed
                ? GpuClockOffsetManagementState.RelinquishedDefaultConfirmed
                : GpuClockOffsetManagementState.Relinquished;

            return Task.CompletedTask;
        }

        public Task<bool> InvalidateGpuClockOffsetConfirmationAsync(
            CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            bool requiresRevalidation = GpuClockOffsetManagementState is
                GpuClockOffsetManagementState.Managed
                or GpuClockOffsetManagementState.ResetConfirmed;
            if (GpuClockOffsetManagementState ==
                GpuClockOffsetManagementState.ResetConfirmed)
            {
                GpuClockOffsetManagementState =
                    GpuClockOffsetManagementState.Unknown;
            }
            if (GpuClockOffsetManagementState == GpuClockOffsetManagementState.Managed)
            {
                State = State with { GpuClockOffsets = null };
            }
            if (GpuClockOffsetManagementState ==
                GpuClockOffsetManagementState.RelinquishedDefaultConfirmed)
            {
                GpuClockOffsetManagementState =
                    GpuClockOffsetManagementState.Relinquished;
            }

            return Task.FromResult(requiresRevalidation);
        }

        public Task SetFanModeAsync(FanMode value, CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            Calls.Add("SetFans");
            FanSetCalls++;
            if (FanFailure is not null)
            {
                throw FanFailure;
            }

            if (ShouldConfirm(DeviceSubsystem.Fans))
            {
                State = State with { Fans = value };
            }

            AfterSetter?.Invoke(DeviceSubsystem.Fans);
            return Task.CompletedTask;
        }

        public Task SetFanControlAsync(
            FanControlSettings value,
            CancellationToken cancellationToken)
        {
            FanControlWrites.Add(value.Mode);
            return SetFanModeAsync(value.Mode, cancellationToken);
        }

        public Task SetFanTargetsAsync(
            int fan1Rpm,
            int fan2Rpm,
            CancellationToken cancellationToken) =>
            Refuse("Manual fan targets are unavailable in this test device.");

        public Task SetChargeLimitAsync(
            BatteryPolicy value,
            CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            Calls.Add("SetChargeLimit");
            BatterySetterCalls.Add("SetChargeLimit");
            BatterySetCalls++;
            if (BatteryWriteFailure is not null)
            {
                throw BatteryWriteFailure;
            }

            if (ShouldConfirm(DeviceSubsystem.Battery))
            {
                State = State with
                {
                    Battery = new ConfirmedBatteryState(
                        protectionEnabled: true,
                        chargeLimitPercent: value.ChargeLimitPercent,
                        temporaryFullCharge: false),
                };
            }

            AfterSetter?.Invoke(DeviceSubsystem.Battery);
            return Task.CompletedTask;
        }

        public Task SetBatteryProtectionOffAsync(CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            Calls.Add("SetProtectionOff");
            BatterySetterCalls.Add("SetProtectionOff");
            BatterySetCalls++;
            if (BatteryWriteFailure is not null)
            {
                throw BatteryWriteFailure;
            }

            if (ShouldConfirm(DeviceSubsystem.Battery))
            {
                State = State with { Battery = new ConfirmedBatteryState(false, null, false) };
            }

            AfterSetter?.Invoke(DeviceSubsystem.Battery);
            return Task.CompletedTask;
        }

        public Task SetTemporaryFullChargeAsync(
            bool enabled,
            CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            Calls.Add("SetTemporaryFullCharge");
            BatterySetterCalls.Add("SetTemporaryFullCharge");
            BatterySetCalls++;
            if (BatteryWriteFailure is not null)
            {
                throw BatteryWriteFailure;
            }

            if (ShouldConfirm(DeviceSubsystem.Battery) && State.Battery is { } battery)
            {
                State = State with
                {
                    Battery = new ConfirmedBatteryState(
                        battery.ProtectionEnabled,
                        battery.ChargeLimitPercent,
                        enabled),
                };
            }

            AfterSetter?.Invoke(DeviceSubsystem.Battery);
            return Task.CompletedTask;
        }

        public Task SetLightingAsync(
            LightingSettings value,
            CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            Calls.Add("SetLighting");
            LightingSetCalls++;
            if (LightingFailure is not null)
            {
                throw LightingFailure;
            }

            if (ShouldConfirm(DeviceSubsystem.Lighting) && !LeaveKeyboardEffectUnconfirmed)
            {
                State = State with { Lighting = value };
            }

            AfterSetter?.Invoke(DeviceSubsystem.Lighting);
            return Task.CompletedTask;
        }

        public Task SetIndependentLightingAsync(
            IndependentLightingSettings value,
            CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            Calls.Add("SetIndependentLighting");
            IndependentLightingSetCalls++;
            if (ShouldConfirm(DeviceSubsystem.Lighting))
            {
                State = State with
                {
                    IndependentLighting = new(
                        value.Brightness ?? State.IndependentLighting?.Brightness,
                        value.LogoMode ?? State.IndependentLighting?.LogoMode,
                        value.VaporChamberLightingEnabled ?? State.IndependentLighting?.VaporChamberLightingEnabled,
                        value.TouchpadStatusIndicatorEnabled ?? State.IndependentLighting?.TouchpadStatusIndicatorEnabled),
                };
            }

            AfterSetter?.Invoke(DeviceSubsystem.Lighting);
            return Task.CompletedTask;
        }

        public Task<byte> StepKeyboardBrightnessAsync(
            KeyboardBrightnessDirection direction,
            CancellationToken cancellationToken) =>
            Refuse<byte>("Keyboard brightness stepping is unavailable in this test device.");

        public Task ApplyOneShotLaptopControlAsync(
            ApplyOneShotLaptopControl value,
            CancellationToken cancellationToken) =>
            Refuse("One-shot laptop controls are unavailable in this test device.");

        public Task PulseReactiveKeyAsync(
            ReactiveKeyPulse pulse,
            CancellationToken cancellationToken) =>
            Refuse("Reactive lighting input is unavailable in this test device.");

        public Task PushAmbientLightingFrameAsync(
            AmbientLightingFrame frame,
            CancellationToken cancellationToken) =>
            Refuse("Ambient Awareness input is unavailable in this test device.");

        public Task SetPlaybackMuteIndicatorAsync(
            bool muted,
            CancellationToken cancellationToken) =>
            Refuse("Playback mute indication is unavailable in this test device.");

        private bool ShouldConfirm(DeviceSubsystem subsystem) =>
            AutoConfirmWrites && SuppressConfirmationFor != subsystem;

        private static Task Refuse(string message) =>
            Task.FromException(new CapabilityUnavailableException(message));

        private static Task<T> Refuse<T>(string message) =>
            Task.FromException<T>(new CapabilityUnavailableException(message));
    }
}
