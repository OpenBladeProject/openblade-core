using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

internal sealed partial class ExperimentalBladePort
{
    internal static CustomPerformanceCapabilities CreateCustomCapabilities() =>
        CreateCustomCapabilities(ExperimentalBladeModels.All.Single(item => item.ProductId == 0x02A0));

    internal static CustomPerformanceCapabilities CreateCustomCapabilities(ExperimentalBladeModel model) => new(
        (from cpu in Enum.GetValues<CustomPerformanceLevel>()
         from gpu in Enum.GetValues<CustomPerformanceLevel>()
         let combination = new CustomPerformanceCombination(cpu, gpu)
         where SupportsExperimentalCustom(model) && combination.IsWellFormed
             && (gpu != CustomPerformanceLevel.Boost || model.ThermalPolicy?.SupportsGpuBoost == true)
             && (model.ProductId is 0x029F or 0x02A0 || model.ThermalPolicy?.SupportsCpuBoost == true
                 || cpu != CustomPerformanceLevel.Boost
                 && (model.ThermalPolicy is not null
                     || (cpu, gpu) is not (CustomPerformanceLevel.High, CustomPerformanceLevel.High)))
         select combination).ToHashSet())
    {
        // 029D: pinned product-669 main.8e09720cb94da405eead.js enables
        // hasMaxFanSpeedModeEnabled (byte 162554); its 6737.439ff1a12463933a6346.js
        // setter writes Power Mode Control bit 2 like 029F, and its
        // rzDevice25.1094c437ecd0242743f8.js binds that to 07/8F/07/0F (byte 57848). See
        // evidence/source-reviewed-blades/2026-11-19-rz09-0482-maximum-fans.json.
        SupportsMaximumFans = model.ThermalPolicy?.SupportsMaximumFans ?? (model.ProductId is 0x029F or 0x029D or 0x02A0),
    };

    // 029F High/High and CPU Boost are explicit Synapse captures in tdakhran
    // 8e12e778/data/README.md. Product 672 sets CPU and GPU levels independently
    // in pinned 6737.e50bb836b878190315d7.js at UTF-8 bytes 1560351/1560392, with no
    // pair restriction. All twelve 02A0 pairs are source-backed experimental;
    // Observer additionally corroborates Boost/Low and Boost/High. See
    // docs/blade18-observer-evidence.md. Other models retain their bounds. The
    // exact 694/695 UI instances enable their thermal CPU Boost value 3 (UI bytes
    // 6972774/6906371), separate from native overclocking. 696 has only reviewed
    // levels 0..2. 711 passes both Max flags and lists value 3 for the CPU and the
    // GPU, with no pair restriction (892.12b29c32.chunk.js bytes 165848, 83465 and
    // 83702). See evidence/source-reviewed-blades/2026-12-22-custom-stored-levels.json.
    private async Task<CustomPerformanceSettings> ReadCustomPerformanceAsync(CancellationToken cancellationToken) =>
        (await ReadStoredCustomLevelsAsync(cancellationToken).ConfigureAwait(false)).Settings!;

    /// <summary>
    /// CPU level 4 is Synapse's CPU overclocking level, not a level OpenBlade offers. Every
    /// Synapse module reviewed for this path stores it while its overclocking option is on, and its
    /// CPU level setter also writes it before the requested level (711 mw/6737 bytes 1890647
    /// and 1977324). Synapse replaces it directly with 0D/07, without a preset change first.
    /// </summary>
    private const CustomPerformanceLevel SynapseCpuOverclockLevel = (CustomPerformanceLevel)4;

