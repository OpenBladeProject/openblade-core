using System.Buffers.Binary;
using System.Collections.Frozen;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.Json.Serialization.Metadata;

namespace OpenBlade.Contracts;

public static class OpenBladeIpc
{
    // Protocol 85 adds the cooling-pad Auto fan mode and its profile.
    // Protocol 86 adds the HyperBoost Turbo base-mode slot and entry restriction
    // (RZ09-0510), and admits HyperBoost with manual fans.
    // Protocol 87 adds the Session Agent's advisory Windows Dynamic Lighting
    // report and the matching status field.
    // Protocol 88 adds Intel CPU power limits, firmware Gaming-mode GPU overclock,
    // local dimming capability and state, and the local dimming Clear request.
    // Protocol 89 adds the RZ09-0530 keyboard-MCU edition for regional key maps.
    // Protocol 90 reports cooling-pad lighting left in place while OpenBlade controls the fan.
    // Protocol 91 reports keyboard effects that have no firmware readback (RZ09-0370).
    // Protocol 92 adds cooling-pad settings to power and application profiles.
    // Protocol 93 adds the read-only firmware GPU mode and native panel mode readouts.
    // Protocol 94 admits GPU Boost in Custom levels and combinations, and a confirmed Custom
    // state whose levels are unknown; fields and types are unchanged.
    // Protocol 95 adds the reason why every laptop control stays off while the service runs.
    public const int ProtocolVersion = 95;
    public const int ReadOnlyCompatibilityProtocolVersion = 51;
    public const int MaximumMessageBytes = 64 * 1024;
    public const int MaximumDiagnosticArchiveBytes = 16 * 1024 * 1024;
    public const int MaximumDiagnosticResponseBytes = 24 * 1024 * 1024;
    public const string PipeName = "OpenBlade.Service.v2";
}

public sealed class IpcProtocolVersionMismatchException : IOException
{
    public IpcProtocolVersionMismatchException(int expectedVersion, int actualVersion)
        : base("IPC protocol version is unsupported.")
    {
        ExpectedVersion = expectedVersion;
        ActualVersion = actualVersion;
    }

    public int ExpectedVersion { get; }

    public int ActualVersion { get; }
}

public static class IpcMessageCodec
{
    private static readonly JsonSerializerOptions SerializerOptions =
        CreateSerializerOptions(protocol51Projection: false);
    private static readonly JsonSerializerOptions Protocol51SerializerOptions =
        CreateSerializerOptions(protocol51Projection: true);

    public static Task WriteRequestAsync(
        Stream stream,
        ServiceRequest request,
        CancellationToken token)
        => WriteRequestAsync(stream, request, token, timing: null);

    internal static Task WriteRequestAsync(
        Stream stream,
        ServiceRequest request,
        CancellationToken token,
        IpcRequestWriteTiming? timing)
    {
        ValidateRequest(request);
        return WriteFramedAsync<ServiceRequest>(stream, request, token, timing: timing);
    }

    public static async Task<ServiceRequest> ReadRequestAsync(
        Stream stream,
        CancellationToken token)
    {
        ServiceRequest request = await ReadFramedAsync<ServiceRequest>(stream, token)
            .ConfigureAwait(false);
        ValidateRequest(request);
        return request;
    }

    public static async Task<ServiceRequest> ReadRequestWithProtocol51CompatibilityAsync(
        Stream stream,
        CancellationToken token)
    {
        ServiceRequest request = await ReadFramedAsync<ServiceRequest>(
                stream,
                token,
                allowProtocol51: true)
            .ConfigureAwait(false);
        if (request.Version == OpenBladeIpc.ProtocolVersion)
        {
            ValidateRequest(request);
            return request;
        }

        if (request.Version != OpenBladeIpc.ReadOnlyCompatibilityProtocolVersion
            || request.RequestId == Guid.Empty)
        {
            throw new InvalidDataException("IPC request body is invalid.");
        }

        return request;
    }

    public static Task WriteServerFrameAsync(
        Stream stream,
        ServiceServerFrame frame,
        CancellationToken token)
    {
        ValidateServerFrame(frame);
        return WriteFramedAsync<ServiceServerFrame>(stream, frame, token);
    }

    public static async Task<ServiceServerFrame> ReadServerFrameAsync(
        Stream stream,
        CancellationToken token)
    {
        ServiceServerFrame frame = await ReadFramedAsync<ServiceServerFrame>(stream, token)
            .ConfigureAwait(false);
        ValidateServerFrame(frame);
        return frame;
    }

    public static async Task<ServiceServerFrame> ReadDiagnosticArchiveFrameAsync(
        Stream stream,
        CancellationToken token)
    {
        ServiceServerFrame frame = await ReadFramedAsync<ServiceServerFrame>(
                stream, token, maximumMessageBytes: OpenBladeIpc.MaximumDiagnosticResponseBytes)
            .ConfigureAwait(false);
        ValidateServerFrame(frame);
        return frame;
    }

    public static Task WriteProtocol51ReadOnlyServerFrameAsync(
        Stream stream,
        ServiceServerFrame frame,
        CancellationToken token)
    {
        ValidateServerFrame(frame);
        ServiceServerFrame projected = frame switch
        {
            ServiceResponse response => response with
            {
                Version = OpenBladeIpc.ReadOnlyCompatibilityProtocolVersion,
                Result = response.Result is null ? null : response.Result with
                {
                    HyperBoostRestoredPerformance = response.Result.HyperBoostRestoredPerformance is { } restored
                        && IsProtocol51PerformancePreset(restored) ? restored : null,
                },
                Status = response.Status is null
                    ? null
                    : ProjectProtocol51ReadOnlyStatus(response.Status),
            },
            ServiceStatusEvent statusEvent => statusEvent with
            {
                Version = OpenBladeIpc.ReadOnlyCompatibilityProtocolVersion,
                Status = ProjectProtocol51ReadOnlyStatus(statusEvent.Status),
            },
            _ => throw new InvalidDataException("IPC server frame body is invalid."),
        };
        return WriteFramedAsync(
            stream,
            projected,
            token,
            Protocol51SerializerOptions);
    }

    // Internal for the candidate-receipt fixtures in OpenBlade.Setup.Tests, which compare
    // the native readiness serializer with this framing and write malformed frames.
    internal static async Task WriteFramedAsync<T>(
        Stream stream,
        T message,
        CancellationToken cancellationToken,
        JsonSerializerOptions? serializerOptions = null,
        IpcRequestWriteTiming? timing = null)
    {
        ArgumentNullException.ThrowIfNull(stream);
        ArgumentNullException.ThrowIfNull(message);
        byte[] payload;
        try
        {
            payload = JsonSerializer.SerializeToUtf8Bytes(
                message,
                serializerOptions ?? SerializerOptions);
        }
        catch (JsonException exception)
        {
            throw InvalidBody(exception);
        }
        catch (NotSupportedException exception)
        {
            throw new InvalidDataException("IPC message body is invalid.", exception);
        }

        int maximum = serializerOptions is null && message is ServiceResponse { Archive: not null }
            ? OpenBladeIpc.MaximumDiagnosticResponseBytes : OpenBladeIpc.MaximumMessageBytes;
        if (payload.Length > maximum)
        {
            throw new InvalidDataException(maximum == OpenBladeIpc.MaximumMessageBytes
                ? "IPC message exceeds the 64 KiB limit."
                : "Diagnostic response exceeds the 24 MiB limit.");
        }

        byte[] prefix = new byte[sizeof(int)];
        BinaryPrimitives.WriteInt32LittleEndian(prefix, payload.Length);
        try
        {
            timing?.Header.Begin(cancellationToken);
            await stream.WriteAsync(prefix, cancellationToken).ConfigureAwait(false);
            timing?.Header.End(cancellationToken, succeeded: true);
            timing?.Body.Begin(cancellationToken);
            await stream.WriteAsync(payload, cancellationToken).ConfigureAwait(false);
            timing?.Body.End(cancellationToken, succeeded: true);
            timing?.Flush.Begin(cancellationToken);
            await stream.FlushAsync(cancellationToken).ConfigureAwait(false);
            timing?.Flush.End(cancellationToken, succeeded: true);
        }
        catch
        {
            timing?.FailPending(cancellationToken);
            throw;
        }
    }

