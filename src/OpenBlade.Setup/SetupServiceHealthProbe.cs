using System.IO.Pipes;
using System.Security.Principal;
using OpenBlade.Contracts;

namespace OpenBlade.Setup;

public interface ISetupServiceHealthProbe
{
    Task VerifyAsync(CancellationToken cancellationToken);

    internal Task VerifyWithTimingAsync(CancellationToken cancellationToken, SetupServiceHealthTiming timing)
        => VerifyAsync(cancellationToken);
}

// The Service runs and answers, but only to say that it did not take over the
// laptop. An install that ends there did not work, so this is a failed check. It
// is no IOException, which the check would repeat: asking again changes nothing.
// Only the Service's own answer can say that it is about the records.
internal sealed class SetupServiceBlockedException(bool recordsUnconfirmed = false) : InvalidOperationException(recordsUnconfirmed
    ? SetupStrings.Get("OpenBlade cannot control this laptop, because the records that another version of OpenBlade left on this computer could not be confirmed. Install the newest version of OpenBlade. If this is already the newest version, report a problem on GitHub and attach the setup log.")
    : SetupStrings.Get("OpenBlade cannot control this laptop, because it could not check its records on this computer. Restart the computer, then run this installer again. If this happens again, report a problem on GitHub and attach the setup log."));

public sealed class SetupServiceHealthProbe : ISetupServiceHealthProbe
{
    private readonly Func<CancellationToken, ValueTask<Stream>> connectAsync;
    private readonly Func<GetStatusRequest> createRequest;

    public SetupServiceHealthProbe()
        : this(token => ConnectAsync(TokenImpersonationLevel.None, token), CreateStatusRequest)
    {
    }

    public SetupServiceHealthProbe(
        Func<CancellationToken, ValueTask<Stream>> connectAsync,
        Func<GetStatusRequest> createRequest)
    {
        this.connectAsync = connectAsync ?? throw new ArgumentNullException(nameof(connectAsync));
        this.createRequest = createRequest ?? throw new ArgumentNullException(nameof(createRequest));
    }

    internal static SetupServiceHealthProbe CreateCandidate()
        => new(token => ConnectAsync(TokenImpersonationLevel.Identification, token), CreateStatusRequest);

    private static GetStatusRequest CreateStatusRequest()
        => new(OpenBladeIpc.ProtocolVersion, Guid.NewGuid());

    public Task VerifyAsync(CancellationToken cancellationToken)
        => VerifyAsync(cancellationToken, timing: null);

    Task ISetupServiceHealthProbe.VerifyWithTimingAsync(
        CancellationToken cancellationToken,
        SetupServiceHealthTiming timing)
        => VerifyAsync(cancellationToken, timing);

    internal async Task VerifyAsync(
        CancellationToken cancellationToken,
        SetupServiceHealthTiming? timing,
        SetupCandidateServiceVerification? candidate = null)
    {
        if (candidate is not null)
        {
            cancellationToken.ThrowIfCancellationRequested();
        }

        if (timing is not null)
        {
            timing.StagesObserved = true;
        }
        GetStatusRequest request = createRequest();
        timing?.Connect.Begin(cancellationToken);
        try
        {
            await using Stream connection = await connectAsync(cancellationToken);
            timing?.Connect.End(cancellationToken, succeeded: true);
            try
            {
                if (candidate is not null)
                {
                    candidate.VerifyPeer(connection);
                    await candidate.VerifyLaunchAsync(cancellationToken);
                }

                await VerifyConnectionAsync(connection, request, cancellationToken, timing);

                // Keep the original client handle through the final checks.
                if (candidate is not null)
                {
                    candidate.VerifyPeer(connection);
                    await candidate.VerifyLaunchAsync(cancellationToken);
                }
            }
            finally
            {
                timing?.IdentifyPeer(connection);
            }
        }
        finally
        {
            timing?.Connect.FailIfPending(cancellationToken);
        }
    }

    private static async Task VerifyConnectionAsync(
        Stream connection,
        GetStatusRequest request,
        CancellationToken cancellationToken,
        SetupServiceHealthTiming? timing)
    {
        await IpcMessageCodec.WriteRequestAsync(connection, request, cancellationToken, timing?.RequestWrite);
        ServiceServerFrame frame;
        timing?.ResponseRead.Begin(cancellationToken);
        try
        {
            frame = await IpcMessageCodec.ReadServerFrameAsync(connection, cancellationToken);
            timing?.ResponseRead.End(cancellationToken, succeeded: true);
        }
        finally
        {
            timing?.ResponseRead.FailIfPending(cancellationToken);
        }

        if (frame is not ServiceResponse response)
        {
            throw new InvalidDataException("Service health check returned an unexpected frame.");
        }

        if (response.RequestId != request.RequestId)
        {
            throw new InvalidDataException("Service health response ID does not match the request.");
        }

        if (!response.Success || response.Status is null)
        {
            throw new InvalidDataException("Service health check did not return a status snapshot.");
        }

        if (response.Status.ControlsOffReason is ControlsOffReason.TakeoverRefused or ControlsOffReason.TakeoverRecordsUnavailable)
        { throw new SetupServiceBlockedException(response.Status.ControlsOffReason == ControlsOffReason.TakeoverRefused); }
    }

    private static async ValueTask<Stream> ConnectAsync(
        TokenImpersonationLevel impersonationLevel, CancellationToken cancellationToken)
    {
        var pipe = new NamedPipeClientStream(
            ".",
            OpenBladeIpc.PipeName,
            PipeDirection.InOut,
            PipeOptions.Asynchronous,
            impersonationLevel);
        try
        {
            await pipe.ConnectAsync(cancellationToken);
            return pipe;
        }
        catch
        {
            await pipe.DisposeAsync();
            throw;
        }
    }
}