    /// <summary>The CPU and GPU levels the firmware stores, whether or not Custom is active.</summary>
    private sealed record StoredCustomLevels(
        CustomPerformanceLevel Cpu, CustomPerformanceLevel Gpu, bool MaximumFans)
    {
        /// <summary>Null when the stored CPU level is <see cref="SynapseCpuOverclockLevel"/>.</summary>
        internal CustomPerformanceSettings? Settings => Cpu == SynapseCpuOverclockLevel
            ? null
            : new(Cpu, Gpu) { MaximumFans = MaximumFans };

        public override string ToString() => $"CPU={(Settings is null ? "SynapseOverclock" : Cpu)};GPU={Gpu}"
            + (MaximumFans ? ";MaximumFans=True" : string.Empty);
    }

    // State reads stay strict. Only a write that replaces the stored level or leaves
    // Custom passes admitCpuOverclock: a level Synapse left behind is not a firmware
    // prerequisite, so it must not keep the laptop out of Custom or inside it.
    private async Task<StoredCustomLevels> ReadStoredCustomLevelsAsync(
        CancellationToken cancellationToken, bool includeMaximumFans = true, bool admitCpuOverclock = false)
    {
        // Product 672 defaults Custom GETs to profile 1; the exact CPU request
        // is retained in the 2026-10-16 Observer fixture. Dynamic-source models
        // independently pin profile 1; upstream-only profiles retain their shape.
        byte profile = model.ThermalPolicy?.QueryProfile ?? (model.ProductId == 0x02A0 || UsesDynamicExperimentalFanRange(model) ? (byte)1 : (byte)0);
        ReadOnlyMemory<byte> cpu = await ExchangeAsync("CustomPerformance", 0x0D, 0x87,
            [profile, 1, 0], false, cancellationToken).ConfigureAwait(false);
        ReadOnlyMemory<byte> gpu = await ExchangeAsync("CustomPerformance", 0x0D, 0x87,
            [profile, 2, 0], false, cancellationToken).ConfigureAwait(false);
        string reported = $"CpuSelector={cpu.Span[1]};CpuLevel={cpu.Span[2]};GpuSelector={gpu.Span[1]};GpuLevel={gpu.Span[2]}";
        if (cpu.Span[1] != 1 || gpu.Span[1] != 2
            || (model.ThermalPolicy is not null || UsesDynamicExperimentalFanRange(model)) && (cpu.Span[0] != profile || gpu.Span[0] != profile))
        {
            RecordQuery("CustomPerformance", "InconsistentState", reported, "ClusterSelector");
            throw new IOException("Experimental custom performance readback returned an unexpected cluster selector.");
        }
        var combination = new CustomPerformanceCombination(
            (CustomPerformanceLevel)cpu.Span[2], (CustomPerformanceLevel)gpu.Span[2]);
        CustomPerformanceCapabilities capabilities = CreateCustomCapabilities(model);
        bool replaceableOverclock = admitCpuOverclock && combination.Cpu == SynapseCpuOverclockLevel
            && capabilities.AllowedCombinations.Any(allowed => allowed.Gpu == combination.Gpu);
        if (!replaceableOverclock && !capabilities.AllowedCombinations.Contains(combination))
        {
            RecordQuery("CustomPerformance", "UnsupportedState", reported, "OutsideRepresentableCustomLevels");
            throw ContentRejected("Experimental custom performance levels are not representable.",
                DeviceStateQuery.CustomPerformanceCombination, cpu.Span, gpu.Span);
        }
        var result = new StoredCustomLevels(combination.Cpu, combination.Gpu,
            includeMaximumFans && capabilities.SupportsMaximumFans
                && await ReadMaximumFansAsync(cancellationToken).ConfigureAwait(false));
        RecordQuery("CustomPerformance", replaceableOverclock ? "ReplaceableState" : "Confirmed", result.ToString());
        return result;
    }

