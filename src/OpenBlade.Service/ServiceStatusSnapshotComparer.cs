using OpenBlade.Contracts;

namespace OpenBlade.Service;

// Compares status content only. The runtime owns revisions and publication policy.
internal static class ServiceStatusSnapshotComparer
{
    internal static bool Equivalent(ServiceStatusSnapshot left, ServiceStatusSnapshot right) =>
        left.CoolingPad == right.CoolingPad
        && left.DeviceVerified == right.DeviceVerified
        && left.WritesBlocked == right.WritesBlocked
        && left.ExternalPowerPresent == right.ExternalPowerPresent
        && left.PotentialControllers.SequenceEqual(
            right.PotentialControllers,
            StringComparer.Ordinal)
        && ((left.HyperBoostBlockingControllers is null
                && right.HyperBoostBlockingControllers is null)
            || (left.HyperBoostBlockingControllers is not null
                && right.HyperBoostBlockingControllers is not null
                && left.HyperBoostBlockingControllers.SequenceEqual(
                    right.HyperBoostBlockingControllers,
                    StringComparer.Ordinal)))
        && string.Equals(
            left.ControllerDetectionWarning,
            right.ControllerDetectionWarning,
            StringComparison.Ordinal)
        && left.ExternalChanges.SequenceEqual(right.ExternalChanges)
        && left.UnconfirmedWrites.SequenceEqual(right.UnconfirmedWrites)
        && left.HyperBoostRestorePending == right.HyperBoostRestorePending
        && left.UnsupportedLaptop == right.UnsupportedLaptop

        && CpuTuningEqual(left.CpuTuning, right.CpuTuning)
        && ThermalConvergenceEqual(
            left.ThermalConvergence,
            right.ThermalConvergence)
        && left.Message == right.Message
        && left.ObservationReason == right.ObservationReason
        && left.ControlsOffReason == right.ControlsOffReason
        && left.PadlessHyperBoostEligibility == right.PadlessHyperBoostEligibility
        && CapabilitiesEqual(left.Capabilities, right.Capabilities)
        && left.ConfirmedState == right.ConfirmedState
        && left.Profiles == right.Profiles
        && left.DesiredState == right.DesiredState
        && left.ActiveApplicationProfileId == right.ActiveApplicationProfileId
        && left.EffectiveLaptopBehavior == right.EffectiveLaptopBehavior
        && left.ActivePowerSource == right.ActivePowerSource
        && left.LiveReadings == right.LiveReadings
        && left.PerformanceOverride == right.PerformanceOverride
        && left.PerformanceShortcutPreview == right.PerformanceShortcutPreview
        && left.FanOverride == right.FanOverride
        && left.FanControlOverride == right.FanControlOverride
        && left.BatterySaverFanStopStatus == right.BatterySaverFanStopStatus
        && left.FanStopStatus == right.FanStopStatus
        && left.LightingOverride == right.LightingOverride
        && left.BatteryPolicyOverride == right.BatteryPolicyOverride
        && left.BatteryProtectionOverride == right.BatteryProtectionOverride
        && left.FullChargeOverride == right.FullChargeOverride
        && left.StartupAnimationEnabled == right.StartupAnimationEnabled
        && left.FunctionKeyPrimary == right.FunctionKeyPrimary
        && left.GamingModeEnabled == right.GamingModeEnabled
        && left.KeyboardDriverModeActive == right.KeyboardDriverModeActive
        && left.AlwaysOverrideExternalLightingChanges
            == right.AlwaysOverrideExternalLightingChanges
        && left.LightingRefreshRate == right.LightingRefreshRate
        && left.AllowUntestedFirmware == right.AllowUntestedFirmware
        && left.AllowExperimentalFeatures == right.AllowExperimentalFeatures
        && left.ExperimentalWritesPaused == right.ExperimentalWritesPaused
        && left.IsExperimentalDevice == right.IsExperimentalDevice
        && string.Equals(
            left.ExperimentalSupportSource,
            right.ExperimentalSupportSource,
            StringComparison.Ordinal)
        && left.FirmwareCompatibility == right.FirmwareCompatibility
        && left.DisplayBrightnessHidAvailability
            == right.DisplayBrightnessHidAvailability
        && left.KeyboardLightingControlMode == right.KeyboardLightingControlMode
        && left.WindowsDynamicLightingAdvisory == right.WindowsDynamicLightingAdvisory
        && left.GpuMode == right.GpuMode
        && left.NativePanelMode == right.NativePanelMode
        && left.LightingRendererOwnership == right.LightingRendererOwnership
        && (left.LightingSuppressions ?? []).SequenceEqual(
            right.LightingSuppressions ?? [])
        && left.Firmware == right.Firmware
        && left.BatteryHealth == right.BatteryHealth
        && string.Equals(left.ServiceVersion, right.ServiceVersion, StringComparison.Ordinal);

