using System.Reflection;
using System.Text.Json.Serialization;
using OpenBlade.Contracts;

namespace OpenBlade.Contracts.Tests;

public sealed class ServiceMessageContractTests
{
    [Fact]
    public void ProtocolConstants_AreCurrentAndRetainExactSizeLimit()
    {
        Assert.Equal(95, OpenBladeIpc.ProtocolVersion);
        Assert.Equal("OpenBlade.Service.v2", OpenBladeIpc.PipeName);
        Assert.Equal(64 * 1024, OpenBladeIpc.MaximumMessageBytes);
        Assert.Equal(16 * 1024 * 1024, OpenBladeIpc.MaximumDiagnosticArchiveBytes);
        Assert.Equal(24 * 1024 * 1024, OpenBladeIpc.MaximumDiagnosticResponseBytes);
    }

    [Theory]
    [InlineData(PerformancePreset.Silent, 0)]
    [InlineData(PerformancePreset.Balanced, 1)]
    [InlineData(PerformancePreset.Performance, 2)]
    [InlineData(PerformancePreset.BatterySaver, 3)]
    [InlineData(PerformancePreset.BatteryBalanced, 4)]
    [InlineData(PerformancePreset.Custom, 5)]
    [InlineData(PerformancePreset.Turbo, 6)]
    [InlineData(PerformancePreset.MaximumPower, 7)]
    [InlineData(PerformancePreset.Gaming, 8)]
    [InlineData(PerformancePreset.Creator, 9)]
    public void PerformancePreset_WireValuesAppendDistinctModesWithoutRenumbering(
        PerformancePreset preset, int wireValue)
    {
        Assert.Equal(wireValue, (int)preset);
    }

