using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

// Synapse features that OpenBlade represents as ObservedOnly. Each one is
// applied by Synapse through an unreviewed native vendor DLL, so no OpenBlade
// write path exists (AGENTS.md rule 6). See docs/experimental-blade-support.md and
// evidence/source-reviewed-blades/2026-11-20-observed-features-and-local-dimming.json.
// Offsets below are UTF-8 byte offsets into the pinned file.
internal sealed partial class ExperimentalBladePort
{
    // hasAMDOverclock in product 694 (RZ09-0508) and 709 (RZ09-0530) mw main.
    // activePowerPreset CPUPowerLimit applies in Custom mode only; the UI range is
    // 45-95 W in 1 W steps (694 ui main.415cc878.js byte 6945431, 709 ui chunk
    // 2915.4e513855.chunk.js byte 88779). Product 669 (RZ09-0482) is series 9:
    // its power-limit path drives the V22 curve optimizer instead, so it has no
    // CPU power limit here.
    internal static bool SupportsObservedAmdCpuPowerLimit(ExperimentalBladeModel model) =>
        model.ProductId == 0x02C5 || Observes(model, SourceReviewedBladeModels.AmdCpuPowerLimit);

    // hasIntelCPUOverclocking in product 671 (RZ09-0483), 672 (RZ09-0484), 695
    // (RZ09-0510), 696 (RZ09-0509), 711 (RZ09-0529) and 737 (RZ09-0582) mw main, each with the
    // default profile PL2 160 W enabled, PL1 120 W and tau 56 s (RzIntelOverClock
    // control IDs 47 PL2, 48 PL1, 49 PL2 enable, 66 tau).
    internal static bool SupportsObservedIntelCpuPowerLimit(ExperimentalBladeModel model) =>
        model.ProductId is 0x029F or 0x02A0 || Observes(model, SourceReviewedBladeModels.IntelCpuPowerLimits);

    // Products 582 (RZ09-0300), 616 (RZ09-0351), 623 (RZ09-0369) and 597
    // (RZ09-0328) use the rzDevice25LedMatrixBladeWattage setOverClockingMode:
    // Gaming mode reads the 0D/83 GPU and VRAM fields and passes them to native
    // SetGPUValue; other modes send 0,0. The same 0D/83 bytes also carry
    // fan-table fields. The 582 and 623 Wattage modules are pinned, and 623's
    // matches 582's apart from build identifiers. The 597 (5473a2df...) and 616
    // (f57ee707...) Wattage modules were not downloaded, so those two rest on
    // their pinned main, 6737 and rzDevice25 files. The 2018-2021 rows added on
    // 2026-12-22 each pin the module that carries their own setOverClockingMode.
    internal static bool SupportsObservedFirmwareGamingGpuOverclock(ExperimentalBladeModel model) =>
        model.ProductId == 0x0255 || Observes(model, SourceReviewedBladeModels.FirmwareGamingGpuOverclock);

    private static bool Observes(ExperimentalBladeModel model, string feature) =>
        model.ThermalPolicy?.ObservedFeatures.Any(item => item.Feature == feature) == true;

    // UI ranges from 695 main.65ed4ee5.js (byte 6904126), 696 main.cb24c0fc.js
    // (byte 7174591), 711 chunk 892.12b29c32.js (byte 113285) and 737 chunk
    // 7934.25938d65.chunk.js: PL2 1-200 W
    // with an enable box, PL1 1-190 W, both in 0.125 W steps, and the tau list.
    internal static readonly IntelCpuPowerLimitCapabilities SynapseIntelCpuPowerLimit = new(
        LongTermPowerMilliwatts: new DeviceNumericRange(1_000, 190_000, 125),
        ShortTermPowerMilliwatts: new DeviceNumericRange(1_000, 200_000, 125),
        TimeWindowSeconds: Array.AsReadOnly(new[]
        {
            1, 2, 3, 4, 5, 6, 7, 8, 10, 12, 14, 16, 20, 24, 28, 32, 40, 48, 56, 64, 80, 96, 112, 128,
        }),
        DefaultLongTermPowerMilliwatts: 120_000,
        DefaultShortTermPowerMilliwatts: 160_000,
        DefaultTimeWindowSeconds: 56,
        Access: DeviceFeatureAccess.ObservedOnly)
    {
        SupportsShortTermPowerEnableDisable = true,
    };

    // Products 671 and 672 pin the same defaults and control IDs, but their UI
    // bundles carrying the ranges were not reviewed. The ranges stay unknown
    // rather than assumed from the other models.
    internal static readonly IntelCpuPowerLimitCapabilities SynapseIntelCpuPowerLimitRangeUnknown =
        SynapseIntelCpuPowerLimit with
        {
            LongTermPowerMilliwatts = null,
            ShortTermPowerMilliwatts = null,
            TimeWindowSeconds = null,
        };