    // Raw 6 (DC Balanced) can remain after a battery HyperBoost exit until a typed
    // AC set. Synapse enters Custom from any mode with the same per-fan mode-4
    // writes and, off battery, then sets the CPU/GPU levels; it neither reads nor
    // leaves the current mode first (product 671 mw-6737 bytes 1,398,696 and
    // 1,398,993; 669 bytes 1,558,801 and 1,559,098; 695 bytes 1,893,039 and
    // 1,893,371). The earlier AC-preset list had no firmware reason to exclude
    // raw 6. Admit it only off battery and only on these three mode-7 models;
    // every other Custom precondition (fan baseline, Maximum Fans flags, stored
    // levels, readback) still applies. The scope is the models whose HyperBoost
    // battery exit leaves raw 6; other Battery Balanced models keep the refusal
    // until their own Custom entry is reviewed.
    private bool AdmitsCustomFromDcBalanced(PerformancePreset? baseline) =>
        baseline == PerformancePreset.BatteryBalanced
        && model.ProductId is 0x029F or 0x029D or 0x02B7
        && ExternalPowerPresent();

    public async Task SetCustomPerformanceAsync(CustomPerformanceSettings value, CancellationToken cancellationToken)
    {
        if (!SupportsExperimentalCustom(model) || !CustomPerformanceSettings.IsWellFormed(value)
            || !CreateCustomCapabilities(model).Supports(value) || value.GpuClockOffsets is not null)
        {
            throw new CapabilityUnavailableException("This custom performance request is outside the experimental model contract.");
        }
        await operationGate.WaitAsync(cancellationToken).ConfigureAwait(false);
        bool submitted = false;
        bool acceptsStatusOnlyAck = UsesSourceBackedSetAckContract(model);
        string requested = FormatCustomPerformance(value);
        try
        {
            RequireWriteAdmission(thermal: true);
            (ProductionPerformanceFanState baseline, StoredCustomLevels? activeLevels) =
                await ReadPerformanceForReplacementAsync(cancellationToken).ConfigureAwait(false);
            // 029F/029D admit fixed targets through Custom entry (sqmagellan
            // 9c66e705/librazer/src/command.rs). A preset-ranged transition needs
            // destination-range continuity; same-Custom edits preserve targets.
            if (baseline.HyperBoostActive || baseline.Fans != FanMode.Automatic
                    && (GetExperimentalFanRange(model) is null
                        || GetExperimentalFanRangesByPerformancePreset(model).Count > 0
                            && baseline.Performance != PerformancePreset.Custom)
                || baseline.Performance is not (PerformancePreset.Balanced or PerformancePreset.Silent
                    or PerformancePreset.Performance or PerformancePreset.Custom
                    or PerformancePreset.Turbo or PerformancePreset.MaximumPower
                    or PerformancePreset.Gaming or PerformancePreset.Creator)
                    && !AdmitsCustomFromDcBalanced(baseline.Performance))
            {
                throw new BladeWriteException(WriteSubmissionState.KnownNotApplied,
                    GetExperimentalFanRangesByPerformancePreset(model).Count > 0 && baseline.Fans != FanMode.Automatic
                        ? "Entering Custom cannot establish that both retained manual targets fit its fresh range. Select Automatic fans explicitly."
                        : model.ThermalPolicy is not null && baseline.Fans != FanMode.Automatic
                        ? "Custom changes cannot preserve this model's manual targets until dynamic fan ranges are admitted. Select Automatic fans explicitly."
                        : "Experimental custom performance requires an ordinary AC preset and a model-supported fan baseline.");
            }
            if (baseline.Fans == FanMode.Fixed && value.MaximumFans)
            {
                // Maximum fans overrides fixed targets. Require an explicit
                // Automatic request rather than silently discarding fan intent.
                throw new BladeWriteException(WriteSubmissionState.KnownNotApplied,
                    "Select Automatic fans before enabling Custom maximum fans.");
            }
            (int First, int Second)? baselineTargets = baseline.Fans == FanMode.Fixed
                ? await ReadFanTargetsAsync(cancellationToken).ConfigureAwait(false) : null;
            // Read the stored levels before entering Custom. An ACK or a guessed
            // default cannot provide an exact baseline for this extrapolated command.
            StoredCustomLevels baselineLevels = activeLevels
                ?? await ReadStoredCustomLevelsAsync(cancellationToken, includeMaximumFans: false,
                    admitCpuOverclock: true).ConfigureAwait(false);
            policy.Record("CustomPerformance", "Baseline", "Confirmed", requested: requested,
                confirmed: $"{baseline.Performance}/{baseline.Fans};{baselineLevels}");
            if (baseline.Performance == PerformancePreset.Custom && baselineLevels.Settings == value)
            {
                return;
            }
            if (CreateCustomCapabilities(model).SupportsMaximumFans)
            {
                // 07/0F replaces the entire shared Power Mode Control byte.
                // Refuse a conflicting maximum-fan change before mode/level writes.
                byte flags = await ReadPowerModeControlAsync(cancellationToken).ConfigureAwait(false);
                if (((flags & TemporaryFullChargeProtocol.MaximumFanSpeedBit) != 0) != value.MaximumFans)
                {
                    RequireMaximumFansWriteBaseline(flags);
                }
            }
            StoredCustomLevels currentLevels = baselineLevels;
            if (baseline.Performance != PerformancePreset.Custom)
            {
                foreach (byte selector in new byte[] { 1, 2 })
                {
                    RequireWriteAdmission(thermal: true);
                    await ExchangeAsync("CustomPerformance", 0x0D, 0x02,
                        [1, selector, 4, baseline.Fans == FanMode.Fixed ? (byte)1 : (byte)0],
                        true, cancellationToken,
                        variableResponse: acceptsStatusOnlyAck,
                        payloadValidator: acceptsStatusOnlyAck ? static payload => payload.Length <= 4 : null,
                        requireEcho: !acceptsStatusOnlyAck).ConfigureAwait(false);
                    submitted = true;
                }
                (ProductionPerformanceFanState entered, StoredCustomLevels? enteredLevels) =
                    await ReadPerformanceForReplacementAsync(cancellationToken).ConfigureAwait(false);
                if (entered.Performance != PerformancePreset.Custom || entered.Fans != baseline.Fans
                    || entered.HyperBoostActive || enteredLevels is null
                    || baselineTargets.HasValue
                        && await ReadFanTargetsAsync(cancellationToken).ConfigureAwait(false) != baselineTargets.Value)
                {
                    throw new IOException("Independent readback did not confirm entry into Custom with representable levels.");
                }
                currentLevels = enteredLevels;
            }
            // Each setter changes one cluster. Use the fewest admitted intermediate
            // combinations; only models with concrete pair restrictions need a bridge.
            // A stored overclocking level is outside every admitted pair, so the first
            // step always replaces it.
            CustomPerformanceCombination[] path = PlanCustomLevelChanges(
                CreateCustomCapabilities(model), currentLevels, value);
            foreach (CustomPerformanceCombination next in path)
            {
                byte cluster = next.Cpu != currentLevels.Cpu ? (byte)1 : (byte)2;
                CustomPerformanceLevel level = cluster == 1 ? next.Cpu : next.Gpu;
                CustomPerformanceLevel current = cluster == 1 ? currentLevels.Cpu : currentLevels.Gpu;
                if (current == level)
                {
                    continue;
                }
                var expected = new CustomPerformanceSettings(next.Cpu, next.Gpu) { MaximumFans = currentLevels.MaximumFans };
                if (!CreateCustomCapabilities(model).Supports(expected))
                {
                    throw new IOException("The intermediate custom combination is not admitted for this model.");
                }
                RequireWriteAdmission(thermal: true);
                if (baselineTargets is { } savedTargets && UsesDynamicExperimentalFanRange(model))
                {
                    if (await ReadFanTargetsAsync(cancellationToken,
                        expectedPerformance: PerformancePreset.Custom).ConfigureAwait(false) != savedTargets)
                    {
                        throw new IOException("Manual fan targets changed before the Custom level update.");
                    }
                    await RequirePresetRangedFanStateAsync(4, 1, 1, null, cancellationToken).ConfigureAwait(false);
                }
                await ExchangeAsync("CustomPerformance", 0x0D, 0x07, [1, cluster, (byte)level],
                    true, cancellationToken,
                    variableResponse: acceptsStatusOnlyAck,
                    payloadValidator: acceptsStatusOnlyAck ? static payload => payload.Length <= 3 : null,
                    requireEcho: !acceptsStatusOnlyAck).ConfigureAwait(false);
                submitted = true;
                CustomPerformanceSettings observed = await ReadCustomPerformanceAsync(cancellationToken).ConfigureAwait(false);
                if (observed != expected)
                {
                    throw new IOException("Independent custom level readback did not confirm the requested intermediate state.");
                }
                currentLevels = new(observed.Cpu, observed.Gpu, observed.MaximumFans);
            }
            if (currentLevels.MaximumFans != value.MaximumFans)
            {
                // Recheck immediately before the whole-byte SET in this session;
                // do not extrapolate read-modify-write or clear another feature.
                RequireMaximumFansWriteBaseline(
                    await ReadPowerModeControlAsync(cancellationToken).ConfigureAwait(false));
                RequireWriteAdmission(thermal: true);
                // The same pinned helpers accept a correlated successful 07/0F ACK without echo
                // (671 helper/public chars 20394/140294; 672 chars 52955/141017; 669 bytes
                // 52963/119262, see UsesStatusOnlyPowerModeControlAck).
                bool statusOnlyPowerModeAck = UsesStatusOnlyPowerModeControlAck(model);
                await ExchangeAsync("MaximumFans", 0x07, 0x0F,
                    [value.MaximumFans ? TemporaryFullChargeProtocol.MaximumFanSpeedBit : (byte)0],
                    true, cancellationToken,
                    variableResponse: statusOnlyPowerModeAck,
                    payloadValidator: statusOnlyPowerModeAck ? static payload => payload.Length <= 1 : null,
                    requireEcho: !statusOnlyPowerModeAck).ConfigureAwait(false);
                submitted = true;
                if (await ReadMaximumFansAsync(cancellationToken).ConfigureAwait(false) != value.MaximumFans)
                {
                    throw new IOException("Independent maximum-fan readback did not confirm the requested flag.");
                }
            }
            ProductionPerformanceFanState confirmed = await ReadPerformanceAsync(cancellationToken).ConfigureAwait(false);
            if (confirmed.Performance != PerformancePreset.Custom || confirmed.Fans != baseline.Fans
                || confirmed.HyperBoostActive || confirmed.CustomPerformance != value
                || baselineTargets.HasValue
                    && await ReadFanTargetsAsync(cancellationToken).ConfigureAwait(false) != baselineTargets.Value)
            {
                throw new IOException("Independent custom performance readback did not confirm the requested levels.");
            }
            policy.Record("CustomPerformance", "Readback", "Confirmed", true, requested, requested);
        }
        catch (Exception exception)
        {
            throw MapWriteFailure("CustomPerformance", submitted, exception);
        }
        finally
        {
            operationGate.Release();
        }
    }

