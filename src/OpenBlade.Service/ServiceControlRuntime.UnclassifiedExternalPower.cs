using OpenBlade.Contracts;

namespace OpenBlade.Service;

public sealed partial class ServiceControlRuntime
{
    private static readonly TimeSpan ExternalPresenceFreshness = TimeSpan.FromSeconds(30);
    private int externalPowerPresent;
    private int windowsPowerKind;
    private int externalClassificationUnavailable;
    private int lastClassifiedExternalSource = -1;
    private long windowsPowerGeneration;
    private long externalPresenceTimestamp;
    private long explicitUnclassifiedOverrideGeneration = -1;
    private long consumedUnclassifiedBoundaryGeneration = -1;
    private bool retainedNonPowerWriteBlock;
    private long powerOnlyWriteBlockRevision = -1;

    // Capture failures are not AC evidence. Native submission uses the same
    // fresh Windows callback, so this presentation fact grants no write itself.
    private PowerSource CaptureControlPowerSource()
    {
        try
        {
            PowerSource source = powerStateProvider.CapturePowerSource();
            int kind = source == PowerSource.Battery ? 1
                : source is PowerSource.ExternalUnknown or PowerSource.PluggedIn or PowerSource.UsbC ? 2 : 0;
            int prior = Interlocked.Exchange(ref windowsPowerKind, kind);
            if (prior != kind)
            {
                Interlocked.Increment(ref windowsPowerGeneration);
            }
            Volatile.Write(ref externalPowerPresent, kind == 2 ? 1 : 0);
            Interlocked.Exchange(ref externalPresenceTimestamp, timeProvider.GetTimestamp());
            if (kind != 2)
            {
                Volatile.Write(ref externalClassificationUnavailable, 0);
                Volatile.Write(ref lastClassifiedExternalSource, -1);
            }
            return source;
        }
        catch
        {
            // A failed read is not a physical source boundary. Revoke live
            // evidence without expiring saved temporary intent or inventing ABA.
            Volatile.Write(ref externalPowerPresent, 0);
            // No adapter result completed. Keep the last presentation and
            // classification disposition; fresh write admission has no AC proof.
            throw;
        }
    }

    private bool HasFreshExternalPowerPresence =>
        Volatile.Read(ref externalPowerPresent) != 0 && !lowPowerGate.IsActive
        && timeProvider.GetElapsedTime(Interlocked.Read(ref externalPresenceTimestamp)) <= ExternalPresenceFreshness;

    private bool IsUnclassifiedExternalContext =>
        Volatile.Read(ref externalClassificationUnavailable) != 0;

    private bool CanAdmitUnclassifiedExternalControl(DeviceSubsystem subsystem, bool throughHold = false)
    {
        if (!HasFreshExternalPowerPresence || !IsUnclassifiedExternalContext)
        {
            return false;
        }
        ServiceStatusSnapshot current = GetStatus();
        if (WritesBlockedFor(current, throughHold) || ownsHyperBoost || hyperBoostJournalSafetyBlock || hyperBoostRestorePending
            || pendingIndeterminateHyperBoostEntryIntent is not null || pendingIndeterminateHyperBoostExitIntent is not null)
        {
            return false;
        }
        return subsystem is DeviceSubsystem.Lighting or DeviceSubsystem.Battery
            || subsystem is DeviceSubsystem.Performance or DeviceSubsystem.Fans
                && current.Capabilities?.SupportsOrdinaryThermalControlOnUnclassifiedExternalPower == true
                && current.ConfirmedState?.HyperBoostActive == false
                && !ownsHyperBoost && !hyperBoostRestorePending && !hyperBoostJournalSafetyBlock;
    }

    private bool FreshUnclassifiedExternalControlIsAdmitted(DeviceSubsystem subsystem, bool throughHold = false)
    {
        PowerSource windows = CaptureControlPowerSource();
        return windows is PowerSource.ExternalUnknown or PowerSource.PluggedIn or PowerSource.UsbC
            && CanAdmitUnclassifiedExternalControl(subsystem, throughHold);
    }

