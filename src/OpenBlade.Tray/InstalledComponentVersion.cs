using System.Diagnostics;
using OpenBlade.Contracts;

namespace OpenBlade.Tray;

internal static class InstalledComponentVersion
{
    /// <summary>
    /// Reads the Session Agent and service versions of the installed backend. Both
    /// belong to one package when a native installation is selected.
    /// </summary>
    internal static (string SessionAgent, string Service) ReadBackend(bool siblingsOnly) =>
        (siblingsOnly ? null : ReadNative(ActiveSessionAgent.Resolve))
            ?? (ReadSibling(ActiveSessionAgent.FileName), ReadSibling("OpenBlade.Service.exe"));

    /// <summary>Null when the managed backend is active.</summary>
    internal static (string SessionAgent, string Service)? ReadNative(Func<ActiveSessionAgent> resolve)
    {
        try
        {
            using ActiveSessionAgent agent = resolve();
            if (agent.NativeVersion is not { } version)
            {
                return null;
            }

            string native = Format(version);
            return (native, native);
        }
        catch (SessionAgentUnavailableException exception)
        {
            DiagnosticTrace.TraceException(
                nameof(InstalledComponentVersion),
                nameof(ReadNative),
                exception);
            return (Unavailable(), Unavailable());
        }
    }

    private static string ReadSibling(string fileName)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(fileName);

        try
        {
            string path = Path.Combine(AppContext.BaseDirectory, fileName);
            if (!File.Exists(path))
            {
                return Unavailable();
            }

            return Format(FileVersionInfo.GetVersionInfo(path).ProductVersion);
        }
        catch (Exception exception) when (
            exception is IOException
            or UnauthorizedAccessException
            or ArgumentException)
        {
            return Unavailable();
        }
    }

    internal static string Format(string? productVersion)
    {
        if (string.IsNullOrWhiteSpace(productVersion))
        {
            return Unavailable();
        }

        string value = productVersion.Trim();
        int metadataSeparator = value.IndexOf('+');
        if (metadataSeparator < 0)
        {
            return value;
        }

        string metadata = value[(metadataSeparator + 1)..];
        return metadata.Length > 8 && metadata.All(Uri.IsHexDigit)
            ? $"{value[..metadataSeparator]}+{metadata[..8].ToLowerInvariant()}"
            : value;
    }

    private static string Unavailable() => LocalizedResources.Get(
        "InstalledComponentVersion_Unavailable",
        "Unavailable");
}