    [Fact]
    public void RequestAndServerFrameBases_DeclareOnlyTheClosedDerivedTypes()
    {
        AssertDerivedTypes(
            typeof(ServiceRequest),
            (typeof(GetStatusRequest), "getStatus"),
            (typeof(SetCoolingPadSettingsRequest), "setCoolingPadSettings"),
            (typeof(ReadCoolingPadStatusRequest), "readCoolingPadStatus"),
            (typeof(ReleaseCoolingPadControlRequest), "releaseCoolingPadControl"),
            (typeof(SetCoolingPadDemandLeaseRequest), "setCoolingPadDemandLease"),
            (typeof(RemoveCoolingPadDemandLeaseRequest), "removeCoolingPadDemandLease"),
            (typeof(ObserveStateRequest), "observeState"),
            (typeof(SubscribeStatusRequest), "subscribeStatus"),
            (typeof(ExportDiagnosticsRequest), "exportDiagnostics"),
            (typeof(UpdateProfilesRequest), "updateProfiles"),
            (typeof(SetPerformanceOverrideRequest), "setPerformanceOverride"),
            (typeof(SetGpuClockTuningRequest), "setGpuClockTuning"),
            (typeof(SetCpuTuningRequest), "setCpuTuning"),
            (typeof(ObserveCpuTuningRequest), "observeCpuTuning"),
            (typeof(RestoreCpuTuningRequest), "restoreCpuTuning"),
            (typeof(SetHyperBoostRequest), "setHyperBoost"),
            (typeof(ValidatePadlessHyperBoostLifecycleRequest), "validatePadlessHyperBoostLifecycle"),
            (typeof(ValidateThermalExternalDriftRequest), "validateThermalExternalDrift"),
            (typeof(CyclePerformanceShortcutRequest), "cyclePerformanceShortcut"),
            (typeof(SetPerformanceShortcutPreviewRequest), "setPerformanceShortcutPreview"),
            (typeof(SetFanOverrideRequest), "setFanOverride"),
            (typeof(SetBatterySaverFanStopRequest), "setBatterySaverFanStop"),
            (typeof(SetFanStopModeRequest), "setFanStopMode"),
            (typeof(SetFanStopSettingsRequest), "setFanStopSettings"),
            (typeof(ResumeAutomaticFanStopRequest), "resumeAutomaticFanStop"),
            (typeof(SetLightingOverrideRequest), "setLightingOverride"),
            (typeof(SetIndependentLightingOverrideRequest), "setIndependentLightingOverride"),
            (typeof(StepKeyboardBrightnessRequest), "stepKeyboardBrightness"),
            (typeof(SetDisplayBrightnessHidUsageRequest), "setDisplayBrightnessHidUsage"),
            (typeof(SetKeyboardLightingControlModeRequest), "setKeyboardLightingControlMode"),
            (typeof(SetExternalLightingOverridePolicyRequest), "setExternalLightingOverridePolicy"),
            (typeof(SetLightingRefreshRateRequest), "setLightingRefreshRate"),
            (typeof(SetFirmwareCompatibilityOverrideRequest), "setFirmwareCompatibilityOverride"),
            (typeof(SetExperimentalFeaturesRequest), "setExperimentalFeatures"),
            (typeof(ResumeExperimentalWritesRequest), "resumeExperimentalWrites"),
            (typeof(ReapplyChangedSettingsRequest), "reapplyChangedSettings"),
            (typeof(RecoverHyperBoostRestoreRequest), "recoverHyperBoostRestore"),
            (typeof(SetThermalControlPolicyRequest), "setThermalControlPolicy"),
            (typeof(AcknowledgeThermalPolicyUpgradeDisclosureRequest), "acknowledgeThermalPolicyUpgradeDisclosure"),
            (typeof(SetLightingSuppressionRequest), "setLightingSuppression"),
            (typeof(PulseReactiveKeyRequest), "pulseReactiveKey"),
            (typeof(PushAmbientLightingFrameRequest), "pushAmbientLightingFrame"),
            (typeof(PushUniformLightingFrameRequest), "pushUniformLightingFrame"),
            (typeof(SetPlaybackMuteIndicatorRequest), "setPlaybackMuteIndicator"),
            (typeof(SetBatteryPolicyRequest), "setBatteryPolicy"),
            (typeof(SetBatteryProtectionRequest), "setBatteryProtection"),
            (typeof(SetFullChargeOverrideRequest), "setFullChargeOverride"),
            (typeof(ApplyOneShotLaptopControlRequest), "applyOneShotLaptopControl"),
            (typeof(ReportSessionPowerTransitionRequest), "reportSessionPowerTransition"),
            (typeof(ReportApplicationContextRequest), "reportApplicationContext"),
            (typeof(ClearLocalDimmingRequest), "clearLocalDimming"),
            (typeof(ReportWindowsDynamicLightingAdvisoryRequest), "reportWindowsDynamicLightingAdvisory"),
            (typeof(SetDiscreteGpuBlockRequest), "setDiscreteGpuBlock"),
            (typeof(ReadDiscreteGpuBlockRequest), "readDiscreteGpuBlock"),
            (typeof(ShutdownOpenBladeRequest), "shutdownOpenBlade"));
        AssertDerivedTypes(
            typeof(ServiceServerFrame),
            (typeof(ServiceResponse), "response"),
            (typeof(ServiceStatusEvent), "statusEvent"));
    }

