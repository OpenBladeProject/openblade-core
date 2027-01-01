using System.Diagnostics;
using System.Security.AccessControl;
using System.Security.Principal;

namespace OpenBlade.GpuPark;

/// <summary>
/// Keeps two helpers apart. It is a file next to the helper that only administrators can open. Any program could take a
/// named lock first, and would then keep the GPU off.
/// </summary>
internal static class GpuParkLock
{
    private const string FileName = "OpenBlade.GpuPark.lock";

    /// <summary>Null if another helper still runs after <paramref name="wait"/>. Windows deletes the file on closing.</summary>
    internal static FileStream? TryTake(string directory, TimeSpan wait)
    {
        var security = new FileSecurity();
        security.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
        foreach (WellKnownSidType sid in (WellKnownSidType[])
            [WellKnownSidType.LocalSystemSid, WellKnownSidType.BuiltinAdministratorsSid])
        {
            security.AddAccessRule(new FileSystemAccessRule(new SecurityIdentifier(sid, null),
                FileSystemRights.FullControl, AccessControlType.Allow));
        }
        return TryTake(directory, wait, security);
    }

    internal static FileStream? TryTake(string directory, TimeSpan wait, FileSecurity? security)
    {
        var file = new FileInfo(Path.Combine(directory, FileName));
        var clock = Stopwatch.StartNew();
        while (true)
        {
            try
            {
                return file.Create(FileMode.OpenOrCreate, FileSystemRights.FullControl, FileShare.None, 1,
                    FileOptions.DeleteOnClose, security);
            }
            // Denied also means that Windows is still deleting the file of the helper before.
            catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
            {
                if (clock.Elapsed >= wait) { return null; }
                Thread.Sleep(100);
            }
        }
    }
}
