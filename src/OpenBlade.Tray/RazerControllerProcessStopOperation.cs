using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Security.Principal;
using Microsoft.Win32.SafeHandles;
using OpenBlade.Platform;

namespace OpenBlade.Tray;

internal sealed record RazerControllerProcess(string Name, Process Instance);

internal static class RazerControllerProcessStopOperation
{
    private const string RazerPublisher = "CN=Razer USA Ltd., O=Razer USA Ltd., L=Irvine, S=California, C=US";
    private const uint TokenQuery = 0x0008;

    internal static IReadOnlyList<RazerControllerProcess> Observe(IReadOnlyList<string> reportedControllers)
    {
        using Process current = Process.GetCurrentProcess();
        using WindowsIdentity user = WindowsIdentity.GetCurrent();
        var verified = new List<RazerControllerProcess>();
        foreach (string name in new[] { "RazerAppEngine", "razerwdl" })
        {
            if (!reportedControllers.Contains(name, StringComparer.OrdinalIgnoreCase))
            {
                continue;
            }

            Process[] instances;
            try
            {
                instances = Process.GetProcessesByName(name);
            }
            catch (Exception exception)
            {
                Trace.TraceWarning("Could not enumerate Razer controller processes: {0}", exception.Message);
                continue;
            }

            foreach (Process process in instances)
            {
                bool retained = false;
                try
                {
                    // Keep the original Windows handle from identification through consent.
                    SafeProcessHandle handle = process.SafeHandle;
                    if (process.HasExited || !ProcessIdToSessionId((uint)process.Id, out uint session)
                        || session != current.SessionId
                        || !HasOwner(handle, user.User)
                        || process.MainModule?.FileName is not { } image
                        || !IsInstalledControllerImage(image, name))
                    {
                        continue;
                    }

                    _ = WindowsDriverApiTrust.VerifyAuthenticodeFile(image, new[] { RazerPublisher });
                    retained = !process.HasExited;
                    if (retained)
                    {
                        verified.Add(new(name + ".exe", process));
                    }
                }
                catch (Exception exception)
                {
                    Trace.TraceWarning("Could not verify Razer controller process {0}: {1}", process.Id, exception.Message);
                }
                finally
                {
                    if (!retained)
                    {
                        process.Dispose();
                    }
                }
            }
        }

        return verified;
    }

    internal static IReadOnlyList<string> Stop(IReadOnlyList<RazerControllerProcess> confirmedProcesses)
    {
        var unconfirmed = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (RazerControllerProcess target in confirmedProcesses)
        {
            Process process = target.Instance;
            try
            {
                if (!process.HasExited && !TerminateProcess(process.SafeHandle, 1) && !process.HasExited)
                {
                    throw new Win32Exception(Marshal.GetLastWin32Error());
                }
            }
            catch (Exception exception)
            {
                Trace.TraceWarning("Could not stop Razer controller process {0}: {1}", process.Id, exception.Message);
            }
        }

        Stopwatch wait = Stopwatch.StartNew();
        foreach (RazerControllerProcess target in confirmedProcesses)
        {
            Process process = target.Instance;
            try
            {
                if (process.WaitForExit(Math.Max(0, 3000 - (int)wait.ElapsedMilliseconds)))
                {
                    continue;
                }
            }
            catch (Exception exception)
            {
                Trace.TraceWarning("Could not confirm Razer controller process {0} exited: {1}", process.Id, exception.Message);
            }

            unconfirmed.Add(target.Name);
        }

        return unconfirmed.ToArray();
    }

    private static bool IsInstalledControllerImage(string image, string name) =>
        Path.GetFileName(image).Equals(name + ".exe", StringComparison.OrdinalIgnoreCase)
        && (IsUnderRazerDirectory(image, Environment.SpecialFolder.ProgramFiles)
            || IsUnderRazerDirectory(image, Environment.SpecialFolder.ProgramFilesX86)
            || IsUnderRazerDirectory(image, Environment.SpecialFolder.CommonProgramFiles)
            || IsUnderRazerDirectory(image, Environment.SpecialFolder.CommonProgramFilesX86));

    private static bool IsUnderRazerDirectory(string image, Environment.SpecialFolder folder)
    {
        string directory = Environment.GetFolderPath(folder);
        return directory.Length != 0
            && Path.GetFullPath(image).StartsWith(Path.Combine(directory, "Razer") + Path.DirectorySeparatorChar,
                StringComparison.OrdinalIgnoreCase);
    }

    private static bool HasOwner(SafeProcessHandle process, SecurityIdentifier? user)
    {
        if (user is null || !OpenProcessToken(process, TokenQuery, out SafeAccessTokenHandle token))
        {
            return false;
        }

        using (token)
        using (var owner = new WindowsIdentity(token.DangerousGetHandle()))
        {
            return owner.User is { } ownerSid && user.Equals(ownerSid);
        }
    }

    [DllImport("advapi32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool OpenProcessToken(SafeProcessHandle process, uint access, out SafeAccessTokenHandle token);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool TerminateProcess(SafeProcessHandle process, uint exitCode);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool ProcessIdToSessionId(uint processId, out uint sessionId);
}