    [Fact]
    public void ServiceStatusSnapshot_ContainsFullControlPlaneState()
    {
        string[] expected =
        [
            "CoolingPad", "Revision", "DeviceVerified", "WritesBlocked", "PotentialControllers",
            "ControllerDetectionWarning", "ExternalChanges", "UnconfirmedWrites", "Message", "ObservationReason",
            "ExternalPowerPresent",
            "Capabilities", "ConfirmedState", "Profiles", "DesiredState",
            "ActiveApplicationProfileId", "EffectiveLaptopBehavior",
            "ActivePowerSource", "LiveReadings",
            "PadlessHyperBoostEligibility",
            "HyperBoostRestorePending", "UnsupportedLaptop", "HyperBoostBlockingControllers",
            "ThermalConvergence",
            "PerformanceOverride", "FanOverride", "FanControlOverride", "LightingOverride",
            "BatteryPolicyOverride", "BatteryProtectionOverride", "FullChargeOverride",
            "Firmware", "ServiceVersion", "LightingRendererOwnership", "LightingSuppressions",
            "StartupAnimationEnabled", "FunctionKeyPrimary", "GamingModeEnabled",
            "AlwaysOverrideExternalLightingChanges", "KeyboardDriverModeActive",
            "LightingRefreshRate",
            "PerformanceShortcutPreview", "BatteryHealth", "KeyboardLightingControlMode",
            "ControlAccess", "AllowUntestedFirmware", "AllowExperimentalFeatures",
            "IsExperimentalDevice", "ExperimentalSupportSource", "ExperimentalWritesPaused", "FirmwareCompatibility",
            "DisplayBrightnessHidAvailability", "BatterySaverFanStopStatus", "FanStopStatus",
            "CpuTuning", "WindowsDynamicLightingAdvisory", "GpuMode", "NativePanelMode",
        ];

        Assert.Equal(
            expected.Order(),
            typeof(ServiceStatusSnapshot).GetProperties().Select(property => property.Name).Order());
        Assert.Equal(typeof(DeviceCapabilities), typeof(ServiceStatusSnapshot).GetProperty("Capabilities")!.PropertyType);
        Assert.Equal(typeof(ConfirmedDeviceState), typeof(ServiceStatusSnapshot).GetProperty("ConfirmedState")!.PropertyType);
        Assert.Equal(typeof(FirmwareVersions), typeof(ServiceStatusSnapshot).GetProperty("Firmware")!.PropertyType);
        Assert.Equal(typeof(string), typeof(ServiceStatusSnapshot).GetProperty("ServiceVersion")!.PropertyType);
        Assert.Equal(typeof(LightingRendererOwnershipState), typeof(ServiceStatusSnapshot).GetProperty("LightingRendererOwnership")!.PropertyType);
        Assert.Equal(typeof(bool?), typeof(ServiceStatusSnapshot).GetProperty("StartupAnimationEnabled")!.PropertyType);
        Assert.Equal(typeof(FunctionKeyPrimaryMode?), typeof(ServiceStatusSnapshot).GetProperty("FunctionKeyPrimary")!.PropertyType);
        Assert.Equal(typeof(bool?), typeof(ServiceStatusSnapshot).GetProperty("GamingModeEnabled")!.PropertyType);
        Assert.Equal(typeof(bool), typeof(ServiceStatusSnapshot).GetProperty("AlwaysOverrideExternalLightingChanges")!.PropertyType);
        Assert.Equal(typeof(LightingRefreshRate), typeof(ServiceStatusSnapshot).GetProperty("LightingRefreshRate")!.PropertyType);
        Assert.Equal(typeof(bool?), typeof(ServiceStatusSnapshot).GetProperty("KeyboardDriverModeActive")!.PropertyType);
        Assert.Equal(typeof(KeyboardLightingControlMode), typeof(ServiceStatusSnapshot).GetProperty("KeyboardLightingControlMode")!.PropertyType);
        Assert.Equal(typeof(PerformanceShortcutPreview), typeof(ServiceStatusSnapshot).GetProperty("PerformanceShortcutPreview")!.PropertyType);
        Assert.Equal(typeof(BatteryHealthStatus), typeof(ServiceStatusSnapshot).GetProperty("BatteryHealth")!.PropertyType);
        Assert.Equal(typeof(SessionControlAccess), typeof(ServiceStatusSnapshot).GetProperty("ControlAccess")!.PropertyType);
        Assert.Equal(typeof(bool), typeof(ServiceStatusSnapshot).GetProperty("AllowUntestedFirmware")!.PropertyType);
        Assert.Equal(typeof(bool), typeof(ServiceStatusSnapshot).GetProperty("AllowExperimentalFeatures")!.PropertyType);
        Assert.Equal(typeof(bool), typeof(ServiceStatusSnapshot).GetProperty("IsExperimentalDevice")!.PropertyType);
        Assert.Equal(typeof(bool), typeof(ServiceStatusSnapshot).GetProperty("ExperimentalWritesPaused")!.PropertyType);
        Assert.Equal(typeof(string), typeof(ServiceStatusSnapshot).GetProperty("ExperimentalSupportSource")!.PropertyType);
        Assert.Equal(typeof(FirmwareCompatibilityStatus), typeof(ServiceStatusSnapshot).GetProperty("FirmwareCompatibility")!.PropertyType);
        Assert.Equal(typeof(DisplayBrightnessHidAvailability), typeof(ServiceStatusSnapshot).GetProperty("DisplayBrightnessHidAvailability")!.PropertyType);
        Assert.Equal(typeof(BatteryPolicy), typeof(ServiceStatusSnapshot).GetProperty("BatteryPolicyOverride")!.PropertyType);
        Assert.Equal(typeof(bool?), typeof(ServiceStatusSnapshot).GetProperty("BatteryProtectionOverride")!.PropertyType);
        Assert.Equal(typeof(ThermalConvergenceStatus), typeof(ServiceStatusSnapshot).GetProperty("ThermalConvergence")!.PropertyType);
        Assert.Equal(typeof(Guid?), typeof(ServiceStatusSnapshot).GetProperty("ActiveApplicationProfileId")!.PropertyType);
        Assert.Equal(typeof(LaptopBehaviorProfileSettings), typeof(ServiceStatusSnapshot).GetProperty("EffectiveLaptopBehavior")!.PropertyType);
    }

