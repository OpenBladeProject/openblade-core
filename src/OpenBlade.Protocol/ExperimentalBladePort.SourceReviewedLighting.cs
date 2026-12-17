namespace OpenBlade.Protocol;

internal sealed partial class ExperimentalBladePort
{
    // Each exact product's pinned Synapse LED matrix backend uses 03/83 and
    // 03/03 for brightness, separately from its unreadable 03/0A matrix effect.
    // See evidence/source-reviewed-blades/2026-11-13-lighting-coverage.json.
    internal static bool SupportsIndependentLighting(ExperimentalBladeModel model) =>
        model.ProductId is 0x0234 or 0x0245 or 0x0246 or 0x024B or 0x024C or 0x0253
            or 0x0268 or 0x026F or 0x0270 or 0x0276 or 0x0279 or 0x02B6 || SupportsReviewedMcuLighting(model);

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
    // RZ09-0370 (1532:0270): Synapse 624 effect encoder, pinned OpenRazer
    //   (RazerBlade142021) and OpenRGB (blade_14_2021_device);
    //   evidence/source-reviewed-blades/2026-12-03-rz09-0370-keyboard-effects.json.
    // RZ09-0409 (1532:0276): Synapse 630 wired LED-matrix encoder (interface 2;
    //   its only 0F/82 caller is on the Bluetooth path);
    //   evidence/source-reviewed-blades/2026-12-02-rz09-0409-keyboard-effects.json.
    // RZ09-0406 (1532:0279): Synapse 633's own effect catalog and wired interface
    //   selection, with LED-matrix modules normalized-identical to product 630;
    //   evidence/source-reviewed-blades/2026-12-05-rz09-0406-keyboard-effects.json.
    // RZ09-0313 (1532:024B): Synapse 587 effect encoder (WAVE_DIRECTION
    //   LeftRight) and pinned OpenRazer standard-matrix branch for 024B;
    //   OpenRGB's native controller has no 024B entry;
    //   evidence/source-reviewed-blades/2026-12-17-rz09-0313-keyboard-effects.json.
    // Like Synapse, OpenBlade applies its own selection without firmware readback.
    internal static bool UsesIntentOnlyMatrixEffects(ExperimentalBladeModel model) =>
        IntentOnlyMatrixEffectEvidence(model) is not null;

    internal static string? IntentOnlyMatrixEffectEvidence(ExperimentalBladeModel model) => model.ProductId switch
    {
        0x0270 => "evidence/source-reviewed-blades/2026-12-03-rz09-0370-keyboard-effects.json",
        0x0276 => "evidence/source-reviewed-blades/2026-12-02-rz09-0409-keyboard-effects.json",
        0x0279 => "evidence/source-reviewed-blades/2026-12-05-rz09-0406-keyboard-effects.json",
        0x024B => "evidence/source-reviewed-blades/2026-12-17-rz09-0313-keyboard-effects.json",
        _ => null,
    };

    private static bool UsesLegacyReviewedMcuEffectSetter(ExperimentalBladeModel model) =>
        model.ProductId is 0x0245 or 0x028A or 0x028B or 0x028C;

    private static bool SupportsSourceReviewedLogo(ExperimentalBladeModel model) =>
        SupportsIndependentLighting(model) && model.ProductId is not (0x0246 or 0x0268 or 0x026F or 0x028A);
}
