using System.Runtime.InteropServices;
using Microsoft.Win32;
using Microsoft.Win32.SafeHandles;
using OpenBlade.Contracts;
using OpenBlade.Platform;

namespace OpenBlade.Service;

internal sealed class WindowsDiscreteGpuBlockPlatform(IPowerStateProvider powerState) : IDiscreteGpuBlockPlatform
{
    private const string DisplayClassKey = @"SYSTEM\CurrentControlSet\Control\Class";
    // Direct3D, Vulkan, OpenGL and OpenCL. Registry value names ignore case.
    private static readonly string[] DriverValues =
        ["UserModeDriverName", "VulkanDriverName", "OpenGLDriverName", "OpenCLDriverName"];
    private readonly RunningAppFinder apps = new();
    private readonly GpuParkStore park = new(GpuParkStore.DefaultDirectory);
    // Neither changes while Windows runs.
    private readonly Lazy<(bool Supported, string BiosVersion)> laptop = new(() =>
        (GpuParkModels.IsThisLaptopSupported(), GpuParkModels.ReadBiosVersion()));

    public IReadOnlyList<string> FindDriverFiles()
    {
        if (WindowsNvidiaGpuPowerState.ReadDriverKey() is not { Length: > 0 } driver) { return []; }
        using RegistryKey? key = Registry.LocalMachine.OpenSubKey($@"{DisplayClassKey}\{driver}");
        if (key is null) { return []; }
        IEnumerable<string> registered = DriverValues
            .SelectMany(name => (string[])[name, name + "Wow"])
            .SelectMany(name => key.GetValue(name) switch
            {
                string[] many => many,
                string one => (string[])[one],
                _ => [],
            });
        string system = Environment.GetFolderPath(Environment.SpecialFolder.System);
        string system32Bit = Environment.GetFolderPath(Environment.SpecialFolder.SystemX86);
        return SelectDriverFiles(registered, system, system32Bit, File.Exists);
    }

    /// <summary>Only files inside the Windows system folders are ever held, whatever is registered.</summary>
    internal static IReadOnlyList<string> SelectDriverFiles(IEnumerable<string> registered,
        string system, string system32Bit, Func<string, bool> exists)
    {
        string[] files = registered
            .Where(path => !string.IsNullOrWhiteSpace(path) && Path.IsPathFullyQualified(path))
            .Select(Path.GetFullPath)
            .Where(path => IsInside(path, system) || IsInside(path, system32Bit))
            .Where(exists)
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToArray();
        // CUDA is not in the adapter's registration.
        return files.Length == 0 ? [] : files
            .Concat(new[] { Path.Combine(system, "nvcuda.dll"), Path.Combine(system32Bit, "nvcuda.dll") }
                .Where(exists))
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToArray();
    }

    private static bool IsInside(string path, string folder) =>
        path.StartsWith(folder.TrimEnd('\\') + '\\', StringComparison.OrdinalIgnoreCase);

    public FanStopGpuPowerState ReadGpuPower() => WindowsNvidiaGpuPowerState.Read();

    public DiscreteGpuParkState ReadPark() =>
        ClassifyPark(park.Read(), laptop.Value.Supported, laptop.Value.BiosVersion);

    /// <summary>The helper checks everything again, the GPU included, before it changes anything.</summary>
    internal static DiscreteGpuParkState ClassifyPark(GpuParkRecords records, bool supported, string biosVersion) =>
        records.JournalUnreadable ? DiscreteGpuParkState.RecoveryRequired
        : records.Journal?.Phase switch
        {
            GpuParkPhase.Parked => DiscreteGpuParkState.Parked,
            GpuParkPhase.RestartRequired => DiscreteGpuParkState.RestartRequired,
            GpuParkPhase.RecoveryRequired => DiscreteGpuParkState.RecoveryRequired,
            not null => DiscreteGpuParkState.Changing,
            null when !supported => DiscreteGpuParkState.Unsupported,
            null => biosVersion.Length > 0
                && string.Equals(records.Trial?.BiosVersion, biosVersion, StringComparison.Ordinal)
                    ? DiscreteGpuParkState.Ready : DiscreteGpuParkState.TrialRequired,
        };

    public bool IsOnBattery() => powerState.CapturePowerSource() == PowerSource.Battery;

    public string? FindRunningApp(IReadOnlyList<string> executablePaths) => apps.Find(executablePaths);

    public IDisposable? TryHold(string path) => TryHoldFile(path);

