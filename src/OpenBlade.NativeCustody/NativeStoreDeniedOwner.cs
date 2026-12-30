using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;

namespace OpenBlade.NativeCustody;

// Reads who owns an entry named like the native store when its owner denies
// everyone that read. ProgramData lets any user create such an entry, and one
// that cannot be read counts as Setup's store, so it would keep the managed
// Service from starting. The Service uses this as LocalSystem, and Setup as an
// administrator, on a duplicate of its own token that has SeBackupPrivilege
// enabled and that only this thread impersonates for the one open. Every
// failure is an unknown owner (null).
[SupportedOSPlatform("windows")]
internal sealed class NativeStoreDeniedOwner(Func<bool> mayRead, Func<SafeAccessTokenHandle?> openBackupToken,
    Func<string, SecurityIdentifier?> readOwner)
{
    internal static NativeStoreDeniedOwner LocalSystem { get; } = new(IsLocalSystem, OpenBackupToken, WindowsNativeEpochFiles.ReadOwner);
#if OPENBLADE_NATIVE_PACKAGE_TESTS
    // A test is no administrator, so it says whose entry it is.
    internal static AsyncLocal<NativeStoreDeniedOwner?> SetupForTests { get; } = new();
    internal static NativeStoreDeniedOwner Setup => SetupForTests.Value ?? Administrator;
#else
    internal static NativeStoreDeniedOwner Setup => Administrator;
#endif
    private static NativeStoreDeniedOwner Administrator { get; } = new(static () => true, OpenBackupToken, WindowsNativeEpochFiles.ReadOwner);

    internal SecurityIdentifier? Read(string path)
    {
        try
        {
            if (!mayRead()) { return null; }
            using SafeAccessTokenHandle? token = openBackupToken();
            // Reverts the thread before it returns or throws, and ends the
            // process if the thread cannot be reverted.
            return token is null ? null : WindowsIdentity.RunImpersonated(token, () => readOwner(path));
        }
        catch (Exception failure) when (failure is Win32Exception or IOException or UnauthorizedAccessException or InvalidOperationException
            or System.Security.SecurityException or ArgumentException)
        {
            System.Diagnostics.Trace.TraceWarning("The owner of {0} could not be read: {1}", path, failure.Message);
            return null;
        }
    }

    private static bool IsLocalSystem()
    {
        using WindowsIdentity current = WindowsIdentity.GetCurrent(TokenAccessLevels.Query);
        return current.IsSystem;
    }

    // An impersonation token of this process, which it changes nothing of.
    internal static SafeAccessTokenHandle DuplicateOwnToken()
    {
        const uint adjustPrivileges = 0x20, query = 0x8, impersonate = 0x4;
        const int securityImpersonation = 2, tokenImpersonation = 2;
        using WindowsIdentity current = WindowsIdentity.GetCurrent(TokenAccessLevels.Query | TokenAccessLevels.Duplicate);
        return DuplicateTokenEx(current.AccessToken, adjustPrivileges | query | impersonate, 0, securityImpersonation, tokenImpersonation, out SafeAccessTokenHandle token)
            ? token : throw new Win32Exception(Marshal.GetLastPInvokeError());
    }

    // That token with the privilege enabled, or null when this process does
    // not hold the privilege.
    internal static SafeAccessTokenHandle? OpenBackupToken()
    {
        const uint privilegeEnabled = 0x2;
        const int notAllAssigned = 1300;
        SafeAccessTokenHandle token = DuplicateOwnToken();
        try
        {
            if (!LookupPrivilegeValueW(null, "SeBackupPrivilege", out Luid privilege)) { throw new Win32Exception(Marshal.GetLastPInvokeError()); }
            var privileges = new TokenPrivileges { Count = 1, Id = privilege, Attributes = privilegeEnabled };
            if (!AdjustTokenPrivileges(token, false, ref privileges, 0, 0, 0)) { throw new Win32Exception(Marshal.GetLastPInvokeError()); }
            // The call also succeeds when it enabled nothing.
            int error = Marshal.GetLastPInvokeError();
            if (error == 0) { return token; }
            token.Dispose();
            return error == notAllAssigned ? null : throw new Win32Exception(error);
        }
        catch { token.Dispose(); throw; }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct Luid { public uint Low; public int High; }
    [StructLayout(LayoutKind.Sequential)]
    private struct TokenPrivileges { public uint Count; public Luid Id; public uint Attributes; }
    [DllImport("advapi32.dll", SetLastError = true, ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool DuplicateTokenEx(SafeAccessTokenHandle token, uint access, nint attributes, int level, int type, out SafeAccessTokenHandle duplicate);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true, ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool LookupPrivilegeValueW(string? system, string name, out Luid id);
    [DllImport("advapi32.dll", SetLastError = true, ExactSpelling = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool AdjustTokenPrivileges(SafeAccessTokenHandle token, [MarshalAs(UnmanagedType.Bool)] bool disable,
        ref TokenPrivileges privileges, uint length, nint previous, nint returned);
}
