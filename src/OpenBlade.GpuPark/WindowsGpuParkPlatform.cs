using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Cryptography.X509Certificates;
using System.Security.Principal;
using Microsoft.Win32;
using Microsoft.Win32.SafeHandles;
using OpenBlade.Platform;

namespace OpenBlade.GpuPark;

/// <summary>Where the pieces are. Tests on a throw-away machine point these at a dummy device.</summary>
internal sealed record GpuParkLocations(
    string PackageDirectory,
    string RecordsDirectory,
    string HelperExecutable,
    string HardwarePrefix = @"PCI\VEN_10DE&");

internal class WindowsGpuParkPlatform(GpuParkLocations locations) : IGpuParkPlatform
{
    internal const string DriverName = "OpenBladeGpuPark";
    private static readonly TimeSpan DriverChangeLimit = TimeSpan.FromMinutes(3);
    private const string MonitorClass = "{4d36e96e-e325-11ce-bfc1-08002be10318}";
    private const string EnumKey = @"SYSTEM\CurrentControlSet\Enum\";
    private static readonly StoreName[] CertificateStores = [StoreName.Root, StoreName.TrustedPublisher];

    private const string SignedPrefix = "signed-";
    // A new name each time, so that nobody can have prepared the folder.
    private readonly string signedPackage = Path.Combine(locations.RecordsDirectory, SignedPrefix + Guid.NewGuid().ToString("N"));

    public virtual DateTimeOffset UtcNow => DateTimeOffset.UtcNow;

    public virtual TimeSpan Uptime => TimeSpan.FromMilliseconds(Environment.TickCount64);

    public virtual void Sleep(TimeSpan duration) => Thread.Sleep(duration);

    public void KeepAwake(bool on) =>
        // ES_CONTINUOUS, with the system and the display required. A dark screen would spoil a measurement.
        _ = SetThreadExecutionState(on ? 0x80000003 : 0x80000000);

    public virtual bool IsSupportedLaptop() => GpuParkModels.IsThisLaptopSupported();

    public virtual bool IsSmartAppControlOn()
    {
        using RegistryKey? policy = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Control\CI\Policy");
        return policy?.GetValue("VerifiedAndReputablePolicyState") is 1;
    }

    public virtual string ReadBiosVersion() => GpuParkModels.ReadBiosVersion();

    public virtual GpuParkBattery? ReadBattery()
    {
        if (CallNtPowerInformation(5 /* SystemBatteryState */, 0, 0, out BatteryState state,
                Marshal.SizeOf<BatteryState>()) != 0
            || state.BatteryPresent == 0 || state.MaxCapacity == 0) { return null; }
        return new GpuParkBattery(state.AcOnLine == 0, state.RemainingCapacity,
            (int)Math.Min(100, state.RemainingCapacity * 100L / state.MaxCapacity));
    }

    public IReadOnlyList<GpuParkFunction> FindCard()
    {
        // Goes by the hardware, not by the driver: a parked GPU is no display adapter any more.
        GpuParkFunction[] all = [.. DeviceNodes.List(locations.HardwarePrefix.Split('\\')[0])
            .Where(id => id.StartsWith(locations.HardwarePrefix, StringComparison.OrdinalIgnoreCase))
            .Select(ReadFunction)];
        GpuParkFunction[] gpus = [.. all.Where(function => function.IsGpu)];
        if (gpus.Length != 1) { return []; }
        // Everything on the card must sleep before the slot can lose its power. The GPU is changed last.
        return [.. all.Where(function => !function.IsGpu
            && string.Equals(function.PortId, gpus[0].PortId, StringComparison.OrdinalIgnoreCase)), gpus[0]];
    }

    private static GpuParkFunction ReadFunction(string id)
    {
        IReadOnlyList<string> hardware = DeviceNodes.ReadStrings(id, DeviceNodes.HardwareIds);
        string port = DeviceNodes.ReadString(id, DeviceNodes.Parent);
        if (hardware.Count == 0 || port.Length == 0)
        {
            // A function that is overlooked would keep its driver, and the slot its power.
            throw new InvalidOperationException("Windows did not describe a device on the NVIDIA card.");
        }
        string inf = DeviceNodes.ReadString(id, DeviceNodes.DriverInf);
        return new GpuParkFunction(id, hardware[0], IsGpu(hardware), port, inf,
            DeviceNodes.ReadString(id, DeviceNodes.Service), DeviceNodes.IsWorking(id),
            inf.Length > 0 && DeviceNodes.FindStoredPackage(InfPath(inf)).Length > 0);
    }

