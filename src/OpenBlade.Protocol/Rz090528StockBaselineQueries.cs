using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

internal sealed record Rz090528StockBaselineSnapshot(FanRpmReadings? Fans, string? Failure);

/// <summary>
/// Developer-only stock Performance observations on the exact RZ09-0528. This type has no setter:
/// it can only send the three query commands below.
/// </summary>
internal sealed class Rz090528StockBaselineQueries : IAsyncDisposable
{
    private static readonly TimeSpan QueryTimeout = TimeSpan.FromSeconds(1);
    private readonly IRazerCommandSession session;
    private readonly ValidationRunContext context;
    private readonly ICoolingPadDiscoverySource pads;
    private readonly Func<bool> isolated;
    private bool failed;

    private Rz090528StockBaselineQueries(IRazerCommandSession session, ValidationRunContext context,
        ICoolingPadDiscoverySource pads, Func<bool> isolated)
    {
        this.session = session;
        this.context = context;
        this.pads = pads;
        this.isolated = isolated;
    }

    internal async Task<Rz090528StockBaselineSnapshot> ReadAsync(CancellationToken token)
    {
        // One snapshot takes five transactions; keep every sample complete or absent.
        if (context.RemainingTransactions < 5)
        {
            return new(null, "TransactionBudgetExhausted");
        }

        try
        {
            if (failed || !isolated())
            {
                return new(null, "IsolationOrSessionLost");
            }

            for (byte channel = 1; channel <= 2; channel++)
            {
                token.ThrowIfCancellationRequested();
                var mode = await QueryAsync(new(0x0D, 0x82, new byte[] { 1, channel, 0, 0 }, 4), token)
                    .ConfigureAwait(false);
                if (mode.Failure is not null || !mode.Value.Span.SequenceEqual(new byte[] { 1, channel, 2, 0 }))
                {
                    failed = true;
                    return new(null, "ThermalReadOrPairAmbiguous");
                }
            }

            var power = await QueryAsync(new(7, 0x8C, new byte[] { 0, 0 }, 2), token).ConfigureAwait(false);
            if (power.Failure is not null || !power.Value.Span.SequenceEqual(new byte[] { 0x11, 0x11 }))
            {
                return new(null, "FullPowerNotConfirmed");
            }

            if (pads.Observe() != CoolingPadConnectionState.Absent)
            {
                return new(null, "PadAbsenceLost");
            }

            var fans = new int[2];
            for (byte selector = 1; selector <= 2; selector++)
            {
                if (!isolated())
                {
                    return new(null, "IsolationLost");
                }

                token.ThrowIfCancellationRequested();
                var fan = await QueryAsync(new(0x0D, 0x88, new byte[] { 1, selector, 0 }, 3), token)
                    .ConfigureAwait(false);
                if (fan.Failure is not null || !FanRpmProtocol.TryDecodeQuery(
                    fan.Value.Span, (FanRpmSelector)selector, out fans[selector - 1]))
                {
                    failed = true;
                    return new(null, "FanReadAmbiguous");
                }
            }

            return isolated() ? new(new(fans[0], fans[1]), null) : new(null, "IsolationLost");
        }
        catch
        {
            failed = true;
            return new(null, "SnapshotReadAmbiguous");
        }
    }

    public ValueTask DisposeAsync() => session.DisposeAsync();

    private Task<HidSessionResult<ReadOnlyMemory<byte>>> QueryAsync(
        RazerCommandSpec command, CancellationToken token) =>
        context.TryAllocateTransaction(out byte transaction)
            ? session.ExecuteAsync(command, () => TransactionIdAssignment.Valid(transaction), QueryTimeout, token)
            : Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(default, HidSessionFailureKind.Exhausted));

    internal sealed class Source(
        IValidationActorFactory actors, ICoolingPadDiscoverySource pads, Func<bool> isolated)
    {
        internal bool IsEligible() => isolated() && pads.Observe() == CoolingPadConnectionState.Absent;

        internal async Task<Rz090528StockBaselineQueries> OpenAsync()
        {
            if (!IsEligible())
            {
                throw new InvalidOperationException("Baseline identity, isolation or pad absence not confirmed.");
            }

            var context = new ValidationRunContext();
            var opened = await actors.OpenAsync(context).ConfigureAwait(false);
            if (opened.Failure is not null || opened.Value is not { } actor)
            {
                if (opened.Value is not null)
                {
                    await opened.Value.DisposeAsync().ConfigureAwait(false);
                }

                throw new InvalidOperationException("Baseline query actor could not open.");
            }

            return new(actor.Session, context, pads, isolated);
        }
    }
}
