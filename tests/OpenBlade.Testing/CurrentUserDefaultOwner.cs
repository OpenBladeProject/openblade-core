using System.ComponentModel;
using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;

namespace OpenBlade.Testing;

// Private native epoch fixtures are owned by the token user, and so must every
// child a test, the code under test or a child process creates in them. A
// non-elevated token already defaults new objects to its user. An elevated token,
// as on hosted runners, defaults them to BUILTIN\Administrators, so children
// created without an explicit descriptor fail the fixture owner check. This makes
// the token user the default owner of the test process, as it is in a developer
// session. It changes no check and no product path. Child processes inherit it.
[SupportedOSPlatform("windows")]
internal static class CurrentUserDefaultOwner
{
    private const int TokenOwner = 4;
    private const uint TokenQuery = 0x0008;
    private const uint TokenAdjustDefault = 0x0080;

#pragma warning disable CA2255 // It must run before the assembly's first test creates an object.
    [ModuleInitializer]
#pragma warning restore CA2255
    internal static void Initialize() => Ensure();

    internal static void Ensure()
    {
        using WindowsIdentity identity = WindowsIdentity.GetCurrent();
        SecurityIdentifier user = identity.User
            ?? throw new InvalidOperationException("The test process token has no user SID.");
        if (identity.Owner == user)
        {
            return;
        }

        Set(user);
        using WindowsIdentity confirmed = WindowsIdentity.GetCurrent();
        if (confirmed.Owner != user)
        {
            throw new InvalidOperationException("The test process token did not adopt its user as default owner.");
        }
    }

    // Windows admits only the token user or a group the token may assign as owner.
    internal static void Set(SecurityIdentifier owner)
    {
        ArgumentNullException.ThrowIfNull(owner);
        byte[] sid = new byte[owner.BinaryLength];
        owner.GetBinaryForm(sid, 0);
        if (!OpenProcessToken(GetCurrentProcess(), TokenQuery | TokenAdjustDefault, out SafeAccessTokenHandle token))
        {
            throw new Win32Exception(Marshal.GetLastPInvokeError());
        }

        using (token)
        {
            GCHandle pinned = GCHandle.Alloc(sid, GCHandleType.Pinned);
            try
            {
                // TOKEN_OWNER is a single PSID.
                IntPtr tokenOwner = pinned.AddrOfPinnedObject();
                if (!SetTokenInformation(token, TokenOwner, ref tokenOwner, IntPtr.Size))
                {
                    throw new Win32Exception(Marshal.GetLastPInvokeError());
                }
            }
            finally
            {
                pinned.Free();
            }
        }
    }

    [DllImport("kernel32.dll")]
    private static extern IntPtr GetCurrentProcess();

    [DllImport("advapi32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool OpenProcessToken(IntPtr process, uint access, out SafeAccessTokenHandle token);

    [DllImport("advapi32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetTokenInformation(
        SafeAccessTokenHandle token, int informationClass, ref IntPtr information, int length);
}