    private static CustomPerformanceCombination[] PlanCustomLevelChanges(
        CustomPerformanceCapabilities capabilities,
        StoredCustomLevels baseline,
        CustomPerformanceSettings requested)
    {
        var start = new CustomPerformanceCombination(baseline.Cpu, baseline.Gpu);
        var target = new CustomPerformanceCombination(requested.Cpu, requested.Gpu);
        if (start == target)
        {
            return [];
        }
        // At most sixteen combinations exist. Breadth-first search preserves direct
        // transitions and adds a bridge only when both direct orderings are blocked.
        var visited = new HashSet<CustomPerformanceCombination> { start };
        var queue = new Queue<(CustomPerformanceCombination State, CustomPerformanceCombination[] Path)>();
        queue.Enqueue((start, []));
        CustomPerformanceCombination[] candidates = capabilities.AllowedCombinations
            .OrderByDescending(item => item.Cpu == target.Cpu)
            .ThenByDescending(item => item.Gpu == target.Gpu)
            .ThenBy(item => Math.Abs((int)item.Cpu - (int)CustomPerformanceLevel.Medium))
            .ToArray();
        while (queue.TryDequeue(out var current))
        {
            foreach (CustomPerformanceCombination next in candidates)
            {
                if ((next.Cpu == current.State.Cpu) == (next.Gpu == current.State.Gpu)
                    || !visited.Add(next))
                {
                    continue;
                }
                CustomPerformanceCombination[] path = [.. current.Path, next];
                if (next == target)
                {
                    return path;
                }
                queue.Enqueue((next, path));
            }
        }
        throw new IOException("No admitted transition connects these custom performance combinations.");
    }