    /// <summary>PCI class 03 is a display controller.</summary>
    private static bool IsGpu(IEnumerable<string> hardwareIds) => hardwareIds.Any(id =>
        id.LastIndexOf("&CC_", StringComparison.OrdinalIgnoreCase) is var at and >= 0
        && id.AsSpan(at + 4).StartsWith("03", StringComparison.Ordinal));

    public virtual bool HasConnectedDisplay(string gpuId) => DeviceNodes.List(MonitorClass).Any(monitor =>
        string.Equals(DeviceNodes.ReadString(monitor, DeviceNodes.Parent), gpuId, StringComparison.OrdinalIgnoreCase));

    public virtual int? ReadPowerState(string instanceId) => DeviceNodes.ReadPowerState(instanceId);

    public virtual bool AreDriverFilesFree()
    {
        // The service always includes this file and lets go of all its files together.
        try
        {
            using var file = new FileStream(Path.Combine(Environment.SystemDirectory, "nvcuda.dll"),
                FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            return true;
        }
        catch (FileNotFoundException) { return true; }
        catch (IOException) { return false; }
    }

    private const string D3Cold = "D3ColdSupported";

    public IReadOnlyList<string> ReadD3ColdKeys(string instanceId) => FindD3ColdKeys(instanceId, _ => true);

    public IReadOnlyList<string> ReadD3ColdOffKeys(string instanceId) => FindD3ColdKeys(instanceId, value => value is 0);

    private static IReadOnlyList<string> FindD3ColdKeys(string instanceId, Func<object, bool> wanted)
    {
        using RegistryKey? root = Registry.LocalMachine.OpenSubKey(EnumKey + instanceId + @"\Device Parameters");
        if (root is null) { return []; }
        var found = new List<string>();
        void Visit(RegistryKey key, string path, int depth)
        {
            if (key.GetValue(D3Cold) is { } value && wanted(value)) { found.Add(path); }
            if (depth == 4) { return; }
            foreach (string name in key.GetSubKeyNames())
            {
                using RegistryKey? child = key.OpenSubKey(name);
                if (child is not null) { Visit(child, path.Length == 0 ? name : path + "\\" + name, depth + 1); }
            }
        }
        Visit(root, string.Empty, 0);
        return found;
    }

    public void RestoreD3ColdKeys(GpuParkDevice device)
    {
        // The parked driver's INF adds this value and turns it on. One that was there before stays.
        foreach (string path in ReadD3ColdKeys(device.InstanceId)
            .Except(device.OriginalD3ColdKeys, StringComparer.OrdinalIgnoreCase))
        {
            using RegistryKey? key = OpenParameters(device.InstanceId, path);
            key?.DeleteValue(D3Cold, throwOnMissingValue: false);
        }
        foreach (string path in device.OriginalD3ColdOffKeys
            .Except(ReadD3ColdOffKeys(device.InstanceId), StringComparer.OrdinalIgnoreCase))
        {
            using RegistryKey? key = OpenParameters(device.InstanceId, path);
            key?.SetValue(D3Cold, 0, RegistryValueKind.DWord);
        }
    }

    private static RegistryKey? OpenParameters(string instanceId, string path) => Registry.LocalMachine.OpenSubKey(
        (EnumKey + instanceId + @"\Device Parameters\" + path).TrimEnd('\\'), writable: true);

    public virtual void WakeGpu(string gpuId)
    {
        // Any use of the NVIDIA driver wakes the GPU. It sleeps again within a second or two, so look all the time.
        string tool = Path.Combine(Environment.SystemDirectory, "nvidia-smi.exe");
        for (int attempt = 0; attempt < 5; attempt++)
        {
            var clock = Stopwatch.StartNew();
            using Process waker = Process.Start(new ProcessStartInfo(tool) { UseShellExecute = false, CreateNoWindow = true })
                ?? throw new InvalidOperationException("The GPU cannot be woken.");
            if (WaitUntilAwake(() => ReadPowerState(gpuId), () => waker.HasExited, () => clock.Elapsed, Thread.Sleep)) { return; }
            if (!waker.HasExited) { throw new InvalidOperationException("The NVIDIA driver did not answer."); }
        }
        throw new InvalidOperationException("The GPU did not wake up.");
    }

    /// <summary>
    /// True once the program that wakes the GPU is done and the GPU was on just now. Having been on earlier is not
    /// enough: the driver change must start from a GPU that is on.
    /// </summary>
    internal static bool WaitUntilAwake(Func<int?> readPowerState, Func<bool> hasExited, Func<TimeSpan> elapsed,
        Action<TimeSpan> sleep)
    {
        TimeSpan? seen = null, exited = null;
        while (elapsed() < TimeSpan.FromSeconds(15))
        {
            if (readPowerState() == 0) { seen = elapsed(); }
            if (hasExited())
            {
                if (elapsed() - seen < TimeSpan.FromMilliseconds(500)) { return true; }
                exited ??= elapsed();
                if (elapsed() - exited > TimeSpan.FromSeconds(1)) { return false; }
            }
            sleep(TimeSpan.FromMilliseconds(20));
        }
        return false;
    }

    public virtual bool ProtectRecords()
    {
        // The restore task runs as the system and trusts what is here, so only administrators may write to it.
        string parent = Path.GetDirectoryName(locations.RecordsDirectory)!;
        if (!Directory.Exists(parent)) { throw new DirectoryNotFoundException("The machine data folder is missing."); }
        new DirectoryInfo(locations.RecordsDirectory).Create(AdministratorsOnly()); // Leaves an existing folder as it is.
        // While these are open, nobody can rename or delete them. An empty one can still become a link; see below.
        using SafeFileHandle parentPin = Pin(parent);
        using SafeFileHandle recordsPin = Pin(locations.RecordsDirectory);
        RequireNoRedirect(locations.RecordsDirectory);
        string[] open = [.. ((string[])[parent, locations.RecordsDirectory]).Where(IsOpenToOthers)];
        if (open.Length > 0)
        {
            // Before the folder looks protected: if a record stays, the next run must not trust it either.
            ClearRecords(locations.RecordsDirectory);
            foreach (string path in open)
            {
                Trace.TraceWarning("Others could change {0}. It is limited to administrators again.", path);
                new DirectoryInfo(path).SetAccessControl(AdministratorsOnly());
            }
            ClearRecords(locations.RecordsDirectory);
        }
        GpuParkLog.Start(locations.RecordsDirectory);
        Trace.TraceInformation("GPU park: the records are ready.");
        // That line opened the log, and a folder with an open file cannot become a link any more.
        RequireNoRedirect(locations.RecordsDirectory);
        return open.Length == 0;
    }

    /// <summary>
    /// Whoever could write here may have written the records. This deletes only files that OpenBlade names, as
    /// someone else may still control what is below this folder.
    /// </summary>
    internal static void ClearRecords(string directory)
    {
        foreach (string name in GpuParkStore.FileNames) { File.Delete(Path.Combine(directory, name)); }
    }

    /// <summary>Whether the folder can be written to as it is. Changes nothing.</summary>
    internal static bool AreRecordsProtected(string directory)
    {
        if (!Directory.Exists(directory)) { return false; }
        try
        {
            RequireNoRedirect(directory);
            return !IsOpenToOthers(directory) && !IsOpenToOthers(Path.GetDirectoryName(directory)!);
        }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException or InvalidDataException)
        {
            return false;
        }
    }

    private static void RequireNoRedirect(string directory)
    {
        for (string? path = directory; path is not null; path = Path.GetDirectoryName(path))
        {
            if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0)
            {
                throw new InvalidDataException("The machine data folder is redirected.");
            }
        }
    }

    /// <summary>Keeps a folder from being renamed or deleted. Does not follow a link.</summary>
    internal static SafeFileHandle Pin(string directory)
    {
        SafeFileHandle handle = CreateFileW(directory, 0x1 /* FILE_LIST_DIRECTORY */, FileShare.ReadWrite, 0,
            3 /* OPEN_EXISTING */, 0x02200000 /* FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT */, 0);
        if (!handle.IsInvalid) { return handle; }
        int error = Marshal.GetLastPInvokeError();
        handle.Dispose();
        throw new IOException($"The machine data folder cannot be kept in place (error {error}).");
    }

    private static bool IsOpenToOthers(string path)
    {
        DirectorySecurity security = ReadSecurity(path);
        return !IsTrusted(security.GetOwner(typeof(SecurityIdentifier))) || LetsOthersWrite(security);
    }

    private static DirectorySecurity ReadSecurity(string path) => new DirectoryInfo(path).GetAccessControl(
        AccessControlSections.Owner | AccessControlSections.Access);

    private static DirectorySecurity AdministratorsOnly()
    {
        var security = new DirectorySecurity();
        security.SetOwner(new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null));
        security.SetAccessRuleProtection(isProtected: true, preserveInheritance: false);
        foreach (WellKnownSidType sid in (WellKnownSidType[])
            [WellKnownSidType.BuiltinAdministratorsSid, WellKnownSidType.LocalSystemSid])
        {
            security.AddAccessRule(new FileSystemAccessRule(new SecurityIdentifier(sid, null), FileSystemRights.FullControl,
                InheritanceFlags.ContainerInherit | InheritanceFlags.ObjectInherit,
                PropagationFlags.None, AccessControlType.Allow));
        }
        return security;
    }

