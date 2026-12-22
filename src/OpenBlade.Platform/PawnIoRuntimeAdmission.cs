using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using Microsoft.Win32;
using OpenBlade.Contracts;

namespace OpenBlade.Platform;

public sealed record PawnIoInstallation(Version Version, bool Started, string ContentIdentity);

/// <summary>Read-only admission of the actual PawnIO kernel service and its signed PnP package.</summary>
public static class PawnIoRuntimeAdmission
{
    public static PawnIoInstallation VerifyAvailable(CancellationToken cancellationToken = default)
    {
        PawnIoInstallation state = Inspect(cancellationToken)
            ?? throw new InvalidOperationException("PawnIO is not installed.");
        if (!state.Started)
        {
            throw new InvalidOperationException("The trusted PawnIO device is not started; a restart may be required.");
        }
        return state;
    }

    public static PawnIoInstallation? Inspect(CancellationToken cancellationToken = default)
    {
        cancellationToken.ThrowIfCancellationRequested();
        TraceObservation("OpenServiceManager", "Access=Connect; inspection is read-only.");
        nint manager = OpenSCManager(null, null, 1);
        if (manager == 0) { throw new Win32Exception(Marshal.GetLastWin32Error()); }
        try
        {
            TraceObservation("OpenService", "Service=PawnIO; Access=QueryConfig|QueryStatus.");
            nint service = OpenService(manager, "PawnIO", 1 | 4); // QUERY_CONFIG | QUERY_STATUS
            if (service == 0)
            {
                int error = Marshal.GetLastWin32Error();
                if (error == 1060)
                {
                    // A partial vendor installation must not trigger a second installation.
                    using RegistryKey? uninstall = Registry.LocalMachine.OpenSubKey(
                        @"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO");
                    using RegistryKey? devices = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Enum\ROOT\PawnIO");
                    string[] instances = devices?.GetSubKeyNames() ?? [];
                    TraceObservation("ServiceAbsent", $"UninstallRegistration={uninstall is not null}; RegisteredDevices={instances.Length}.");
                    VerifyNoInstallation(uninstall is not null, instances,
                        (string id, out uint node) => CM_Locate_DevNode(out node, id, 0), cancellationToken);
                    return null;
                }
                throw new Win32Exception(error);
            }
            try
            {
                TraceObservation("QueryServiceConfiguration", "Service=PawnIO.");
                nint buffer = ReadServiceConfigurationBuffer(
                    (nint target, int size, out int needed) => QueryServiceConfig(service, target, size, out needed));
                try
                {
                    ServiceConfig config = Marshal.PtrToStructure<ServiceConfig>(buffer);
                    string imagePath = Marshal.PtrToStringUni(config.BinaryPath) ?? string.Empty;
                    TraceObservation("ServiceConfiguration", $"ServiceType={config.ServiceType}; StartType={config.StartType}; ErrorControl={config.ErrorControl}; ImagePath={imagePath}");
                    string windows = Environment.GetFolderPath(Environment.SpecialFolder.Windows);
                    if (ResolveLegacyDriverPath(config.ServiceType, config.StartType, imagePath, windows,
                        Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles)) is { } legacyDriver)
                    { return InspectLegacy(service, legacyDriver, cancellationToken); }
                    if (config.ServiceType != 1 || config.StartType != 3)
                    { throw new InvalidDataException("PawnIO is not the expected demand-start kernel service."); }
                    string driver = NormalizeDriverPath(imagePath, windows);
                    TraceObservation("ReadDriverVersion", $"DriverPath={driver}");
                    FileVersionInfo info = FileVersionInfo.GetVersionInfo(driver);
                    Version version = new(info.FileMajorPart, info.FileMinorPart, info.FileBuildPart, info.FilePrivatePart);
                    // Version is provenance. The reviewed API/module handshake and a
                    // complete temperature read establish runtime compatibility; the
                    // bundled installer's version is not a runtime build allowlist.
                    string catalog = Path.Combine(Path.GetDirectoryName(driver)!, "PawnIO.cat");
                    TraceObservation("VerifyCatalog", $"DriverPath={driver}; CatalogPath={catalog}; FileVersion={version}");
                    string identity = WindowsDriverApiTrust.VerifyCatalogMembers(catalog, [driver],
                        [WindowsDriverApiTrust.MicrosoftHardwareCompatibilityPublisher], cancellationToken);
                    TraceObservation("QueryServiceStatus", "Service=PawnIO; signed catalog verified.");
                    if (!QueryServiceStatus(service, out ServiceStatus status))
                    { throw new Win32Exception(Marshal.GetLastWin32Error()); }
                    if (!InspectDevice(status.CurrentState, cancellationToken))
                    {
                        // Issue #969: the vendor uninstall left only its stopped service
                        // and DriverStore package. Report absence so the official
                        // installer can recreate the device; readback still applies.
                        return null;
                    }
                    // The official 2.1 INF has the same root binding but its driver
                    // predates full PnP support (upstream b312f788). Require the
                    // actual kernel service to be running, without treating an old
                    // devnode's DN_STARTED flag as an API compatibility selector.
                    bool started = status.CurrentState == 4;
                    TraceObservation("Admitted", $"FileVersion={version}; ServiceState={status.CurrentState}; Started={started}; CatalogIdentity={identity}");
                    return new(version, started, identity);
                }
                finally { Marshal.FreeHGlobal(buffer); }
            }
            finally { CloseServiceHandle(service); }
        }
        finally { CloseServiceHandle(manager); }
    }

    /// <summary>
    /// Returns the driver path only for the layout of PawnIO setups before 2.1.0:
    /// an auto-start kernel service bound to the vendor's Program Files directory.
    /// </summary>
    internal static string? ResolveLegacyDriverPath(uint serviceType, uint startType, string imagePath,
        string windows, string programFiles)
    {
        // Issue #1089: PawnIO 2.0.x predates the Root\PawnIO device and DriverStore
        // package. It serves the same \Device\PawnIO load/execute interface, and the
        // 2.2.0 installer documents in-place upgrade only from 2.1.0, so a trusted
        // shared copy is reused rather than replaced.
        if (serviceType != 1 || startType != 2) { return null; }
        string path = WindowsDriverServiceImagePath.Resolve(imagePath, windows, allowSystem32Relative: false);
        string expected = Path.Combine(programFiles, "PawnIO", "PawnIO.sys");
        return Path.IsPathFullyQualified(expected) && string.Equals(path, expected, StringComparison.OrdinalIgnoreCase)
            ? expected : null;
    }

    private static PawnIoInstallation InspectLegacy(nint service, string driver, CancellationToken cancellationToken)
    {
        RequireLegacyDriverFile(driver);
        FileVersionInfo info = FileVersionInfo.GetVersionInfo(driver);
        Version version = new(info.FileMajorPart, info.FileMinorPart, info.FileBuildPart, info.FilePrivatePart);
        TraceObservation("VerifyLegacySignature", $"DriverPath={driver}; FileVersion={version}");
        // This layout has no package catalog. Require Microsoft's signature in the
        // driver itself; it can follow the vendor's own primary signature.
        string identity = WindowsDriverApiTrust.VerifyEmbeddedSignature(driver,
            [WindowsDriverApiTrust.MicrosoftHardwareCompatibilityPublisher], cancellationToken);
        using RegistryKey? root = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Enum\ROOT\PawnIO");
        VerifyLegacyBinding(root?.GetSubKeyNames() ?? [],
            (string id, out uint node) => CM_Locate_DevNode(out node, id, 0), cancellationToken);
        if (!QueryServiceStatus(service, out ServiceStatus status))
        { throw new Win32Exception(Marshal.GetLastWin32Error()); }
        bool started = status.CurrentState == 4;
        TraceObservation("AdmittedLegacy", $"FileVersion={version}; ServiceState={status.CurrentState}; Started={started}; ContentIdentity={identity}");
        return new(version, started, identity);
    }

    internal static void RequireLegacyDriverFile(string driver)
    {
        if (!File.Exists(driver))
        { throw new InvalidDataException($"The PawnIO service is registered, but its driver file is missing: {driver}. Uninstall or reinstall PawnIO, then run setup again."); }
    }

    internal static void VerifyLegacyBinding(string[] instances, DeviceNodeLocator locate, CancellationToken cancellationToken)
    {
        // A live PnP device means two PawnIO installations claim one service.
        int present = LocatePresentDevices(instances, locate, cancellationToken).Count;
        if (present != 0)
        { throw new InvalidDataException($"PawnIO has both an older service and a Root\\PawnIO device (present: {present}). Uninstall PawnIO, restart Windows, then run setup again."); }
    }

    // Setup bridges Trace into its package log, which Burn retains on failure.
    // Keep observations beside their checks so rejected values survive rollback;
    // diagnostic sinks must not change admission, cancellation or native errors.
    internal static void TraceObservation(string stage, string context)
    {
        int nativeError = Marshal.GetLastPInvokeError();
        try
        {
            string sanitized = DiagnosticText.Redact(context).Replace("\r", "\\r").Replace("\n", "\\n");
            const int maximum = 4096;
            if (sanitized.Length > maximum)
            { sanitized = sanitized[..maximum] + " [truncated]"; }
            Trace.TraceInformation("PawnIO admission: {0}; {1}", stage, sanitized);
        }
        catch
        {
            // Best effort only, including an unavailable or throwing Trace listener.
        }
        finally { Marshal.SetLastPInvokeError(nativeError); }
    }

    internal delegate bool ServiceConfigurationQuery(nint buffer, int size, out int needed);

    internal static nint ReadServiceConfigurationBuffer(ServiceConfigurationQuery query)
    {
        // QueryServiceConfigW permits at most 8 KiB. A larger fixed buffer is
        // rejected by the Windows RPC stub (1783), before any data is returned.
        // Follow the documented size probe and keep its result independently bounded.
        bool unexpectedlySucceeded = query(0, 0, out int needed);
        int error = Marshal.GetLastPInvokeError();
        if (unexpectedlySucceeded || error != 122)
        { throw new Win32Exception(unexpectedlySucceeded ? 13 : error); }
        if (needed < Marshal.SizeOf<ServiceConfig>() || needed > 8192)
        { throw new InvalidDataException("PawnIO service configuration size is outside the Windows API contract."); }
        nint buffer = Marshal.AllocHGlobal(needed);
        try
        {
            if (!query(buffer, needed, out _))
            { throw new Win32Exception(Marshal.GetLastPInvokeError()); }
            return buffer;
        }
        catch
        {
            Marshal.FreeHGlobal(buffer);
            throw;
        }
    }

    internal static string NormalizeDriverPath(string imagePath, string windows)
    {
        TraceObservation("DriverPathInput", $"ImagePath={imagePath}; WindowsDirectory={windows}");
        // QueryServiceConfigW paths use the kernel aliases recognized by Microsoft's
        // driver-service resolver (PropertyHelper.cpp, 7895dd22785ddba5e973662ed942be3b3452b89d).
        // Resolve the literal SystemRoot token using the Windows-provided directory,
        // never arbitrary process environment variables. Keep package checks below.
        string path = WindowsDriverServiceImagePath.Resolve(imagePath, windows, allowSystem32Relative: false);
        string root = Path.Combine(windows, "System32", "DriverStore", "FileRepository") + Path.DirectorySeparatorChar;
        TraceObservation("DriverPathValidation", $"CandidatePath={path}; ExpectedRoot={root}; ExpectedFile=PawnIO.sys; ExpectedPackage=pawnio.inf_amd64_*");
        if (!Path.IsPathFullyQualified(path) || !string.Equals(Path.GetFullPath(path), path, StringComparison.OrdinalIgnoreCase)
            || !path.StartsWith(root, StringComparison.OrdinalIgnoreCase)
            || !string.Equals(Path.GetFileName(path), "PawnIO.sys", StringComparison.OrdinalIgnoreCase))
        { throw new InvalidDataException("PawnIO must bind the signed package in the Windows DriverStore."); }
        string package = Path.GetDirectoryName(path)!;
        if (!string.Equals(Path.GetDirectoryName(package) + Path.DirectorySeparatorChar, root, StringComparison.OrdinalIgnoreCase)
            || !Path.GetFileName(package).StartsWith("pawnio.inf_amd64_", StringComparison.OrdinalIgnoreCase))
        { throw new InvalidDataException("PawnIO has an unexpected driver package identity."); }
        return path;
    }

    private static bool InspectDevice(uint serviceState, CancellationToken cancellationToken)
    {
        using RegistryKey? root = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Enum\ROOT\PawnIO");
        string[] instances = root?.GetSubKeyNames() ?? [];
        DeviceNodeLocator locate = (string id, out uint node) => CM_Locate_DevNode(out node, id, 0);
        if (IsOrphanedServiceResidue(serviceState, () =>
            {
                using RegistryKey? uninstall = Registry.LocalMachine.OpenSubKey(
                    @"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\PawnIO");
                return uninstall is not null;
            }, instances, locate, cancellationToken))
        { return false; }
        InspectDevice(instances, locate,
            selected =>
            {
                using RegistryKey instance = root!.OpenSubKey(selected)
                    ?? throw new InvalidDataException("The PawnIO device registration disappeared.");
                if (!string.Equals(instance.GetValue("Service") as string, "PawnIO", StringComparison.OrdinalIgnoreCase)
                    || instance.GetValue("HardwareID") is not string[] ids
                    || !ids.Contains(@"Root\PawnIO", StringComparer.OrdinalIgnoreCase))
                { throw new InvalidDataException("The PawnIO device is not bound to its reviewed service and hardware ID."); }
            }, node => CM_Get_DevNode_Status(out _, out _, node, 0), cancellationToken);
        return true;
    }

    /// <summary>
    /// True only for the stopped service and DriverStore package left after the
    /// vendor removal took its device and uninstall registration. Any live device
    /// returns false for normal binding admission. A registered or running install
    /// without its device is preserved for repair, never replaced.
    /// </summary>
    internal static bool IsOrphanedServiceResidue(uint serviceState, Func<bool> uninstallRegistrationExists,
        string[] instances, DeviceNodeLocator locate, CancellationToken cancellationToken)
    {
        if (LocatePresentDevices(instances, locate, cancellationToken).Count != 0) { return false; }
        bool registered = uninstallRegistrationExists();
        TraceObservation("DeviceAbsent", $"ServiceState={serviceState}; UninstallRegistration={registered}; RegisteredDevices={instances.Length}.");
        if (serviceState != 1) // SERVICE_STOPPED
        { throw new InvalidOperationException($"PawnIO service is active without its Root\\PawnIO device (state {serviceState}). Restart Windows, then run setup again."); }
        if (registered)
        { throw new InvalidOperationException("PawnIO is registered but its Root\\PawnIO device is missing. Repair or reinstall PawnIO, then run setup again."); }
        cancellationToken.ThrowIfCancellationRequested();
        return true;
    }

    internal static void InspectDevice(string[] instances, DeviceNodeLocator locate,
        Action<string> validateBinding, Func<uint, uint> queryStatus, CancellationToken cancellationToken)
    {
        (string selected, uint devnode) = SelectPresentDevice(instances, locate, cancellationToken);
        validateBinding(selected);
        cancellationToken.ThrowIfCancellationRequested();
        uint result = queryStatus(devnode);
        if (result != 0) { throw new InvalidDataException($"PawnIO device status is unavailable (ConfigManager {result})."); }
        cancellationToken.ThrowIfCancellationRequested();
    }

    internal static void VerifyNoInstallation(bool uninstallRegistrationExists, string[] instances,
        DeviceNodeLocator locate, CancellationToken cancellationToken)
    {
        // A disconnected Enum residue alone does not establish a partial install.
        // Keep actual registration/present-device evidence blocking replacement.
        if (uninstallRegistrationExists || LocatePresentDevices(instances, locate, cancellationToken).Count != 0)
        { throw new InvalidOperationException("PawnIO registration exists without its kernel service. Preserve it for repair."); }
    }

    internal delegate uint DeviceNodeLocator(string instanceId, out uint devnode);

    internal static (string Instance, uint Devnode) SelectPresentDevice(string[] instances,
        DeviceNodeLocator locate, CancellationToken cancellationToken)
    {
        var present = LocatePresentDevices(instances, locate, cancellationToken);
        TraceObservation("DevicePresence", $"Present={present.Count}; Registered={instances.Length}");
        if (present.Count != 1)
        {
            throw new InvalidDataException($"PawnIO must have one independently present Root\\PawnIO device "
                + $"(present: {present.Count}; registered: {instances.Length}).");
        }
        TraceObservation("DeviceBinding", $"Instance=ROOT\\PawnIO\\{present[0].Instance}; Devnode={present[0].Devnode}");
        return present[0];
    }

    private static List<(string Instance, uint Devnode)> LocatePresentDevices(string[] instances,
        DeviceNodeLocator locate, CancellationToken cancellationToken)
    {
        // Enum retains disconnected instances after uninstall/reinstall. Count only
        // nodes independently located with CM_LOCATE_DEVNODE_NORMAL (never PHANTOM).
        // Only CR_NO_SUCH_DEVNODE proves absence; other query errors remain failures.
        List<(string Instance, uint Devnode)> present = [];
        foreach (string instance in instances)
        {
            cancellationToken.ThrowIfCancellationRequested();
            uint result = locate(@"ROOT\PawnIO\" + instance, out uint devnode);
            if (result == 0x0D) { continue; } // CR_NO_SUCH_DEVNODE
            if (result != 0)
            { throw new InvalidDataException($"PawnIO device presence is unavailable (ConfigManager {result})."); }
            present.Add((instance, devnode));
        }
        cancellationToken.ThrowIfCancellationRequested();
        return present;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct ServiceConfig
    {
        public uint ServiceType, StartType, ErrorControl;
        public nint BinaryPath, LoadOrderGroup;
        public uint TagId;
        public nint Dependencies, ServiceStartName, DisplayName;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct ServiceStatus
    {
        public uint ServiceType, CurrentState, ControlsAccepted, Win32ExitCode,
            ServiceSpecificExitCode, CheckPoint, WaitHint;
    }
    [DllImport("advapi32.dll", EntryPoint = "OpenSCManagerW", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern nint OpenSCManager(string? machine, string? database, uint access);
    [DllImport("advapi32.dll", EntryPoint = "OpenServiceW", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern nint OpenService(nint manager, string name, uint access);
    [DllImport("advapi32.dll", EntryPoint = "QueryServiceConfigW", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool QueryServiceConfig(nint service, nint config, int size, out int needed);
    [DllImport("advapi32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool QueryServiceStatus(nint service, out ServiceStatus status);
    [DllImport("advapi32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseServiceHandle(nint handle);
    [DllImport("cfgmgr32.dll", EntryPoint = "CM_Locate_DevNodeW", CharSet = CharSet.Unicode)]
    private static extern uint CM_Locate_DevNode(out uint devnode, string id, uint flags);
    [DllImport("cfgmgr32.dll")]
    private static extern uint CM_Get_DevNode_Status(out uint status, out uint problem, uint devnode, uint flags);
}
