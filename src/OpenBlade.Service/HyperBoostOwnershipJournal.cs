using System.Security.Cryptography;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.RegularExpressions;
using OpenBlade.Contracts;

// The Service owns the HyperBoost ownership file. Setup compiles this source too
// and only reads the file, before a switch to the native Service.
namespace OpenBlade.Service;

internal enum HyperBoostOwnershipJournalState
{
    EnablePending,
    OwnedConfirmed,
    RestorePending,
    Relinquished,
}

internal enum HyperBoostRestoreRetryDisposition
{
    None,
    DeferredPreSubmission,
}

internal enum HyperBoostRestoreRetryTarget
{
    None,
    ExactJournalIntent,
    CurrentPowerDestination,
}

internal sealed record HyperBoostRestoreIntent(
    PerformancePreset Performance,
    CustomPerformanceSettings? CustomPerformance,
    GpuClockTuningSettings? GpuClockTuning,
    FanControlSettings FanControl)
{
    internal static HyperBoostRestoreIntent BalancedAutomatic { get; } = new(
        PerformancePreset.Balanced,
        CustomPerformance: null,
        GpuClockTuning: null,
        FanControlSettings.FromLegacy(FanMode.Automatic));

    internal bool IsWellFormed =>
        Enum.IsDefined(Performance)
        && (Performance == PerformancePreset.Custom
            ? CustomPerformanceSettings.IsWellFormed(CustomPerformance)
            : CustomPerformance is null)
        && (GpuClockTuning is null
            || GpuClockTuningSettings.IsWellFormed(GpuClockTuning))
        && FanControl is not null
        && Enum.IsDefined(FanControl.Mode);
}

internal sealed record HyperBoostRecoveryBaseline(
    PerformancePreset? Performance,
    FanMode Fans,
    bool HyperBoostActive,
    CustomPerformanceSettings? CustomPerformance = null,
    GpuClockOffsetSettings? GpuClockOffsets = null,
    UnofferedCustomPerformance? UnofferedCustomPerformance = null)
{
    internal bool IsWellFormed =>
        (Performance is null || Enum.IsDefined(Performance.Value))
        && Enum.IsDefined(Fans)
        && !HyperBoostActive
        && (CustomPerformance is null
            || CustomPerformanceSettings.IsWellFormed(CustomPerformance))
        && (UnofferedCustomPerformance is null
            || Performance == PerformancePreset.Custom && CustomPerformance is null)
        && (GpuClockOffsets is null
            || GpuClockOffsetSettings.IsWellFormed(GpuClockOffsets));
}

internal sealed record HyperBoostOwnershipJournal(
    HyperBoostOwnershipJournalState State,
    PerformancePreset BaseMode,
    bool RequiresCoolingPad,
    DateTimeOffset UpdatedAtUtc)
{
    internal HyperBoostRestoreIntent RestoreIntent { get; init; } =
        HyperBoostRestoreIntent.BalancedAutomatic;

    // Pre-external-mode journals could only capture entry intent on full-power AC.
    internal PowerSource RestorePowerSource { get; init; } = PowerSource.PluggedIn;

    // Monotonic for one owned session: returning to the entry source cannot revive expired intent.
    internal bool RestoreUsesCurrentPowerDestination { get; init; }

    internal HyperBoostRecoveryBaseline? RecoveryBaseline { get; init; }

    internal HyperBoostRestoreRetryDisposition RestoreRetryDisposition { get; init; }

    internal HyperBoostRestoreRetryTarget RestoreRetryTarget { get; init; }

    internal Guid? TransitionId { get; init; }

    internal HyperBoostOwnershipJournal(
        HyperBoostOwnershipJournalState state,
        PerformancePreset baseMode,
        DateTimeOffset updatedAtUtc)
        : this(state, baseMode, RequiresCoolingPad: true, updatedAtUtc)
    {
    }

    internal bool IsWellFormed =>
        Enum.IsDefined(State)
        // A Custom base is restored together with its saved CPU/GPU levels. Older builds
        // reject a Custom or Turbo base as malformed and fail closed.
        && (BaseMode is (PerformancePreset.Silent
                or PerformancePreset.Balanced
                or PerformancePreset.Performance
                or PerformancePreset.Turbo)
            || BaseMode == PerformancePreset.Custom
                && RestoreIntent is { CustomPerformance: not null })
        && RestoreIntent is { IsWellFormed: true }
        && RestorePowerSource is (PowerSource.PluggedIn or PowerSource.UsbC or PowerSource.Battery)
        && Enum.IsDefined(RestoreRetryDisposition)
        && Enum.IsDefined(RestoreRetryTarget)
        && (TransitionId is null || TransitionId != Guid.Empty)
        && (RecoveryBaseline is null
            || State == HyperBoostOwnershipJournalState.RestorePending
                && RecoveryBaseline.IsWellFormed)
        && (RestoreRetryDisposition == HyperBoostRestoreRetryDisposition.None
            ? RestoreRetryTarget == HyperBoostRestoreRetryTarget.None
            : State == HyperBoostOwnershipJournalState.RestorePending
                && RecoveryBaseline is { IsWellFormed: true }
                && RestoreRetryTarget is
                    (HyperBoostRestoreRetryTarget.ExactJournalIntent
                    or HyperBoostRestoreRetryTarget.CurrentPowerDestination))
        && UpdatedAtUtc != default;
}