    private static async Task<T> ReadFramedAsync<T>(
        Stream stream,
        CancellationToken cancellationToken,
        bool allowProtocol51 = false,
        int maximumMessageBytes = OpenBladeIpc.MaximumMessageBytes)
    {
        ArgumentNullException.ThrowIfNull(stream);
        byte[] prefix = new byte[sizeof(int)];
        await stream.ReadExactlyAsync(prefix, cancellationToken).ConfigureAwait(false);
        int length = BinaryPrimitives.ReadInt32LittleEndian(prefix);
        if (length <= 0 || length > maximumMessageBytes)
        {
            throw new InvalidDataException("IPC message length is invalid.");
        }

        byte[] payload = new byte[length];
        await stream.ReadExactlyAsync(payload, cancellationToken).ConfigureAwait(false);
        try
        {
            IpcJsonValidation.ValidateNoDuplicateMembers(payload);
            ValidatePayloadVersion(payload, allowProtocol51);
            T message = JsonSerializer.Deserialize<T>(payload, SerializerOptions)
                ?? throw new InvalidDataException("IPC message body is invalid.");
            if (length > OpenBladeIpc.MaximumMessageBytes
                && message is not ServiceResponse { Archive: not null })
            {
                throw new InvalidDataException("Only a diagnostic archive may use the larger response limit.");
            }
            return message;
        }
        catch (JsonException exception)
        {
            throw InvalidBody(exception);
        }
        catch (NotSupportedException exception)
        {
            throw new InvalidDataException("IPC message body is invalid.", exception);
        }
        catch (ArgumentException exception)
        {
            throw new InvalidDataException("IPC message body is invalid.", exception);
        }
    }

    private static void ValidateRequest(ServiceRequest? request)
    {
        if (request is null)
        {
            throw new InvalidDataException("IPC request is missing.");
        }

        ValidateVersion(request.Version);
        if (request.RequestId == Guid.Empty)
        {
            throw new InvalidDataException("IPC request ID is missing.");
        }

        bool validBody = request switch
        {
            GetStatusRequest => true,
            SetCoolingPadSettingsRequest set => CoolingPadSettings.IsWellFormed(set.Settings),
            SetCoolingPadDemandLeaseRequest lease => lease.LeaseId != Guid.Empty
                && CoolingPadSettings.ValidRpm(lease.Rpm) && lease.DurationSeconds is >= 1 and <= 30,
            RemoveCoolingPadDemandLeaseRequest lease => lease.LeaseId != Guid.Empty,
            ReadCoolingPadStatusRequest or ReleaseCoolingPadControlRequest => true,
            ObserveStateRequest observe =>
                (observe.RequestedLiveReadings & ~LiveReadingSensors.All) == 0,
            SubscribeStatusRequest => true,
            ExportDiagnosticsRequest => true,
            UpdateProfilesRequest update => update.Profiles is not null
                && ValidWindowsPowerModes(update.Profiles.WindowsPowerModes)
                && LegacyWindowsPowerModesAreClear(update.Profiles)
                && ValidApplicationProfiles(update.Profiles.ApplicationProfiles)
                && ValidProfileDisplays(update.Profiles)
                && ValidCoolingPadProfiles(update.Profiles),
            ReportApplicationContextRequest report => report.InstanceId != Guid.Empty
                && report.Sequence > 0
                && (report.ExecutablePath is null
                    || ValidApplicationExecutablePath(report.ExecutablePath)),
            ReportWindowsDynamicLightingAdvisoryRequest report =>
                report.Advisory is WindowsDynamicLightingAdvisory.Off
                    or WindowsDynamicLightingAdvisory.MayControl
                && WindowsDynamicLightingLampArrays.Find(report.ModelNumber) is { } profile
                && string.Equals(profile.ModelNumber, report.ModelNumber, StringComparison.Ordinal),
            SetPerformanceOverrideRequest set =>
                set.Value is null
                || set.Value.IsWellFormed(),
            SetHyperBoostRequest => true,
            SetBatterySaverFanStopRequest => true,
            SetFanStopModeRequest set => Enum.IsDefined(set.Mode),
            SetFanStopSettingsRequest set => FanStopSettings.IsWellFormed(set.Settings),
            ResumeAutomaticFanStopRequest => true,
            SetGpuClockTuningRequest set =>
                GpuClockTuningSettings.IsWellFormed(set.Value)
                && Enum.IsDefined(set.Lifetime),
            SetCpuTuningRequest set =>
                Enum.IsDefined(set.Target)
                && set.Settings is { IsWellFormed: true, IsConfigured: true },
            ObserveCpuTuningRequest => true,
            RestoreCpuTuningRequest restore => Enum.IsDefined(restore.Target),
            ValidatePadlessHyperBoostLifecycleRequest validate =>
                Enum.IsDefined(validate.Scenario)
                && validate.ValidationRunId != Guid.Empty
                && IsHex(validate.ExpectedSourceRevision, 40)
                && IsHex(validate.ExpectedServiceAssemblySha256, 64)
                && IsHex(validate.ExpectedAdmissionManifestSha256, 64),
            ValidateThermalExternalDriftRequest validate =>
                validate.ValidationRunId != Guid.Empty
                && IsHex(validate.ExpectedSourceRevision, 40)
                && IsHex(validate.ExpectedServiceAssemblySha256, 64)
                && IsHex(validate.ExpectedProtocolAssemblySha256, 64)
                && IsHex(validate.ExpectedProductionFixtureSha256, 64),
            CyclePerformanceShortcutRequest cycle => Enum.IsDefined(cycle.Source),
            SetPerformanceShortcutPreviewRequest preview =>
                preview.SessionId != Guid.Empty
                && preview.Generation > 0
                && (preview.Preset is null || Enum.IsDefined(preview.Preset.Value)),
            SetFanOverrideRequest set =>
                set.Value is null
                    ? set.Settings is null
                    : Enum.IsDefined(set.Value.Value)
                        && set.Value.Value != FanMode.Stop
                        && Enum.IsDefined(set.Value.Lifetime)
                        && (set.Settings is null
                            || set.Settings.Mode == set.Value.Value),
            SetLightingOverrideRequest set =>
                set.Value is null
                || set.Value.Value is not null
                    && Enum.IsDefined(set.Value.Lifetime)
                    && LightingSettingsValidation.IsWellFormed(set.Value.Value),
            SetIndependentLightingOverrideRequest set =>
                set.Value is null
                || set.Value.Value is { IsWellFormed: true }
                    && Enum.IsDefined(set.Value.Lifetime),
            StepKeyboardBrightnessRequest step =>
                Enum.IsDefined(step.Direction)
                && Enum.IsDefined(step.Lifetime),
            SetDisplayBrightnessHidUsageRequest set =>
                Enum.IsDefined(set.Usage),
            SetKeyboardLightingControlModeRequest set => Enum.IsDefined(set.Mode),
            SetExternalLightingOverridePolicyRequest => true,
            SetLightingRefreshRateRequest set => Enum.IsDefined(set.RefreshRate),
            SetFirmwareCompatibilityOverrideRequest => true,
            SetExperimentalFeaturesRequest => true,
            ResumeExperimentalWritesRequest => true,
            ApplySettingsAfterSetAsideRequest => true,
            ReapplyChangedSettingsRequest => true,
            RecoverHyperBoostRestoreRequest => true,
            SetThermalControlPolicyRequest set => Enum.IsDefined(set.Policy),
            AcknowledgeThermalPolicyUpgradeDisclosureRequest => true,
            SetLightingSuppressionRequest set => Enum.IsDefined(set.Reason),
            PulseReactiveKeyRequest pulse =>
                pulse.Pulse.MatrixSlot <= ReactiveKeyPulse.MaximumMatrixSlot,
            PushAmbientLightingFrameRequest ambient => ambient.RgbBytes is not null
                && AmbientLightingFrame.IsWellFormedRgbBytes(ambient.RgbBytes),
            PushUniformLightingFrameRequest uniform => uniform.Frame is not null,
            SetPlaybackMuteIndicatorRequest => true,
            SetBatteryPolicyRequest set => set.Value is not null,
            SetBatteryProtectionRequest => true,
            SetFullChargeOverrideRequest => true,
            ApplyOneShotLaptopControlRequest apply =>
                apply.Value is not null && apply.Value.IsWellFormed(),
            ClearLocalDimmingRequest => true,
            ReportSessionPowerTransitionRequest report =>
                report.InstanceId != Guid.Empty
                && report.InstanceStartedQpc > 0
                && report.Sequence > 0
                && report.TimestampQpc >= report.InstanceStartedQpc,
            ShutdownOpenBladeRequest => true,
            _ => false,
        };
        if (!validBody)
        {
            throw new InvalidDataException("IPC request body is invalid.");
        }
    }

    private static bool IsHex(string? value, int length) =>
        value is not null
        && value.Length == length
        && value.All(Uri.IsHexDigit);