    private void RecordExplicitUnclassifiedOverride() =>
        Interlocked.Exchange(ref explicitUnclassifiedOverrideGeneration, Interlocked.Read(ref windowsPowerGeneration));

    private bool PreserveOverridesForExternalClassification(PowerSource destination) =>
        destination is PowerSource.PluggedIn or PowerSource.UsbC
        && HasFreshExternalPowerPresence
        && Interlocked.Read(ref explicitUnclassifiedOverrideGeneration) == Interlocked.Read(ref windowsPowerGeneration)
        && (Volatile.Read(ref lastClassifiedExternalSource) < 0
            || Volatile.Read(ref lastClassifiedExternalSource) == (int)destination);

    private bool OrdinaryUnclassifiedOverrideIsAvailable =>
        IsUnclassifiedExternalContext && HasFreshExternalPowerPresence
        && Volatile.Read(ref status)?.Capabilities?.SupportsOrdinaryThermalControlOnUnclassifiedExternalPower == true;

    private bool CurrentPowerContextMatchesAutomation(PowerSource source) =>
        Automation.PowerSource == source
        || source == PowerSource.ExternalUnknown && IsUnclassifiedExternalContext && HasFreshExternalPowerPresence;

    private void ValidateUnclassifiedPerformanceOverride(PerformanceOverride? value)
    {
        if (!IsUnclassifiedExternalContext || value is null)
        {
            return;
        }
        if (!OrdinaryUnclassifiedOverrideIsAvailable
            || value.Value is not (PerformancePreset.Balanced or PerformancePreset.Silent or PerformancePreset.Performance
                or PerformancePreset.Custom or PerformancePreset.Turbo or PerformancePreset.MaximumPower
                or PerformancePreset.Gaming or PerformancePreset.Creator)
            || value.GpuClockTuning is not null || value.CustomPerformance?.GpuClockOffsets is not null)
        {
            throw new InvalidDataException("This request needs classified power or includes native overclocking; ordinary external presence does not admit it.");
        }
        if (value.Value == PerformancePreset.Custom
            && GetStatus().Capabilities?.CustomPerformance?.Supports(value.CustomPerformance) != true)
        {
            throw new InvalidDataException("The complete Custom CPU/GPU and maximum-fan intent is not admitted for this model.");
        }
    }

    private DesiredBatteryState? ResolveExplicitBatteryBaseline(PowerSource source)
    {
        if (source != PowerSource.ExternalUnknown)
        {
            return Automation.DesiredBattery;
        }
        ServiceStatusSnapshot current = GetStatus();
        if (current.ConfirmedState?.Battery is not { } battery
            || battery.TemporaryFullCharge is null && current.Capabilities is { } capabilities
                && !BatteryOperationPlanner.UnknownOverrideAdmitsPolicy(capabilities))
        {
            return null;
        }
        bool protectionEnabled = Automation.BatteryProtectionOverride ?? battery.ProtectionEnabled;
        // An unreadable override keeps OpenBlade's own intent, as
        // ResolveFullChargeOverride does, so a limiter change cannot be staged
        // while OpenBlade itself turned the override on. Protection off cannot
        // carry the override, so that intent is stale there.
        return new(Automation.BatteryPolicy,
            protectionEnabled,
            protectionEnabled
                && (battery.TemporaryFullCharge ?? Automation.DesiredBattery.TemporaryFullCharge));
    }

    private bool HasFreshDirectControlPowerContext()
    {
        PowerSource source = CaptureControlPowerSource();
        return !IsUnclassifiedExternalContext || source is PowerSource.ExternalUnknown or PowerSource.PluggedIn or PowerSource.UsbC;
    }

    private bool HasExplicitUnclassifiedOverrideInScope =>
        Interlocked.Read(ref explicitUnclassifiedOverrideGeneration) == Interlocked.Read(ref windowsPowerGeneration);

