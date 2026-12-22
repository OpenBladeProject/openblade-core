using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

/// <summary>Reviewed exact-model sources permit controls without claiming physical validation.</summary>
internal sealed record ExperimentalBladeModel(
    string ModelNumber,
    string ProductName,
    ushort ProductId,
    bool SupportsBatteryProtection,
    string EvidenceSource,
    string? AdapterPowerEvidenceSource = null,
    SourceReviewedThermalPolicy? ThermalPolicy = null);

internal static class ExperimentalBladeModels
{
    public const string RazerCtlSource = "https://github.com/tdakhran/razer-ctl/tree/8e12e778d303d4ed01eeb2c1e99ce2e97f1c8917";
    public const string BladeControlSource = "https://github.com/jdsgnrinfo/blade-control/tree/bc48c916d4d6cc47df8c0e32a73ef454dda37cdd";

    public const string Blade18Source = "https://github.com/sqmagellan/razer-ctl/tree/9c66e7055a0e31f5ec25c16185e66fde1f50cf4a";

    internal const string Blade18SynapseSource = "https://apps.razer.com/synapse/products/672/mw/main.57245df0507455a5119e.js";
    internal const string Blade18MappingSdkSource = "https://apps.razer.com/synapse/products/672/mw/7795.8e8d6b06ca4c3fe23fe1.js";
    internal const string Blade18MappingEngineSource = "mapping_engine.dll@1.3.16.5;SHA256=6EABDFDEDF797E042738B630D827C06F7A45DBE560EBAEC96C66698F88F3320A";
    internal const string Blade18SynapseHardwareEventParserSource = "https://apps.razer.com/synapse/products/672/mw/rzHardwareEventsProtocol25Parser.b504c011548aa6f83172.js";
    internal const string Blade18ObserverSource = "https://github.com/user-attachments/files/33499731/blade-evidence-20261015-1459.zip";

    internal const string Blade18ObserverFollowupSource = "https://github.com/user-attachments/files/33530069/blade-evidence-20261016-063420.zip";

    internal const string Blade18ObserverControlsSource = "https://github.com/user-attachments/files/33595838/blade-evidence-20261017-122040.zip";

    internal const string MaintainedRazerCtlSource = "https://github.com/sqmagellan/razer-ctl/tree/9c66e7055a0e31f5ec25c16185e66fde1f50cf4a";
    internal const string OpenRazerSource = "https://github.com/openrazer/openrazer/tree/477f4d6d3ab7e9deb6310d5bd3742560c5cbe80d";
    internal const string ExpandedBladeControlSource = "https://github.com/jdsgnrinfo/blade-control/tree/92beedc82e6e378cb71dac276e5820c8ea84247d";

    internal static IReadOnlyList<ExperimentalFeatureEvidence> FeatureEvidenceFor(ExperimentalBladeModel model) =>
        [.. ModelFeatureEvidence(model), .. ExperimentalBladePort.ObservedFeatureEvidence(model)];