    private static void ValidateServerFrame(ServiceServerFrame? frame)
    {
        if (frame is null)
        {
            throw new InvalidDataException("IPC server frame is missing.");
        }

        ValidateVersion(frame.Version);
        bool valid = frame switch
        {
            ServiceStatusEvent statusEvent => ValidateStatus(statusEvent.Status),
            ServiceResponse response => ValidateResponse(response),
            _ => false,
        };
        if (!valid)
        {
            throw new InvalidDataException("IPC server frame body is invalid.");
        }
    }

    private static bool ValidateResponse(ServiceResponse response)
    {
        if (response.RequestId == Guid.Empty)
        {
            return false;
        }

        int bodyCount = (response.Status is null ? 0 : 1)
            + (response.Result is null ? 0 : 1)
            + (response.Archive is null ? 0 : 1);
        bool valid = response.Success
            ? response.Error is null
                && response.ErrorCode is null
                && bodyCount == 1
            : !string.IsNullOrWhiteSpace(response.Error)
                && bodyCount == 0
                && (response.ErrorCode is null
                    || Enum.IsDefined(response.ErrorCode.Value));
        return valid
            && (response.Status is null || ValidateStatus(response.Status))
            && (response.Result?.CpuTuning is null || response.Result.CpuTuning.IsWellFormed)
            && (response.Archive is null || ValidateArchive(response.Archive));
    }

    private static bool ValidateArchive(DiagnosticArchive archive)
    {
        string fileName = archive.SuggestedFileName;
        byte[] bytes = archive.ZipBytes;
        return !string.IsNullOrWhiteSpace(fileName)
            && string.Equals(Path.GetFileName(fileName), fileName, StringComparison.Ordinal)
            && !fileName.Contains('/')
            && !fileName.Contains('\\')
            && fileName.IndexOfAny(Path.GetInvalidFileNameChars()) < 0
            && string.Equals(Path.GetExtension(fileName), ".zip", StringComparison.OrdinalIgnoreCase)
            && bytes is { Length: >= 4 and <= OpenBladeIpc.MaximumDiagnosticArchiveBytes }
            && bytes[0] == 0x50
            && bytes[1] == 0x4b
            && bytes[2] == 0x03
            && bytes[3] == 0x04;
    }

