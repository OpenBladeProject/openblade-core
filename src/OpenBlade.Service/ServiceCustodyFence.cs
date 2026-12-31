using OpenBlade.Contracts;
using OpenBlade.NativeCustody;

namespace OpenBlade.Service;

// NativeCustody classified the admission failure as a fence: retained history
// needs a trust domain this build does not have, or custody evidence is
// structurally unresolved. A restart reads the same evidence, so the Service does
// not take over the laptop and stays running only to say why (BlockedService).
// Lock contention is not a fence; NativeCustody retries it and then fails startup
// so SCM's restart actions apply.
internal sealed class ServiceCustodyFencedException(Exception cause) : Exception(Describe(cause), cause)
{
    // Only a refusal that is about the records blames them, and so the version
    // that wrote them.
    internal ControlsOffReason Reason { get; } = NativeCustodyAdmission.IsAccessFailure(cause)
        ? ControlsOffReason.TakeoverRecordsUnavailable : ControlsOffReason.TakeoverRefused;

    private static string Describe(Exception cause) => (cause is NativePackageTrustRefusedException
        ? "OpenBlade Service did not take control of the laptop: this PC keeps native or handoff history from a developer (LocalDev) build, and this build cannot verify it. The laptop controls stay off for as long as that history is there. A LocalDev build can still use it."
        : NativeCustodyAdmission.IsAccessFailure(cause)
        ? "OpenBlade Service did not take control of the laptop: it could not check its records on this computer."
        : "OpenBlade Service did not take control of the laptop: its native handoff records could not be confirmed safe.")
        + " Detail: " + NativeCustodyAdmission.Detail(cause);
}

internal static class ServiceHostRun
{
    // Runs the host as IHost.Run does. A custody fence is reported once. Then
    // explain answers the pipe until something stops the Service, and the host
    // stops through its lifetime, so WindowsServiceLifetime reports
    // SERVICE_STOPPED with exit code 0. Setup's restart actions (failure flag 1,
    // WindowsSetupPlatform.ConfigureServiceAsync) act only on a crash or a
    // nonzero exit code, so they do not restart a fenced Service.
    // Returns false when startup was fenced.
    internal static bool Run(IHost host, Action<ServiceCustodyFencedException> report,
        Func<IHost, ServiceCustodyFencedException, Task> explain)
    {
        try
        {
            try { host.StartAsync().GetAwaiter().GetResult(); }
            catch (ServiceCustodyFencedException fence)
            {
                report(fence);
                try { explain(host, fence).GetAwaiter().GetResult(); }
                finally { StopFenced(host); }
                return false;
            }
            host.WaitForShutdown();
            return true;
        }
        finally { host.Dispose(); }
    }

    // Host.StopAsync cannot run once a hosted service failed to construct (its
    // hosted-service list was never resolved). With no hosted service started,
    // stopping is the host's own last steps: signal stopping and stopped, then
    // stop the host lifetime. WindowsServiceLifetime waits for the stopped
    // signal before it reports SERVICE_STOPPED.
    private static void StopFenced(IHost host)
    {
        var application = host.Services.GetRequiredService<IHostApplicationLifetime>();
        application.StopApplication();
        if (application is Microsoft.Extensions.Hosting.Internal.ApplicationLifetime signals) { signals.NotifyStopped(); }
        host.Services.GetRequiredService<IHostLifetime>().StopAsync(CancellationToken.None).GetAwaiter().GetResult();
    }
}