    private static IReadOnlyList<ExperimentalFeatureEvidence> ModelFeatureEvidence(ExperimentalBladeModel model)
    {
        if (model.ThermalPolicy is { } thermal)
        {
            IReadOnlyList<string> sources = thermal.EvidenceSources;
            return [
                new(!thermal.SupportsCustom ? thermal.SupportsCreator
                        ? "ThermalPresetsOnlyBalancedGamingCreator" : "ThermalPresetsOnlyBalancedGaming"
                    : thermal.SupportsGpuBoost ? "PerformanceAndCustomLevels0To3"
                    : thermal.SupportsCpuBoost ? "PerformanceAndCustomCpu0To3Gpu0To2" : "PerformanceAndCustomLevels0To2",
                    "SynapseSourceBackedWithoutPhysicalValidation", sources),
                // Products 581, 587 and 589 select the same Wattage device class; its
                // GPU "wattage" selector forwards the bounded 0D/07 levels unchanged.
                .. (thermal.SupportsGpuWattageSelector
                    ? new ExperimentalFeatureEvidence[] { new("CustomGpuWattageLevels0To2",
                        "SynapseSourceBackedWithoutPhysicalValidation", sources) }
                    : []),
                .. (thermal.Lighting != SourceReviewedLighting.None
                    ? new ExperimentalFeatureEvidence[] { new(thermal.Lighting == SourceReviewedLighting.KeyboardBrightness
                        ? "IndependentKeyboardBrightness" : "IndependentKeyboardBrightnessAndLogo",
                        "SynapseSourceBackedWithoutPhysicalValidation", sources) }
                    : []),
                // RZ09-0370's review adds pinned OpenRazer and OpenRGB and
                // RZ09-0313's adds pinned OpenRazer. The others, except RZ09-0582's,
                // rest on their exact Synapse sources alone.
                .. (thermal.KeyboardEffects is { } effects
                    ? new ExperimentalFeatureEvidence[] { new("KeyboardBuiltInEffectsWithoutEffectReadback",
                        effects.UpstreamCorroborated ? "SynapseAndUpstreamSourceBackedWithoutPhysicalValidation"
                            : "SynapseSourceBackedWithoutPhysicalValidation",
                        [effects.Review, .. sources]) }
                    : []),
                .. (ExperimentalBladePort.SupportsReviewedMcuLighting(model)
                    ? new ExperimentalFeatureEvidence[] { new("ActiveKeyboardLightingAndBrightness",
                        "ExactMcuAndSynapseSourceBackedWithoutPhysicalValidation",
                        [ReviewedMcuLightingSource(model), .. sources]),
                        new("KeyboardBreathingRandomSingleDualColors", "ExactMcuSourceBackedWithoutPhysicalValidation",
                            [ReviewedMcuLightingSource(model), .. sources]),
                        new("KeyboardWaveBothDirections", "ExactMcuAndSelectedModelLabelsWithoutPhysicalValidation",
                            [ReviewedMcuLightingSource(model), .. sources]),
                        new("KeyboardStaticColor", model.ProductId is 0x028A or 0x02B7
                            ? "NotEstablishedHiddenPaletteSelector" : "ExactMcuSourceBackedWithoutPhysicalValidation",
                            [ReviewedMcuLightingSource(model), .. sources]) }
                    : []),
                .. CpuVoltageEvidenceFor(model),
                new("AutomaticFanHandback", "SynapseSourceBackedWithoutPhysicalValidation", sources),
                new("FixedAndCurveFanWrites", ExperimentalBladePort.UsesDynamicExperimentalFanRange(model)
                    ? "SynapseSourceBackedPresetFixedAndAcCurvesWithFreshDynamicFanRanges" : "NotEstablishedDynamicFanRangesRequireReview", sources),
                .. DynamicFanEvidenceFor(model, sources),
                new("ManualBaselinePerformanceChanges", ExperimentalBladePort.UsesDynamicExperimentalFanRange(model)
                    ? "PresetChangesRequireFreshDestinationRangeContinuity" : "BlockedUntilFanTargetPreservationIsAdmitted", sources),
                new("ChargeLimits50To80Step5AndOff", model.SupportsBatteryProtection
                    ? "SynapseSourceBackedWithoutPhysicalValidation" : "NotEstablished", sources),
                new("MaximumFans", thermal.SupportsMaximumFans ? "SynapseSourceBackedWithoutPhysicalValidation" : "NotEstablished", sources),
                .. TemporaryFullChargeEvidenceFor(model),
                new("AdapterPowerClassification", "SynapseSourceBacked", sources),
                .. OrdinaryThermalEvidenceFor(model),
                .. FanStopEvidenceFor(model),
                .. GpuClockOffsetEvidenceFor(model),
                .. (ExperimentalBladePort.SupportsReviewedMcuKeyboardFrames(model)
                    ? new ExperimentalFeatureEvidence[] { new("KeyboardOnlyCustomFramesGridAndUniformEffects",
                        "ExactMcuSourceBackedWithoutPhysicalValidation",
                        [ReviewedMcuLightingSource(model), ReviewedMcuKeyboardFrameReview(model)]) }
                    : []),
                .. (model.ProductId is 0x02B7 or 0x02B8
                    ? new ExperimentalFeatureEvidence[] { new("KeyboardCustomFrames",
                        "NotEstablishedLampArrayAutonomousModeSelectsDisplayedBuffer",
                        [ReviewedMcuLightingSource(model), ReviewedMcuKeyboardFrameReview(model)]) }
                    : []),
                .. (model.ProductId == 0x02C7
                    ? new ExperimentalFeatureEvidence[]
                    {
                        new("KeyboardOnlyCustomFramesAndSoftwareEffects",
                            "ExactMcuAndSynapseSourceBackedWithoutPhysicalValidation",
                            [ReviewedMcuLightingSource(model),
                                "evidence/source-reviewed-blades/2026-11-13-rz09-0529-keyboard-frames.json",
                                "https://apps.razer.com/synapse/lighting-engine/manifest/DeviceManifest_711_0.json;SHA256=FDD5D817BF28F152B3DF498AC6E908291993BBCC6939BE4D86F94AD74F52A9F1"]),
                        new("KeyboardReactiveAndRippleCommonInputMap",
                            "ExactModelRegionalIntersectionWithoutPhysicalValidation",
                            ["Rz090529KeyboardLightingLayout.json;SHA256=71B8324BFA5EECA880701B032F159A4357A09046C718565236DA73DE7A095613"]),
                        new("KeyboardPerKeyColorSequences",
                            "ExactModelLayoutAndFrameSourceBackedWithoutPhysicalValidation",
                            ["evidence/source-reviewed-blades/2026-11-13-rz09-0529-keyboard-frames.json",
                                "Rz090529KeyboardLightingLayout.json;SHA256=71B8324BFA5EECA880701B032F159A4357A09046C718565236DA73DE7A095613"]),
                        new("VaporChamberEnabledAndTouchpadStatusIndicator",
                            "ExactMcuAndSelectedSynapseFieldsWithoutPhysicalValidation",
                            [ReviewedMcuLightingSource(model),
                                "evidence/source-reviewed-blades/2026-11-13-rz09-0529-keyboard-frames.json"]),
                        new("VaporChamberHostFramesWithRestorableBaseline",
                            "ExactMcuSourceBackedWithoutPhysicalValidation",
                            [ReviewedMcuLightingSource(model),
                                "evidence/source-reviewed-blades/2026-11-13-rz09-0529-keyboard-frames.json"]),
                    }
                    : []),
                .. HyperBoostEvidenceFor(model),
                new(model.ProductId == 0x02C7 ? "HyperBoost"
                    : model.ProductId == 0x02B7 ? "CustomFramesAdditionalEffects"
                    : ExperimentalBladePort.SupportsReviewedMcuKeyboardFrames(model)
                    ? "KeyTriggeredEffectsSequencesAndHyperBoost"
                    : ExperimentalBladePort.SupportsReviewedMcuLighting(model)
                    ? "CustomFramesAdditionalEffectsAndHyperBoost"
                    : ExperimentalBladePort.UsesIntentOnlyMatrixEffects(model)
                    ? "HostDrawnEffectsFramesAndHyperBoost"
                    : ExperimentalBladePort.SupportsIndependentLighting(model)
                    ? "KeyboardEffectsFramesAndHyperBoost" : "LightingAndHyperBoost", "NotEstablished", sources),
            ];
        }
        IReadOnlyList<ExperimentalFeatureEvidence> features = model.ProductId switch
        {
            0x029F => [
                new("HyperBoost", "SynapseSourceBacked", [
                    "https://apps.razer.com/synapse/products/671/mw/main.2ceb8f5607c0e7a5901a.js",
                    "https://apps.razer.com/synapse/products/671/mw/6737.e123a2b3f0516116025b.js",
                    "https://apps.razer.com/synapse/products/671/mw/rzDevice25.5e330aa9fdf6f29eec62.js"]),
                new("PadlessHyperBoost", "SourceBackedExtrapolation", [
                    "https://apps.razer.com/synapse/products/671/mw/main.2ceb8f5607c0e7a5901a.js",
                    "https://apps.razer.com/synapse/products/671/mw/6737.e123a2b3f0516116025b.js",
                    "https://apps.razer.com/synapse/products/671/mw/rzDevice25.5e330aa9fdf6f29eec62.js"]),
                new("HyperBoostSystemSkuRecheck", "SynapseSourceBackedCapabilityGate", [
                    "https://apps.razer.com/synapse/products/671/mw/main.2ceb8f5607c0e7a5901a.js;SHA256=CACF8758BF8B4DF35B7D51536830149ED428960AFEDF08CC81367E75520551D1",
                    "https://apps.razer.com/synapse/products/671/mw/6737.e123a2b3f0516116025b.js;SHA256=54D3A9BBEC83568B02342AA54FF47A94EE55A48ECA85B5D9F28D60D01A0B1A9A",
                    Rz090510HyperBoostEvidence]),
                new("PerformanceAndCustom", "UpstreamOwnerTested", [RazerCtlSource, MaintainedRazerCtlSource]),
                new("FixedFansAndMaximumFans", "UpstreamOwnerTested", [RazerCtlSource, MaintainedRazerCtlSource]),
                new("KeyboardAndLogoLighting", "UpstreamOwnerTested", [MaintainedRazerCtlSource]),
                new("CustomFrames", "UpstreamOwnerTestedWithoutRgbReadback", [MaintainedRazerCtlSource, OpenRazerSource]),
                new("UniformAmbientAndAudio", "SourceBackedExtrapolationWithoutRgbReadback", [MaintainedRazerCtlSource, OpenRazerSource]),
                new("ChargeLimits50To100", "UpstreamOwnerTested", [MaintainedRazerCtlSource])],
            0x029D => [
                new("HyperBoost", "SynapseSourceBackedNotPubliclyListed", [
                    "https://apps.razer.com/synapse/products/669/mw/main.8e09720cb94da405eead.js",
                    "https://apps.razer.com/synapse/products/669/mw/6737.439ff1a12463933a6346.js",
                    "https://apps.razer.com/synapse/products/669/mw/rzDevice25.1094c437ecd0242743f8.js"]),
                new("PadlessHyperBoost", "SourceBackedExtrapolationNotPubliclyListed", [
                    "https://apps.razer.com/synapse/products/669/mw/main.8e09720cb94da405eead.js",
                    "https://apps.razer.com/synapse/products/669/mw/6737.439ff1a12463933a6346.js",
                    "https://apps.razer.com/synapse/products/669/mw/rzDevice25.1094c437ecd0242743f8.js"]),
                new("CustomAndFixedFans", "SourceBackedExtrapolation", [RazerCtlSource, MaintainedRazerCtlSource]),
                new("MaximumFans", "SynapseSourceBackedWithoutPhysicalValidation", [
                    "https://apps.razer.com/synapse/products/669/mw/main.8e09720cb94da405eead.js;SHA256=EEB8A171E77D1E066655D7FC997E4015B420B0F936F2464A27A87FDAFB5AC302",
                    "https://apps.razer.com/synapse/products/669/mw/6737.439ff1a12463933a6346.js;SHA256=D1AC2212AED5491D3EAB69ABAFA270B963A2336E859DF6BFBF9ED9A455E3791B",
                    "https://apps.razer.com/synapse/products/669/mw/rzDevice25.1094c437ecd0242743f8.js;SHA256=D76F0E964537BCF19D517E67B16E9D8AC0160230FA779AFB3640DA78B6201AD3",
                    "evidence/source-reviewed-blades/2026-11-19-rz09-0482-maximum-fans.json"]),
                // Product 669 offers CPU Boost as Power Mode Control bit 0x01. It is
                // reported and guards 07/0F writes; OpenBlade has no control for it.
                new("PowerModeCpuBoost", "SynapseSourceObservedOnly", [
                    "https://apps.razer.com/synapse/products/669/mw/main.8e09720cb94da405eead.js;SHA256=EEB8A171E77D1E066655D7FC997E4015B420B0F936F2464A27A87FDAFB5AC302",
                    "https://apps.razer.com/synapse/products/669/mw/6737.439ff1a12463933a6346.js;SHA256=D1AC2212AED5491D3EAB69ABAFA270B963A2336E859DF6BFBF9ED9A455E3791B",
                    "https://apps.razer.com/synapse/products/669/mw/rzDevice25.1094c437ecd0242743f8.js;SHA256=D76F0E964537BCF19D517E67B16E9D8AC0160230FA779AFB3640DA78B6201AD3",
                    "evidence/source-reviewed-blades/2026-11-19-rz09-0482-maximum-fans.json"]),
                new("KeyboardLightingAndLogoOnOff", "UpstreamOwnerReported", [OpenRazerSource, "https://github.com/openrazer/openrazer/pull/2237"]),
                new("LogoStaticAndBreathing", "SourceBackedExtrapolation", [RazerCtlSource, MaintainedRazerCtlSource]),
                new("ChargeLimits50To100", "SourceBackedExtrapolation", [RazerCtlSource, MaintainedRazerCtlSource])],
            0x02C5 => [
                new("BatteryPerformanceModes", "UpstreamOwnerReported", [ExpandedBladeControlSource, "https://github.com/jdsgnrinfo/blade-control/issues/2"]),
                new("CustomPerformance", "SourceBackedExtrapolation", [ExpandedBladeControlSource]),
                new("KeyboardLightingAndLogoOnOff", "UpstreamOwnerReported", [OpenRazerSource, "https://github.com/openrazer/openrazer/pull/2539"]),
                new("LogoStaticAndBreathing", "SourceBackedExtrapolation", [ExpandedBladeControlSource, MaintainedRazerCtlSource]),
                new("ChargeLimits50To100", "SourceBackedExtrapolation", [ExpandedBladeControlSource, MaintainedRazerCtlSource])],
            0x0255 => [
                new("GamingAndCustom", "UpstreamOwnerReported", [ExpandedBladeControlSource]),
                new("SingleZoneRgbLighting", "UpstreamOwnerTested", [ExpandedBladeControlSource])],
            0x02A0 => [
                new("CustomAllLevelCombinations", "SynapseSourceIndependentClusterLevelsExtrapolation",
                    [Blade18SynapseSource,
                     "https://apps.razer.com/synapse/products/672/mw/6737.e50bb836b878190315d7.js"]),
                new("UniformAmbientAndAudio", "SharedSoftwareOnObservedFrameTransportWithoutRgbReadback",
                    [Blade18SynapseSource, Blade18ObserverControlsSource]),
                new("RegionalKeyboardLayout", "SynapseSourceBackedEditionGetterWithoutPhysicalValidation",
                    [Blade18SynapseSource,
                     "https://apps.razer.com/synapse/products/672/mw/rzDevice25LedMatrix.21f461fce761cff01be3.js;SHA256=8F8C464818EF7E7AD75F9B18594E74A47D911F5F869C91DF3923AC2880F7F7F6",
                     "https://apps.razer.com/synapse/products/672/mw/rzDevice25.85ce8530211c29f3c304.js;SHA256=DFB3E3612D36B20910AF02E61A17ED64A1FFD3781E09C63BAAEE7CBEFDEBCA24"]),
                new("SpatialLighting", "SynapseSourceBackedKeyMapAndEffectAlgorithmsWithoutPhysicalValidation",
                    [Blade18SynapseSource,
                     "https://apps.razer.com/synapse/products/672/ui/static/js/main.0d842862.js",
                     "https://apps.razer.com/synapse/lighting-engine/static/js/main.a383ea9e.js",
                     "Blade18KeyboardLightingLayout.json SHA256 B5C03C722EBA0F57C09D211E4C162F35B7E37A68F0B089E43625C526AD43A1D8",
                     "RzLightingEngineApi_v4.0.55.0.dll SHA256 CD9FC2A61FF920B9B73E1F5E27632020E2F8586F443E426A875AD3B042B714FA"]),
                new("Starlight", "SharedSoftwarePatternOnObservedFrameTransportWithoutRgbReadback",
                    [Blade18SynapseSource, Blade18ObserverControlsSource]),
                new("CustomCpuBoostGpuHigh", "SynapseSourceAndObservedRequestsWithoutIndependentReadback",
                    [Blade18SynapseSource, Blade18ObserverSource,
                     "https://apps.razer.com/synapse/products/672/mw/rzDevice25.85ce8530211c29f3c304.js",
                     "https://apps.razer.com/synapse/products/672/mw/6737.e50bb836b878190315d7.js"]),
                new("CustomCpuBoostGpuLow", "SynapseSourceAndObservedRequestsWithoutIndependentReadback",
                    [Blade18SynapseSource, Blade18ObserverFollowupSource,
                     "https://apps.razer.com/synapse/products/672/mw/rzDevice25.85ce8530211c29f3c304.js",
                     "https://apps.razer.com/synapse/products/672/mw/6737.e50bb836b878190315d7.js"]),
                new("ChargeLimits50And80", "SynapseObservedRequestsWithoutIndependentReadback", [Blade18ObserverFollowupSource]),
                new("KeyboardBrightness25And100", "SynapseObservedRequestsWithoutIndependentReadback", [Blade18ObserverFollowupSource]),
                new("AdditionalLightingEffects", "SynapseSourceObservedOnly", [Blade18SynapseSource]),
                new("FireAndWheel", "ObservedFrameTransportWithExperimentalPlaybackWithoutRgbReadback",
                    [Blade18SynapseSource, Blade18ObserverControlsSource,
                     "OpenBlade.Protocol.Fixtures.Blade18FireWheelFrames.json;SHA256=4AB4D50E9B7868D8F1E611000ABEF286532924A88B7BCDDCA69EB991582090C4"]),
                new("FunctionLayerAndFnP", "SynapseSourceBackedDefaultShortcutsWithoutPhysicalInputValidation",
                    [Blade18SynapseSource, Blade18MappingSdkSource, Blade18MappingEngineSource,
                     Blade18SynapseHardwareEventParserSource, Blade18ObserverControlsSource,
                     "SysUtilsNative.dll;SHA256=01223BFABF0355F42705836974E343A1F16F837D692999020D218B2615B8E318",
                     "https://learn.microsoft.com/en-us/windows-hardware/design/component-guidelines/touchpad-enable-or-disable-toggle-button"]),
                new("FixedFanTargets", "SynapseSourceAndObservedRequestsWithSourceBackedTargetReadback",
                    [Blade18SynapseSource, Blade18ObserverFollowupSource, Blade18ObserverControlsSource,
                     "https://apps.razer.com/synapse/products/672/mw/rzDevice25.85ce8530211c29f3c304.js",
                     "https://apps.razer.com/synapse/products/672/mw/6737.e50bb836b878190315d7.js"]),
                new("LogoStaticAndOff", "SynapseSourceAndObservedRequestsWithoutIndependentReadback",
                    [Blade18SynapseSource, Blade18ObserverControlsSource]),
                new("MaximumFans", "UpstreamOwnerReported", [Blade18Source, "https://github.com/sqmagellan/razer-ctl/issues/1"]),
                new("KeyboardAndLogoLighting", "UpstreamOwnerReported", [Blade18Source, "https://github.com/sqmagellan/razer-ctl/issues/1"]),
                new("UniformStaticRgb", "SourceBackedExtrapolationWithoutRgbReadback", [OpenRazerSource, MaintainedRazerCtlSource]),
                new("CustomAndChargeLimits50To100", "SourceBackedExtrapolation", [Blade18Source])],
            _ => [],
        };
        if (model.ProductId is 0x029F or 0x029D or 0x02C5)
        {
            features = [.. features, new("HostGridLighting",
                "SoftwarePatternsOnExactModelUpstreamFramesWithoutRgbReadbackOrPhysicalValidation",
                [OpenRazerSource, "https://github.com/openrazer/openrazer/blob/477f4d6d3ab7e9deb6310d5bd3742560c5cbe80d/driver/razerchromacommon.c#L450"])];
            if (model.ProductId is 0x029D or 0x02C5)
            {
                features = [.. features, new("UniformStaticAmbientAndAudio",
                    "ExactModelUpstreamFramesWithoutRgbReadbackOrPhysicalValidation",
                    [OpenRazerSource, "https://github.com/openrazer/openrazer/blob/477f4d6d3ab7e9deb6310d5bd3742560c5cbe80d/driver/razerchromacommon.c#L450"])];
            }
        }
        if (model.ProductId == 0x02C5)
        {
            features = [.. features, new("MappedReactiveRippleAndSequence",
                "KeyboardMcuEditionSelectedRegionalBindingsWithoutRgbReadbackOrPhysicalValidation",
                ["https://dl.razerzone.com/drivers/Razer%20Blade%2014%E2%80%9D%20%282025%29%20%7C%20RZ09-0530/PI4110-MCUv01.04.00.exe;SHA256=AED7039BE5CC4EC3F166A2728B0C1B90839BAE72C8A04150056654F64F20581F",
                 "Blade14KeyboardLightingLayout.json;SHA256=9356BC177DFBCB458E4C9E465D93AD7E32AF94A61ADBDF7C7E2A7319A7D3E623"])];
        }
        if (ExperimentalBladePort.SupportsStaticSourceHostCurves(model))
        {
            IReadOnlyList<string> curveSources = model.ProductId == 0x029F
                ? [MaintainedRazerCtlSource,
                   "https://apps.razer.com/synapse/products/671/mw/6737.e123a2b3f0516116025b.js;SHA256=54D3A9BBEC83568B02342AA54FF47A94EE55A48ECA85B5D9F28D60D01A0B1A9A",
                   "https://apps.razer.com/synapse/products/671/mw/rzDevice25.5e330aa9fdf6f29eec62.js;SHA256=41E7758114AD3605B5B3EE0E65E79AF3055124F775904902BA3285F710AF55C9"]
                : [MaintainedRazerCtlSource,
                   "https://apps.razer.com/synapse/products/669/mw/6737.439ff1a12463933a6346.js;SHA256=D1AC2212AED5491D3EAB69ABAFA270B963A2336E859DF6BFBF9ED9A455E3791B"];
            features = [.. features, new("StaticSourceHostFanCurves", model.ProductId == 0x029F
                ? "UpstreamMeasuredFloorDeclaredFixedRangeAndSoftwareHostCurveWithoutPhysicalCurveValidation"
                : "SourceExtrapolatedFixedRangeAndSoftwareHostCurveWithoutPhysicalCurveValidation", curveSources)];
        }
        if (model.ProductId is 0x0255 or 0x02C5)
        {
            IReadOnlyList<string> exactSources = model.ProductId == 0x0255
                ? ["https://apps.razer.com/synapse/products/597/mw/main.a1e24f33c1759c4315e3.js;SHA256=A864DC2BE2D35BC3703B81476C1659CAAA4D2C144C89616D9D5D0EE398F030FB",
                   "https://apps.razer.com/synapse/products/597/mw/rzDevice25.ae57bbfa911460c03510.js;SHA256=2F41299C36E60E65D0BFCCE1E666FF67F0FC07F21F4523BED0A4E8CA5AC6043D",
                   "https://apps.razer.com/synapse/products/597/mw/6737.6da70458ec9e64b00f37.js;SHA256=C6E6E76DFB61F960913E22B864A31273280547E21E1462DE3138F096D2DB56EA",
                   "https://apps.razer.com/synapse/products/597/ui/static/js/main.8d820ba2.js;SHA256=ECE69EE8F422A9D919D280C9B4793B2823D5FC7D821AC9DD82519128BA48EAC1"]
                : ["https://apps.razer.com/synapse/products/709/mw/main.bb0dd1873a58a987c63a.js;SHA256=CC8E0EFD2B37F1ED5AF6C8CC8C3AB1327B9502927DC05F20EE7465486AB006F1",
                   "https://apps.razer.com/synapse/products/709/mw/rzDevice25.d532642d8de7a9cfcf5d.js;SHA256=9109826D790FEB8597BBFC115231066CA66E2C480ED9769BB85F3F91188AAD0A",
                   "https://apps.razer.com/synapse/products/709/mw/6737.d34a3f9a638030f35c6a.js;SHA256=4758FB7E2D8296564FB9CE971F6DCE3D580ED5407EEF07A69E1C362A04FF28C0",
                   "https://apps.razer.com/synapse/products/709/ui/static/js/main.fd91712e.js;SHA256=338D8F51C9A1179D3B2436F77FD44B3D393C3CC987D0EC73928E1F636BF3A9B7",
                   "https://apps.razer.com/synapse/products/709/ui/static/js/2915.4e513855.chunk.js;SHA256=6D6106090CDC8D26F527F0265C07DBB4035EC57FBD0BDC41F0EDB1A205ADCEB2"];
            features = [.. features, .. DynamicFanEvidenceFor(model, exactSources),
                new("FixedAndCurveFanWrites", "SynapseSourceBackedPresetFixedAndAcCurvesWithFreshDynamicFanRanges", exactSources),
                new(model.ProductId == 0x0255 ? "CreatorPerformanceRaw2" : "MaximumPowerPerformanceRaw2",
                    "SynapseSourceBackedWithoutPhysicalValidation", exactSources)];
        }
        features = [.. features, .. FanStopEvidenceFor(model), .. OrdinaryThermalEvidenceFor(model), .. CpuVoltageEvidenceFor(model),
            .. GpuClockOffsetEvidenceFor(model),
            .. TemporaryFullChargeEvidenceFor(model)];
        return model.AdapterPowerEvidenceSource is { } source
            ? [.. features, new("AdapterPowerClassification", "SynapseSourceBacked", [source])]
            : features;
    }

