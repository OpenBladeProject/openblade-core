namespace OpenBlade.Setup;

public enum SetupCommand
{
    Install,
    Uninstall,
    UninstallAndPurge,
}

public readonly record struct SetupInvocation(
    SetupCommand Command,
    bool BundleManaged,
    bool RecoverOrphanedBundle = false,
    string? ProgressPipeName = null,
    string? BundleOwnerId = null,
    string? LogPath = null,
    string? BundlePath = null);

public static class SetupCommandParser
{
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
                out string? installLogPath,
                out string? installBundlePath))
        {
            invocation = new(
                SetupCommand.Install,
                BundleManaged: true,
                ProgressPipeName: installProgressPipe,
                BundleOwnerId: installBundleOwnerId,
                LogPath: installLogPath,
                BundlePath: installBundlePath);
            return true;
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
                out string? uninstallLogPath,
                out _))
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
        out string? logPath,
        out string? bundlePath)
    {
        purge = false;
        progressPipeName = null;
        bundleOwnerId = null;
        logPath = null;
        bundlePath = null;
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

            if (progressPipeName is null
                && string.Equals(option, "--progress-pipe", StringComparison.OrdinalIgnoreCase)
                && index + 1 < arguments.Count
                && !string.IsNullOrWhiteSpace(arguments[index + 1])
                && !arguments[index + 1].StartsWith("--", StringComparison.Ordinal))
            {
                progressPipeName = arguments[index + 1];
                index += 2;
                continue;
            }

            if (bundleOwnerId is null
                && string.Equals(option, "--bundle-owner-id", StringComparison.OrdinalIgnoreCase)
                && index + 1 < arguments.Count
                && Guid.TryParseExact(arguments[index + 1], "D", out Guid parsedBundleOwnerId))
            {
                bundleOwnerId = parsedBundleOwnerId.ToString("D");
                index += 2;
                continue;
            }

            // The Burn-allocated package log; only a fully qualified path is accepted.
            if (logPath is null
                && string.Equals(option, "--log", StringComparison.OrdinalIgnoreCase)
                && index + 1 < arguments.Count
                && !string.IsNullOrWhiteSpace(arguments[index + 1])
                && Path.IsPathFullyQualified(arguments[index + 1]))
            {
                logPath = arguments[index + 1];
                index += 2;
                continue;
            }

            // The installer that was started. An install does not need it, so no value of it is refused here.
            // An uninstall starts no Service and does not get it.
            if (!allowPurge
                && bundlePath is null
                && string.Equals(option, "--bundle-path", StringComparison.OrdinalIgnoreCase)
                && index + 1 < arguments.Count)
            {
                bundlePath = arguments[index + 1];
                index += 2;
                continue;
            }

            return false;
        }

        return bundleOwnerId is not null;
    }
}