    private static bool IsTrusted(IdentityReference? identity) => identity is SecurityIdentifier sid
        && (sid.IsWellKnown(WellKnownSidType.BuiltinAdministratorsSid) || sid.IsWellKnown(WellKnownSidType.LocalSystemSid));

    /// <summary>
    /// Reading is harmless. Explorer grants full control to a person who opens the folder and confirms.
    /// </summary>
    internal static bool LetsOthersWrite(DirectorySecurity security)
    {
        const int read = (int)(FileSystemRights.ReadAndExecute | FileSystemRights.Synchronize)
            | unchecked((int)0x80000000) | 0x20000000; // GENERIC_READ, GENERIC_EXECUTE
        return security.GetAccessRules(true, true, typeof(SecurityIdentifier)).Cast<FileSystemAccessRule>()
            .Any(rule => rule.AccessControlType == AccessControlType.Allow && !IsTrusted(rule.IdentityReference)
                && ((int)rule.FileSystemRights & ~read) != 0);
    }

    public void SignPackage()
    {
        RemoveCertificates();
        DeleteSignedPackages();
        Directory.CreateDirectory(signedPackage);
        foreach (string extension in (string[])[".dll", ".inf"])
        {
            File.Copy(Path.Combine(locations.PackageDirectory, DriverName + extension),
                Path.Combine(signedPackage, DriverName + extension));
        }
        (byte[] catalog, X509Certificate2 certificate) = GpuParkCatalogSigner.Sign(
            File.ReadAllBytes(Path.Combine(locations.PackageDirectory, DriverName + ".cat")), UtcNow);
        using (certificate)
        {
            string path = Path.Combine(signedPackage, DriverName + ".cat");
            File.WriteAllBytes(path, catalog);
            foreach (StoreName name in CertificateStores)
            {
                using var store = new X509Store(name, StoreLocation.LocalMachine);
                store.Open(OpenFlags.ReadWrite);
                store.Add(certificate);
            }
            // Windows can take a moment to trust a root certificate that was only just added.
            var clock = Stopwatch.StartNew();
            int status;
            while ((status = VerifyCatalog(path)) != 0)
            {
                if (clock.Elapsed > TimeSpan.FromSeconds(20))
                {
                    throw new InvalidOperationException($"Windows does not accept the driver's signature (0x{status:X8}).");
                }
                Thread.Sleep(250);
            }
        }
    }

