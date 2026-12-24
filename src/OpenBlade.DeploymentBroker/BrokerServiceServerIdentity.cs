using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;

namespace OpenBlade.DeploymentBroker;

internal sealed record BrokerServiceConfigurationEvidence(
    bool Exists,
    bool IsRunning,
    uint ServiceType,
    uint StartType,
    string BinaryPath,
    string StartName,
    bool ProgramFilesDirectoryExists,
    bool InstallDirectoryExists,
    bool ExecutableExists,
    bool ProgramFilesDirectoryIsReparsePoint,
    bool InstallDirectoryIsReparsePoint,
    bool ExecutableIsReparsePoint)
{
    public uint Win32ExitCode { get; init; }
    public uint ServiceSpecificExitCode { get; init; }
    public uint ProcessId { get; init; }
}

internal static class BrokerServiceConfigurationPolicy
{
    internal const uint Win32OwnProcess = 0x00000010;
    internal const uint AutoStart = 0x00000002;

    internal static bool IsTrusted(
        BrokerServiceConfigurationEvidence evidence,
        string expectedExecutablePath)
    {
        ArgumentNullException.ThrowIfNull(evidence);
        ArgumentException.ThrowIfNullOrWhiteSpace(expectedExecutablePath);
        try
        {
            string expected = Path.GetFullPath(expectedExecutablePath);
            return evidence.Exists
                && evidence.IsRunning
                && evidence.ServiceType == Win32OwnProcess
                && evidence.StartType == AutoStart
                && string.Equals(evidence.StartName, "LocalSystem", StringComparison.Ordinal)
                && string.Equals(evidence.BinaryPath, $"\"{expected}\"", StringComparison.OrdinalIgnoreCase)
                && evidence.ProgramFilesDirectoryExists
                && evidence.InstallDirectoryExists
                && evidence.ExecutableExists
                && !evidence.ProgramFilesDirectoryIsReparsePoint
                && !evidence.InstallDirectoryIsReparsePoint
                && !evidence.ExecutableIsReparsePoint;
        }
        catch (Exception exception) when (exception is
            ArgumentException or NotSupportedException)
        {
            DiagnosticTrace.TraceException(nameof(BrokerServiceConfigurationPolicy), nameof(IsTrusted), exception);
            return false;
        }
    }
}

/// <summary>
/// The native installation that the OpenBlade service runs from, or null while the
/// managed backend is active. It opens the reader the Tray uses: only a committed
/// selection that the service configuration names is returned, and an unfinished,
/// changed or untrusted one throws. It takes no lock and writes nothing.
/// </summary>
internal static class WindowsBrokerNativeSelection
{
    internal static WindowsNativeSelectedAgent? Open() => WindowsNativeSelectedAgent.OpenProduct(
        () => ReadServiceCommand(WindowsBrokerServiceConfigurationReader.Read));

    /// <summary>The configured command line, or null when the service does not exist.</summary>
    internal static string? ReadServiceCommand(Func<BrokerServiceConfigurationEvidence> readService)
    {
        try
        {
            BrokerServiceConfigurationEvidence evidence = readService();
            return evidence.Exists ? evidence.BinaryPath : null;
        }
        catch (Win32Exception exception)
        {
            // Callers treat an unreadable installation as IOException.
            throw new IOException("The OpenBlade service configuration is unavailable.", exception);
        }
    }
}

internal sealed class WindowsBrokerServiceHealthProbe : IBrokerServiceHealthProbe
{
    internal const string ServiceName = "OpenBlade";
    private readonly Func<BrokerServiceConfigurationEvidence> readService;
    private readonly Func<Func<string?>, WindowsNativeSelectedAgent?> openNative;

    public WindowsBrokerServiceHealthProbe()
        : this(WindowsBrokerServiceConfigurationReader.Read, WindowsNativeSelectedAgent.OpenProduct)
    {
    }

    internal WindowsBrokerServiceHealthProbe(
        Func<BrokerServiceConfigurationEvidence> readService,
        Func<Func<string?>, WindowsNativeSelectedAgent?> openNative)
    {
        this.readService = readService;
        this.openNative = openNative;
    }

