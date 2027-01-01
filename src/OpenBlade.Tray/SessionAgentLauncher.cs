using System.Diagnostics;
using OpenBlade.Contracts;

namespace OpenBlade.Tray;

internal static class SessionAgentLauncher
{
    internal static bool TryStart() => TryStart(ActiveSessionAgent.Resolve, Process.Start);

    internal static bool TryStart(
        Func<ActiveSessionAgent> resolve,
        Func<ProcessStartInfo, Process?> start)
    {
        using ActiveSessionAgent agent = resolve();
        if (!File.Exists(agent.ExecutablePath))
        {
            return false;
        }

        // Setup can publish another installation after the agent was resolved.
        agent.RequireCurrent();
        using Process? process = start(new ProcessStartInfo
        {
            FileName = agent.ExecutablePath,
            WorkingDirectory = agent.WorkingDirectory,
            UseShellExecute = false,
            CreateNoWindow = true,
            WindowStyle = ProcessWindowStyle.Hidden,
        });
        return process is not null;
    }

    internal static bool TryStop() => TryStop(AppContext.BaseDirectory, ActiveSessionAgent.Resolve);

    /// <summary>
    /// Stops the agent beside the tray and the native installation's agent. Both
    /// can be running after a backend change. The first needs no verification, so
    /// it stops even when the native installation cannot be resolved.
    /// </summary>
    internal static bool TryStop(string trayDirectory, Func<ActiveSessionAgent> resolve)
    {
        string sibling = ActiveSessionAgent.SiblingPath(trayDirectory);
        bool stopped = TrySignal(sibling);
        using ActiveSessionAgent agent = resolve();
        return agent.ExecutablePath == sibling ? stopped : TrySignal(agent.ExecutablePath) || stopped;
    }

    private static bool TrySignal(string executable)
    {
        try
        {
            using EventWaitHandle shutdownEvent = EventWaitHandle.OpenExisting(
                SessionAgentShutdownEndpoint.ForExecutablePath(executable));
            return shutdownEvent.Set();
        }
        catch (WaitHandleCannotBeOpenedException)
        {
            return false;
        }
    }
}
