namespace OpenBlade.Setup;

public enum SetupCommand
{
    Install,
    Uninstall,
    UninstallAndPurge,
    // Asks the user in windows. It takes only the places for its output, so that
    // no command line can say yes for the user.
    SetRecordsAside,
}

public readonly record struct SetupInvocation(
    SetupCommand Command,
    bool BundleManaged,
    bool RecoverOrphanedBundle = false,
    string? ProgressPipeName = null,
    string? BundleOwnerId = null,
    string? LogPath = null);

public static class SetupCommandParser
{
    internal const string SetRecordsAsideCommand = "set-records-aside";

    public static bool TryParseInvocation(
        IReadOnlyList<string> arguments,
        out SetupInvocation invocation)
    {
        if (arguments.Count == 1
            && string.Equals(arguments[0], "install", StringComparison.OrdinalIgnoreCase))
        {
            invocation = new(SetupCommand.Install, BundleManaged: false);
            return true;
        }

        if (TryParseBundleManaged(
                arguments,
                "install",
                allowPurge: false,
                out _,
                out string? installProgressPipe,
                out string? installBundleOwnerId,
                out string? installLogPath))
        {
            invocation = new(
                SetupCommand.Install,
                BundleManaged: true,
                ProgressPipeName: installProgressPipe,
                BundleOwnerId: installBundleOwnerId,
                LogPath: installLogPath);
            return true;
        }

        if (arguments.Count > 0
            && string.Equals(arguments[0], SetRecordsAsideCommand, StringComparison.OrdinalIgnoreCase))
        {
            string? pipe = null, log = null;
            int next = 1;
            while (TryReadOutput(arguments, ref next, ref pipe, ref log)) { }
            invocation = next == arguments.Count ? new(SetupCommand.SetRecordsAside, BundleManaged: false, ProgressPipeName: pipe, LogPath: log) : default;
            return next == arguments.Count;
        }

        if (arguments.Count == 1
            && string.Equals(arguments[0], "uninstall", StringComparison.OrdinalIgnoreCase))
        {
            invocation = new(SetupCommand.Uninstall, BundleManaged: false);
            return true;
        }

        if (IsInteractiveUninstall(arguments))
        {
            invocation = new(SetupCommand.Uninstall, BundleManaged: false);
            return true;
        }

        if (TryParseBundleManaged(
                arguments,
                "uninstall",
                allowPurge: true,
                out bool purge,
                out string? uninstallProgressPipe,
                out string? uninstallBundleOwnerId,
                out string? uninstallLogPath))
        {
            invocation = new(
                purge ? SetupCommand.UninstallAndPurge : SetupCommand.Uninstall,
                BundleManaged: true,
                ProgressPipeName: uninstallProgressPipe,
                BundleOwnerId: uninstallBundleOwnerId,
                LogPath: uninstallLogPath);
            return true;
        }

        if (arguments.Count == 2
            && string.Equals(arguments[0], "uninstall", StringComparison.OrdinalIgnoreCase)
            && string.Equals(
                arguments[1],
                "--recover-orphaned-bundle",
                StringComparison.OrdinalIgnoreCase))
        {
            invocation = new(
                SetupCommand.Uninstall,
                BundleManaged: false,
                RecoverOrphanedBundle: true);
            return true;
        }

        if (arguments.Count == 2
            && string.Equals(arguments[0], "uninstall", StringComparison.OrdinalIgnoreCase)
            && string.Equals(arguments[1], "--purge", StringComparison.OrdinalIgnoreCase))
        {
            invocation = new(SetupCommand.UninstallAndPurge, BundleManaged: false);
            return true;
        }

        invocation = default;
        return false;
    }

    public static bool IsInteractiveUninstall(IReadOnlyList<string> arguments) =>
        arguments.Count == 2
        && string.Equals(arguments[0], "uninstall", StringComparison.OrdinalIgnoreCase)
        && string.Equals(arguments[1], "--interactive", StringComparison.OrdinalIgnoreCase);

    private static bool TryParseBundleManaged(
        IReadOnlyList<string> arguments,
        string command,
        bool allowPurge,
        out bool purge,
        out string? progressPipeName,
        out string? bundleOwnerId,
        out string? logPath)
    {
        purge = false;
        progressPipeName = null;
        bundleOwnerId = null;
        logPath = null;
        if (arguments.Count < 2
            || !string.Equals(arguments[0], command, StringComparison.OrdinalIgnoreCase)
            || !string.Equals(
                arguments[1],
                "--bundle-managed",
                StringComparison.OrdinalIgnoreCase))
        {
            return false;
        }

        int index = 2;
        while (index < arguments.Count)
        {
            string option = arguments[index];
            if (allowPurge
                && !purge
                && string.Equals(option, "--purge", StringComparison.OrdinalIgnoreCase))
            {
                purge = true;
                index++;
                continue;
            }

            if (TryReadOutput(arguments, ref index, ref progressPipeName, ref logPath)) { continue; }

            if (bundleOwnerId is null
                && string.Equals(option, "--bundle-owner-id", StringComparison.OrdinalIgnoreCase)
                && index + 1 < arguments.Count
                && Guid.TryParseExact(arguments[index + 1], "D", out Guid parsedBundleOwnerId))
            {
                bundleOwnerId = parsedBundleOwnerId.ToString("D");
                index += 2;
                continue;
            }

            return false;
        }

        return bundleOwnerId is not null;
    }

    // Where the graphical installer reads what a run does.
    private static bool TryReadOutput(IReadOnlyList<string> arguments, ref int index, ref string? progressPipeName, ref string? logPath)
    {
        if (index + 1 >= arguments.Count || string.IsNullOrWhiteSpace(arguments[index + 1])) { return false; }
        string option = arguments[index], value = arguments[index + 1];
        if (progressPipeName is null && string.Equals(option, "--progress-pipe", StringComparison.OrdinalIgnoreCase) && !value.StartsWith("--", StringComparison.Ordinal)) { progressPipeName = value; }
        // The Burn-allocated package log; only a fully qualified path is accepted.
        else if (logPath is null && string.Equals(option, "--log", StringComparison.OrdinalIgnoreCase) && Path.IsPathFullyQualified(value)) { logPath = value; }
        else { return false; }
        index += 2;
        return true;
    }
}
