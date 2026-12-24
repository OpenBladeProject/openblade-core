using OpenBlade.NativeCustody;
using OpenBlade.Tray;

namespace OpenBlade.DeploymentClient;

internal interface ISelectedSessionAgentSource
{
    /// <summary>The selected native Agent, or null for the Agent beside the Tray.</summary>
    /// <exception cref="SessionAgentUnavailableException">
    /// A native installation exists but could not be verified or is changing.
    /// </exception>
    string? ReadNativePath(InstalledPayloadPaths paths);
}

// Nothing stays open: a held native image would block the next install, and the
// client only compares process paths with the answer.
internal sealed class WindowsSelectedSessionAgentSource : ISelectedSessionAgentSource
{
    public string? ReadNativePath(InstalledPayloadPaths paths)
    {
        using ActiveSessionAgent agent = ActiveSessionAgent.Resolve(
            paths.InstallDirectory,
            () => WindowsNativeSelectedAgent.OpenProduct(
                () => ActiveSessionAgent.ReadServiceCommand(WindowsRegistryReader.ReadLocalMachineString)));
        return agent.NativeVersion is null ? null : agent.ExecutablePath;
    }
}