    private static bool ValidateStatus(ServiceStatusSnapshot? status)
    {
        if (status is null)
        {
            throw InvalidStatus("snapshot is missing");
        }

        if (!Enum.IsDefined(status.ObservationReason))
        {
            throw InvalidStatus("observation reason is invalid");
        }

        if (!Enum.IsDefined(status.ControlsOffReason))
        {
            throw InvalidStatus("controls-off reason is invalid");
        }

        if (status.FanStopStatus is not { } fanStop
            || !Enum.IsDefined(fanStop.RequestedMode)
            || !Enum.IsDefined(fanStop.State)
            || !Enum.IsDefined(fanStop.UnavailableReason)
            || !FanStopSettings.IsWellFormed(fanStop.Settings)
            || !Enum.IsDefined(fanStop.AutomationState)
            || !Enum.IsDefined(fanStop.AutomationPauseReason)
            || fanStop.State is FanStopState.Unavailable or FanStopState.RecoveryRequired
                && (fanStop.CanStop || fanStop.CanReturnToAutomatic)
            || fanStop.CanReturnToAutomatic && fanStop.State is not
                (FanStopState.Stopped or FanStopState.Starting or FanStopState.ReturningToAutomatic))
        {
            throw InvalidStatus("fan-stop status is invalid");
        }

        if (status.CpuTuning is { IsWellFormed: false })
        {
            throw InvalidStatus("CPU tuning state is invalid");
        }

        if (status.GpuMode is { IsWellFormed: false }
            || status.NativePanelMode is { IsWellFormed: false })
        {
            throw InvalidStatus("GPU mode or native panel mode is invalid");
        }

        if (status.Revision < 0)
        {
            throw InvalidStatus("revision must be nonnegative");
        }

        if (status.PotentialControllers is null)
        {
            throw InvalidStatus("potential-controller collection is missing");
        }

        if (status.PotentialControllers.Count > 16)
        {
            throw InvalidStatus("potential-controller collection exceeds 16 entries");
        }

        SortedCollectionStatus potentialControllerStatus = ValidateSortedUnique(
            status.PotentialControllers,
            StringComparer.Ordinal);
        if (potentialControllerStatus == SortedCollectionStatus.Duplicate)
        {
            throw InvalidStatus("potential-controller collection contains duplicates");
        }

        if (potentialControllerStatus == SortedCollectionStatus.Unsorted)
        {
            throw InvalidStatus("potential-controller collection is not ordinally sorted");
        }

        if (status.HyperBoostBlockingControllers is { } thermalBlockers)
        {
            if (thermalBlockers.Count > 16)
            {
                throw InvalidStatus("HyperBoost blocker collection exceeds 16 entries");
            }

            SortedCollectionStatus blockerStatus = ValidateSortedUnique(
                thermalBlockers,
                StringComparer.Ordinal);
            if (blockerStatus != SortedCollectionStatus.Valid
                || thermalBlockers.Any(controller =>
                    !status.PotentialControllers.Contains(controller, StringComparer.OrdinalIgnoreCase)))
            {
                throw InvalidStatus("HyperBoost blocker collection is invalid");
            }
        }

        if (status.ExternalChanges is null)
        {
            throw InvalidStatus("external-change collection is missing");
        }

        if (status.ExternalChanges.Count > 4)
        {
            throw InvalidStatus("external-change collection exceeds four entries");
        }

        if (!status.ExternalChanges.All(Enum.IsDefined))
        {
            throw InvalidStatus("external-change collection contains an unknown subsystem");
        }

        SortedCollectionStatus externalChangeStatus = ValidateSortedUnique(
            status.ExternalChanges,
            Comparer<DeviceSubsystem>.Default);
        if (externalChangeStatus == SortedCollectionStatus.Duplicate)
        {
            throw InvalidStatus("external-change collection contains duplicates");
        }

        if (externalChangeStatus == SortedCollectionStatus.Unsorted)
        {
            throw InvalidStatus("external-change collection is not sorted");
        }

        if (status.UnconfirmedWrites is null)
        {
            throw InvalidStatus("unconfirmed-write collection is missing");
        }

        if (status.UnconfirmedWrites.Count > 4)
        {
            throw InvalidStatus("unconfirmed-write collection exceeds four entries");
        }

        if (!status.UnconfirmedWrites.All(Enum.IsDefined))
        {
            throw InvalidStatus("unconfirmed-write collection contains an unknown subsystem");
        }

        SortedCollectionStatus unconfirmedWriteStatus = ValidateSortedUnique(
            status.UnconfirmedWrites,
            Comparer<DeviceSubsystem>.Default);
        if (unconfirmedWriteStatus == SortedCollectionStatus.Duplicate)
        {
            throw InvalidStatus("unconfirmed-write collection contains duplicates");
        }

        if (unconfirmedWriteStatus == SortedCollectionStatus.Unsorted)
        {
            throw InvalidStatus("unconfirmed-write collection is not sorted");
        }

        if (status.Message is null)
        {
            throw InvalidStatus("message is missing");
        }

        if (status.Profiles is null)
        {
            throw InvalidStatus("profile set is missing");
        }

        if (!ValidWindowsPowerModes(status.Profiles.WindowsPowerModes))
        {
            throw InvalidStatus("Windows power mode associations are malformed");
        }
        if (!ValidApplicationProfiles(status.Profiles.ApplicationProfiles)
            || status.ActiveApplicationProfileId.HasValue
                && !status.Profiles.ApplicationProfiles.Any(profile =>
                    profile.Id == status.ActiveApplicationProfileId.Value && profile.Enabled))
        {
            throw InvalidStatus("application profile state is invalid");
        }
        if (!ValidProfileDisplays(status.Profiles))
        {
            throw InvalidStatus("display profile state is invalid");
        }
        if (!ValidCoolingPadProfiles(status.Profiles))
        {
            throw InvalidStatus("cooling pad profile state is invalid");
        }
        if (status.EffectiveLaptopBehavior is null)
        {
            throw InvalidStatus("effective laptop behavior is missing");
        }

        if (!LegacyWindowsPowerModesAreClear(status.Profiles))
        {
            throw InvalidStatus("legacy Windows power mode fields are not allowed");
        }

        if (!ValidThxAudioProfiles(status.Profiles))
        {
            throw InvalidStatus("THX audio profiles are malformed");
        }

        if (status.DesiredState is null)
        {
            throw InvalidStatus("desired state is missing");
        }

        if (!ValidProfileLighting(status.Profiles)
            || status.DesiredState.Lighting is null
            || !Enum.IsDefined(status.DesiredState.Lighting.Source)
            || !LightingSettingsValidation.IsWellFormed(
                status.DesiredState.Lighting.Value)
            || status.ConfirmedState?.Lighting is { } confirmedLighting
                && !LightingSettingsValidation.IsWellFormed(confirmedLighting)
            || status.LightingOverride is { } lightingOverride
                && (!Enum.IsDefined(lightingOverride.Lifetime)
                    || !LightingSettingsValidation.IsWellFormed(
                        lightingOverride.Value)))
        {
            throw InvalidStatus("lighting state is malformed");
        }

        if (!ValidPerformanceState(
                status.DesiredState.Performance.Value,
                status.DesiredState.CustomPerformance))
        {
            throw InvalidStatus("desired performance state is inconsistent");
        }

        if (status.DesiredState.GpuClockTuning is { } gpuClockTuning
            && !GpuClockTuningSettings.IsWellFormed(gpuClockTuning))
        {
            throw InvalidStatus("desired GPU clock tuning state is inconsistent");
        }

        if (status.ConfirmedState is { } confirmed
            // Custom can be confirmed while its levels are not ones OpenBlade can report.
            && !(confirmed is { Performance: PerformancePreset.Custom, CustomPerformance: null })
            && !ValidPerformanceState(
                confirmed.Performance,
                confirmed.CustomPerformance))
        {
            throw InvalidStatus("confirmed performance state is inconsistent");
        }

        if (!Enum.IsDefined(status.PadlessHyperBoostEligibility))
        {
            throw InvalidStatus("pad-less HyperBoost eligibility is unknown");
        }

        if (status.ConfirmedState is { HyperBoostActive: true } hyperBoost
            && (status.Capabilities?.HyperBoostAccess is not (
                    DeviceFeatureAccess.ObservedOnly
                    or DeviceFeatureAccess.ReadOnly
                    or DeviceFeatureAccess.ReadWrite)
                || hyperBoost.Performance is not null
                // Synapse can run mode 7 with manual fans (RZ09-0510); exit then
                // confirms Automatic fans.
                || hyperBoost.Fans is not (FanMode.Automatic or FanMode.Fixed)))
        {
            throw InvalidStatus("confirmed HyperBoost state is inconsistent");
        }

        if (status.ConfirmedState?.GpuClockOffsets is { } gpuClockOffsets
            && !gpuClockOffsets.IsWellFormed)
        {
            throw InvalidStatus("confirmed GPU clock-offset state is inconsistent");
        }

        if (status.PerformanceOverride is { } performanceOverride
            && !performanceOverride.IsWellFormed())
        {
            throw InvalidStatus("performance override is malformed");
        }

        if (status.PerformanceShortcutPreview is { } preview
            && (preview.SessionId == Guid.Empty
                || preview.Generation <= 0
                || !Enum.IsDefined(preview.Preset)))
        {
            throw InvalidStatus("performance-shortcut preview is malformed");
        }

        if (!Enum.IsDefined(status.ActivePowerSource))
        {
            throw InvalidStatus("active power source is unknown");
        }

        if (!Enum.IsDefined(status.LightingRendererOwnership))
        {
            throw InvalidStatus("lighting-renderer ownership is unknown");
        }

        if (!Enum.IsDefined(status.KeyboardLightingControlMode))
        {
            throw InvalidStatus("keyboard-lighting control mode is unknown");
        }

        if (!Enum.IsDefined(status.WindowsDynamicLightingAdvisory))
        {
            throw InvalidStatus("Windows Dynamic Lighting advisory is unknown");
        }

        if (!Enum.IsDefined(status.LightingRefreshRate))
        {
            throw InvalidStatus("lighting refresh rate is unknown");
        }

        if (!Enum.IsDefined(status.ControlAccess))
        {
            throw InvalidStatus("session control access is unknown");
        }

        if (!Enum.IsDefined(status.DisplayBrightnessHidAvailability))
        {
            throw InvalidStatus("display-brightness HID availability is unknown");
        }

        if (status.FunctionKeyPrimary is { } functionKeyPrimary
            && !Enum.IsDefined(functionKeyPrimary))
        {
            throw InvalidStatus("function-key primary mode is unknown");
        }

        if (status.BatteryHealth is { } batteryHealth
            && (batteryHealth.DesignCapacityMilliwattHours is <= 0 or > 1_000_000
                || batteryHealth.FullChargeCapacityMilliwattHours
                    is <= 0 or > 1_000_000
                || batteryHealth.FullChargeCapacityMilliwattHours
                    > batteryHealth.DesignCapacityMilliwattHours * 2L))
        {
            throw InvalidStatus("battery-health capacities are outside the valid range");
        }

        if (status.LightingSuppressions is { } suppressions
            && (suppressions.Count > 2
                || suppressions.Any(reason => !Enum.IsDefined(reason))
                || ValidateSortedUnique(
                    suppressions,
                    Comparer<LightingSuppressionReason>.Default)
                    != SortedCollectionStatus.Valid))
        {
            throw InvalidStatus("lighting-suppression collection is malformed");
        }

        if (status.ThermalConvergence is { } thermalConvergence)
        {
            if (!Enum.IsDefined(thermalConvergence.Policy))
            {
                throw InvalidStatus("thermal-control policy is unknown");
            }

            if (!Enum.IsDefined(thermalConvergence.Disclosure))
            {
                throw InvalidStatus("thermal-policy disclosure state is unknown");
            }

            if (!Enum.IsDefined(thermalConvergence.State))
            {
                throw InvalidStatus("thermal-convergence state is unknown");
            }

            if (!Enum.IsDefined(thermalConvergence.Reason))
            {
                throw InvalidStatus("thermal-convergence reason is unknown");
            }

            if (thermalConvergence.AffectedComponents is null)
            {
                throw InvalidStatus("thermal-convergence affected-component collection is missing");
            }

            if (thermalConvergence.AffectedComponents.Count > 2)
            {
                throw InvalidStatus("thermal-convergence affected-component collection exceeds two entries");
            }

            if (!thermalConvergence.AffectedComponents.All(Enum.IsDefined))
            {
                throw InvalidStatus("thermal-convergence affected-component collection contains an unknown component");
            }

            SortedCollectionStatus affectedComponentStatus = ValidateSortedUnique(
                thermalConvergence.AffectedComponents,
                Comparer<ThermalComponent>.Default);
            if (affectedComponentStatus == SortedCollectionStatus.Duplicate)
            {
                throw InvalidStatus("thermal-convergence affected-component collection contains duplicates");
            }

            if (affectedComponentStatus == SortedCollectionStatus.Unsorted)
            {
                throw InvalidStatus("thermal-convergence affected-component collection is not sorted");
            }
        }

        if (!CoolingPadStatusSnapshot.IsWellFormed(status.CoolingPad))
        {
            throw InvalidStatus("cooling-pad status is malformed");
        }

        if (status.Capabilities is { IsWellFormed: false })
        {
            throw InvalidStatus("capability collections are malformed");
        }

        if (string.IsNullOrWhiteSpace(status.ServiceVersion))
        {
            throw InvalidStatus("service version is missing");
        }

        if (status.ServiceVersion.Length > 64)
        {
            throw InvalidStatus("service version exceeds 64 characters");
        }

        if (!string.Equals(
                status.ServiceVersion,
                status.ServiceVersion.Trim(),
                StringComparison.Ordinal))
        {
            throw InvalidStatus("service version contains surrounding whitespace");
        }

        if (status.LiveReadings is not null && !ValidLiveReadings(status.LiveReadings))
        {
            throw InvalidStatus("live readings are outside the valid range");
        }

        return true;
    }

    private static InvalidDataException InvalidStatus(string reason) =>
        new($"IPC server status is invalid: {reason}.");

    private static bool ValidPerformanceState(
        PerformancePreset? performance,
        CustomPerformanceSettings? customPerformance) =>
        performance is null
            ? customPerformance is null
            : Enum.IsDefined(performance.Value)
                && (performance == PerformancePreset.Custom
                    ? CustomPerformanceSettings.IsWellFormed(customPerformance)
                    : customPerformance is null);

    private static bool ValidProfileLighting(ProfileSet profiles) =>
        profiles.PluggedIn is not null
        && LightingSettingsValidation.IsWellFormed(profiles.PluggedIn.Lighting)
        && profiles.Battery is not null
        && LightingSettingsValidation.IsWellFormed(profiles.Battery.Lighting)
        && profiles.UsbC is not null
        && LightingSettingsValidation.IsWellFormed(profiles.UsbC.Lighting);

    private static bool ValidWindowsPowerModes(
        WindowsPowerModeAssociations? associations) =>
        associations is not null
        && Enum.GetValues<PerformancePreset>().All(performance =>
            associations.ForPerformance(performance) is not { } mode
            || Enum.IsDefined(mode));