    [Fact]
    public void ThermalControlContracts_DeclareClosedPolicyAndStatusValues()
    {
        Assert.Equal(
            ["MaintainDesiredState", "Strict"],
            Enum.GetNames<ThermalControlPolicy>());
        Assert.Equal(
            ["NotRequired", "UpgradeDisclosurePending", "Acknowledged"],
            Enum.GetNames<ThermalPolicyUpgradeDisclosureState>());
        Assert.Equal(
            [
                "Matched", "AwaitingObservation", "Converging", "Paused",
                "Suppressed", "External", "RestorePending",
                "ReconciliationUnavailable",
            ],
            Enum.GetNames<ThermalConvergenceState>());
        Assert.Equal(
            ["Performance", "Fans"],
            Enum.GetNames<ThermalComponent>());
    }

    [Fact]
    public void AdapterPowerState_ExperimentalExternalDoesNotClaimWattage()
    {
        Assert.Equal(10, (int)AdapterPowerState.ExperimentalExternal);
        Assert.DoesNotContain(
            "W",
            AdapterPowerState.ExperimentalExternal.ToString(),
            StringComparison.Ordinal);
    }

    [Fact]
    public void DeviceSubsystem_DeclaresOnlyTheClosedControlPlaneSubsystems()
    {
        Assert.Equal(
            ["Performance", "Fans", "Battery", "Lighting"],
            Enum.GetNames<DeviceSubsystem>());
    }

    [Fact]
    public void ServiceResponse_ExposesExactlyThreeTypedBodiesAndStatusEventHasNoRequestId()
    {
        Assert.Equal(
            new[]
            {
                "Archive", "Error", "ErrorCode", "RequestId", "Result", "Status", "Success", "Version",
            },
            typeof(ServiceResponse).GetProperties().Select(property => property.Name).Order());
        Assert.DoesNotContain(
            typeof(ServiceStatusEvent).GetProperties(),
            property => property.Name == "RequestId");
        Assert.Equal(
            typeof(ControlOperationResult),
            typeof(ServiceResponse).GetProperty("Result")!.PropertyType);
        Assert.Equal(
            typeof(DiagnosticArchive),
            typeof(ServiceResponse).GetProperty("Archive")!.PropertyType);
        Assert.Equal(
            typeof(ServiceResponseErrorCode?),
            typeof(ServiceResponse).GetProperty("ErrorCode")!.PropertyType);
    }

