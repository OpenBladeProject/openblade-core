using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

internal sealed partial class ExperimentalBladePort
{
    // RZ09-0370, RZ09-0409, RZ09-0406 and RZ09-0313 keyboard effects. Synapse
    // 624's effect encoder, OpenRazer's standard matrix setters and OpenRGB's
    // blade_14_2021_device (0370), and the wired LED-matrix encoder of Synapse
    // 630 (0409), 633 (0406) and 587 (0313), each send these 03/0A arguments
    // for LED 5: Off [0], Wave [1,dir], Breathing [3,3], [3,1,RGB] or
    // [3,2,RGB,RGB], Spectrum [4] and Static [6,RGB]. Products 624, 630, 633
    // and 587 declare Wave as LeftRight (left=1, right=2). No source has a
    // wired effect getter, so this never queries 0F/82 or 03/8A: brightness and
    // logo keep their own readback, and the effect stays OpenBlade intent, as in
    // Synapse. UsesIntentOnlyMatrixEffects admits each exact product separately.
    // Later rows were reviewed against the same encoder in their own files; a row
    // without Wave is refused before this point.
    internal static byte[] CreateIntentOnlyMatrixEffectArguments(LightingSettings settings) =>
        settings.Effect switch
        {
            LightingEffect.Off => [0],
            LightingEffect.Wave => [1, ReviewedMcuWaveDirection(settings)],
            LightingEffect.Breathing => CreateReviewedMcuBreathingArguments(settings, legacy: true),
            LightingEffect.Spectrum => [4],
            LightingEffect.Static => [6, settings.Color.Red, settings.Color.Green, settings.Color.Blue],
            _ => throw new CapabilityUnavailableException(
                "This keyboard effect is not admitted for the exact model."),
        };

    private async Task SetIntentOnlyMatrixLightingAsync(
        LightingSettings settings,
        CancellationToken cancellationToken)
    {
        byte[] arguments = CreateIntentOnlyMatrixEffectArguments(settings);
        byte raw = LightingBrightnessProtocol.PercentToRaw(settings.Brightness);
        string requested = $"{settings.Effect};Raw={raw};Logo={settings.LogoMode?.ToString() ?? "Unchanged"}";
        await operationGate.WaitAsync(cancellationToken).ConfigureAwait(false);
        bool submitted = false;
        try
        {
            RequireWriteAdmission();
            byte baselineRaw = await ReadBrightnessAsync(cancellationToken).ConfigureAwait(false);
            LogoLightingMode? baselineLogo = settings.LogoMode is null
                ? null
                : await ReadLogoAsync(cancellationToken).ConfigureAwait(false);
            policy.Record("KeyboardLighting", "Baseline", "Unavailable", requested: requested,
                confirmed: $"Effect=Unavailable;Raw={baselineRaw};Logo={baselineLogo?.ToString() ?? "Unchanged"}",
                failure: "EffectReadbackUnavailable");

            async Task ApplyBrightnessAsync()
            {
                if (baselineRaw == raw)
                {
                    return;
                }
                RequireWriteAdmission();
                await ExchangeAsync("KeyboardBrightness", 0x03, 0x03, [1, 5, raw], true,
                    cancellationToken).ConfigureAwait(false);
                submitted = true;
                if (await ReadBrightnessAsync(cancellationToken).ConfigureAwait(false) != raw)
                {
                    throw new IOException(
                        "Independent keyboard brightness readback did not confirm the requested raw value.");
                }
                baselineRaw = raw;
            }

            // The same order as the other independent backends: a visible effect
            // gets its brightness first; Off, or a lit effect leaving zero
            // brightness, is staged while the keyboard is still dark.
            bool brightnessAfterEffect = settings.Effect == LightingEffect.Off
                || baselineRaw == 0 && raw != 0;
            if (!brightnessAfterEffect)
            {
                await ApplyBrightnessAsync().ConfigureAwait(false);
            }
            RequireWriteAdmission();
            await ExchangeAsync("KeyboardLighting", 0x03, 0x0A, arguments, true, cancellationToken,
                variableResponse: true,
                payloadValidator: static value => value.Length <= RazerReport.MaximumPayloadLength,
                requireEcho: false).ConfigureAwait(false);
            submitted = true;
            if (brightnessAfterEffect)
            {
                await ApplyBrightnessAsync().ConfigureAwait(false);
            }
            if (settings.LogoMode is { } logo && logo != baselineLogo)
            {
                await SetLogoAsync(logo, cancellationToken, () => submitted = true)
                    .ConfigureAwait(false);
            }
            policy.Record("KeyboardLighting", "Readback", "Unavailable", submitted,
                requested, "EffectIntent", "EffectReadbackUnavailable");
        }
        catch (Exception exception)
        {
            throw MapWriteFailure("KeyboardLighting", submitted, exception);
        }
        finally
        {
            operationGate.Release();
        }
    }
}