    internal static string ExpectedExecutablePath => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),
        "OpenBlade",
        "OpenBlade.Service.exe");

    public Task<BrokerServiceObservation> ObserveAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        try
        {
            BrokerServiceConfigurationEvidence evidence = readService();
            if (!evidence.Exists)
            {
                return Task.FromResult(BrokerServiceObservation.Absent);
            }

            using WindowsNativeSelectedAgent? native = openNative(() => evidence.BinaryPath);
            if (native is null
                ? BrokerServiceConfigurationPolicy.IsTrusted(evidence, ExpectedExecutablePath)
                : IsTrustedNative(evidence, native))
            {
                return Task.FromResult(BrokerServiceObservation.Healthy);
            }

            try
            {
                Trace.TraceWarning(
                    "component={0} operation={1} state=indeterminate {2}",
                    nameof(WindowsBrokerServiceHealthProbe),
                    nameof(ObserveAsync),
                    FormatServiceStatusContext(evidence));
            }
            catch
            {
                // Diagnostic sinks must not change the fail-closed health result.
            }
            return Task.FromResult(BrokerServiceObservation.Indeterminate);
        }
        catch (Exception exception) when (exception is
            Win32Exception or IOException or UnauthorizedAccessException
            or InvalidDataException or InvalidOperationException)
        {
            DiagnosticTrace.TraceException(nameof(WindowsBrokerServiceHealthProbe), nameof(ObserveAsync), exception);
            return Task.FromResult(BrokerServiceObservation.Indeterminate);
        }
    }

    // The managed policy with the selected epoch's Service path, over images that
    // match their package. Nothing may change until the check ends: the service
    // stays the same configured process and the selection stays current.
    private bool IsTrustedNative(
        BrokerServiceConfigurationEvidence evidence,
        WindowsNativeSelectedAgent native)
    {
        if (!BrokerServiceConfigurationPolicy.IsTrusted(evidence, native.ServicePath))
        {
            return false;
        }

        native.VerifyImages();
        bool sameService = readService() == evidence;
        native.RequireCurrent();
        return sameService;
    }

    internal static string FormatServiceStatusContext(BrokerServiceConfigurationEvidence evidence) =>
        $"running={evidence.IsRunning} "
        + $"win32ExitCode={evidence.Win32ExitCode} win32ExitCodeHex=0x{evidence.Win32ExitCode:X8} "
        + $"serviceSpecificExitCode={evidence.ServiceSpecificExitCode} "
        + $"serviceSpecificExitCodeHex=0x{evidence.ServiceSpecificExitCode:X8}";
}

internal static class WindowsBrokerServiceConfigurationReader
{
    private const uint ScManagerConnect = 0x0001;
    private const uint ServiceQueryConfig = 0x0001;
    private const uint ServiceQueryStatus = 0x0004;
    private const int ScStatusProcessInfo = 0;
    private const uint ServiceRunning = 4;
    private const int ErrorInsufficientBuffer = 122;
    private const int ErrorServiceDoesNotExist = 1060;

