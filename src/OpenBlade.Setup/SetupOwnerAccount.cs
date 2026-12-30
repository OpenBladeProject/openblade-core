using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Security;
using System.Security.Principal;
using Microsoft.Win32;
using OpenBlade.Contracts;

namespace OpenBlade.Setup;

// What Windows says about the account that installed a single-user release.
internal sealed record SetupOwnerAccount(
    Func<SecurityIdentifier> ComputerSid,
    Func<SecurityIdentifier, int> LookupError,
    Func<SecurityIdentifier, bool> HasProfile)
{
    internal const int ErrorNoneMapped = 1332;
    internal static SetupOwnerAccount Windows { get; } = new(ReadComputerSid, ReadLookupError, ReadHasProfile);

    // Only for an account of this computer does "not mapped" prove that it was
    // deleted: Windows says the same when it cannot reach a domain. A question
    // that fails proves nothing.
    internal bool WasDeleted(SecurityIdentifier account)
    {
        try
        {
            return account.AccountDomainSid == ComputerSid() && LookupError(account) == ErrorNoneMapped && !HasProfile(account);
        }
        catch (Exception failure) when (failure is Win32Exception or IOException or SecurityException or UnauthorizedAccessException)
        {
            DiagnosticTrace.TraceException(nameof(SetupOwnerAccount), nameof(WasDeleted), failure, "owner account");
            return false;
        }
    }

    private static SecurityIdentifier ReadComputerSid()
    {
        int error = NetUserModalsGet(null, 2, out nint buffer);
        if (error != 0) { throw new Win32Exception(error); }
        try { return new SecurityIdentifier(Marshal.PtrToStructure<UserModalsInfo2>(buffer).DomainId); }
        finally { _ = NetApiBufferFree(buffer); }
    }

    private static int ReadLookupError(SecurityIdentifier account)
    {
        byte[] sid = new byte[account.BinaryLength];
        account.GetBinaryForm(sid, 0);
        // Without buffers a known account answers "insufficient buffer".
        uint name = 0, domain = 0;
        return LookupAccountSidW(null, sid, 0, ref name, 0, ref domain, out _) ? 0 : Marshal.GetLastPInvokeError();
    }

    private static bool ReadHasProfile(SecurityIdentifier account)
    {
        using var machine = RegistryKey.OpenBaseKey(RegistryHive.LocalMachine, RegistryView.Registry64);
        using var profile = machine.OpenSubKey(@"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\" + account.Value);
        return profile is not null;
    }

    [StructLayout(LayoutKind.Sequential)]
    private readonly struct UserModalsInfo2 { internal readonly nint DomainName, DomainId; }

    [DllImport("netapi32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
    private static extern int NetUserModalsGet(string? server, int level, out nint buffer);
    [DllImport("netapi32.dll", ExactSpelling = true)]
    private static extern int NetApiBufferFree(nint buffer);
    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool LookupAccountSidW(string? system, byte[] sid, nint name, ref uint nameLength, nint domain, ref uint domainLength, out int use);
}