    /// <summary>Windows keeps its own copy of an installed package. These are only what it was installed from.</summary>
    private void DeleteSignedPackages()
    {
        foreach (string folder in Directory.EnumerateDirectories(locations.RecordsDirectory, SignedPrefix + "*"))
        {
            try
            {
                using (Pin(folder))
                {
                    if ((File.GetAttributes(folder) & FileAttributes.ReparsePoint) != 0 || IsOpenToOthers(folder)) { continue; }
                    foreach (string extension in (string[])[".dll", ".inf", ".cat"])
                    {
                        File.Delete(Path.Combine(folder, DriverName + extension));
                    }
                }
                Directory.Delete(folder);
            }
            catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
            {
                Trace.TraceWarning("An old copy of the driver stays: {0}", exception.Message);
            }
        }
    }

    public void RemoveCertificates()
    {
        foreach (StoreName name in CertificateStores)
        {
            using var store = new X509Store(name, StoreLocation.LocalMachine);
            store.Open(OpenFlags.ReadWrite);
            foreach (X509Certificate2 certificate in store.Certificates)
            {
                using (certificate)
                {
                    if (IsOurs(certificate)) { store.Remove(certificate); }
                }
            }
        }
    }

    public bool HasCertificates() => CertificateStores.Any(name =>
    {
        using var store = new X509Store(name, StoreLocation.LocalMachine);
        store.Open(OpenFlags.ReadOnly);
        return store.Certificates.Any(IsOurs);
    });

