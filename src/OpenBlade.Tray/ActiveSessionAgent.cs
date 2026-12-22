using System.ComponentModel;
using System.Security;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;

namespace OpenBlade.Tray;

/// <summary>
/// The Session Agent that belongs to the installed backend: the one beside the
/// tray, or the selected native installation's. A native image stays pinned
/// until disposal.
/// </summary>
internal sealed class ActiveSessionAgent : IDisposable
{
    internal const string FileName = "OpenBlade.SessionAgent.exe";
    private readonly WindowsNativeSelectedAgent? native;

    private ActiveSessionAgent(string trayDirectory, WindowsNativeSelectedAgent? native)
    {
        this.native = native;
        WorkingDirectory = native?.AppDirectory ?? trayDirectory;
        ExecutablePath = native?.AgentPath ?? SiblingPath(trayDirectory);
    }

    internal string ExecutablePath { get; }

    internal string WorkingDirectory { get; }

    /// <summary>The native product version, or null for the managed backend.</summary>
    internal string? NativeVersion => native?.Version;

    internal static string SiblingPath(string trayDirectory) => Path.Combine(trayDirectory, FileName);

    /// <exception cref="SessionAgentUnavailableException">
    /// A native installation exists but could not be verified or is changing.
    /// </exception>
    internal static ActiveSessionAgent Resolve() => Resolve(
        AppContext.BaseDirectory, WindowsNativeEpochFiles.ProductRoot, WindowsRegistryReader.ReadLocalMachineString);

    internal static ActiveSessionAgent Resolve(
        string trayDirectory,
        string productRoot,
        Func<string, string, string?> readLocalMachine) =>
        Resolve(
            trayDirectory,
            () => WindowsNativeSelectedAgent.OpenProduct(productRoot, () => ReadServiceCommand(readLocalMachine)));

    internal static ActiveSessionAgent Resolve(
        string trayDirectory,
        Func<WindowsNativeSelectedAgent?> openNative) =>
        new(trayDirectory, Verified(openNative));

    /// <summary>Refuses when the native selection changed since it was resolved.</summary>
    internal void RequireCurrent() => Verified(() =>
    {
        native?.RequireCurrent();
        return true;
    });

    public void Dispose() => native?.Dispose();

    private static T Verified<T>(Func<T> read)
    {
        try
        {
            return read();
        }
        catch (Exception exception) when (exception is IOException or InvalidDataException
            or UnauthorizedAccessException or SecurityException or Win32Exception)
        {
            throw new SessionAgentUnavailableException(exception);
        }
    }

    // Only administrators can change a service's configuration.
    internal static string? ReadServiceCommand(Func<string, string, string?> readLocalMachine) => readLocalMachine(
        $@"SYSTEM\CurrentControlSet\Services\{OpenBladeWindowsService.Name}",
        "ImagePath");
}

internal sealed class SessionAgentUnavailableException(Exception innerException) : Exception(
    "The native OpenBlade installation could not be verified or is being changed, so no Session Agent was selected: "
        + innerException.Message,
    innerException);