    private static bool LegacyWindowsPowerModesAreClear(ProfileSet profiles) =>
        profiles.PluggedIn?.WindowsPowerMode is null
        && profiles.Battery?.WindowsPowerMode is null
        && profiles.UsbC?.WindowsPowerMode is null;

    private static void ValidatePayloadVersion(
        ReadOnlySpan<byte> payload,
        bool allowProtocol51)
    {
        var reader = new Utf8JsonReader(payload);
        if (!reader.Read() || reader.TokenType != JsonTokenType.StartObject)
        {
            return;
        }

        while (reader.Read())
        {
            if (reader.TokenType == JsonTokenType.EndObject)
            {
                return;
            }
            if (reader.TokenType != JsonTokenType.PropertyName)
            {
                return;
            }

            string? propertyName = reader.GetString();
            if (!reader.Read())
            {
                return;
            }
            if (string.Equals(propertyName, "version", StringComparison.OrdinalIgnoreCase)
                && reader.TokenType == JsonTokenType.Number
                && reader.TryGetInt32(out int version))
            {
                if (allowProtocol51
                    && version == OpenBladeIpc.ReadOnlyCompatibilityProtocolVersion)
                {
                    return;
                }

                ValidateVersion(version);
                return;
            }

            reader.Skip();
        }
    }

    private static bool ValidLiveReadings(LiveReadings readings) =>
        readings.BatteryPowerFlowMilliwatts is null
            or >= -1_000_000 and <= 1_000_000
        && readings.Fan1Rpm is null or >= 0 and <= 20_000
        && readings.Fan2Rpm is null or >= 0 and <= 20_000
        && readings.CpuTemperatureCelsius is null or >= 0 and <= 115
        && readings.GpuTemperatureCelsius is null or >= 0 and <= 115;

    private static void ValidateVersion(int version)
    {
        if (version != OpenBladeIpc.ProtocolVersion)
        {
            throw new IpcProtocolVersionMismatchException(
                OpenBladeIpc.ProtocolVersion,
                version);
        }
    }

    private static bool HyperBoostWithManualFans(ConfirmedDeviceState state) =>
        state.HyperBoostActive == true && state.Fans != FanMode.Automatic;

    private static InvalidDataException InvalidBody(JsonException exception) =>
        new("IPC message body is invalid.", exception);

    private static ServiceStatusSnapshot ProjectProtocol51ReadOnlyStatus(
        ServiceStatusSnapshot status)
    {
        BatteryPolicy projectedPolicy = IsProtocol51BatteryLimit(
            status.Profiles.BatteryPolicy.ChargeLimitPercent)
                ? status.Profiles.BatteryPolicy
                : BatteryPolicy.Create(80);
        DeviceCapabilities? projectedCapabilities = status.Capabilities is null
            ? null
            : status.Capabilities with
            {
                FanSpeedRange = ProjectProtocol51FanRange(status.Capabilities.FanSpeedRange),
                FanModes = status.Capabilities.FanModes.Where(mode => mode != FanMode.Stop).ToHashSet(),
                PerformancePresets = status.Capabilities.PerformancePresets
                    .Where(IsProtocol51PerformancePreset)
                    .ToHashSet(),
                ObservedPowerSourceBehaviors = status.Capabilities.ObservedPowerSourceBehaviors
                    .Where(observation => IsProtocol51PerformancePreset(observation.SelectedPerformance))
                    .ToArray(),
                ChargeLimits = status.Capabilities.ChargeLimits
                    .Where(IsProtocol51BatteryLimit)
                    .ToHashSet(),
                // Protocol 85 fields have no protocol 51 representation.
                IntelCpuPowerLimit = null,
                FirmwareGamingGpuOverclockAccess = null,
                LocalDimming = null,
                GpuModeAccess = null,
                NativePanelModeAccess = null,
                SupportsIndependentLightingControls = false,
                CustomPerformance = ProjectProtocol51CustomCapabilities(
                    status.Capabilities.CustomPerformance),
                LightingEffects = IsProtocol51LightingLayout(
                    status.Capabilities.KeyboardLightingLayoutId)
                        ? status.Capabilities.LightingEffects
                        : status.Capabilities.LightingEffects
                            .Where(effect => effect != LightingEffect.Sequence)
                            .ToHashSet(),
                KeyboardLightingLayoutId = IsProtocol51LightingLayout(
                    status.Capabilities.KeyboardLightingLayoutId)
                        ? status.Capabilities.KeyboardLightingLayoutId
                        : null,
            };
        ConfirmedDeviceState? projectedConfirmedState = status.ConfirmedState is null
            ? null
            : status.ConfirmedState with
            {
                IndependentLighting = null,
                LocalDimmingActive = null,
                Battery = status.ConfirmedState.Battery is
                { ChargeLimitPercent: int confirmedLimit }
                    && !IsProtocol51BatteryLimit(confirmedLimit)
                        ? null
                        : status.ConfirmedState.Battery,
                // Protocol 51 refuses Custom without levels, so show that state as unknown.
                Performance = IsProtocol51CustomState(status.ConfirmedState.CustomPerformance)
                    && status.ConfirmedState is not { Performance: PerformancePreset.Custom, CustomPerformance: null }
                    && status.ConfirmedState.Performance is { } confirmedPerformance
                    && IsProtocol51PerformancePreset(confirmedPerformance)
                        ? confirmedPerformance : null,
                CustomPerformance = IsProtocol51CustomState(status.ConfirmedState.CustomPerformance)
                    ? status.ConfirmedState.CustomPerformance : null,
                Fans = status.ConfirmedState.Fans == FanMode.Stop
                    || status.ConfirmedState.CustomPerformance?.MaximumFans == true
                    || HyperBoostWithManualFans(status.ConfirmedState)
                    ? null : status.ConfirmedState.Fans,
                // Protocol 51 only knows HyperBoost with Automatic fans; show manual-fan
                // HyperBoost as unknown, which that read-only projection shows as off.
                HyperBoostActive = HyperBoostWithManualFans(status.ConfirmedState)
                    ? null : status.ConfirmedState.HyperBoostActive,
                Lighting = status.ConfirmedState.Lighting is { } confirmedLighting
                    && IsProtocol51LightingSetting(confirmedLighting)
                        ? confirmedLighting with { IndependentControls = null, ControlsKeyboardEffect = false }
                        : null,
            };

        return status with
        {
            WritesBlocked = true,
            Message = "OpenBlade was updated. Update or repair the app to restore hardware control.",
            Capabilities = projectedCapabilities,
            ConfirmedState = projectedConfirmedState,
            // Legacy desired/profile values are display placeholders only. Never
            // project an unrepresentable hardware observation as confirmed.
            Profiles = status.Profiles with
            {
                BatteryPolicy = projectedPolicy,
                PluggedIn = ProjectProtocol51Profile(status.Profiles.PluggedIn, PerformancePreset.Balanced),
                Battery = ProjectProtocol51Profile(status.Profiles.Battery, PerformancePreset.BatterySaver),
                UsbC = ProjectProtocol51Profile(status.Profiles.UsbC, PerformancePreset.Balanced),
            },
            DesiredState = status.DesiredState with
            {
                Fans = status.DesiredState.Fans with
                {
                    Value = status.DesiredState.Fans.Value == FanMode.Stop
                        ? status.BatterySaverFanStopStatus?.NormalFanControl?.Mode ?? FanMode.Automatic
                        : status.DesiredState.Fans.Value,
                },
                FanControl = ProjectProtocol51FanControl(status.DesiredState.FanControl?.Mode == FanMode.Stop
                    ? status.BatterySaverFanStopStatus?.NormalFanControl ?? FanControlSettings.Default
                    : status.DesiredState.FanControl),
                Performance = status.DesiredState.Performance with
                {
                    Value = IsProtocol51PerformancePreset(status.DesiredState.Performance.Value)
                        ? status.DesiredState.Performance.Value
                        : status.ActivePowerSource == PowerSource.Battery
                            ? PerformancePreset.BatterySaver : PerformancePreset.Balanced,
                    Source = IsProtocol51PerformancePreset(status.DesiredState.Performance.Value)
                        ? status.DesiredState.Performance.Source : SettingValueSource.PowerProfile,
                },
                Battery = new DesiredBatteryState(
                    IsProtocol51BatteryLimit(status.DesiredState.Battery.ConfiguredPolicy.ChargeLimitPercent)
                        ? status.DesiredState.Battery.ConfiguredPolicy
                        : projectedPolicy,
                    status.DesiredState.Battery.ProtectionEnabled,
                    status.DesiredState.Battery.TemporaryFullCharge),
                CustomPerformance = ProjectProtocol51CustomSettings(
                    status.DesiredState.CustomPerformance),
                Lighting = status.DesiredState.Lighting with
                {
                    Value = ProjectProtocol51LightingSetting(
                        status.DesiredState.Lighting.Value),
                },
            },
            FanControlOverride = ProjectProtocol51FanControl(status.FanControlOverride),
            PerformanceOverride = status.PerformanceOverride is { } performanceOverride
                && IsProtocol51PerformancePreset(performanceOverride.Value)
                ? performanceOverride with
                {
                    CustomPerformance = ProjectProtocol51CustomSettings(
                        performanceOverride.CustomPerformance),
                } : null,
            PerformanceShortcutPreview = status.PerformanceShortcutPreview is { } preview
                && IsProtocol51PerformancePreset(preview.Preset) ? preview : null,
            BatteryPolicyOverride = status.BatteryPolicyOverride is { } batteryOverride
                && IsProtocol51BatteryLimit(batteryOverride.ChargeLimitPercent)
                    ? batteryOverride
                    : null,
            LightingOverride = status.LightingOverride is { Value: { } overrideLighting }
                && IsProtocol51LightingSetting(overrideLighting)
                    ? status.LightingOverride with { Value = ProjectProtocol51LightingSetting(overrideLighting) }
                    : null,
            ThermalConvergence = null,
            HyperBoostBlockingControllers = null,
            ObservationReason = DeviceObservationReason.None,
            ControlsOffReason = ControlsOffReason.None,
            UnsupportedLaptop = false,
            CpuTuning = null,
            GpuMode = null,
            NativePanelMode = null,
        };

        static bool IsProtocol51BatteryLimit(int value) =>
            value is >= 50 and <= 80 && value % 5 == 0;
    }