    // The mw main sets isNvidiaOverclockUISupported (711 at byte 175107, 709 at
    // byte 169200, 737 at byte 65200); the UI chunk (711 892, 709 2915, 737 7934)
    // carries the offset envelope.
    private static IEnumerable<ExperimentalFeatureEvidence> GpuClockOffsetEvidenceFor(ExperimentalBladeModel model) =>
        !ExperimentalBladePort.SupportsExperimentalGpuClockOffsets(model) ? [] :
        [new("GpuClockOffsets", "SynapseSourceBackedNvmlWithoutPhysicalValidation",
            model.ThermalPolicy is { } thermal
                ? [thermal.Pin("mw/main"), thermal.Pin(model.ProductId == 0x02E1 ? "ui/static/js/7934" : "ui/static/js/892"),
                    thermal.Pin("ui/static/js/main")]
                : ["https://apps.razer.com/synapse/products/709/mw/main.bb0dd1873a58a987c63a.js;SHA256=CC8E0EFD2B37F1ED5AF6C8CC8C3AB1327B9502927DC05F20EE7465486AB006F1",
                    "https://apps.razer.com/synapse/products/709/ui/static/js/2915.4e513855.chunk.js;SHA256=6D6106090CDC8D26F527F0265C07DBB4035EC57FBD0BDC41F0EDB1A205ADCEB2",
                    "https://apps.razer.com/synapse/products/709/ui/static/js/main.fd91712e.js;SHA256=338D8F51C9A1179D3B2436F77FD44B3D393C3CC987D0EC73928E1F636BF3A9B7"])];