    private async Task<bool> ReadMaximumFansAsync(CancellationToken cancellationToken) =>
        (await ReadPowerModeControlAsync(cancellationToken).ConfigureAwait(false)
            & TemporaryFullChargeProtocol.MaximumFanSpeedBit) != 0;

    private async Task<byte> ReadPowerModeControlAsync(CancellationToken cancellationToken)
    {
        ReadOnlyMemory<byte> payload = await ExchangeAsync("MaximumFans", 0x07, 0x8F,
            [0], false, cancellationToken, variableResponse: true,
            payloadValidator: static value => value.Length <= RazerReport.MaximumPayloadLength).ConfigureAwait(false);
        if (!TemporaryFullChargeProtocol.TryDecodeQuery(payload.Span, out _))
        {
            RecordQuery("MaximumFans", "UnsupportedState",
                DeviceStateContentRejection.FormatPayload(payload.Span), "OutsideSharedPowerModeControlContract");
            throw ContentRejected("Experimental Power Mode Control is outside the shared bitmask contract.",
                DeviceStateQuery.PerformanceAndFans, payload.Span);
        }
        RecordQuery("MaximumFans", "Confirmed",
            $"PowerModeControl=0x{payload.Span[0]:X2};MaximumFans={(payload.Span[0] & TemporaryFullChargeProtocol.MaximumFanSpeedBit) != 0};"
                + $"OtherSettings=0x{payload.Span[0] & ~TemporaryFullChargeProtocol.MaximumFanSpeedBit:X2};"
                + $"TemporaryFullChargeBit={(payload.Span[0] & TemporaryFullChargeProtocol.TemporaryFullChargeBit) != 0};"
                + $"CpuBoostBit={(payload.Span[0] & TemporaryFullChargeProtocol.CpuBoostBit) != 0};"
                + $"LocalDimmingBit={(payload.Span[0] & TemporaryFullChargeProtocol.LocalDimmingBit) != 0}");
        return payload.Span[0];
    }

    private static void RequireMaximumFansWriteBaseline(byte flags)
    {
        byte otherSettings = (byte)(flags & ~TemporaryFullChargeProtocol.MaximumFanSpeedBit);
        if (otherSettings == 0)
        {
            return;
        }
        var names = new List<string>(TemporaryFullChargeProtocol.DescribeOtherSettings(otherSettings));
        if ((otherSettings & TemporaryFullChargeProtocol.TemporaryFullChargeBit) != 0)
        {
            names.Add("temporary full charge");
        }
        // 07/0F replaces the whole byte. Another option set elsewhere, such as CPU
        // Boost from Synapse on 029D, makes a write ambiguous, so stop before it.
        throw new BladeWriteException(WriteSubmissionState.KnownNotApplied,
            "OpenBlade won't change maximum fans because it would also change other laptop settings that are on ("
                + string.Join(", ", names) + "). Turn them off where they were set, such as in Synapse, then try again.");
    }

    private static string FormatCustomPerformance(CustomPerformanceSettings value) =>
        $"CPU={value.Cpu};GPU={value.Gpu}" + (value.MaximumFans ? ";MaximumFans=True" : string.Empty);
}