    // Freeze the original six values. Future enum extensions must be reviewed
    // explicitly before they can enter the closed, read-only protocol 51 shape.
    private static bool IsProtocol51PerformancePreset(PerformancePreset preset) => preset is
        PerformancePreset.Silent or PerformancePreset.Balanced or PerformancePreset.Performance
        or PerformancePreset.BatterySaver or PerformancePreset.BatteryBalanced or PerformancePreset.Custom;

    private static bool IsProtocol51CustomState(CustomPerformanceSettings? settings) =>
        settings is null || !settings.MaximumFans
            && settings.Cpu != CustomPerformanceLevel.Boost
            && settings.Gpu != CustomPerformanceLevel.Boost
            && !(settings.Cpu == CustomPerformanceLevel.High
                && settings.Gpu == CustomPerformanceLevel.High);

    private static CustomPerformanceSettings? ProjectProtocol51CustomSettings(
        CustomPerformanceSettings? settings) => settings is null ? null
        : IsProtocol51CustomState(settings) ? settings
        : CustomPerformanceSettings.Default;

    private static PowerProfile ProjectProtocol51Profile(
        PowerProfile profile, PerformancePreset placeholder) =>
        profile with
        {
            Performance = IsProtocol51PerformancePreset(profile.Performance) ? profile.Performance : placeholder,
            CustomPerformance = ProjectProtocol51CustomSettings(profile.CustomPerformance),
            Lighting = ProjectProtocol51LightingSetting(profile.Lighting),
            ThxAudio = null,
            CoolingPad = null,
            FanControl = ProjectProtocol51FanControl(profile.FanControl),
        };

    // Values outside v51's closed numeric range are display placeholders only.
    // Never modify the live intent or manufacture confirmed hardware readback.
    private static FanSpeedRange? ProjectProtocol51FanRange(FanSpeedRange? range) =>
        range is null ? null
            : range.MinimumRpm > FanControlSettings.MaximumSpeedRpm ? null
            : range with { MaximumRpm = Math.Min(range.MaximumRpm, FanControlSettings.MaximumSpeedRpm) };

    private static FanControlSettings? ProjectProtocol51FanControl(FanControlSettings? settings) =>
        settings is null ? null : new FanControlSettings(
            settings.Mode == FanMode.Stop ? FanMode.Automatic : settings.Mode,
            Math.Min(settings.FixedSpeedRpm, FanControlSettings.MaximumSpeedRpm),
            new ManualFanCurve(
                settings.ManualCurve.Cpu.Select(point => new FanCurvePoint(
                    point.TemperatureCelsius, Math.Min(point.SpeedRpm, FanControlSettings.MaximumSpeedRpm))).ToArray(),
                settings.ManualCurve.Gpu.Select(point => new FanCurvePoint(
                    point.TemperatureCelsius, Math.Min(point.SpeedRpm, FanControlSettings.MaximumSpeedRpm))).ToArray(),
                settings.ManualCurve.UseHigherTemperatureForBoth));

    private static bool IsProtocol51LightingLayout(string? layoutId) =>
        layoutId is null
        || string.Equals(layoutId, KeyboardLightingLayoutIds.Rz09_0581, StringComparison.Ordinal)
        || string.Equals(layoutId, KeyboardLightingLayoutIds.Rz09_0528, StringComparison.Ordinal);

    private static bool IsProtocol51LightingSetting(LightingSettings settings) =>
        settings.Parameters is not SequenceLightingParameters sequence
        || IsProtocol51LightingLayout(sequence.LayoutId);

    // Frozen v51 profiles require valid lighting settings. Use a placeholder only
    // in this read-only projection; unrepresentable confirmed lighting stays unknown.
    private static LightingSettings ProjectProtocol51LightingSetting(LightingSettings settings) =>
        IsProtocol51LightingSetting(settings)
            ? settings with { IndependentControls = null, ControlsKeyboardEffect = false }
            : LightingSettingsFactory.Off() with { LogoMode = settings.LogoMode };

    private static bool ValidThxAudioProfiles(ProfileSet profiles) =>
        (profiles.PluggedIn.ThxAudio is null
            || ThxAudioProfileSettings.IsWellFormed(profiles.PluggedIn.ThxAudio))
        && (profiles.Battery.ThxAudio is null
            || ThxAudioProfileSettings.IsWellFormed(profiles.Battery.ThxAudio))
        && (profiles.UsbC.ThxAudio is null
            || ThxAudioProfileSettings.IsWellFormed(profiles.UsbC.ThxAudio));

    private static bool ValidApplicationProfiles(
        IReadOnlyList<ApplicationProfileDefinition>? profiles)
    {
        if (profiles is null || profiles.Count > ApplicationProfileDefinition.MaximumProfiles)
        {
            return false;
        }
        var ids = new HashSet<Guid>();
        var paths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        return profiles.All(profile => profile is not null
            && profile.Id != Guid.Empty
            && ids.Add(profile.Id)
            && !string.IsNullOrWhiteSpace(profile.Name)
            && profile.Name.Length <= ApplicationProfileDefinition.MaximumNameLength
            && !profile.Name.Any(char.IsControl)
            && Enum.IsDefined(profile.ActivationMode)
            && profile.Overrides?.IsConfigured == true
            && ValidApplicationOverrides(profile.Overrides)
            && ValidApplicationExecutablePath(profile.ExecutablePath)
            && paths.Add(profile.ExecutablePath));
    }

    private static bool ValidApplicationExecutablePath(string path)
    {
        try
        {
            return string.Equals(
                path,
                ApplicationProfileDefinition.NormalizeExecutablePath(path),
                StringComparison.Ordinal);
        }
        catch (Exception exception) when (exception is
            ArgumentException or NotSupportedException or PathTooLongException)
        {
            return false;
        }
    }

    private static bool ValidApplicationOverrides(ApplicationProfileOverrideSet overrides) =>
        ValidApplicationOverride(overrides.PluggedIn)
        && ValidApplicationOverride(overrides.Battery)
        && ValidApplicationOverride(overrides.UsbC);

    private static bool ValidApplicationOverride(ApplicationPowerProfileOverride? value) =>
        value is null
        || value.IsConfigured
        && (!value.Performance.HasValue || Enum.IsDefined(value.Performance.Value))
        && (value.CustomPerformance is null
            || CustomPerformanceSettings.IsWellFormed(value.CustomPerformance))
        && (value.GpuClockTuning is null
            || GpuClockTuningSettings.IsWellFormed(value.GpuClockTuning))
        && (!value.Fans.HasValue || Enum.IsDefined(value.Fans.Value))
        && (value.Lighting is null
            || LightingSettingsValidation.IsWellFormed(value.Lighting))
        && CoolingPadSettings.IsProfileEntry(value.CoolingPad)
        && ValidDisplay(value.Display);