    // Exact product 694, 695, 696, 709, 711 and 737 command and middleware pins; see
    // evidence/source-reviewed-blades/2026-12-22-rz09-0582.json,
    // evidence/source-reviewed-blades/2026-12-22-temporary-full-charge-rz09-0508-0509-0510.json
    // and evidence/source-reviewed-blades/2026-11-19-temporary-full-charge-rz09-0529-0530.json.
    private static IEnumerable<ExperimentalFeatureEvidence> TemporaryFullChargeEvidenceFor(ExperimentalBladeModel model) =>
        model switch
        {
            { ProductId: 0x02C5 } => [new("TemporaryFullCharge", "SynapseSourceBackedWithoutPhysicalValidation", [
                "https://apps.razer.com/synapse/products/709/mw/rzDevice25.d532642d8de7a9cfcf5d.js;SHA256=9109826D790FEB8597BBFC115231066CA66E2C480ED9769BB85F3F91188AAD0A",
                "https://apps.razer.com/synapse/products/709/mw/6737.d34a3f9a638030f35c6a.js;SHA256=4758FB7E2D8296564FB9CE971F6DCE3D580ED5407EEF07A69E1C362A04FF28C0",
                "https://apps.razer.com/synapse/products/709/mw/main.bb0dd1873a58a987c63a.js;SHA256=CC8E0EFD2B37F1ED5AF6C8CC8C3AB1327B9502927DC05F20EE7465486AB006F1"])],
            { ProductId: 0x02B6 or 0x02B7 or 0x02B8 or 0x02C7 or 0x02E1, ThermalPolicy: { } thermal } => [new("TemporaryFullCharge", "SynapseSourceBackedWithoutPhysicalValidation",
                [thermal.Pin("mw/rzDevice25"), thermal.Pin("mw/6737"), thermal.Pin("mw/main")])],
            _ => [],
        };
    internal const string Rz090510HyperBoostEvidence =
        "evidence/source-reviewed-blades/2026-11-20-rz09-0510-hyperboost.json";