    internal static BrokerServiceConfigurationEvidence Read()
    {
        using SafeServiceHandle serviceManager = OpenSCManager(
            machineName: null,
            databaseName: null,
            ScManagerConnect);
        if (serviceManager.IsInvalid)
        {
            throw NativeFailure("The Windows service manager is unavailable.");
        }

        using SafeServiceHandle service = OpenService(
            serviceManager,
            WindowsBrokerServiceHealthProbe.ServiceName,
            ServiceQueryConfig | ServiceQueryStatus);
        if (service.IsInvalid)
        {
            if (Marshal.GetLastWin32Error() == ErrorServiceDoesNotExist)
            {
                return new BrokerServiceConfigurationEvidence(
                    Exists: false,
                    IsRunning: false,
                    ServiceType: 0,
                    StartType: 0,
                    BinaryPath: string.Empty,
                    StartName: string.Empty,
                    ProgramFilesDirectoryExists: false,
                    InstallDirectoryExists: false,
                    ExecutableExists: false,
                    ProgramFilesDirectoryIsReparsePoint: false,
                    InstallDirectoryIsReparsePoint: false,
                    ExecutableIsReparsePoint: false);
            }

            throw NativeFailure("The OpenBlade service registration is unavailable.");
        }

        uint statusSize = checked((uint)Marshal.SizeOf<ServiceStatusProcess>());
        if (!QueryServiceStatusEx(
            service,
            ScStatusProcessInfo,
            out ServiceStatusProcess status,
            statusSize,
            out _))
        {
            throw NativeFailure("The OpenBlade service status is unavailable.");
        }

        QueryServiceConfig(service, IntPtr.Zero, 0, out uint bytesNeeded);
        int initialError = Marshal.GetLastWin32Error();
        if (bytesNeeded == 0 || initialError != ErrorInsufficientBuffer)
        {
            throw NativeFailure("The OpenBlade service configuration size is unavailable.");
        }

        IntPtr buffer = Marshal.AllocHGlobal(checked((int)bytesNeeded));
        try
        {
            if (!QueryServiceConfig(service, buffer, bytesNeeded, out _))
            {
                throw NativeFailure("The OpenBlade service configuration is unavailable.");
            }

            QueryServiceConfigValue config = Marshal.PtrToStructure<QueryServiceConfigValue>(buffer);
            string expected = Path.GetFullPath(WindowsBrokerServiceHealthProbe.ExpectedExecutablePath);
            string installDirectory = Path.GetDirectoryName(expected)
                ?? throw new InvalidDataException(
                    "The protected OpenBlade install directory is unavailable.");
            string programFilesDirectory = Path.GetFullPath(
                Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles));
            DirectoryInfo programFiles = new(programFilesDirectory);
            DirectoryInfo install = new(installDirectory);
            FileInfo executable = new(expected);
            return new BrokerServiceConfigurationEvidence(
                Exists: true,
                IsRunning: status.CurrentState == ServiceRunning,
                ServiceType: config.ServiceType,
                StartType: config.StartType,
                BinaryPath: Marshal.PtrToStringUni(config.BinaryPathName) ?? string.Empty,
                StartName: Marshal.PtrToStringUni(config.ServiceStartName) ?? string.Empty,
                ProgramFilesDirectoryExists: programFiles.Exists,
                InstallDirectoryExists: install.Exists,
                ExecutableExists: executable.Exists,
                ProgramFilesDirectoryIsReparsePoint: programFiles.Exists
                    && programFiles.Attributes.HasFlag(FileAttributes.ReparsePoint),
                InstallDirectoryIsReparsePoint: install.Exists
                    && install.Attributes.HasFlag(FileAttributes.ReparsePoint),
                ExecutableIsReparsePoint: executable.Exists
                    && executable.Attributes.HasFlag(FileAttributes.ReparsePoint))
            {
                Win32ExitCode = status.Win32ExitCode,
                ServiceSpecificExitCode = status.ServiceSpecificExitCode,
                ProcessId = status.ProcessId,
            };
        }
        finally
        {
            Marshal.FreeHGlobal(buffer);
        }
    }

    private static Win32Exception NativeFailure(string message) => new(
        Marshal.GetLastWin32Error(),
        message);

    [StructLayout(LayoutKind.Sequential)]
    private struct ServiceStatusProcess
    {
        internal uint ServiceType;
        internal uint CurrentState;
        internal uint ControlsAccepted;
        internal uint Win32ExitCode;
        internal uint ServiceSpecificExitCode;
        internal uint CheckPoint;
        internal uint WaitHint;
        internal uint ProcessId;
        internal uint ServiceFlags;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct QueryServiceConfigValue
    {
        internal uint ServiceType;
        internal uint StartType;
        internal uint ErrorControl;
        internal IntPtr BinaryPathName;
        internal IntPtr LoadOrderGroup;
        internal uint TagId;
        internal IntPtr Dependencies;
        internal IntPtr ServiceStartName;
        internal IntPtr DisplayName;
    }

    private sealed class SafeServiceHandle : SafeHandleZeroOrMinusOneIsInvalid
    {
        private SafeServiceHandle()
            : base(ownsHandle: true)
        {
        }

        protected override bool ReleaseHandle() => CloseServiceHandle(handle);
    }

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern SafeServiceHandle OpenSCManager(
        string? machineName,
        string? databaseName,
        uint desiredAccess);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern SafeServiceHandle OpenService(
        SafeServiceHandle serviceManager,
        string serviceName,
        uint desiredAccess);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool QueryServiceConfig(
        SafeServiceHandle service,
        IntPtr serviceConfig,
        uint bufferSize,
        out uint bytesNeeded);

    [DllImport("advapi32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool QueryServiceStatusEx(
        SafeServiceHandle service,
        int infoLevel,
        out ServiceStatusProcess buffer,
        uint bufferSize,
        out uint bytesNeeded);

    [DllImport("advapi32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool CloseServiceHandle(IntPtr serviceHandle);
}