internal readonly record struct HyperBoostOwnershipJournalLoadResult(
    HyperBoostOwnershipJournal? Journal,
    bool Invalid,
    bool AllowsExplicitRecoveryBaselineCapture = false,
    string? Sha256 = null);

internal sealed record HyperBoostOwnershipJournalDocument(
    int SchemaVersion,
    HyperBoostOwnershipJournalState State,
    PerformancePreset BaseMode,
    DateTimeOffset UpdatedAtUtc,
    bool? RequiresCoolingPad = null,
    PerformancePreset? RestorePerformance = null,
    CustomPerformanceSettings? RestoreCustomPerformance = null,
    GpuClockTuningSettings? RestoreGpuClockTuning = null,
    FanControlSettings? RestoreFanControl = null,
    HyperBoostRecoveryBaseline? RecoveryBaseline = null,
    HyperBoostRestoreRetryDisposition? RestoreRetryDisposition = null,
    HyperBoostRestoreRetryTarget? RestoreRetryTarget = null,
    Guid? TransitionId = null,
    PowerSource? RestorePowerSource = null,
    bool RestoreUsesCurrentPowerDestination = false);

internal static class HyperBoostOwnershipJournalReader
{
    internal const int CurrentSchemaVersion = 8;
    private const int TransitionIdSchemaVersion = 7;
    private const int RetryDispositionSchemaVersion = 5;
    private const int RetryTargetSchemaVersion = 6;
    internal static readonly JsonSerializerOptions SerializerOptions =
        new(JsonSerializerDefaults.Web)
        {
            RespectRequiredConstructorParameters = true,
            WriteIndented = true,
        };
    private static readonly JsonSerializerOptions NativeSerializerOptions =
        new(SerializerOptions)
        {
            PropertyNameCaseInsensitive = false,
            AllowDuplicateProperties = false,
            UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
            NumberHandling = JsonNumberHandling.Strict,
        };