    // Product 695 declares isHyperBoostSystem, Hyperboost_Mode:7 and MCU minimum
    // 1.3.0.0 for 02B7. Padless use reuses the same mode-7 pair without a pad.
    private static IEnumerable<ExperimentalFeatureEvidence> HyperBoostEvidenceFor(ExperimentalBladeModel model)
    {
        if (model is not { ProductId: 0x02B7, ThermalPolicy: { } thermal })
        {
            return [];
        }
        string[] sources = [thermal.Pin("mw/main"), thermal.Pin("mw/6737"), thermal.Pin("mw/rzDevice25"),
            Rz090510HyperBoostEvidence];
        return [
            new("HyperBoost", "SynapseSourceBackedWithoutPhysicalValidation", sources),
            new("PadlessHyperBoost", "SourceBackedExtrapolationWithoutPhysicalValidation", sources),
            new("HyperBoostSystemSkuRecheck", "SynapseSourceBackedCapabilityGate", sources),
        ];
    }

    private static IEnumerable<ExperimentalFeatureEvidence> CpuVoltageEvidenceFor(ExperimentalBladeModel model) =>
        model.ProductId is not (0x02B6 or 0x029D or 0x02C5) ? [] :
        [new("CpuVoltageOptimizer", model.ProductId == 0x02C5
            ? "ObservedOnlyTenCoreNativeContractNotEstablished"
            : "SynapseSourceBackedInstalledAmdSdk212LiveReadbackWithoutPhysicalValidation",
            CpuVoltageSourcesFor(model.ProductId))];

