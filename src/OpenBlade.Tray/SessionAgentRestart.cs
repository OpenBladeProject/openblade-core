using System.Diagnostics;
using OpenBlade.Contracts;

namespace OpenBlade.Tray;

/// <summary>
/// Starts a Session Agent that ended soon after the tray started it, for
/// example because the installation or the service was still changing. It looks
/// three times with growing waits and then leaves the agent alone until the next
/// tray start or sign-in.
/// </summary>
/// <remarks>
/// The token ends it before the tray exits. A shutdown of OpenBlade holds the
/// looks while it is open: one that is canceled or cannot be confirmed lets them
/// go on, and one that happened exits the tray first. Setup, the deployment
/// broker and the uninstaller end the tray before they stop the agent, so an
/// agent stopped on purpose is never started again. An agent that still runs, or
/// is still ending, keeps its shutdown event, and two agents that start at once
/// are settled by the agent's own sign-in lease.
/// </remarks>
internal static class SessionAgentRestart
{
    internal static readonly TimeSpan[] Waits =
        [TimeSpan.FromMinutes(1), TimeSpan.FromMinutes(5), TimeSpan.FromMinutes(15)];

    /// <param name="looks">
    /// Held during each look, and by a shutdown for as long as it is open.
    /// </param>
    /// <param name="cancellationToken">Ends the looks for good.</param>
    internal static Task RunAsync(SemaphoreSlim looks, CancellationToken cancellationToken) => RunAsync(
        Environment.IsPrivilegedProcess,
        looks,
        Task.Delay,
        ActiveSessionAgent.Resolve,
        IsRunning,
        Process.Start,
        cancellationToken);

    internal static async Task RunAsync(
        bool elevated,
        SemaphoreSlim looks,
        Func<TimeSpan, CancellationToken, Task> delay,
        Func<ActiveSessionAgent> resolve,
        Func<string, bool> isRunning,
        Func<ProcessStartInfo, Process?> start,
        CancellationToken cancellationToken)
    {
        // The agent would inherit the tray's elevation, which it refuses.
        if (elevated)
        {
            return;
        }

        foreach (TimeSpan wait in Waits)
        {
            try
            {
                await delay(wait, cancellationToken).ConfigureAwait(false);
                await looks.WaitAsync(cancellationToken).ConfigureAwait(false);
                try
                {
                    _ = SessionAgentLauncher.TryStart(
                        resolve,
                        info =>
                        {
                            // An agent that cannot be told apart from a running one
                            // throws here and is not started.
                            if (isRunning(info.FileName))
                            {
                                return null;
                            }

                            cancellationToken.ThrowIfCancellationRequested();
                            Trace.TraceWarning("OpenBlade is starting its Session Agent again because it is not running.");
                            return start(info);
                        });
                }
                finally
                {
                    _ = looks.Release();
                }
            }
            catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
            {
                return;
            }
            catch (Exception exception)
            {
                DiagnosticTrace.TraceException(
                    "OpenBlade.Tray.SessionAgentRestart",
                    "StartSessionAgent",
                    exception);
            }
        }
    }

    /// <summary>
    /// Whether the agent's shutdown event exists. It is closed again at once: the
    /// agent refuses to start while anyone else holds it.
    /// </summary>
    internal static bool IsRunning(string executable)
    {
        if (!EventWaitHandle.TryOpenExisting(
            SessionAgentShutdownEndpoint.ForExecutablePath(executable),
            out EventWaitHandle? shutdown))
        {
            return false;
        }

        shutdown.Dispose();
        return true;
    }
}
