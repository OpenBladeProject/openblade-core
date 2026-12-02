using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

internal sealed partial class ExperimentalBladePort : IWriteOnlyKeyboardEffectPort
{
    public async Task SubmitKeyboardEffectAsync(
        LightingSettings value, Func<bool> writeAllowed, CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(writeAllowed);
        recoveryWriteGate.ThrowIfBlocked();
        RequireLightingModel();
        if (!UsesSynapseWriteOnlyKeyboardEffects(model) || !value.ControlsKeyboardEffect
            || value.LogoMode.HasValue || value.IndependentControls is not null
            || !IsSupportedLightingSetting(value))
        {
            throw new CapabilityUnavailableException("This exact-model command requires an explicit keyboard-only effect.");
        }

        byte[] arguments = CreateLegacyMatrixEffectArguments(value);
        await operationGate.WaitAsync(cancellationToken).ConfigureAwait(false);
        bool submitted = false;
        try
        {
            // Product 630's exact USB path uses 03/0A for built-in effects. A
            // command acknowledgement leaves the current effect unreadable.
            RequireWriteAdmission();
            await ExchangeAsync("KeyboardLighting", 0x03, 0x0A, arguments, true, cancellationToken,
                variableResponse: true, requireEcho: false, writeAdmission: writeAllowed).ConfigureAwait(false);
            submitted = true;

            if (value.Effect != LightingEffect.Off)
            {
                byte brightness = LightingBrightnessProtocol.PercentToRaw(value.Brightness);
                if (await ReadBrightnessAsync(cancellationToken).ConfigureAwait(false) != brightness)
                {
                    RequireWriteAdmission();
                    await WriteIndependentLightingCommandAsync(0x03, [1, 5, brightness], cancellationToken, writeAllowed)
                        .ConfigureAwait(false);
                    if (await ReadBrightnessAsync(cancellationToken).ConfigureAwait(false) != brightness)
                    {
                        throw new IOException("Independent keyboard brightness readback did not confirm the updated value.");
                    }
                }
            }

            policy.Record("KeyboardLighting", "EffectSubmission", "SubmittedUnverified", true,
                requested: value.Effect.ToString());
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