    private static IReadOnlyList<string> CpuVoltageSourcesFor(ushort product) => product switch
    {
        0x02B6 => [
            "https://apps.razer.com/synapse/products/694/ui/static/js/main.415cc878.js;SHA256=C22750AAD6E54EE86E04B3D7F7D7DA520636293C209734358FC26A744D84F6B1",
            "https://app-assets.razer.com/files/synapse/devices/common/blades/RazerAMDOverClockSetup-v1.0.1.0.exe;SHA256=FB8F7A50D349F2CC05743628E47AF67A6A0391E67CAA548CA3A545279FA6169E"],
        0x029D => [
            "https://apps.razer.com/synapse/products/669/ui/static/js/main.bb65de57.js;SHA256=604B380FF60909D350407B2B431B64A9C74C742CBC2ACACC24D4985CB9F413C7",
            "https://app-assets.razer.com/files/synapse/devices/common/blades/RazerAMDOverClockSetup-v1.0.1.0.exe;SHA256=FB8F7A50D349F2CC05743628E47AF67A6A0391E67CAA548CA3A545279FA6169E"],
        0x02C5 => [
            "https://apps.razer.com/synapse/products/709/ui/static/js/main.fd91712e.js;SHA256=338D8F51C9A1179D3B2436F77FD44B3D393C3CC987D0EC73928E1F636BF3A9B7",
            "https://apps.razer.com/synapse/products/709/mw/manifest.json;SHA256=BFA2BFAB7A93356E834044CF096DCD5A548756A0AFEF2A47EF6224E65B625830"],
        _ => [],
    };

    private static IEnumerable<ExperimentalFeatureEvidence> OrdinaryThermalEvidenceFor(ExperimentalBladeModel model) =>
        OrdinaryThermalPowerAdmission.SupportsProduct(model.ProductId)
            ? [new(OrdinaryThermalPowerAdmission.FeatureName,
                OrdinaryThermalPowerAdmission.EvidenceBasis, [OrdinaryThermalPowerAdmission.EvidenceSource])]
            : [];

    private static IEnumerable<ExperimentalFeatureEvidence> DynamicFanEvidenceFor(
        ExperimentalBladeModel model, IReadOnlyList<string> sources) =>
        !ExperimentalBladePort.UsesDynamicExperimentalFanRange(model) ? []
            : ExperimentalBladePort.GetExperimentalFanRangesByPerformancePreset(model).Select(pair =>
                new ExperimentalFeatureEvidence(
                    $"ManualFanRange{pair.Key}{pair.Value.MinimumRpm}To{pair.Value.MaximumRpm}Step{pair.Value.StepRpm}",
                    pair.Key == PerformancePreset.BatteryBalanced
                        ? "SynapseSourceBackedFixedOnlyWithFreshDynamicRangeAndBatteryAgreement"
                        : "SynapseSourceBackedFixedAndHostCurveWithFreshDynamicRangeWithoutPhysicalValidation", sources));

    private static IReadOnlyList<ExperimentalFeatureEvidence> FanStopEvidenceFor(ExperimentalBladeModel model)
    {
        IReadOnlyList<FanStopModelContract> contracts = FanStopModelContract.ForProfile(
            model.ModelNumber, model.ProductId, model.ProductName);
        return contracts.Count == 0 ? [] :
            [new("FanStopAndGuardianAuto", "FirmwareSourceBackedWithoutPhysicalValidation",
                ["https://github.com/OpenBladeProject/openblade-core/blob/main/docs/fan-stop-model-coverage.md",
                    .. contracts.Select(contract => $"{contract.FirmwareIdentity};SHA256={contract.FirmwareSha256}")])];
    }

    public static IReadOnlyList<ExperimentalBladeModel> All { get; } = Array.AsReadOnly<ExperimentalBladeModel>(
    [
        new("RZ09-0483", "Blade 16 - RZ09-0483", 0x029F, true, RazerCtlSource,
            "https://apps.razer.com/synapse/products/671/mw/main.2ceb8f5607c0e7a5901a.js"),
        // Published DMI report: https://img.unikoshardware.com/wp-content/uploads/2023/06/RAZER_BLADE_14Report.htm
        new("RZ09-0482", "Blade 14 - RZ09-0482", 0x029D, true, RazerCtlSource,
            "https://apps.razer.com/synapse/products/669/mw/main.8e09720cb94da405eead.js"),
        // Published system model: https://browser.geekbench.com/v6/cpu/compare/14894027?baseline=2340230
        new("RZ09-0530", "Blade 14 - RZ09-0530", 0x02C5, true, BladeControlSource,
            "https://apps.razer.com/synapse/products/709/mw/main.bb0dd1873a58a987c63a.js"),
        // Windows System Model reported by an owner:
        // https://learn.microsoft.com/en-us/answers/questions/3810665/intel-wi-fi-6-ax201-is-not-working
        new("RZ09-0328", "Blade 15 Base Model (Early 2020) - RZ09-0328", 0x0255, false, BladeControlSource,
            "https://apps.razer.com/synapse/products/597/mw/main.a1e24f33c1759c4315e3.js"),
        // Exact-model owner report: https://github.com/sqmagellan/razer-ctl/issues/1
        // Windows product: https://browser.geekbench.com/v6/cpu/6428586
        new("RZ09-0484", "Blade 18 - RZ09-0484", 0x02A0, true, Blade18Source,
            "https://apps.razer.com/synapse/products/672/mw/main.57245df0507455a5119e.js"),
        .. SourceReviewedBladeModels.All,
    ]);

