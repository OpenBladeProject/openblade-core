using System.Runtime.InteropServices;
using System.Text;

namespace OpenBlade.SessionAgent;

/// <summary>
/// Whether keyboard input reaches this session's ordinary desktop. The lock screen,
/// a UAC prompt and other secure desktops take the input away from it; then
/// GetForegroundWindow returns null, GetAsyncKeyState reports no key down and
/// SendInput fails for every thread on the ordinary desktop.
/// </summary>
internal static class WindowsInputDesktop
{
    private const uint DesktopReadObjects = 0x0001;
    private const int UserObjectName = 2;
    private const int UserObjectReceivesInput = 6;

    /// <summary>The input desktop is named Default. Used with a session check.</summary>
    internal static bool IsDefault()
    {
        nint desktop = OpenInputDesktop(0, false, DesktopReadObjects);
        if (desktop == 0)
        {
            return false;
        }
        try
        {
            var name = new StringBuilder(256);
            return GetUserObjectInformationW(desktop, UserObjectName, name,
                    (uint)(name.Capacity * sizeof(char)), out _)
                && name.ToString().Equals("Default", StringComparison.OrdinalIgnoreCase);
        }
        finally
        {
            _ = CloseDesktop(desktop);
        }
    }

    /// <summary>
    /// The calling thread's own desktop is receiving input. Unlike the input desktop's
    /// name, this is false in a disconnected session, where OpenInputDesktop returns
    /// the desktop that becomes active on reconnect. Fails closed.
    /// </summary>
    internal static bool ReceivesInput()
    {
        nint desktop = GetThreadDesktop(GetCurrentThreadId());
        return desktop != 0
            && GetUserObjectInformationW(desktop, UserObjectReceivesInput, out int receiving, sizeof(int), out _)
            && receiving != 0;
    }

    [DllImport("user32.dll", SetLastError = true)]
    private static extern nint OpenInputDesktop(uint flags, [MarshalAs(UnmanagedType.Bool)] bool inherit,
        uint desiredAccess);

    // The thread's desktop handle is not closed: GetThreadDesktop does not open one.
    [DllImport("user32.dll", SetLastError = true)]
    private static extern nint GetThreadDesktop(uint threadId);

    [DllImport("kernel32.dll")]
    private static extern uint GetCurrentThreadId();

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetUserObjectInformationW(nint handle, int index, StringBuilder value,
        uint length, out uint needed);

    [DllImport("user32.dll", EntryPoint = "GetUserObjectInformationW", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetUserObjectInformationW(nint handle, int index, out int value,
        uint length, out uint needed);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseDesktop(nint desktop);
}
