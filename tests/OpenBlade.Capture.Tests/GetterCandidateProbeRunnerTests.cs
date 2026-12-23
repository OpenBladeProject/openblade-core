using OpenBlade.Capture;
using OpenBlade.Protocol;

namespace OpenBlade.Capture.Tests;

public sealed class GetterCandidateProbeRunnerTests
{
    [Fact]
    public async Task DeviceModeRunner_SendsOnlyTheFixedQueryAndDisposes()
    {
        var session = new RecordingSession();
        var runner = DeviceModeRunner(session);

        HidSessionResult<GetterCandidateProbeSnapshot> result =
            await runner.RunAsync(default);

        Assert.Null(result.Failure);
        Assert.Equal("0300", result.Value!.ResponsePayloadHex);
        Assert.Equal([1], session.TransactionIds);
        RazerCommandSpec command = Assert.Single(session.Commands);
        Assert.Equal(DeviceModeProtocol.OperationClass, command.ClassId);
        Assert.Equal(DeviceModeProtocol.QueryOperationId, command.CommandId);
        Assert.Equal(DeviceModeProtocol.QueryArguments.ToArray(), command.Arguments.ToArray());
        Assert.Equal(2, command.ExpectedPayloadLength);
        Assert.Equal(1, session.DisposeCount);

        HidSessionResult<GetterCandidateProbeSnapshot> second =
            await runner.RunAsync(default);
        Assert.Equal(HidSessionFailureKind.Disposed, second.Failure);
        Assert.Single(session.Commands);
        Assert.Equal(1, session.DisposeCount);
    }

    [Fact]
    public async Task Runner_PreservesFirstFailureAndDoesNotRetry()
    {
        var diagnostic = new HidSessionFailureDiagnostic(
            HidSessionFailurePhase.ProtocolValidation,
            HidSessionFailureKind.ProtocolFailure,
            null,
            null)
        {
            ProtocolValidationFailure = HidProtocolValidationFailure.Status,
        };
        var session = new RecordingSession(
            failure: HidSessionFailureKind.ProtocolFailure,
            diagnostic: diagnostic);

        HidSessionResult<GetterCandidateProbeSnapshot> result =
            await DeviceModeRunner(session).RunAsync(default);

        Assert.Equal(HidSessionFailureKind.ProtocolFailure, result.Failure);
        Assert.Equal(diagnostic, result.Diagnostic);
        Assert.Single(session.Commands);
        Assert.Equal(1, session.DisposeCount);
    }

    [Fact]
    public async Task Runner_CanceledBeforeOpenPerformsNoIo()
    {
        var session = new RecordingSession();
        using var cancellation = new CancellationTokenSource();
        cancellation.Cancel();

        HidSessionResult<GetterCandidateProbeSnapshot> result =
            await DeviceModeRunner(session).RunAsync(cancellation.Token);

        Assert.Equal(HidSessionFailureKind.Canceled, result.Failure);
        Assert.Empty(session.Commands);
        Assert.Equal(0, session.DisposeCount);
    }

    [Fact]
    public void CandidateTypes_AreAbsentFromTheProductionProtocolAssembly()
    {
        string[] names = typeof(TargetBladeDevice).Assembly.GetTypes()
            .Select(type => type.FullName ?? string.Empty)
            .ToArray();

        Assert.DoesNotContain(names, name =>
            name.Contains("GetterCandidate", StringComparison.Ordinal));
    }

    private static DeviceModeQueryRunner DeviceModeRunner(
        IRazerCommandSession session) => new(
        static () => new ValidationRunContext(),
        new ActorFactory(new ValidationActor(
            session,
            new UnsupportedBatteryCommands(),
            new UnsupportedTemporaryCommands())),
        TimeProvider.System,
        TimeSpan.FromSeconds(3),
        TimeSpan.FromSeconds(5),
        new PendingDisposalRegistry());

    private sealed class ActorFactory(ValidationActor actor) : IValidationActorFactory
    {
        public ValueTask<HidSessionResult<ValidationActor>> OpenAsync(
            ValidationRunContext context) =>
            ValueTask.FromResult(new HidSessionResult<ValidationActor>(actor, null));
    }

    private sealed class RecordingSession(
        byte[]? response = null,
        HidSessionFailureKind? failure = null,
        HidSessionFailureDiagnostic? diagnostic = null) : IRazerCommandSession
    {
        private readonly byte[] response = response ?? [0x03, 0x00];

        internal List<byte> TransactionIds { get; } = [];
        internal List<RazerCommandSpec> Commands { get; } = [];
        internal int DisposeCount { get; private set; }

        public RazerCommandSessionDisposition Disposition { get; private set; } =
            RazerCommandSessionDisposition.Healthy;

        public Task<HidSessionResult<ReadOnlyMemory<byte>>> ExecuteAsync(
            RazerCommandSpec command,
            Func<TransactionIdAssignment> assignTransactionId,
            TimeSpan exchangeTimeout,
            CancellationToken cancellationToken)
        {
            TransactionIds.Add(assignTransactionId().TransactionId);
            Commands.Add(command);
            return Task.FromResult(failure is null
                ? new HidSessionResult<ReadOnlyMemory<byte>>(response, null)
                : new HidSessionResult<ReadOnlyMemory<byte>>(default, failure)
                {
                    Diagnostic = diagnostic,
                });
        }

        public ValueTask DisposeAsync()
        {
            DisposeCount++;
            Disposition = RazerCommandSessionDisposition.FullyDisposed;
            return ValueTask.CompletedTask;
        }
    }

    private sealed class UnsupportedBatteryCommands : IBatteryCommandClient
    {
        public Task<HidSessionResult<BatteryValidationSetting>> QueryAsync(
            byte transactionId,
            CancellationToken cancellationToken) => throw new NotSupportedException();

        public Task<HidSessionResult<HidUnit>> SetAsync(
            byte transactionId,
            BatteryValidationSetting setting,
            CancellationToken cancellationToken) => throw new NotSupportedException();
    }

    private sealed class UnsupportedTemporaryCommands : ITemporaryFullChargeCommandClient
    {
        public Task<HidSessionResult<bool>> QueryAsync(
            byte transactionId,
            CancellationToken cancellationToken) => throw new NotSupportedException();

        public Task<HidSessionResult<TemporaryFullChargeReading>> QueryReadingAsync(
            byte transactionId,
            CancellationToken cancellationToken) => throw new NotSupportedException();

        public Task<HidSessionResult<HidUnit>> SetAsync(
            byte transactionId,
            bool enabled,
            CancellationToken cancellationToken) => throw new NotSupportedException();
    }
}