    [Fact]
    public void UnavailableCapabilities_ContainNoHardwareClaims()
    {
        DeviceCapabilities capabilities = DeviceCapabilities.Unavailable();

        Assert.Empty(capabilities.PerformancePresets);
        Assert.Empty(capabilities.FanModes);
        Assert.Empty(capabilities.LightingEffects);
        Assert.Empty(capabilities.ChargeLimits);
        Assert.False(capabilities.SupportsBatteryProtectionOff);
        Assert.False(capabilities.SupportsTemporaryFullCharge);
        Assert.Null(capabilities.KeyboardLightingLayoutId);
    }

    [Fact]
    public void ExportedMessageSurface_ContainsNoRawOrFirmwareCommandFields()
    {
        Type[] roots = [typeof(ServiceRequest), typeof(ServiceServerFrame)];
        HashSet<Type> visited = [];

        foreach (Type root in roots)
        {
            AssertSafeSurface(root, visited);
        }
    }

    private static void AssertDerivedTypes(
        Type baseType,
        params (Type Type, string Discriminator)[] expected)
    {
        JsonPolymorphicAttribute polymorphic = Assert.Single(
            baseType.GetCustomAttributes<JsonPolymorphicAttribute>());
        Assert.NotNull(polymorphic.TypeDiscriminatorPropertyName);
        JsonDerivedTypeAttribute[] actual =
            baseType.GetCustomAttributes<JsonDerivedTypeAttribute>().ToArray();
        Assert.Equal(expected.Length, actual.Length);
        foreach ((Type type, string discriminator) in expected)
        {
            Assert.Contains(actual, attribute =>
                attribute.DerivedType == type
                && string.Equals(attribute.TypeDiscriminator?.ToString(), discriminator, StringComparison.Ordinal));
        }
    }

    private static void AssertSafeSurface(
        Type type,
        HashSet<Type> visited,
        bool allowBoundedTypedBytes = false)
    {
        type = Nullable.GetUnderlyingType(type) ?? type;
        if (type.IsArray)
        {
            if (type.GetElementType() == typeof(byte))
            {
                Assert.True(allowBoundedTypedBytes);
                return;
            }
            AssertSafeSurface(type.GetElementType()!, visited);
            return;
        }

        if (type.IsGenericType)
        {
            Type definition = type.GetGenericTypeDefinition();
            Assert.NotEqual(typeof(Memory<>), definition);
            Assert.NotEqual(typeof(ReadOnlyMemory<>), definition);
            foreach (Type argument in type.GetGenericArguments())
            {
                AssertSafeSurface(argument, visited);
            }
        }

        if (!visited.Add(type) || type.Namespace != typeof(ServiceRequest).Namespace)
        {
            return;
        }

        Assert.NotEqual(typeof(IntPtr), type);
        foreach (PropertyInfo property in type.GetProperties(BindingFlags.Instance | BindingFlags.Public))
        {
            Assert.DoesNotContain(
                property.Name,
                ["transactionId", "commandClass", "commandId"],
                StringComparer.OrdinalIgnoreCase);
            AssertSafeSurface(
                property.PropertyType,
                visited,
                allowBoundedTypedBytes:
                    (type == typeof(DiagnosticArchive)
                        && property.Name == nameof(DiagnosticArchive.ZipBytes))
                    || (type == typeof(PushAmbientLightingFrameRequest)
                        && property.Name == nameof(PushAmbientLightingFrameRequest.RgbBytes)));
        }

        foreach (JsonDerivedTypeAttribute derived in type.GetCustomAttributes<JsonDerivedTypeAttribute>())
        {
            AssertSafeSurface(derived.DerivedType, visited);
        }
    }
}
