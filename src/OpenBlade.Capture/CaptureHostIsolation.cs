using System.Diagnostics;
using OpenBlade.Protocol;

namespace OpenBlade.Capture;

/// <summary>Read-only host and controller checks shared by the remaining Capture observations.</summary>
internal static class CaptureHostIsolation
{
    internal static bool IsExactRz090581Bios400Host()
    {
        var registry = new WindowsRegistryValueSource();
        HostIdentityReadResult identity = new WindowsHostIdentitySource(
            registry,
            new RuntimeWindowsPlatformEvidenceSource(registry))
            .ReadExactIdentity();
        return identity is
        {
            Evidence.BiosVersion: "4.00",
            Failure: null,
        };
    }

    internal static bool IsRz090528Isolated() =>
        HasOneExactRz090528ProtocolCollection()
        && HasNoProcess("RazerAppEngine")
        && HasNoProcess("GameManagerService3")
        && HasNoProcess("razer_elevation_service")
        && HasNoProcess("OpenBlade.Service")
        && HasNoProcess("USBPcapCMD");

    internal static bool AreGpuTuningToolsInactive() =>
        HasNoProcess("MSIAfterburner")
        && HasNoProcess("RTSS");

    private static bool HasOneExactRz090528ProtocolCollection()
    {
        try
        {
            return WindowsHidEnumerator
                .FindCollections(0x1532, 0x02C6)
                .Count(collection =>
                    collection.UsagePage == 0x0001
                    && collection.Usage == 0x0002
                    && collection.FeatureReportByteLength == 91) == 1;
        }
        catch
        {
            return false;
        }
    }

    private static bool HasNoProcess(string name)
    {
        Process[] processes;
        try
        {
            processes = Process.GetProcessesByName(name);
        }
        catch
        {
            return false;
        }

        try
        {
            return processes.Length == 0;
        }
        finally
        {
            foreach (Process process in processes)
            {
                process.Dispose();
            }
        }
    }
}