    private static bool IsOurs(X509Certificate2 certificate) =>
        string.Equals(certificate.Subject, GpuParkCatalogSigner.SubjectName, StringComparison.Ordinal);

    public GpuParkInstallResult InstallParkedDriver(GpuParkDevice device) =>
        DeviceNodes.Install(device.HardwareId, Path.Combine(signedPackage, DriverName + ".inf"), DriverChangeLimit);

    public bool RunsParkedDriver(string instanceId) => FindParkedPackages()
        .Contains(DeviceNodes.ReadString(instanceId, DeviceNodes.DriverInf), StringComparer.OrdinalIgnoreCase);

    public bool AcceptedPowerSettings(string instanceId) =>
        DeviceNodes.ReadNumber(instanceId, DeviceNodes.ParkIdleStatus) == 0;

    public int ReadExtraCycles(string gpuId) =>
        (int)(DeviceNodes.ReadNumber(gpuId, DeviceNodes.ParkCycleCount) ?? 0);

    public IReadOnlyList<string> FindParkedPackages() =>
        // Reads the INF files, because the output of Windows' own tool is translated.
        [.. Directory.EnumerateFiles(InfPath(string.Empty), "oem*.inf")
            .Where(path => IsParkedInf(path, DeviceNodes.FindStoredPackage))
            .Select(path => Path.GetFileName(path)!)];

    /// <summary>
    /// Any program may have one of these files open without sharing it, and that must not stop the way back. Then the
    /// driver store decides: there the file still has the name that it was added with.
    /// </summary>
    internal static bool IsParkedInf(string path, Func<string, string> findStored)
    {
        for (int attempt = 0; attempt < 5; attempt++)
        {
            try { return NamesParkedCatalog(path); }
            catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
            {
                Thread.Sleep(50);
            }
        }
        bool parked = Path.GetFileName(findStored(path)).Equals(DriverName + ".inf", StringComparison.OrdinalIgnoreCase);
        Trace.TraceWarning("{0} is in use. By its name in the driver store it is {1}the parked driver.",
            Path.GetFileName(path), parked ? string.Empty : "not ");
        return parked;
    }

    private static bool NamesParkedCatalog(string path)
    {
        try
        {
            using var file = new FileStream(path, FileMode.Open, FileAccess.Read,
                FileShare.ReadWrite | FileShare.Delete);
            using var reader = new StreamReader(file, detectEncodingFromByteOrderMarks: true);
            while (reader.ReadLine() is { } line)
            {
                string[] parts = line.Split('=', 2, StringSplitOptions.TrimEntries);
                if (parts.Length == 2 && parts[0].Equals("CatalogFile", StringComparison.OrdinalIgnoreCase))
                {
                    return parts[1].Equals(DriverName + ".cat", StringComparison.OrdinalIgnoreCase);
                }
            }
            return false;
        }
        catch (FileNotFoundException) { return false; }
    }

    public IReadOnlyList<GpuParkDevice> FindParkedDevices() =>
        [.. DeviceNodes.List(locations.HardwarePrefix.Split('\\')[0])
            .Where(id => id.StartsWith(locations.HardwarePrefix, StringComparison.OrdinalIgnoreCase) && RunsParkedDriver(id))
            .Select(id =>
            {
                IReadOnlyList<string> hardware = DeviceNodes.ReadStrings(id, DeviceNodes.HardwareIds);
                return new GpuParkDevice(id, hardware.Count > 0 ? hardware[0] : id, IsGpu(hardware),
                    string.Empty, string.Empty, [], []);
            })];

