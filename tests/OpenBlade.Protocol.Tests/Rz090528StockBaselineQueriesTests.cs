using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

public sealed class Rz090528StockBaselineQueriesTests
{
    [Fact]
    public async Task ReadsPerformanceFullPowerAndFansWithQueriesOnly()
    {
        var session = new Session();
        await using (var queries = await Source(session, new Pad()).OpenAsync())
        {
            var sample = await queries.ReadAsync(CancellationToken.None);
            Assert.Null(sample.Failure);
            Assert.Equal(new FanRpmReadings(3000, 3000), sample.Fans);
        }

        Assert.Equal(["0D82", "0D82", "078C", "0D88", "0D88"], session.Commands);
        Assert.True(session.Disposed);
    }

    [Theory]
    [InlineData(CoolingPadConnectionState.PresentExact, true)]
    [InlineData(CoolingPadConnectionState.Absent, false)]
    public async Task RefusesPadPresenceOrLostIsolationBeforeOpening(CoolingPadConnectionState pad, bool isolated)
    {
        var actors = new Actors(new Session());
        var source = new Rz090528StockBaselineQueries.Source(actors, new Pad { State = pad }, () => isolated);
        Assert.False(source.IsEligible());
        await Assert.ThrowsAsync<InvalidOperationException>(source.OpenAsync);
        Assert.Equal(0, actors.Opens);
    }

    [Theory]
    [InlineData("0D82", "ThermalReadOrPairAmbiguous")]
    [InlineData("0D88", "FanReadAmbiguous")]
    public async Task AmbiguousReadStopsEveryLaterQuery(string failing, string expected)
    {
        var session = new Session { Failing = failing };
        await using var queries = await Source(session, new Pad()).OpenAsync();
        Assert.Equal(expected, (await queries.ReadAsync(CancellationToken.None)).Failure);
        int submitted = session.Commands.Count;
        Assert.Equal("IsolationOrSessionLost", (await queries.ReadAsync(CancellationToken.None)).Failure);
        Assert.Equal(submitted, session.Commands.Count);
    }

    [Theory]
    [InlineData(0, 0x11, "ThermalReadOrPairAmbiguous")]
    [InlineData(2, 0x07, "FullPowerNotConfirmed")]
    public async Task RejectsAnotherModeOrPowerSource(byte mode, byte power, string expected)
    {
        await using var queries = await Source(new Session { Mode = mode, Power = power }, new Pad()).OpenAsync();
        var sample = await queries.ReadAsync(CancellationToken.None);
        Assert.Equal(expected, sample.Failure);
        Assert.Null(sample.Fans);
    }

    [Fact]
    public async Task PadArrivalAndExhaustedBudgetEndObservation()
    {
        var pad = new Pad();
        var session = new Session();
        await using var queries = await Source(session, pad).OpenAsync();
        Rz090528StockBaselineSnapshot sample;
        while ((sample = await queries.ReadAsync(CancellationToken.None)).Failure is null)
        {
        }

        Assert.Equal("TransactionBudgetExhausted", sample.Failure);
        Assert.True(session.Commands.Count >= 80, "Preflight and fifteen samples must fit in one session.");

        await using var second = await Source(new Session(), pad).OpenAsync();
        pad.State = CoolingPadConnectionState.PresentExact;
        Assert.Equal("PadAbsenceLost", (await second.ReadAsync(CancellationToken.None)).Failure);
    }

    private static Rz090528StockBaselineQueries.Source Source(Session session, Pad pad) =>
        new(new Actors(session), pad, () => true);

    private sealed class Pad : ICoolingPadDiscoverySource
    {
        internal CoolingPadConnectionState State = CoolingPadConnectionState.Absent;
        public CoolingPadConnectionState Observe() => State;
    }

    private sealed class Actors(Session session) : IValidationActorFactory
    {
        internal int Opens;
        public ValueTask<HidSessionResult<ValidationActor>> OpenAsync(ValidationRunContext context)
        {
            Opens++;
            return ValueTask.FromResult(new HidSessionResult<ValidationActor>(new ValidationActor(session,
                new BatteryCommandClient(session, TimeSpan.FromSeconds(3))), null));
        }
    }

    private sealed class Session : IRazerCommandSession
    {
        internal readonly List<string> Commands = [];
        internal string? Failing;
        internal byte Mode = 2, Power = 0x11;
        internal bool Disposed;
        public RazerCommandSessionDisposition Disposition => RazerCommandSessionDisposition.Healthy;

        public Task<HidSessionResult<ReadOnlyMemory<byte>>> ExecuteAsync(RazerCommandSpec command,
            Func<TransactionIdAssignment> assignTransactionId, TimeSpan exchangeTimeout,
            CancellationToken cancellationToken)
        {
            _ = assignTransactionId();
            string id = $"{command.ClassId:X2}{command.CommandId:X2}";
            Commands.Add(id);
            if (id == Failing)
            {
                return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(default, HidSessionFailureKind.Timeout));
            }

            byte[] response = id switch
            {
                "0D82" => [1, command.Arguments.Span[1], Mode, 0],
                "0D88" => [1, command.Arguments.Span[1], 30],
                "078C" => [Power, 0x11],
                _ => throw new InvalidOperationException($"Unexpected command {id}."),
            };
            return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(response, null));
        }

        public ValueTask DisposeAsync()
        {
            Disposed = true;
            return ValueTask.CompletedTask;
        }
    }
}