    internal static IntelCpuPowerLimitCapabilities? ObservedIntelCpuPowerLimit(ExperimentalBladeModel model) =>
        !SupportsObservedIntelCpuPowerLimit(model) ? null
        : model.ProductId is 0x029F or 0x02A0 ? SynapseIntelCpuPowerLimitRangeUnknown
        : SynapseIntelCpuPowerLimit;

    private const string SynapseProducts = "https://apps.razer.com/synapse/products/";
    internal const string ObservedFeaturesReview = "evidence/source-reviewed-blades/2026-11-20-observed-features-and-local-dimming.json";

    // Feature evidence for the ObservedOnly features above and the mini-LED Clear.
    internal static IReadOnlyList<ExperimentalFeatureEvidence> ObservedFeatureEvidence(ExperimentalBladeModel model)
    {
        List<ExperimentalFeatureEvidence> features = [.. DisplayModeFeatureEvidence(model)];
        if (model.ThermalPolicy is { } thermal)
        {
            features.AddRange(thermal.ObservedFeatures.Select(item =>
                new ExperimentalFeatureEvidence(item.Feature, item.Basis, item.Sources)));
            if (SupportsLocalDimmingClear(model))
            {
                features.Add(new("LocalDimmingClearOnMiniLedPanels", "SynapseSourceBackedWithoutPhysicalValidation",
                    [thermal.Pin("mw/rzDevice25"), thermal.Pin("mw/6737"), thermal.Pin("ui/static/js/main"), ObservedFeaturesReview]));
            }
            if (model.ProductId == 0x02E1)
            {
                features.Add(new("LocalDimmingFollowsWindowsHdr", "SynapseSourceObservedOnly",
                    [thermal.Pin("mw/main"), thermal.Pin("mw/6737"), ObservedFeaturesReview]));
            }
            return features;
        }
        if (model.ProductId == 0x02C5)
        {
            features.Add(new(SourceReviewedBladeModels.AmdCpuPowerLimit, SourceReviewedBladeModels.ObservedVendorWrite,
                [SynapseProducts + "709/mw/main.bb0dd1873a58a987c63a.js;SHA256=CC8E0EFD2B37F1ED5AF6C8CC8C3AB1327B9502927DC05F20EE7465486AB006F1",
                    SynapseProducts + "709/ui/static/js/2915.4e513855.chunk.js;SHA256=6D6106090CDC8D26F527F0265C07DBB4035EC57FBD0BDC41F0EDB1A205ADCEB2", ObservedFeaturesReview]));
        }
        if (model.ProductId is 0x029F or 0x02A0)
        {
            features.Add(new(SourceReviewedBladeModels.IntelCpuPowerLimits, SourceReviewedBladeModels.ObservedVendorWrite + "RangeUnknown",
                [SynapseProducts + (model.ProductId == 0x029F
                    ? "671/mw/main.2ceb8f5607c0e7a5901a.js;SHA256=CACF8758BF8B4DF35B7D51536830149ED428960AFEDF08CC81367E75520551D1"
                    : "672/mw/main.5cd0d12a2bff4b5edcf2.js;SHA256=61832E9F7C55E727D929DE103136D0684919020D7BA833FCDF16C9061667DAA4"),
                    ObservedFeaturesReview]));
        }
        if (model.ProductId == 0x0255)
        {
            features.Add(new(SourceReviewedBladeModels.FirmwareGamingGpuOverclock,
                SourceReviewedBladeModels.ObservedVendorWrite + "WattageModuleUnpinned",
                [SynapseProducts + "597/mw/6737.6da70458ec9e64b00f37.js;SHA256=C6E6E76DFB61F960913E22B864A31273280547E21E1462DE3138F096D2DB56EA",
                    SynapseProducts + "597/mw/rzDevice25.ae57bbfa911460c03510.js;SHA256=2F41299C36E60E65D0BFCCE1E666FF67F0FC07F21F4523BED0A4E8CA5AC6043D", ObservedFeaturesReview]));
        }
        if (model.ProductId == 0x02C5)
        {
            features.Add(new("LocalDimmingFollowsWindowsHdr", "SynapseSourceObservedOnly", [
                SynapseProducts + "709/mw/main.bb0dd1873a58a987c63a.js;SHA256=CC8E0EFD2B37F1ED5AF6C8CC8C3AB1327B9502927DC05F20EE7465486AB006F1",
                SynapseProducts + "709/mw/6737.d34a3f9a638030f35c6a.js;SHA256=4758FB7E2D8296564FB9CE971F6DCE3D580ED5407EEF07A69E1C362A04FF28C0",
                ObservedFeaturesReview]));
        }
        return features;
    }
}
