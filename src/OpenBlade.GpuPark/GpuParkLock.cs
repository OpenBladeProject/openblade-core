using System.Diagnostics;
using System.Security.AccessControl;
using System.Security.Principal;

namespace OpenBlade.GpuPark;

/// <summary>
/// Keeps two helpers apart. Any program could take a named lock first, and would then keep the GPU off. So this is a
/// file, in a folder of its own that only administrators can list: whoever may list a folder can open its files for
/// their attributes, whatever the rights of the file, and Windows cannot finish deleting a file that is open.
/// </summary>
internal static class GpuParkLock
{
    private const string FolderName = "gpu-park-lock";

    /// <summary>Null if another helper still runs after <paramref name="wait"/>. Windows deletes the file on closing.</summary>
    internal static FileStream? TryTake(string directory, TimeSpan wait)
    {
        var security = new DirectorySecurity();
        security.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
        foreach (WellKnownSidType sid in (WellKnownSidType[])
            [WellKnownSidType.LocalSystemSid, WellKnownSidType.BuiltinAdministratorsSid])
        {
            security.AddAccessRule(new FileSystemAccessRule(new SecurityIdentifier(sid, null),
                FileSystemRights.FullControl, InheritanceFlags.ObjectInherit, PropagationFlags.None, AccessControlType.Allow));
        }
        return TryTake(directory, wait, security);
    }

    internal static FileStream? TryTake(string directory, TimeSpan wait, DirectorySecurity security)
    {
        var folder = new DirectoryInfo(Path.Combine(directory, FolderName));
        var clock = Stopwatch.StartNew();
        while (true)
        {
            try
            {
                // Keeps a folder that is already there. Only administrators can make one next to the helper.
                if (!folder.Exists) { folder.Create(security); }
                return new FileStream(Path.Combine(folder.FullName, "lock"), FileMode.OpenOrCreate, FileAccess.ReadWrite,
                    FileShare.None, 1, FileOptions.DeleteOnClose);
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