    private static bool ThermalConvergenceEqual(
        ThermalConvergenceStatus? left,
        ThermalConvergenceStatus? right) =>
        ReferenceEquals(left, right)
        || (left is not null
            && right is not null
            && left.Policy == right.Policy
            && left.Disclosure == right.Disclosure
            && left.State == right.State
            && left.AffectedComponents.SequenceEqual(right.AffectedComponents)
            && left.Reason == right.Reason
            && left.ExplicitReapplyRequired == right.ExplicitReapplyRequired);

    private static bool CapabilitiesEqual(
        DeviceCapabilities? left,
        DeviceCapabilities? right) =>
        ReferenceEquals(left, right)
        || (left is not null && right is not null
            && left.PerformancePresets.SetEquals(right.PerformancePresets)
            && CustomPerformanceCapabilitiesEqual(
                left.CustomPerformance,
                right.CustomPerformance)
            && left.CpuPowerLimit == right.CpuPowerLimit
            && left.IntelCpuPowerLimit == right.IntelCpuPowerLimit
            && left.FirmwareGamingGpuOverclockAccess == right.FirmwareGamingGpuOverclockAccess
            && left.LocalDimming == right.LocalDimming
            && left.GpuModeAccess == right.GpuModeAccess
            && left.NativePanelModeAccess == right.NativePanelModeAccess
            && left.CpuVoltageOptimizer == right.CpuVoltageOptimizer
            && left.GpuOverclock == right.GpuOverclock
            && left.HyperBoostAccess == right.HyperBoostAccess
            && left.HyperBoostWithoutCoolingPadAccess
                == right.HyperBoostWithoutCoolingPadAccess
            && left.HyperBoostBaseModes == right.HyperBoostBaseModes
            && left.HyperBoostEntryRestriction == right.HyperBoostEntryRestriction
            && left.SpecialKeyBindingsAccess == right.SpecialKeyBindingsAccess
            && left.WritableSpecialKeySlots == right.WritableSpecialKeySlots
            && left.LampArrayLightingAccess == right.LampArrayLightingAccess
            && left.SupportsIndependentLightingControls == right.SupportsIndependentLightingControls
            && left.SupportsVaporChamberLighting == right.SupportsVaporChamberLighting
            && left.SupportsTouchpadStatusIndicator == right.SupportsTouchpadStatusIndicator
            && left.ObservedPowerSourceBehaviors.SequenceEqual(
                right.ObservedPowerSourceBehaviors)
            && left.FanModes.SetEquals(right.FanModes)
            && left.FanSpeedRange == right.FanSpeedRange
            && left.FanSpeedRangesByPerformancePreset.Count
                == right.FanSpeedRangesByPerformancePreset.Count
            && left.FanSpeedRangesByPerformancePreset.All(entry =>
                right.FanSpeedRangesByPerformancePreset.TryGetValue(
                    entry.Key,
                    out FanSpeedRange? rightRange)
                && entry.Value == rightRange)
            && left.ObservedFanSpeedRangesByPerformancePreset.Count
                == right.ObservedFanSpeedRangesByPerformancePreset.Count
            && left.ObservedFanSpeedRangesByPerformancePreset.All(entry =>
                right.ObservedFanSpeedRangesByPerformancePreset.TryGetValue(entry.Key, out FanSpeedRange? observed)
                && entry.Value == observed)
            && left.SupportsBatterySaverFanStop == right.SupportsBatterySaverFanStop
            && left.HasFanStopTrialEvidence == right.HasFanStopTrialEvidence
            && left.HasFanStopSourceEvidence == right.HasFanStopSourceEvidence
            && left.SupportsFanStop == right.SupportsFanStop
            && left.ReportsPerformanceWithManualFans == right.ReportsPerformanceWithManualFans
            && left.SupportsManualFansOnLimitedPower == right.SupportsManualFansOnLimitedPower
            && left.SupportsOrdinaryThermalControlOnUnclassifiedExternalPower
                == right.SupportsOrdinaryThermalControlOnUnclassifiedExternalPower
            && left.LightingEffects.SetEquals(right.LightingEffects)
            && left.ObservedLightingEffects.SetEquals(right.ObservedLightingEffects)
            && left.ObservedLightingZones.SetEquals(right.ObservedLightingZones)
            && left.SupportedLightingRefreshRates.SetEquals(
                right.SupportedLightingRefreshRates)
            && left.LogoLightingModes.SetEquals(right.LogoLightingModes)
            && left.OneShotLaptopControls.SetEquals(right.OneShotLaptopControls)
            && left.HostManagedLaptopControls.SetEquals(right.HostManagedLaptopControls)
            && left.KeyboardEffectReadbackUnavailable == right.KeyboardEffectReadbackUnavailable
            && left.ChargeLimits.SetEquals(right.ChargeLimits)
            && left.SupportsKeyboardBrightness == right.SupportsKeyboardBrightness
            && left.SupportsBreathingColorSelection == right.SupportsBreathingColorSelection
            && OptionalSetEquals(
                left.SupportedBreathingColorModes,
                right.SupportedBreathingColorModes)
            && left.SupportsUniformLightingFrames == right.SupportsUniformLightingFrames
            && left.SupportsWaveDirectionSelection == right.SupportsWaveDirectionSelection
            && left.SupportsPlaybackMuteIndicator
                == right.SupportsPlaybackMuteIndicator
            && left.Blade18KeyboardLayoutId == right.Blade18KeyboardLayoutId
            && left.Blade14KeyboardEdition == right.Blade14KeyboardEdition
            && string.Equals(
                left.KeyboardLightingLayoutId,
                right.KeyboardLightingLayoutId,
                StringComparison.Ordinal)
            && left.SupportsBatteryProtectionOff == right.SupportsBatteryProtectionOff
            && left.SupportsTemporaryFullCharge == right.SupportsTemporaryFullCharge);

