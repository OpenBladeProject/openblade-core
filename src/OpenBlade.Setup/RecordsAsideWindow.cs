using System.Runtime.InteropServices;

namespace OpenBlade.Setup;

// The questions of SetupRecordsAside.
internal interface IRecordsAsideWindow
{
    // Whether a person can see and answer a window here.
    bool CanAsk { get; }
    bool AskToRequest(string damagedFile);
    // False takes the request back.
    bool AskToRestart();
    bool AskToMove();
    // The move cannot be done now. False takes the request back.
    bool AskToWait(string reason);
    // Off: OpenBlade does not start until an installer turns it on.
    void ShowMoved(string folder, bool off);
    void ShowCancelled();
}

internal sealed class RecordsAsideWindow : IRecordsAsideWindow
{
    private const uint Ok = 0x0, OkCancel = 0x1, YesNo = 0x4, IconError = 0x10, IconWarning = 0x30, IconInformation = 0x40, SecondIsDefault = 0x100, TaskModal = 0x2000,
        // The graphical installer starts Setup in the background.
        InFront = 0x50000;
    private const int OkAnswer = 1, YesAnswer = 6;

    public bool CanAsk => Environment.UserInteractive;

    public bool AskToRequest(string damagedFile) => Show(SetupStrings.Format("OpenBlade cannot read its records of what it last changed on this laptop. The file {0} is damaged.\n\nIf a newer OpenBlade version exists, install that first.\n\nIf you continue, OpenBlade stops until you restart Windows and run this installer again. Setup then moves the records to a separate folder and keeps them. Nothing is deleted, and your profiles stay. To turn OpenBlade on again after that, run the newest OpenBlade installer.\n\nAfterwards OpenBlade does not know how the fans, charge limit and other settings were left. It changes nothing until you tell it to. When it is on again, check the fans first. Do not install an older OpenBlade version afterwards.\n\nDo you want to continue?", damagedFile), YesNo | SecondIsDefault | IconWarning) == YesAnswer;

    public bool AskToRestart() => Show(SetupStrings.Get("OpenBlade is off. Choose OK, then restart Windows. Use Restart, not Shut down. Then run this installer again. When it stops, choose \"Move damaged records\".\n\nTo leave the records where they are, choose Cancel. OpenBlade then starts as before when you restart Windows."), OkCancel | IconInformation) == OkAnswer;

    public bool AskToMove() => Show(SetupStrings.Get("Windows has restarted. Setup can now move the damaged records to a separate folder and keep them. Nothing is deleted.\n\nAfterwards OpenBlade changes nothing on this laptop until you tell it to. When it is on again, check the fans first.\n\nDo you want to move the records?"), YesNo | SecondIsDefault | IconWarning) == YesAnswer;

    public bool AskToWait(string reason) => Show(SetupStrings.Format("{0} OpenBlade stays off until then.\n\nTo leave the records where they are, choose Cancel. OpenBlade then starts as before when you restart Windows.", reason), OkCancel | IconWarning) == OkAnswer;

    public void ShowMoved(string folder, bool off) => _ = Show(off
        ? SetupStrings.Format("The damaged records are now in this folder:\n{0}\n\nNothing was deleted.\n\nOpenBlade is still off. To use it again, run the newest OpenBlade installer. Do not install an older version.", folder)
        : SetupStrings.Format("The damaged records are already in this folder:\n{0}\n\nNothing was deleted, and there is nothing left to do.", folder), Ok | IconInformation);

    public void ShowCancelled() => _ = Show(SetupStrings.Get("The records were not moved. OpenBlade starts as before when you restart Windows."), Ok | IconInformation);

    internal static void ShowFailure(string message) => _ = Show(message, Ok | IconError);

    private static int Show(string text, uint type) => MessageBox(0, text, SetupStrings.Get("Set damaged records aside"), type | TaskModal | InFront);

    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int MessageBox(nint windowHandle, string text, string caption, uint type);
}