    private bool ProjectUnclassifiedIntent => IsUnclassifiedExternalContext
        && (Automation.PowerSource == PowerSource.ExternalUnknown || HasExplicitUnclassifiedOverrideInScope);

    private PowerSource EffectiveControlPowerSource(ServiceStatusSnapshot current) =>
        IsUnclassifiedExternalContext ? PowerSource.ExternalUnknown : current.ActivePowerSource;

    // A transient read or probe failure only relabels the published state; it
    // adds no block of its own. A block under that label is treated as
    // non-power unless the publish layer tracked it as power-only, so a missed
    // read cannot turn a stale power-only block into one that a fresh
    // classification may not discharge.
    private bool HasExplicitNonPowerWriteBlock(ServiceStatusSnapshot current) =>
        HasNonPowerWriteBlockOwner(current)
        || current.WritesBlocked && IsTransientObservationReason(current.ObservationReason)
            && current.Revision != Interlocked.Read(ref powerOnlyWriteBlockRevision);

    private static bool IsTransientObservationReason(DeviceObservationReason reason) =>
        reason is DeviceObservationReason.CheckingConnection or DeviceObservationReason.RefreshingControls;

    // Owned HyperBoost keeps a block from counting as power-only, because its
    // handback still needs a fresh read. It is not write uncertainty: that
    // has its own journal, restore and intent owners below.
    private bool HasNonPowerWriteBlockOwner(ServiceStatusSnapshot current) =>
        retainedNonPowerWriteBlock || SetAsideStands
        || ownsHyperBoost && (current.WritesBlocked || IsUnclassifiedExternalContext)
        || HasWriteUncertaintyOwner(current);

    // Owners whose block stands for a write that may have been submitted. A
    // failed read, a lost device, an unclassified adapter and owned HyperBoost
    // are not among them: they block writes until a fresh read or
    // classification, but no write is pending. Fencing on owned HyperBoost
    // also blocked the HyperBoost exit until restart (#1052). A set-aside hold
    // is not among them either: it ends when the user says so.
    private bool HasWriteUncertaintyOwner(ServiceStatusSnapshot current) =>
        hyperBoostJournalSafetyBlock || hyperBoostRestorePending
        || pendingIndeterminateHyperBoostEntryIntent is not null || pendingIndeterminateHyperBoostExitIntent is not null
        || deviceProvider.IsExperimentalWritesPaused || pendingWriteConfirmations.HasPending
        || laptopControlExecutor.RequiresReconciliation
        || unexpectedExitRecoveryDeferredForUserConfiguration && current.WritesBlocked;

    private bool NonPowerClassificationWriteBlock(ServiceStatusSnapshot current) =>
        HasExplicitNonPowerWriteBlock(current)
        || current.WritesBlocked && current.ObservationReason != DeviceObservationReason.RetainedPowerSource
            && current.Revision != Interlocked.Read(ref powerOnlyWriteBlockRevision);

    private void PublishCompletedUnresolvedPowerClassification(CancellationToken token)
    {
        token.ThrowIfCancellationRequested();
        ServiceStatusSnapshot current = GetStatus();
        bool nonPowerBlock = NonPowerClassificationWriteBlock(current);
        PowerSource presentation = PowerSourceForStatus(PowerSource.ExternalUnknown);
        bool powerBlock = !IsUnclassifiedExternalContext || !HasFreshExternalPowerPresence || !current.DeviceVerified;
        PublishIfChangedWithPowerBlock(current with
        {
            ActivePowerSource = presentation,
            ObservationReason = IsTransientObservationReason(current.ObservationReason)
                ? current.ObservationReason
                : presentation == PowerSource.ExternalUnknown ? DeviceObservationReason.None : DeviceObservationReason.RetainedPowerSource,
            // Ordinary unclassified control also needs a fresh successful read,
            // as in the periodic classifier.
            WritesBlocked = nonPowerBlock || powerBlock || IsTransientObservationReason(current.ObservationReason),
            Message = nonPowerBlock ? current.Message
                : presentation == PowerSource.ExternalUnknown ? UnclassifiedExternalPowerMessage : TransientExternalPowerMessage,
            // A block this classification adds only because a read label is
            // transient is still its own: track it as power-only, so Fan Stop
            // admission does not mistake it for another owner's block (#1052).
            // The next successful observation ends it, as do a classified
            // source change and a clean pass whose presentation differs. A
            // block that existed before, tracked or not, is judged by
            // nonPowerBlock.
        }, powerOnlyWriteBlock: !nonPowerBlock
            && (powerBlock || IsTransientObservationReason(current.ObservationReason)));
    }