    // Exact acquisition pins are source provenance, not installed firmware admission.
    private static string ReviewedMcuLightingSource(ExperimentalBladeModel model) => model.ProductId switch
    {
        0x0245 => "https://rzr.to/KkxlH;SHA256=58F880CC46A64379131E7EDC3D1A8C63418DC2989179D3A514D6D79EA38E49E5",
        0x028A => "https://dl.razerzone.com/drivers/Razer%20Blade%2015%22%20%282022%29%20%7C%20RZ09-0421x/RazerUpdater_v1.1.1.3_CH580_EC_0103_MCU_010300_v2.exe;SHA256=6FCFD96615C514C6CD25944405980B6B39D8A2B0458F8CABCE299DAC37728118",
        0x028B => "https://dl.razerzone.com/drivers/Razer%20Blade%2017%22%20%282022%29%20%7C%20RZ09-0423x/RazerUpdater_v1.1.1.3_DI780-ECv0105_MCUv010200_VBIOS_v3.exe;SHA256=3F096851BED1679A83630FA588DAF0D977F0944634075E75493658CFAD03C554",
        0x028C => "https://dl.razerzone.com/drivers/Razer%20Blade%2014%20%282022%29%20%E2%80%93%20RZ09-0427/RazerUpdater_v1.1.1.3_PI480-MCUv010100-PDv11-BIOSv3.06v1-ECv0106.exe;SHA256=6DC6495A1BDEBF7AEA343F2A5F1E82E5565AECE7D1FBF50CBD2E450CC18B04EF",
        0x02B7 => "https://dl.razerzone.com/drivers/Razer%20Blade%2016%22%20%282024%29%20%7C%20RZ09-0510/RazerUpdater_v1.1.1.3_SO6100_EC_0102_MCU_010300_VBIOS.exe;SHA256=2912408C872D57176E42D2DA09B68566CECF9B723F51CCE4AE4E717A9E98E295",
        0x02B8 => "https://dl.razerzone.com/drivers/RazerBlade18RZ09-0509/RazerUpdater_v1.1.1.3_KI8100_EC_1.02_MCU_010100v2.exe;SHA256=6E06D131E1A77A733FBF5C37E5BA95CCDA2E496257A7BB4747B1E274DDA74C38",
        0x02C7 => "https://dl.razerzone.com/drivers/RazerBlade18RZ09-0529/KI8110-MCUv01.07.00.exe;SHA256=30C06BA3D2D057593BBF3C812249D4EDD020D17FC157A8CC7C29264A9E72F9DC",
        _ => throw new ArgumentOutOfRangeException(nameof(model)),
    };

    // 2026-11-19 exact keyboard MCU frame reviews: admitted for 0245/028A/028B/028C,
    // recorded as not established for 02B7/02B8.
    internal static string ReviewedMcuKeyboardFrameReview(ExperimentalBladeModel model) =>
        $"evidence/source-reviewed-blades/2026-11-19-{model.ModelNumber.ToLowerInvariant()}-keyboard-frames.json";

    internal static IHostIdentitySource CreateIdentity(
        ExperimentalBladeModel model,
        IRegistryValueSource registry,
        IWindowsPlatformEvidenceSource platform) =>
        new WindowsHostIdentitySource(registry, platform,
            new ExpectedHostIdentity("Razer", model.ProductName, model.ModelNumber,
                Array.Empty<string>(), FirmwareAdmissionScope.ModelScoped));

    // Windows product names that Razer gave to several laptops. Some have rows here;
    // others, such as 1532:020F and 1532:0224 ("Blade") or 1532:0205 ("Blade Stealth"),
    // do not. The name identifies no model until its exact USB product is present.
    internal static IReadOnlySet<string> NamesSharedByOtherLaptops { get; } =
        new HashSet<string>(StringComparer.Ordinal) { "Blade", "Blade Stealth" };

    internal static IReadOnlyList<ExperimentalBladeModel> FindCurrentHost()
    {
        if (!OperatingSystem.IsWindows())
        {
            return [];
        }
        var registry = new WindowsRegistryValueSource();
        return FindHost(All, registry, new RuntimeWindowsPlatformEvidenceSource(registry));
    }

    // Every model with this host's exact product name. The name alone does not
    // choose between them; ExperimentalBladeFactory does, by exact USB product.
    internal static IReadOnlyList<ExperimentalBladeModel> FindHost(IReadOnlyList<ExperimentalBladeModel> models,
        IRegistryValueSource registry, IWindowsPlatformEvidenceSource platform) =>
        models.FirstOrDefault(model => CreateIdentity(model, registry, platform).ReadExactIdentity().Evidence is not null)
            is { } match
            ? [.. models.Where(model => model.ProductName == match.ProductName)]
            : [];
}

internal enum ExperimentalRecoveryScope
{
    All,
    ThermalOnly,
    LightingFieldsOnly,
}

internal sealed class ExperimentalFeaturesPolicy(ExperimentalBladeModel model)
{
    private readonly object sync = new();
    private readonly LinkedList<ExperimentalControlObservation> observations = new();
    private readonly Dictionary<string, (string Outcome, string? Confirmed, string? Failure)> lastQueries = new(StringComparer.Ordinal);
    private LinkedListNode<ExperimentalControlObservation>? uniformFrameSuccess;
    private long uniformFrameSuccessCount;
    private LinkedListNode<ExperimentalControlObservation>? animationFrameSuccess;
    private long animationFrameSuccessCount;
    private System.Collections.Immutable.ImmutableDictionary<PerformancePreset, FanSpeedRange> confirmedFanRanges =
        System.Collections.Immutable.ImmutableDictionary<PerformancePreset, FanSpeedRange>.Empty;
    private int recoveryRequired;
    private ExperimentalRecoveryScope recoveryScope = ExperimentalRecoveryScope.All;
    private bool temporaryFullChargeRecoveryRequired;
    private int temporaryFullChargeReadUnavailable;
    private int temporaryFullChargeLastKnownActive;

    // Observed capability metadata only; never a saved fan target or write admission.
    internal IReadOnlyDictionary<PerformancePreset, FanSpeedRange> ConfirmedFanRanges => Volatile.Read(ref confirmedFanRanges);

    internal void ConfirmFanRange(PerformancePreset preset, FanSpeedRange range) =>
        System.Collections.Immutable.ImmutableInterlocked.AddOrUpdate(ref confirmedFanRanges, preset, range, (_, _) => range);

    // Latest successful 0D/8F panel reading for this exact device: 1 mini-LED,
    // 0 no mini-LED, -1 not read yet. A failed read is remembered separately and
    // never replaces a confirmed reading, so one transient failure on a later
    // port open does not withdraw an offered Clear. Capability metadata only;
    // every local dimming Clear reads the panel afresh before writing.
    private int miniLedPanel = -1;
    private int miniLedPanelReadUnavailable;
    // The latest optional 07/8F state read failed. Local dimming skips its own
    // read until full charge, a Clear or recovery reads Power Mode Control again.
    private int localDimmingReadUnavailable;
    private bool localDimmingRecoveryRequired;

    internal bool? MiniLedPanel => Volatile.Read(ref miniLedPanel) switch
    {
        1 => true,
        0 => false,
        _ => null,
    };

    /// <summary>The panel was read, or its read failed; port opens skip 0D/8F.</summary>
    internal bool MiniLedPanelResolved =>
        MiniLedPanel is not null || Volatile.Read(ref miniLedPanelReadUnavailable) != 0;

    internal void ConfirmMiniLedPanel(bool present)
    {
        Volatile.Write(ref miniLedPanel, present ? 1 : 0);
        Volatile.Write(ref miniLedPanelReadUnavailable, 0);
    }

    internal void RecordMiniLedPanelReadUnavailable() =>
        Volatile.Write(ref miniLedPanelReadUnavailable, 1);

    internal bool LocalDimmingReadUnavailable => Volatile.Read(ref localDimmingReadUnavailable) != 0;

    internal void RecordLocalDimmingRead(bool readable) =>
        Volatile.Write(ref localDimmingReadUnavailable, readable ? 0 : 1);