    // Runs after ValidProfileDisplays has established that all three profiles exist.
    private static bool ValidCoolingPadProfiles(ProfileSet profiles) =>
        CoolingPadSettings.IsProfileEntry(profiles.PluggedIn.CoolingPad)
        && CoolingPadSettings.IsProfileEntry(profiles.Battery.CoolingPad)
        && CoolingPadSettings.IsProfileEntry(profiles.UsbC.CoolingPad);

    private static bool ValidProfileDisplays(ProfileSet profiles) =>
        profiles.PluggedIn is not null
        && profiles.Battery is not null
        && profiles.UsbC is not null
        && ValidDisplay(profiles.PluggedIn.Display)
        && ValidDisplay(profiles.Battery.Display)
        && ValidDisplay(profiles.UsbC.Display);

    private static bool ValidDisplay(DisplayProfileSettings? display) =>
        display?.BrightnessPercent is not > 100;

    private static CustomPerformanceCapabilities? ProjectProtocol51CustomCapabilities(
        CustomPerformanceCapabilities? capabilities)
    {
        if (capabilities is null)
        {
            return null;
        }
        HashSet<CustomPerformanceCombination> allowed = capabilities.AllowedCombinations
            .Where(combination => combination.Cpu != CustomPerformanceLevel.Boost
                && combination.Gpu != CustomPerformanceLevel.Boost
                && !(combination.Cpu == CustomPerformanceLevel.High
                    && combination.Gpu == CustomPerformanceLevel.High))
            .ToHashSet();
        return allowed.Count == 0 ? null : new(allowed);
    }