    public virtual GpuParkInstallResult ReinstallOriginalDriver(GpuParkDevice device)
    {
        string stored = DeviceNodes.FindStoredPackage(InfPath(device.OriginalInf));
        if (stored.Length == 0) { return GpuParkInstallResult.Failed; }
        GpuParkInstallResult result = DeviceNodes.Reinstall(device.InstanceId, stored, DriverChangeLimit);
        if (result == GpuParkInstallResult.TimedOut
            || result == GpuParkInstallResult.Done && HasOriginalDriver(device)) { return result; }
        Trace.TraceWarning("The quick way back did not work ({0}). Windows installs the driver again.", result);
        return DeviceNodes.Install(device.HardwareId, stored, DriverChangeLimit);
    }

    public GpuParkInstallResult DeleteParkedPackage(string inf)
    {
        GpuParkInstallResult result = RunPnpUtil("/delete-driver", inf, "/uninstall");
        return result == GpuParkInstallResult.Failed ? RunPnpUtil("/delete-driver", inf, "/uninstall", "/force") : result;
    }

    public GpuParkInstallResult ScanForDevices() => RunPnpUtil("/scan-devices");

    public GpuParkInstallResult RemoveDevice(string instanceId) => RunPnpUtil("/remove-device", instanceId);

    public bool HasOriginalDriver(GpuParkDevice device)
    {
        // What really runs, not what is configured: they differ if Windows could not restart the device.
        if (!DeviceNodes.IsWorking(device.InstanceId)
            || DeviceNodes.ReadStrings(device.InstanceId, DeviceNodes.Stack)
                .Any(driver => driver.EndsWith(@"\WUDFRd", StringComparison.OrdinalIgnoreCase))) { return false; }
        string service = DeviceNodes.ReadString(device.InstanceId, DeviceNodes.Service);
        return !service.Equals("WUDFRd", StringComparison.OrdinalIgnoreCase)
            && (device.OriginalService.Length == 0
                || service.Equals(device.OriginalService, StringComparison.OrdinalIgnoreCase));
    }

    public bool IsPresent(string instanceId) => DeviceNodes.IsPresent(instanceId);

    public string ReadInf(string instanceId) => DeviceNodes.ReadString(instanceId, DeviceNodes.DriverInf);

    public string Describe(string instanceId) =>
        $"{DeviceNodes.ReadStatus(instanceId)}, driver {DeviceNodes.ReadString(instanceId, DeviceNodes.DriverInf)}, "
        + $"service {DeviceNodes.ReadString(instanceId, DeviceNodes.Service)}, "
        + $"stack {string.Join(' ', DeviceNodes.ReadStrings(instanceId, DeviceNodes.Stack))}";

    private const string DriverCallMark = @"SOFTWARE\OpenBladeGpuParkDriverCall";
    private const string RestoreMark = @"SOFTWARE\OpenBladeGpuParkRestore";

    public void BeginDriverCall() => Mark(DriverCallMark);
    public void EndDriverCall() => Unmark(DriverCallMark);
    public bool HasUnfinishedDriverCall() => IsMarked(DriverCallMark);

    public void BeginRestore() => Mark(RestoreMark);
    public void EndRestore() => Unmark(RestoreMark);
    public bool HasUnfinishedRestore() => IsMarked(RestoreMark);

    // Windows keeps a volatile key until its kernel really restarts, so also across a Fast Startup shutdown, and drops
    // it then. No clock is involved. Only administrators can write here.
    private static void Mark(string name)
    {
        using RegistryKey key = Registry.LocalMachine.CreateSubKey(name, writable: true, RegistryOptions.Volatile);
    }

    private static void Unmark(string name) => Registry.LocalMachine.DeleteSubKey(name, throwOnMissingSubKey: false);

    private static bool IsMarked(string name)
    {
        using RegistryKey? key = Registry.LocalMachine.OpenSubKey(name);
        return key is not null;
    }