    /// <summary>
    /// A possibly submitted 07/0F local dimming Clear must be reconciled from a
    /// real 07/8F reading. No other pause depends on that query.
    /// </summary>
    internal bool LocalDimmingRecoveryRequired
    {
        get
        {
            lock (sync)
            {
                return localDimmingRecoveryRequired;
            }
        }
    }

    internal bool IsPaused => Volatile.Read(ref recoveryRequired) != 0;

    internal bool WritesAllowed => !IsPaused;

    internal ExperimentalRecoveryScope RecoveryScope
    {
        get
        {
            lock (sync)
            {
                return recoveryScope;
            }
        }
    }

    /// <summary>
    /// A possibly submitted 07/0F temporary full charge write must be reconciled
    /// from a real 07/8F reading. No other pause depends on that query.
    /// </summary>
    internal bool TemporaryFullChargeRecoveryRequired
    {
        get
        {
            lock (sync)
            {
                return temporaryFullChargeRecoveryRequired;
            }
        }
    }

    /// <summary>
    /// The latest 07/8F read failed or returned an undecodable mask. Charge-limit
    /// writes and optional recovery reads then keep their limiter-only behaviour
    /// instead of repeating a query that may end the session.
    /// </summary>
    internal bool TemporaryFullChargeReadUnavailable =>
        Volatile.Read(ref temporaryFullChargeReadUnavailable) != 0;

    // An unreadable read keeps the previous known value: it is evidence of
    // nothing, and the limiter must not be written while OpenBlade last saw
    // (or confirmed writing) an active override.
    internal void RecordTemporaryFullChargeRead(bool readable, bool active = false)
    {
        if (readable)
        {
            Volatile.Write(ref temporaryFullChargeLastKnownActive, active ? 1 : 0);
        }
        Volatile.Write(ref temporaryFullChargeReadUnavailable, readable ? 0 : 1);
    }

    internal void RecordTemporaryFullChargeWrite(bool enabled) =>
        Volatile.Write(ref temporaryFullChargeLastKnownActive, enabled ? 1 : 0);

    /// <summary>
    /// The latest decoded 07/8F mask or confirmed 07/0F write reported an active
    /// override. False when the firmware has never answered 07/8F.
    /// </summary>
    internal bool TemporaryFullChargeLastKnownActive =>
        Volatile.Read(ref temporaryFullChargeLastKnownActive) != 0;

    internal void RequireRecovery(ExperimentalRecoveryScope scope = ExperimentalRecoveryScope.All,
        bool temporaryFullCharge = false, bool localDimming = false)
    {
        lock (sync)
        {
            // A known field-only lighting operation needs no effect baseline.
            // Different obligations combine to All; no later fault can narrow
            // an existing battery, effect or unknown submission obligation.
            ExperimentalRecoveryScope requested = scope is ExperimentalRecoveryScope.ThermalOnly
                or ExperimentalRecoveryScope.LightingFieldsOnly ? scope : ExperimentalRecoveryScope.All;
            recoveryScope = !IsPaused ? requested
                : recoveryScope == requested ? recoveryScope : ExperimentalRecoveryScope.All;
            temporaryFullChargeRecoveryRequired = temporaryFullCharge
                || IsPaused && temporaryFullChargeRecoveryRequired;
            localDimmingRecoveryRequired = localDimming || IsPaused && localDimmingRecoveryRequired;
            Volatile.Write(ref recoveryRequired, 1);
        }
    }

    // The caller owns the provider hardware gate and has reconciled fresh readback.
    internal void CompleteRecovery()
    {
        lock (sync)
        {
            recoveryScope = ExperimentalRecoveryScope.All;
            temporaryFullChargeRecoveryRequired = false;
            localDimmingRecoveryRequired = false;
            Volatile.Write(ref recoveryRequired, 0);
        }
    }

    internal bool TryCompleteRecovery(ExperimentalRecoveryScope observedScope, Func<bool> acceptObservedState,
        bool localDimmingObserved = true)
    {
        lock (sync)
        {
            // Keep runtime acceptance and pause release together. A widened
            // obligation cannot be discharged by an earlier partial observation.
            // A Clear obligation needs the 07/8F reading the recovery state carries.
            if (!IsPaused || recoveryScope != observedScope
                || localDimmingRecoveryRequired && !localDimmingObserved || !acceptObservedState()
                || recoveryScope != observedScope)
            {
                return false;
            }
            CompleteRecovery();
            return true;
        }
    }

    internal void Record(string operation, string stage, string outcome, bool submitted = false,
        string? requested = null, string? confirmed = null, string? failure = null)
    {
        lock (sync)
        {
            if (stage == "Query")
            {
                var current = (outcome, confirmed, failure);
                if (lastQueries.TryGetValue(operation, out var previous) && previous == current)
                {
                    return;
                }
                lastQueries[operation] = current;
            }
            Append(new(DateTimeOffset.UtcNow, operation, stage, outcome,
                submitted, requested, confirmed, failure));
        }
    }

    internal void RecordUniformFrameApplied(RgbColor color)
    {
        lock (sync)
        {
            uniformFrameSuccessCount++;
            if (uniformFrameSuccess?.List is not null)
            {
                observations.Remove(uniformFrameSuccess);
            }
            uniformFrameSuccess = Append(new(
                DateTimeOffset.UtcNow,
                "KeyboardUniformFrame",
                "Readback",
                "Unavailable",
                true,
                $"LastRGB={color.Red:X2}{color.Green:X2}{color.Blue:X2}",
                $"AppliedWithoutColorReadback;Frames={uniformFrameSuccessCount}",
                "FrameColorReadbackUnavailable"));
        }
    }

    internal void RecordAnimationFrameApplied(LightingEffect effect)
    {
        lock (sync)
        {
            animationFrameSuccessCount++;
            if (animationFrameSuccess?.List is not null)
            {
                observations.Remove(animationFrameSuccess);
            }
            animationFrameSuccess = Append(new(DateTimeOffset.UtcNow,
                "KeyboardAnimationFrame", "Readback", "Unavailable", true,
                effect.ToString(), $"AppliedWithoutColorReadback;Frames={animationFrameSuccessCount}",
                "FrameColorReadbackUnavailable"));
        }
    }

    private LinkedListNode<ExperimentalControlObservation> Append(
        ExperimentalControlObservation observation)
    {
        while (observations.Count >= DiagnosticExperimentalSupport.MaxObservations)
        {
            LinkedListNode<ExperimentalControlObservation>? removed = observations.First;
            if (removed is null)
            {
                break;
            }
            observations.RemoveFirst();
            if (ReferenceEquals(removed, uniformFrameSuccess))
            {
                uniformFrameSuccess = null;
            }
        }
        return observations.AddLast(observation);
    }

    internal DiagnosticExperimentalSupport Snapshot()
    {
        lock (sync)
        {
            return new(model.ModelNumber, model.EvidenceSource, true, IsPaused, observations.ToArray())
            {
                FeatureEvidence = ExperimentalBladeModels.FeatureEvidenceFor(model),
            };
        }
    }
}