    /// <summary>
    /// Opens the file so that others cannot read or run it, while installers may still rename or
    /// delete it. Windows enforces this only for a caller with write permission on the file, which
    /// the service has on driver files. A second open proves it, so a hold that denies nothing is
    /// never reported as a block.
    /// </summary>
    internal static IDisposable? TryHoldFile(string path)
    {
        SafeFileHandle? hold = null;
        bool denied = false;
        try
        {
            hold = File.OpenHandle(path, FileMode.Open, FileAccess.Read, FileShare.Delete);
            denied = IsDeniedToOthers(path);
            if (denied) { return hold; }
        }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException)
        {
            // In use right now, or replaced by a driver update. The next step decides again.
        }
        finally
        {
            if (!denied) { hold?.Dispose(); }
        }
        return null;
    }

    private static bool IsDeniedToOthers(string path)
    {
        const int sharingViolation = unchecked((int)0x80070020);
        try
        {
            using SafeFileHandle probe = File.OpenHandle(path, FileMode.Open, FileAccess.Read,
                FileShare.ReadWrite | FileShare.Delete);
            return false;
        }
        catch (IOException exception)
        {
            return exception.HResult == sharingViolation;
        }
    }

    public IDisposable? WatchDisplayConnections(Action connected) => new DisplayConnectionWatch(connected);

    /// <summary>Process paths are read once per process; the list itself is cheap enough for 10 reads a second.</summary>
    private sealed class RunningAppFinder
    {
        // Windows reuses process IDs. Reading every path again now and then bounds a stale entry.
        private static readonly TimeSpan CacheLifetime = TimeSpan.FromSeconds(5);
        private Dictionary<uint, string?> paths = [];
        private uint[] ids = new uint[1024];
        private long cachedAt;

        internal string? Find(IReadOnlyList<string> executablePaths)
        {
            uint size;
            while (true)
            {
                if (!EnumProcesses(ids, (uint)(ids.Length * sizeof(uint)), out size))
                {
                    throw new System.ComponentModel.Win32Exception(Marshal.GetLastPInvokeError());
                }
                if (size < ids.Length * sizeof(uint)) { break; }
                ids = new uint[ids.Length * 2];
            }
            if (paths.Count > 0 && TimeProvider.System.GetElapsedTime(cachedAt) > CacheLifetime) { paths = []; }
            if (paths.Count == 0) { cachedAt = TimeProvider.System.GetTimestamp(); }

            var current = new Dictionary<uint, string?>();
            string? found = null;
            foreach (uint id in ids.AsSpan(0, (int)(size / sizeof(uint))))
            {
                if (!paths.TryGetValue(id, out string? path)) { path = ReadPath(id); }
                current[id] = path;
                if (found is null && path is not null
                    && executablePaths.Contains(path, StringComparer.OrdinalIgnoreCase)) { found = path; }
            }
            paths = current;
            return found;
        }

        private static string? ReadPath(uint id)
        {
            using SafeProcessHandle process = OpenProcess(0x1000 /* query limited information */, false, id);
            if (process.IsInvalid) { return null; }
            char[] buffer = new char[1024];
            uint length = (uint)buffer.Length;
            if (QueryFullProcessImageName(process, 0, buffer, ref length)) { return new string(buffer, 0, (int)length); }
            if (Marshal.GetLastPInvokeError() != 122 /* insufficient buffer */) { return null; }
            buffer = new char[ApplicationProfileDefinition.MaximumExecutablePathLength + 1];
            length = (uint)buffer.Length;
            return QueryFullProcessImageName(process, 0, buffer, ref length) ? new string(buffer, 0, (int)length) : null;
        }

        [DllImport("kernel32.dll", EntryPoint = "K32EnumProcesses", SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool EnumProcesses([Out] uint[] ids, uint bytes, out uint needed);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern SafeProcessHandle OpenProcess(uint access,
            [MarshalAs(UnmanagedType.Bool)] bool inherit, uint processId);
        [DllImport("kernel32.dll", EntryPoint = "QueryFullProcessImageNameW", CharSet = CharSet.Unicode, SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool QueryFullProcessImageName(SafeProcessHandle process, uint flags,
            [Out] char[] path, ref uint length);
    }

    private sealed class DisplayConnectionWatch : IDisposable
    {
        private readonly NotifyCallback callback;
        private nint registration;

        internal DisplayConnectionWatch(Action connected)
        {
            // The field keeps the delegate alive for as long as Windows may call it.
            callback = (_, _, action, _, _) =>
            {
                if (action == 0 /* interface arrival */)
                {
                    try { connected(); }
                    catch (Exception exception) when (exception is not OutOfMemoryException)
                    {
                        // An exception must not cross into the native caller.
                        DiagnosticTrace.TraceException(nameof(WindowsDiscreteGpuBlockPlatform),
                            nameof(DisplayConnectionWatch), exception);
                    }
                }
                return 0;
            };
            var filter = new NotifyFilter
            {
                Size = (uint)Marshal.SizeOf<NotifyFilter>(),
                InterfaceClass = new Guid("e6f07b5f-ee97-4a90-b076-33f57bf4eaa7"), // monitors
            };
            uint result = RegisterNotification(ref filter, 0, callback, out registration);
            if (result != 0)
            {
                throw new InvalidOperationException(
                    $"CM_Register_Notification failed with CONFIGRET 0x{result:X8}.");
            }
        }

        // Unregistering waits for a callback that is still running.
        public void Dispose()
        {
            nint previous = Interlocked.Exchange(ref registration, 0);
            if (previous != 0) { _ = UnregisterNotification(previous); }
            GC.KeepAlive(callback);
        }

        [StructLayout(LayoutKind.Explicit, Size = 416)]
        private struct NotifyFilter
        {
            [FieldOffset(0)] internal uint Size;
            [FieldOffset(16)] internal Guid InterfaceClass;
        }

        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate uint NotifyCallback(nint notification, nint context, uint action, nint data, uint size);
        [DllImport("CfgMgr32.dll", EntryPoint = "CM_Register_Notification")]
        private static extern uint RegisterNotification(ref NotifyFilter filter, nint context,
            NotifyCallback callback, out nint registration);
        [DllImport("CfgMgr32.dll", EntryPoint = "CM_Unregister_Notification")]
        private static extern uint UnregisterNotification(nint registration);
    }
}