    // Reads the published block and its owners under the publish lock, so a
    // concurrent publish cannot pair one snapshot with another's owners.
    private (bool WritesBlocked, bool WriteUncertain) CapturePublishedWriteBlockOwnership()
    {
        lock (statusPublishGate)
        {
            ServiceStatusSnapshot current = GetStatus();
            return (current.WritesBlocked,
                HasWriteUncertaintyOwner(current) || current.UnconfirmedWrites.Count > 0);
        }
    }

    // Only a published block with no non-power owner qualifies: pending
    // confirmations, HyperBoost recovery, write pauses, laptop-control
    // reconciliation and untracked blocks all keep theirs.
    private bool HoldsOnlyPowerWriteBlock(ServiceStatusSnapshot current) =>
        current is { DeviceVerified: true, WritesBlocked: true }
        && !IsUnclassifiedExternalContext
        && !NonPowerClassificationWriteBlock(current);

    // A fresh classified source change ends the power-only block that an
    // unresolved or conflicting classification published. Without this, the
    // destination transition's thermal step was refused with "Thermal write
    // authority closed" and dropped. The transition still performs its fresh
    // exact-device, read, power, session, controller and ownership admission
    // before any write. The caller decides eligibility before it invalidates
    // pending confirmations, so a block they held is never released here.
    // The same snapshot carries the classified source, so no reader sees the
    // stale unclassified presentation with writes allowed.
    private void ReleasePowerOnlyWriteBlockForClassifiedSource(PowerSource classifiedSource)
    {
        ServiceStatusSnapshot current = GetStatus();
        if (!HoldsOnlyPowerWriteBlock(current))
        {
            return;
        }
        PublishIfChanged(current with
        {
            ActivePowerSource = classifiedSource,
            WritesBlocked = false,
            ObservationReason = current.ObservationReason == DeviceObservationReason.RetainedPowerSource
                ? DeviceObservationReason.None
                : current.ObservationReason,
        });
    }

    private CustomPerformanceSettings? ResolveOrdinaryShortcutCustomIntent(ServiceStatusSnapshot current)
    {
        CustomPerformanceSettings? explicitIntent = Automation.PerformanceOverride?.CustomPerformance;
        CustomPerformanceSettings? confirmed = current.ConfirmedState?.CustomPerformance;
        CustomPerformanceSettings settings;
        if (explicitIntent is not null)
        {
            settings = explicitIntent with { GpuClockOffsets = null };
        }
        else if (confirmed is not null
            && current.Capabilities?.CustomPerformance?.Supports(confirmed with { GpuClockOffsets = null }) == true)
        {
            settings = confirmed with { GpuClockOffsets = null };
        }
        else
        {
            settings = CustomPerformanceSettings.Default;
        }
        // A shortcut requests an ordinary tuple, never advanced tuning or a
        // power-profile slot. Explicit unsupported intent remains rejected.
        return current.Capabilities?.CustomPerformance?.Supports(settings) == true
            && (!settings.MaximumFans || current.ConfirmedState?.Fans == FanMode.Automatic)
                ? settings : null;
    }

}