    internal static HyperBoostOwnershipJournalLoadResult Read(byte[] json)
    {
        try
        {
            HyperBoostOwnershipJournalDocument? document =
                JsonSerializer.Deserialize<HyperBoostOwnershipJournalDocument>(
                    json,
                    SerializerOptions);
            bool recognizedSchema = document is
            { SchemaVersion: 1, RequiresCoolingPad: null }
                or { SchemaVersion: 2, RequiresCoolingPad: not null }
                or
            {
                SchemaVersion: 3 or 4 or RetryDispositionSchemaVersion
                    or RetryTargetSchemaVersion or TransitionIdSchemaVersion or CurrentSchemaVersion,
                RequiresCoolingPad: not null,
                RestorePerformance: not null,
                RestoreFanControl: not null,
            };
            HyperBoostRestoreIntent restoreIntent = document is
            {
                SchemaVersion: 3 or 4 or RetryDispositionSchemaVersion
                    or RetryTargetSchemaVersion or TransitionIdSchemaVersion or CurrentSchemaVersion,
                RestorePerformance: { } restorePerformance,
                RestoreFanControl: { } restoreFanControl,
            }
                ? new HyperBoostRestoreIntent(
                    restorePerformance,
                    document.RestoreCustomPerformance,
                    document.RestoreGpuClockTuning,
                    restoreFanControl)
                : document is null
                    ? HyperBoostRestoreIntent.BalancedAutomatic
                    : new HyperBoostRestoreIntent(
                        document.BaseMode,
                        CustomPerformance: null,
                        GpuClockTuning: null,
                        FanControlSettings.FromLegacy(FanMode.Automatic));
            var journal = document is null
                ? null
                : new HyperBoostOwnershipJournal(
                    document.State,
                    document.BaseMode,
                    document.SchemaVersion == 1
                        ? true
                        : document.RequiresCoolingPad!.Value,
                    document.UpdatedAtUtc)
                {
                    RestoreIntent = restoreIntent,
                    RestorePowerSource = document.SchemaVersion == CurrentSchemaVersion
                        ? document.RestorePowerSource ?? (PowerSource)(-1)
                        : PowerSource.PluggedIn,
                    // Old entry capture was full-power AC, but a pending
                    // exit could already contain a battery/limited destination.
                    // Its missing destination provenance must be rebound fresh.
                    RestoreUsesCurrentPowerDestination = document.SchemaVersion == CurrentSchemaVersion
                        ? document.RestoreUsesCurrentPowerDestination
                        : document.State == HyperBoostOwnershipJournalState.RestorePending,
                    RecoveryBaseline = document.SchemaVersion
                        is 4 or RetryDispositionSchemaVersion
                            or RetryTargetSchemaVersion or TransitionIdSchemaVersion or CurrentSchemaVersion
                            ? document.RecoveryBaseline
                            : null,
                    RestoreRetryDisposition = document.SchemaVersion
                        is RetryDispositionSchemaVersion
                            or RetryTargetSchemaVersion or TransitionIdSchemaVersion or CurrentSchemaVersion
                            ? document.RestoreRetryDisposition
                                ?? HyperBoostRestoreRetryDisposition.None
                            : HyperBoostRestoreRetryDisposition.None,
                    RestoreRetryTarget = document.SchemaVersion
                        is RetryTargetSchemaVersion or TransitionIdSchemaVersion or CurrentSchemaVersion
                            ? document.RestoreRetryTarget
                                ?? HyperBoostRestoreRetryTarget.None
                            : HyperBoostRestoreRetryTarget.None,
                    TransitionId = document.SchemaVersion is TransitionIdSchemaVersion or CurrentSchemaVersion
                        ? document.TransitionId
                        : null,
                };
            return !recognizedSchema
                || journal is not { IsWellFormed: true }
                ? new HyperBoostOwnershipJournalLoadResult(null, true)
                : new HyperBoostOwnershipJournalLoadResult(
                    journal,
                    Invalid: false,
                    AllowsExplicitRecoveryBaselineCapture:
                        document!.SchemaVersion is 3 or 4
                            or RetryDispositionSchemaVersion
                            or RetryTargetSchemaVersion or TransitionIdSchemaVersion or CurrentSchemaVersion
                        && journal.State
                            == HyperBoostOwnershipJournalState.RestorePending
                        && journal.RecoveryBaseline is null,
                    Sha256: Convert.ToHexString(SHA256.HashData(json)));
        }
        catch (Exception)
        {
            return new HyperBoostOwnershipJournalLoadResult(null, true);
        }
    }

    // Whether the native Service admits the record as finished as well. Its
    // reader is stricter than Read (relinquished in hyperboost_journal.rs):
    // each member once at every depth and as this class writes it, GPU offsets
    // in any schema that names them, a full update time that is not on the first
    // or last day, no recovery baseline and no Turbo base.
    // The shared vectors show that it admits every record this one does.
    internal static bool IsRelinquishedForNative(byte[] json)
    {
        if (Read(json).Journal is not { State: HyperBoostOwnershipJournalState.Relinquished, BaseMode: not PerformancePreset.Turbo })
        {
            return false;
        }
        try
        {
            // The serializer does not look for duplicates in a member it only
            // writes, such as effectiveOffsets.
            using JsonDocument text = JsonDocument.Parse(json, new JsonDocumentOptions { AllowDuplicateProperties = false });
            return JsonSerializer.Deserialize<HyperBoostOwnershipJournalDocument>(json, NativeSerializerOptions)
                    is { RecoveryBaseline: null, RestoreGpuClockTuning: null or { Offsets: not null }, UpdatedAtUtc.Year: > 1 and < 9999 }
                && Regex.IsMatch(
                    text.RootElement.GetProperty("updatedAtUtc").GetString()!,
                    @"\A[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]{1,7})?(Z|[+-][0-9]{2}:[0-9]{2})\z",
                    RegexOptions.CultureInvariant);
        }
        catch (JsonException)
        {
            return false;
        }
    }
}