    private static bool OptionalSetEquals<T>(
        IReadOnlySet<T>? left,
        IReadOnlySet<T>? right) =>
        left is null ? right is null : right is not null && left.SetEquals(right);

    private static bool CpuTuningEqual(CpuTuningStatus? left, CpuTuningStatus? right) =>
        ReferenceEquals(left, right)
        || (left is not null && right is not null
            && left.Firmware == right.Firmware && left.Live == right.Live
            && left.PendingBoot == right.PendingBoot && left.RestorePending == right.RestorePending
            && left.FirmwareRecovery == right.FirmwareRecovery && left.LiveRecovery == right.LiveRecovery
            && SavedCpuEqual(left.SavedConfiguration, right.SavedConfiguration)
            && (ReferenceEquals(left.LiveState, right.LiveState)
                || (left.LiveState is { } liveLeft && right.LiveState is { } liveRight
                    && liveLeft.PowerLimits == liveRight.PowerLimits
                    && liveLeft.CoreValues.SequenceEqual(liveRight.CoreValues))));

    private static bool SavedCpuEqual(CpuSavedConfiguration? left, CpuSavedConfiguration? right) =>
        ReferenceEquals(left, right)
        || (left is not null && right is not null
            && left.PowerLimitMilliwatts == right.PowerLimitMilliwatts
            && left.Policy == right.Policy && left.PowerMode == right.PowerMode
            && (ReferenceEquals(left.CurveOptimizer, right.CurveOptimizer)
                || (left.CurveOptimizer is { } curveLeft && right.CurveOptimizer is { } curveRight
                    && curveLeft.Mode == curveRight.Mode && curveLeft.AllCoreValue == curveRight.AllCoreValue
                    && curveLeft.CoreValues.SequenceEqual(curveRight.CoreValues))));

    private static bool CustomPerformanceCapabilitiesEqual(
        CustomPerformanceCapabilities? left,
        CustomPerformanceCapabilities? right) =>
        ReferenceEquals(left, right)
        || (left is not null
            && right is not null
            && left.SupportsMaximumFans == right.SupportsMaximumFans
            && left.AllowedCombinations.SetEquals(right.AllowedCombinations));
}