    public void RegisterRestoreTask(GpuParkRestoreTrigger trigger)
    {
        GpuParkRestoreTask.Register(GpuParkRestoreTask.Name, GpuParkRestoreTask.BuildXml(
            locations.HelperExecutable, Program.RestoreFromTask, trigger, DateTimeOffset.Now));
        if (!GpuParkRestoreTask.Exists(GpuParkRestoreTask.Name))
        {
            throw new InvalidOperationException("The restore task could not be created.");
        }
    }

    public void DeleteRestoreTask() => GpuParkRestoreTask.Delete(GpuParkRestoreTask.Name);

    private static string InfPath(string inf) =>
        Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Windows), "INF", inf);

    private static GpuParkInstallResult RunPnpUtil(params string[] arguments)
    {
        var start = new ProcessStartInfo(Path.Combine(Environment.SystemDirectory, "pnputil.exe"))
        {
            UseShellExecute = false,
            CreateNoWindow = true,
            RedirectStandardOutput = true,
        };
        foreach (string argument in arguments) { start.ArgumentList.Add(argument); }
        using Process process = Process.Start(start) ?? throw new InvalidOperationException("PnPUtil did not start.");
        Task<string> output = process.StandardOutput.ReadToEndAsync();
        if (!process.WaitForExit(DriverChangeLimit)) { return GpuParkInstallResult.TimedOut; }
        if (process.ExitCode is 3010 or 1641) { return GpuParkInstallResult.RestartNeeded; }
        if (process.ExitCode == 0) { return GpuParkInstallResult.Done; }
        Trace.TraceWarning("PnPUtil {0} returned {1}: {2}", arguments[0], process.ExitCode,
            output.GetAwaiter().GetResult().Trim());
        return GpuParkInstallResult.Failed;
    }

    /// <summary>0 when Windows trusts the catalog's signature.</summary>
    internal static int VerifyCatalog(string path)
    {
        nint pathPointer = Marshal.StringToHGlobalUni(path);
        nint filePointer = Marshal.AllocHGlobal(Marshal.SizeOf<TrustFile>());
        try
        {
            Marshal.StructureToPtr(new TrustFile { Size = Marshal.SizeOf<TrustFile>(), Path = pathPointer }, filePointer, false);
            var data = new TrustData
            {
                Size = Marshal.SizeOf<TrustData>(),
                UserInterface = 2, // none
                UnionChoice = 1, // file
                File = filePointer,
                ProviderFlags = 0x1000, // cache only: a certificate made on this PC has nothing to look up
            };
            var action = new Guid("00AAC56B-CD44-11d0-8CC2-00C04FC295EE");
            return WinVerifyTrust(-1, ref action, ref data);
        }
        finally
        {
            Marshal.FreeHGlobal(filePointer);
            Marshal.FreeHGlobal(pathPointer);
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct TrustFile { internal int Size; internal nint Path; internal nint Handle; internal nint KnownSubject; }

    [StructLayout(LayoutKind.Sequential)]
    private struct TrustData
    {
        internal int Size;
        internal nint PolicyCallback;
        internal nint SipClient;
        internal uint UserInterface;
        internal uint RevocationChecks;
        internal uint UnionChoice;
        internal nint File;
        internal uint StateAction;
        internal nint StateData;
        internal nint UrlReference;
        internal uint ProviderFlags;
        internal uint UiContext;
        internal nint SignatureSettings;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct BatteryState
    {
        internal byte AcOnLine;
        internal byte BatteryPresent;
        internal byte Charging;
        internal byte Discharging;
        internal byte Spare1, Spare2, Spare3, Tag;
        internal uint MaxCapacity;
        internal uint RemainingCapacity;
        internal int Rate;
        internal uint EstimatedTime;
        internal uint DefaultAlert1;
        internal uint DefaultAlert2;
    }

    [DllImport("kernel32.dll")]
    private static extern uint SetThreadExecutionState(uint flags);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern SafeFileHandle CreateFileW(string path, uint access, FileShare share, nint security,
        uint disposition, uint flags, nint template);
    [DllImport("powrprof.dll")]
    private static extern int CallNtPowerInformation(int level, nint input, int inputSize, out BatteryState output, int outputSize);
    [DllImport("wintrust.dll")]
    private static extern int WinVerifyTrust(nint window, ref Guid action, ref TrustData data);
}
