using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

public sealed class BatteryValidationRunFactoryTests
{
    [Fact]
    public async Task OpenAsync_AlreadyCanceled_DoesNotCreateContextOrOpenActor()
    {
        int contexts = 0;
        var actors = new ActorFactory(new Session());
        var factory = new BatteryValidationRunFactory(
            () => { contexts++; return new ValidationRunContext(); }, actors);

        HidSessionResult<IBatteryValidationPort> result = await factory.OpenAsync(new CancellationToken(true));

        Assert.Equal(HidSessionFailureKind.Canceled, result.Failure);
        Assert.Equal(0, contexts);
        Assert.Equal(0, actors.OpenCount);
    }

    [Fact]
    public async Task OpenAsync_CancellationAfterActorOpen_DisposesActorAndReturnsCanceled()
    {
        using var cancellation = new CancellationTokenSource();
        var session = new Session();
        var actors = new ActorFactory(session) { OnOpen = cancellation.Cancel };

        HidSessionResult<IBatteryValidationPort> result = await Factory(actors).OpenAsync(cancellation.Token);

        Assert.Equal(HidSessionFailureKind.Canceled, result.Failure);
        Assert.Null(result.Value);
        Assert.Equal(1, session.DisposeCount);
    }

    [Fact]
    public async Task OpenAsync_FailureWithActor_DisposesActorAndPreservesFailure()
    {
        var session = new Session();
        var actors = new ActorFactory(session) { Failure = HidSessionFailureKind.ConflictBlocked };

        HidSessionResult<IBatteryValidationPort> result = await Factory(actors).OpenAsync(default);

        Assert.Equal(HidSessionFailureKind.ConflictBlocked, result.Failure);
        Assert.Null(result.Value);
        Assert.Equal(1, session.DisposeCount);
    }

    [Fact]
    public async Task DisposedPort_IsIdempotentAndDoesNoMoreIo()
    {
        var session = new Session();
        IBatteryValidationPort port = (await Factory(new ActorFactory(session)).OpenAsync(default)).Value!;

        await port.DisposeAsync();
        await port.DisposeAsync();

        Assert.Equal(1, session.DisposeCount);
        Assert.Equal(HidSessionFailureKind.Disposed, (await port.QueryAsync(default)).Failure);
        Assert.Equal(
            HidSessionFailureKind.Disposed,
            (await port.ApplyAsync(BatteryValidationSetting.Limit80, default)).Failure);
        Assert.Equal(0, session.ExecuteCount);
    }

    private static BatteryValidationRunFactory Factory(ActorFactory actors) =>
        new(static () => new ValidationRunContext(), actors);

    private sealed class ActorFactory(Session session) : IValidationActorFactory
    {
        internal int OpenCount { get; private set; }

        internal Action? OnOpen { get; init; }

        internal HidSessionFailureKind? Failure { get; init; }

        public ValueTask<HidSessionResult<ValidationActor>> OpenAsync(ValidationRunContext context)
        {
            OpenCount++;
            OnOpen?.Invoke();
            var actor = new ValidationActor(
                session, new BatteryCommandClient(session, TimeSpan.FromSeconds(3)));
            return ValueTask.FromResult(new HidSessionResult<ValidationActor>(actor, Failure));
        }
    }

    private sealed class Session : IRazerCommandSession
    {
        public RazerCommandSessionDisposition Disposition { get; private set; }

        internal int DisposeCount { get; private set; }

        internal int ExecuteCount { get; private set; }

        public Task<HidSessionResult<ReadOnlyMemory<byte>>> ExecuteAsync(
            RazerCommandSpec command,
            Func<TransactionIdAssignment> assignTransactionId,
            TimeSpan exchangeTimeout,
            CancellationToken cancellationToken)
        {
            ExecuteCount++;
            return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(
                default, HidSessionFailureKind.NativeIoFailure));
        }

        public ValueTask DisposeAsync()
        {
            DisposeCount++;
            Disposition = RazerCommandSessionDisposition.FullyDisposed;
            return ValueTask.CompletedTask;
        }
    }
}
