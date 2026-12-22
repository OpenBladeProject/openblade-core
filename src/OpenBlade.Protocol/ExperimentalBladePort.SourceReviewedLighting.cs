namespace OpenBlade.Protocol;

internal sealed partial class ExperimentalBladePort
{
    // Each exact product's pinned Synapse LED matrix backend uses 03/83 and
    // 03/03 for brightness, separately from its unreadable 03/0A matrix effect.
    // See evidence/source-reviewed-blades/2026-11-13-lighting-coverage.json.
    internal static bool SupportsIndependentLighting(ExperimentalBladeModel model) =>
        model.ThermalPolicy is { Lighting: not SourceReviewedLighting.None };

    // Seven separately reviewed MCU images implement a bounded active 0F/82
    // getter and matching 0F/02 setters, including actual color parameters.
    // Synapse's inherited old-matrix setter alone does not establish this API.
    internal static bool SupportsReviewedMcuLighting(ExperimentalBladeModel model) =>
        model.ProductId is 0x0245 or 0x028A or 0x028B or 0x028C or 0x02B7 or 0x02B8 or 0x02C7;

    private static bool SupportsOnlyIndependentLighting(ExperimentalBladeModel model) =>
        SupportsIndependentLighting(model) && !SupportsReviewedMcuLighting(model);

    // Built-in keyboard effects through the standard 03/0A matrix setter, with
    // no effect getter. Each exact product was reviewed separately and found to
    // encode the same arguments; no model's evidence admits another:
    // RZ09-0370: Synapse 624, pinned OpenRazer (RazerBlade142021) and OpenRGB
    //   (blade_14_2021_device).
    // RZ09-0409: Synapse 630 wired encoder (interface 2; its only 0F/82 caller is
    //   on the Bluetooth path).
    // RZ09-0406: Synapse 633's own effect catalog and wired interface selection,
    //   with LED-matrix modules normalized-identical to product 630.
    // RZ09-0313: Synapse 587 (WAVE_DIRECTION LeftRight) and pinned OpenRazer's
    //   standard-matrix branch; OpenRGB's native controller has no 024B entry.
    // The rows added on 2026-12-22 each name their own review file.
    // Like Synapse, OpenBlade applies its own selection without firmware readback.
    internal static bool UsesIntentOnlyMatrixEffects(ExperimentalBladeModel model) =>
        IntentOnlyMatrixEffectEvidence(model) is not null;

    internal static string? IntentOnlyMatrixEffectEvidence(ExperimentalBladeModel model) =>
        model.ThermalPolicy?.KeyboardEffects?.Review;

    // One-zone keyboards use the same setter, but their products offer no Wave.
    private static bool SupportsIntentOnlyWave(ExperimentalBladeModel model) =>
        model.ThermalPolicy is { KeyboardEffects.Wave: true };

    private static bool UsesLegacyReviewedMcuEffectSetter(ExperimentalBladeModel model) =>
        model.ProductId is 0x0245 or 0x028A or 0x028B or 0x028C;

    private static bool SupportsSourceReviewedLogo(ExperimentalBladeModel model) =>
        model.ThermalPolicy is { Lighting: SourceReviewedLighting.KeyboardBrightnessAndLogo };
}