    private static JsonSerializerOptions CreateSerializerOptions(
        bool protocol51Projection)
    {
        var resolver = new DefaultJsonTypeInfoResolver();
        resolver.Modifiers.Add(typeInfo =>
        {
            if (protocol51Projection)
            {
                foreach (JsonPropertyInfo property in typeInfo.Properties.Where(property =>
                    property.Name.Equals("stopFansInBatterySaver", StringComparison.OrdinalIgnoreCase)
                    || property.Name.Equals("supportsBatterySaverFanStop", StringComparison.OrdinalIgnoreCase)
                    || property.Name.Equals("hasFanStopTrialEvidence", StringComparison.OrdinalIgnoreCase)
                    || property.Name.Equals("hasFanStopSourceEvidence", StringComparison.OrdinalIgnoreCase)
                    || property.Name.Equals("supportsFanStop", StringComparison.OrdinalIgnoreCase)
                    || property.Name.Equals("fanStopStatus", StringComparison.OrdinalIgnoreCase)
                    || property.Name.Equals("batterySaverFanStopStatus", StringComparison.OrdinalIgnoreCase)))
                {
                    property.ShouldSerialize = static (_, _) => false;
                }
            }
            if (protocol51Projection
                && (typeInfo.Type == typeof(ServiceStatusSnapshot)
                    || typeInfo.Type == typeof(ControlOperationResult)))
            {
                JsonPropertyInfo cpuTuning = typeInfo.Properties.Single(property =>
                    string.Equals(property.Name, "cpuTuning", StringComparison.OrdinalIgnoreCase));
                cpuTuning.ShouldSerialize = static (_, _) => false;
            }

            if (typeInfo.Type == typeof(ProfileSet))
            {
                JsonPropertyInfo windowsPowerModes = typeInfo.Properties.Single(property =>
                    string.Equals(
                        property.Name,
                        "windowsPowerModes",
                        StringComparison.OrdinalIgnoreCase));
                windowsPowerModes.IsRequired = true;
                if (protocol51Projection)
                {
                    typeInfo.Properties.Single(property => string.Equals(
                        property.Name, "applicationProfiles", StringComparison.OrdinalIgnoreCase))
                        .ShouldSerialize = static (_, _) => false;
                }
            }

            if (protocol51Projection && typeInfo.Type == typeof(WindowsPowerModeAssociations))
            {
                foreach (string member in new[] { "turbo", "maximumPower", "gaming", "creator" })
                {
                    typeInfo.Properties.Single(property => string.Equals(
                        property.Name, member, StringComparison.OrdinalIgnoreCase))
                        .ShouldSerialize = static (_, _) => false;
                }
            }

            if (protocol51Projection && typeInfo.Type == typeof(HyperBoostBaseModeCapabilities))
            {
                foreach (string member in new[] { "custom", "turbo", "coolingPadEntryBaseMode" })
                {
                    typeInfo.Properties.Single(property => string.Equals(
                        property.Name, member, StringComparison.OrdinalIgnoreCase))
                        .ShouldSerialize = static (_, _) => false;
                }
            }

            if (protocol51Projection
                && (typeInfo.Type == typeof(CustomPerformanceSettings)
                    || typeInfo.Type == typeof(CustomPerformanceCapabilities)))
            {
                string propertyName = typeInfo.Type == typeof(CustomPerformanceSettings)
                    ? "maximumFans" : "supportsMaximumFans";
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, propertyName, StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
            }

            if (protocol51Projection
                && typeInfo.Type == typeof(ConfirmedDeviceState))
            {
                // Protocol 51 clients only understand confirmed on or off. Their
                // projection is read-only, so unknown HyperBoost is shown as
                // inactive there and can never authorize a write.
                JsonPropertyInfo hyperBoostActive = typeInfo.Properties.Single(property =>
                    string.Equals(
                        property.Name,
                        "hyperBoostActive",
                        StringComparison.OrdinalIgnoreCase));
                hyperBoostActive.Get = static state =>
                    ((ConfirmedDeviceState)state).HyperBoostActive ?? false;
            }

            if (protocol51Projection
                && typeInfo.Type == typeof(ServiceStatusSnapshot))
            {
                typeInfo.Properties.Single(property => string.Equals(property.Name, "coolingPad", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                JsonPropertyInfo thermalConvergence = typeInfo.Properties.Single(property =>
                    string.Equals(
                        property.Name,
                        "thermalConvergence",
                        StringComparison.OrdinalIgnoreCase));
                thermalConvergence.ShouldSerialize = static (_, _) => false;
                JsonPropertyInfo hyperBoostBlockers = typeInfo.Properties.Single(property =>
                    string.Equals(
                        property.Name,
                        "hyperBoostBlockingControllers",
                        StringComparison.OrdinalIgnoreCase));
                hyperBoostBlockers.ShouldSerialize = static (_, _) => false;
                JsonPropertyInfo observationReason = typeInfo.Properties.Single(property =>
                    string.Equals(
                        property.Name,
                        "observationReason",
                        StringComparison.OrdinalIgnoreCase));
                observationReason.ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "controlsOffReason", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "externalPowerPresent", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                JsonPropertyInfo allowExperimentalFeatures = typeInfo.Properties.Single(
                    property => string.Equals(
                        property.Name,
                        "allowExperimentalFeatures",
                        StringComparison.OrdinalIgnoreCase));
                allowExperimentalFeatures.ShouldSerialize = static (_, _) => false;
                JsonPropertyInfo experimentalWritesPaused = typeInfo.Properties.Single(property =>
                    string.Equals(property.Name, "experimentalWritesPaused", StringComparison.OrdinalIgnoreCase));
                experimentalWritesPaused.ShouldSerialize = static (_, _) => false;
                JsonPropertyInfo isExperimentalDevice = typeInfo.Properties.Single(property =>
                    string.Equals(
                        property.Name,
                        "isExperimentalDevice",
                        StringComparison.OrdinalIgnoreCase));
                isExperimentalDevice.ShouldSerialize = static (_, _) => false;
                JsonPropertyInfo experimentalSupportSource = typeInfo.Properties.Single(
                    property => string.Equals(
                        property.Name,
                        "experimentalSupportSource",
                        StringComparison.OrdinalIgnoreCase));
                experimentalSupportSource.ShouldSerialize = static (_, _) => false;
                JsonPropertyInfo unsupportedLaptop = typeInfo.Properties.Single(property =>
                    string.Equals(
                        property.Name,
                        "unsupportedLaptop",
                        StringComparison.OrdinalIgnoreCase));
                unsupportedLaptop.ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "activeApplicationProfileId", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "effectiveLaptopBehavior", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "windowsDynamicLightingAdvisory", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
            }

            if (protocol51Projection
                && typeInfo.Type == typeof(DeviceCapabilities))
            {
                JsonPropertyInfo directManualFanTransitions =
                    typeInfo.Properties.Single(property =>
                        string.Equals(
                            property.Name,
                            "supportsDirectManualFanTransitions",
                            StringComparison.OrdinalIgnoreCase));
                directManualFanTransitions.ShouldSerialize = static (_, _) => false;
                foreach (string member in new[] { "supportsBreathingColorSelection", "supportsWaveDirectionSelection" })
                {
                    typeInfo.Properties.Single(property => string.Equals(
                        property.Name, member, StringComparison.OrdinalIgnoreCase))
                        .ShouldSerialize = static (_, _) => false;
                }
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "supportsManualFansOnLimitedPower", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "supportsOrdinaryThermalControlOnUnclassifiedExternalPower", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "reportsPerformanceWithManualFans", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                JsonPropertyInfo breathingColorModes =
                    typeInfo.Properties.Single(property =>
                        string.Equals(
                            property.Name,
                            "supportedBreathingColorModes",
                            StringComparison.OrdinalIgnoreCase));
                breathingColorModes.ShouldSerialize = static (_, _) => false;
                JsonPropertyInfo uniformLightingFrames =
                    typeInfo.Properties.Single(property =>
                        string.Equals(
                            property.Name,
                            "supportsUniformLightingFrames",
                            StringComparison.OrdinalIgnoreCase));
                uniformLightingFrames.ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "hostManagedLaptopControls", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "keyboardEffectReadbackUnavailable", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "observedFanSpeedRangesByPerformancePreset", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "fanSpeedRangesByPerformancePreset", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "blade18KeyboardLayoutId", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "blade14KeyboardEdition", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "thxAudio", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "observedLightingZones", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "supportsVaporChamberLighting", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "supportsTouchpadStatusIndicator", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "hyperBoostEntryRestriction", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
            }

            if (protocol51Projection
                && typeInfo.Type == typeof(PowerProfile))
            {
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "thxAudio", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
            }

            if (protocol51Projection
                && typeInfo.Type == typeof(DisplayProfileSettings))
            {
                typeInfo.Properties.Single(property => string.Equals(
                    property.Name, "brightnessPercent", StringComparison.OrdinalIgnoreCase))
                    .ShouldSerialize = static (_, _) => false;
            }
        });
        var options = new JsonSerializerOptions(JsonSerializerDefaults.Web)
        {
            RespectRequiredConstructorParameters = true,
            UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
            TypeInfoResolver = resolver,
        };
        if (protocol51Projection)
        {
            options.Converters.Add(new Protocol51SettingValueSourceJsonConverter());
        }
        options.Converters.Add(new BatteryPolicyJsonConverter());
        options.Converters.Add(new ReadOnlySetJsonConverterFactory());
        return options;
    }

    private sealed class Protocol51SettingValueSourceJsonConverter : JsonConverter<SettingValueSource>
    {
        public override SettingValueSource Read(
            ref Utf8JsonReader reader, Type typeToConvert, JsonSerializerOptions options) =>
            throw new JsonException("The protocol 51 projection is write-only.");

        public override void Write(
            Utf8JsonWriter writer, SettingValueSource value, JsonSerializerOptions options) =>
            // Application profiles did not exist in v51. Preserve the original
            // source numbers and show that intent only as a read-only placeholder.
            writer.WriteNumberValue(value switch
            {
                SettingValueSource.ConfirmedFirmwareState => 0,
                SettingValueSource.PowerProfile or SettingValueSource.ApplicationProfile => 1,
                SettingValueSource.TemporaryOverride => 2,
                SettingValueSource.PersistentOverride => 3,
                _ => throw new JsonException("The setting value source is invalid."),
            });
    }

    private sealed class BatteryPolicyJsonConverter : JsonConverter<BatteryPolicy>
    {
        public override BatteryPolicy Read(
            ref Utf8JsonReader reader,
            Type typeToConvert,
            JsonSerializerOptions options)
        {
            using JsonDocument document = JsonDocument.ParseValue(ref reader);
            JsonElement root = document.RootElement;
            if (root.ValueKind != JsonValueKind.Object)
            {
                throw new JsonException("Battery policy must be an object.");
            }

            int? chargeLimitPercent = null;
            foreach (JsonProperty property in root.EnumerateObject())
            {
                if (!string.Equals(
                    property.Name,
                    "chargeLimitPercent",
                    StringComparison.Ordinal))
                {
                    throw new JsonException("Battery policy contains an unknown member.");
                }

                if (chargeLimitPercent.HasValue
                    || property.Value.ValueKind != JsonValueKind.Number
                    || !property.Value.TryGetInt32(out int value))
                {
                    throw new JsonException("Battery policy charge limit is invalid.");
                }

                chargeLimitPercent = value;
            }

            if (!chargeLimitPercent.HasValue)
            {
                throw new JsonException("Battery policy charge limit is missing.");
            }

            try
            {
                return BatteryPolicy.Create(chargeLimitPercent.Value);
            }
            catch (ArgumentOutOfRangeException exception)
            {
                throw new JsonException("Battery policy charge limit is invalid.", exception);
            }
        }

        public override void Write(
            Utf8JsonWriter writer,
            BatteryPolicy value,
            JsonSerializerOptions options)
        {
            writer.WriteStartObject();
            writer.WriteNumber("chargeLimitPercent", value.ChargeLimitPercent);
            writer.WriteEndObject();
        }
    }

    private sealed class ReadOnlySetJsonConverterFactory : JsonConverterFactory
    {
        public override bool CanConvert(Type typeToConvert) =>
            typeToConvert.IsGenericType
            && typeToConvert.GetGenericTypeDefinition() == typeof(IReadOnlySet<>);

        public override JsonConverter CreateConverter(
            Type typeToConvert,
            JsonSerializerOptions options)
        {
            Type elementType = typeToConvert.GetGenericArguments()[0];
            if (elementType == typeof(int))
            {
                return new ChargeLimitSetJsonConverter();
            }

            return (JsonConverter)Activator.CreateInstance(
                typeof(ReadOnlySetJsonConverter<>).MakeGenericType(elementType))!;
        }
    }

    private sealed class ChargeLimitSetJsonConverter : JsonConverter<IReadOnlySet<int>>
    {
        public override IReadOnlySet<int> Read(
            ref Utf8JsonReader reader,
            Type typeToConvert,
            JsonSerializerOptions options)
        {
            if (reader.TokenType != JsonTokenType.StartArray)
            {
                throw new JsonException("Charge limits must be an array.");
            }

            List<int> values = [];
            int? previous = null;
            while (reader.Read() && reader.TokenType != JsonTokenType.EndArray)
            {
                if (reader.TokenType != JsonTokenType.Number
                    || !reader.TryGetInt32(out int value)
                    || value is < 50 or > 100
                    || previous.HasValue && value <= previous.Value)
                {
                    throw new JsonException("Charge limits are invalid.");
                }

                values.Add(value);
                if (values.Count > 51)
                {
                    throw new JsonException("Too many charge limits were supplied.");
                }

                previous = value;
            }

            if (reader.TokenType != JsonTokenType.EndArray)
            {
                throw new JsonException("Charge limits array is incomplete.");
            }

            return values.ToFrozenSet();
        }

        public override void Write(
            Utf8JsonWriter writer,
            IReadOnlySet<int> value,
            JsonSerializerOptions options)
        {
            if (!DeviceCapabilities.AreChargeLimitsWellFormed(value))
            {
                throw new JsonException("Charge limits are invalid.");
            }

            Span<int> sortedLimits = stackalloc int[value.Count];
            int index = 0;
            foreach (int limit in value)
            {
                sortedLimits[index++] = limit;
            }
            sortedLimits.Sort();

            writer.WriteStartArray();
            foreach (int limit in sortedLimits)
            {
                writer.WriteNumberValue(limit);
            }
            writer.WriteEndArray();
        }
    }

    private sealed class ReadOnlySetJsonConverter<T> : JsonConverter<IReadOnlySet<T>>
        where T : notnull
    {
        public override IReadOnlySet<T> Read(
            ref Utf8JsonReader reader,
            Type typeToConvert,
            JsonSerializerOptions options) =>
            JsonSerializer.Deserialize<HashSet<T>>(ref reader, options)
            ?? throw new JsonException("Set value is missing.");

        public override void Write(
            Utf8JsonWriter writer,
            IReadOnlySet<T> value,
            JsonSerializerOptions options) =>
            JsonSerializer.Serialize(writer, value.ToArray(), options);
    }

    private static SortedCollectionStatus ValidateSortedUnique<T>(
        IReadOnlyList<T> values,
        IComparer<T> comparer)
    {
        for (int index = 1; index < values.Count; index++)
        {
            int comparison = comparer.Compare(values[index - 1], values[index]);
            if (comparison == 0)
            {
                return SortedCollectionStatus.Duplicate;
            }
            if (comparison > 0)
            {
                return SortedCollectionStatus.Unsorted;
            }
        }
        return SortedCollectionStatus.Valid;
    }

    private enum SortedCollectionStatus
    {
        Valid,
        Duplicate,
        Unsorted,
    }
}
