using System;
using WixToolset.BootstrapperApplicationApi;

namespace OpenBlade.Installer.UI;

// What Setup reports about damaged records that it can move (SetupRecordsState).
internal enum InstallerRecordsState
{
    NotAsked,
    WaitsForRestart,
    Restarted,
}

internal enum InstallerRecordsOutcome
{
    Moved,
    RestartNeeded,
    Cancelled,
    Failed,
}

// Decides about the step that moves damaged records: when the failure page
// offers it, what Burn runs for it and how it ended. Setup asks the user and
// decides about the records. Nothing here reads them.
internal static class InstallerRecordsStep
{
    internal const string Package = "OpenBladeRecordsAside";
    // The package's InstallCondition. Without it no other action runs the step.
    internal const string RunVariable = "OpenBladeRunRecordsStep";
    private const int UserCancelled = unchecked((int)0x800704C7);

    internal static bool TryReadState(string? value, out InstallerRecordsState state) =>
        Enum.TryParse(value, ignoreCase: false, out state)
        && Enum.IsDefined(typeof(InstallerRecordsState), state)
        && value == state.ToString();

    internal static bool CanStart(InstallerRecordsState? reported, bool applying, Display display) =>
        reported is not null && !applying && display == Display.Full;

    internal static RequestState SelectPackageState(string packageId, RequestState recommended) =>
        packageId == Package ? recommended : RequestState.None;

    internal static InstallerRecordsOutcome SelectOutcome(int status, bool restartNeeded) => status switch
    {
        UserCancelled => InstallerRecordsOutcome.Cancelled,
        < 0 => InstallerRecordsOutcome.Failed,
        _ => restartNeeded ? InstallerRecordsOutcome.RestartNeeded : InstallerRecordsOutcome.Moved,
    };
}
