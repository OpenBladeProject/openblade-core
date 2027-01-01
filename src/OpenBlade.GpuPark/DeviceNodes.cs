using System.Runtime.InteropServices;
using System.Text;

namespace OpenBlade.GpuPark;

/// <summary>Reads and changes Plug and Play devices. Property reads do not wake a sleeping device.</summary>
internal static class DeviceNodes
{
    internal readonly record struct Property(Guid Set, uint Id);

    private static readonly Guid DeviceSet = new("a45c254e-df1c-4efd-8020-67d146a850e0");
    private static readonly Guid ParkSet = new("d2f4a7c1-5b38-4e96-a10d-7c42e8196fb5"); // OpenBladeGpuPark.c

    internal static readonly Property HardwareIds = new(DeviceSet, 3);
    internal static readonly Property CompatibleIds = new(DeviceSet, 4);
    internal static readonly Property Service = new(DeviceSet, 6);
    internal static readonly Property PowerData = new(DeviceSet, 32);
    internal static readonly Property Parent = new(new Guid("4340a6c5-93fa-4706-972c-7b648008a5a7"), 8);
    internal static readonly Property DriverInf = new(new Guid("a8b865dd-2e3d-4094-ad97-e593a70c75d6"), 5);
    internal static readonly Property Stack = new(new Guid("540b947e-8b40-45bc-a8a2-6a0b894cbda2"), 14);
    internal static readonly Property ParkIdleStatus = new(ParkSet, 2);
    internal static readonly Property ParkCycleCount = new(ParkSet, 3);

    /// <summary>Present devices of an enumerator such as PCI, or of a setup class given as a GUID in braces.</summary>
    internal static IReadOnlyList<string> List(string filter)
    {
        uint flags = 0x100 | (filter.StartsWith('{') ? 0x200u : 1u);
        // A device may arrive between the two calls.
        for (int attempt = 0; attempt < 5; attempt++)
        {
            uint error = CM_Get_Device_ID_List_SizeW(out uint length, filter, flags);
            byte[] ids = new byte[length * 2];
            if (error == 0) { error = CM_Get_Device_ID_ListW(filter, ids, length, flags); }
            if (error == 0) { return Split(ids, ids.Length); }
            if (error != BufferSmall) { break; }
        }
        throw new InvalidOperationException("Windows did not list its devices.");
    }

    /// <summary>True when the device is present, started and has no problem.</summary>
    internal static bool IsWorking(string instanceId) =>
        CM_Locate_DevNodeW(out uint node, instanceId, 0) == 0
        && CM_Get_DevNode_Status(out uint status, out _, node, 0) == 0
        && (status & 0x408) == 0x008; // DN_STARTED without DN_HAS_PROBLEM

    internal static bool IsPresent(string instanceId) => CM_Locate_DevNodeW(out _, instanceId, 0) == 0;

    internal static string ReadStatus(string instanceId)
    {
        uint status = 0, problem = 0;
        uint error = CM_Locate_DevNodeW(out uint node, instanceId, 0);
        if (error == 0) { error = CM_Get_DevNode_Status(out status, out problem, node, 0); }
        return error == 0 ? $"{instanceId}: status 0x{status:X8}, problem {problem}" : $"{instanceId}: not found ({error})";
    }

    internal static string ReadString(string instanceId, Property property) =>
        Read(instanceId, property, out uint type) is { } data && type == 0x12
            ? Encoding.Unicode.GetString(data).TrimEnd('\0') : string.Empty;

    internal static IReadOnlyList<string> ReadStrings(string instanceId, Property property) =>
        Read(instanceId, property, out uint type) is { } data && type == 0x2012 ? Split(data, data.Length) : [];

    /// <summary>A number, a Win32 error or an NTSTATUS.</summary>
    internal static uint? ReadNumber(string instanceId, Property property) =>
        Read(instanceId, property, out uint type) is { Length: >= 4 } data && type is 0x07 or 0x17 or 0x18
            ? BitConverter.ToUInt32(data) : null;

    internal static int? ReadPowerState(string instanceId)
    {
        if (Read(instanceId, PowerData, out uint type) is not { Length: >= 8 } data || type != 0x1003) { return null; }
        int state = BitConverter.ToInt32(data, 4);
        return state is >= 1 and <= 4 ? state - 1 : null;
    }

    /// <summary>Installs the package on the device even if another driver matches better.</summary>
    internal static GpuParkInstallResult Install(string hardwareId, string inf, TimeSpan limit) =>
        RunBounded((out bool restart) => UpdateDriverForPlugAndPlayDevicesW(0, hardwareId, inf,
            1 | 4 /* INSTALLFLAG_FORCE, INSTALLFLAG_NONINTERACTIVE */, out restart) ? 0 : LastError(), limit);

    /// <summary>
    /// Gives a device back a driver whose package and files are still on this PC. These are the steps of Windows'
    /// own installer without the file copy: for NVIDIA's package that compares every file, takes about 25 seconds
    /// and copies nothing, because parking never touches those files.
    /// </summary>
    internal static GpuParkInstallResult Reinstall(string instanceId, string storedInf, TimeSpan limit) =>
        RunBounded((out bool restart) => ReinstallCore(instanceId, storedInf, out restart), limit);

    /// <summary>Where the driver store keeps the package of an installed INF, or an empty string.</summary>
    internal static string FindStoredPackage(string inf)
    {
        var path = new StringBuilder(1024);
        return SetupGetInfDriverStoreLocationW(inf, 0, null, path, path.Capacity, 0) ? path.ToString() : string.Empty;
    }

    private const uint BufferSmall = 0x1A;

    private delegate int DriverCall(out bool restart);

    /// <summary>
    /// The firmware may never answer a driver change. The call then stays on its own thread and is left alone.
    /// </summary>
    private static GpuParkInstallResult RunBounded(DriverCall call, TimeSpan limit)
    {
        int error = 0;
        bool restart = false;
        var thread = new Thread(() => error = call(out restart)) { IsBackground = true };
        thread.Start();
        if (!thread.Join(limit)) { return GpuParkInstallResult.TimedOut; }
        if (error != 0)
        {
            System.Diagnostics.Trace.TraceWarning("Windows returned 0x{0:X8} for a driver change.", error);
            return GpuParkInstallResult.Failed;
        }
        return restart ? GpuParkInstallResult.RestartNeeded : GpuParkInstallResult.Done;
    }

    private static int ReinstallCore(string instanceId, string storedInf, out bool restart)
    {
        restart = false;
        nint set = SetupDiCreateDeviceInfoList(0, 0);
        if (set == -1) { return LastError(); }
        try
        {
            var device = new DeviceInfo { Size = Marshal.SizeOf<DeviceInfo>() };
            var parameters = new InstallParameters { Size = Marshal.SizeOf<InstallParameters>() };
            if (!SetupDiOpenDeviceInfoW(set, instanceId, 0, 0, ref device)
                || !SetupDiGetDeviceInstallParamsW(set, ref device, ref parameters)) { return LastError(); }
            parameters.Flags |= 0x10000 | 0x800000 | 0x1000000; // DI_ENUMSINGLEINF, DI_QUIETINSTALL, DI_NOFILECOPY
            parameters.FlagsEx |= 0x800; // DI_FLAGSEX_ALLOWEXCLUDEDDRVS
            parameters.DriverPath = storedInf;
            if (!SetupDiSetDeviceInstallParamsW(set, ref device, ref parameters)
                || !SetupDiBuildDriverInfoList(set, ref device, 2 /* SPDIT_COMPATDRIVER */)
                || !SetupDiCallClassInstaller(0x17 /* DIF_SELECTBESTCOMPATDRV */, set, ref device)) { return LastError(); }
            // DIF_ALLOW_INSTALL, DIF_REGISTER_COINSTALLERS, DIF_INSTALLINTERFACES, DIF_INSTALLDEVICE
            foreach (uint step in (uint[])[0x18, 0x22, 0x20, 0x02])
            {
                if (SetupDiCallClassInstaller(step, set, ref device)) { continue; }
                int error = LastError();
                // ERROR_DI_DO_DEFAULT for the first step only means that nobody objects.
                if (step != 0x18 || error != unchecked((int)0xE000020E)) { return error; }
            }
            if (SetupDiGetDeviceInstallParamsW(set, ref device, ref parameters))
            {
                restart = (parameters.Flags & 0x180) != 0; // DI_NEEDRESTART, DI_NEEDREBOOT
            }
            return 0;
        }
        finally { _ = SetupDiDestroyDeviceInfoList(set); }
    }

    private static byte[]? Read(string instanceId, Property property, out uint type)
    {
        type = 0;
        // Also finds a device that is known but not present.
        if (CM_Locate_DevNodeW(out uint node, instanceId, 1) != 0) { return null; }
        var key = new PropertyKey { Set = property.Set, Id = property.Id };
        uint size = 512;
        while (true)
        {
            byte[] data = new byte[size];
            uint error = CM_Get_DevNode_PropertyW(node, ref key, out type, data, ref size, 0);
            if (error == 0) { return data[..(int)size]; }
            if (error != BufferSmall || size is 0 or > 64 * 1024) { return null; }
        }
    }

    private static string[] Split(byte[] data, int length) => Encoding.Unicode.GetString(data, 0, length)
        .Split('\0', StringSplitOptions.RemoveEmptyEntries);

    private static int LastError() => Marshal.GetLastPInvokeError() is var error && error != 0 ? error : 31;

    [StructLayout(LayoutKind.Sequential)]
    private struct PropertyKey { internal Guid Set; internal uint Id; }

    [StructLayout(LayoutKind.Sequential)]
    internal struct DeviceInfo { internal int Size; internal Guid Class; internal uint Node; internal nint Reserved; }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct InstallParameters
    {
        internal int Size;
        internal uint Flags;
        internal uint FlagsEx;
        internal nint Parent;
        internal nint MessageHandler;
        internal nint MessageContext;
        internal nint FileQueue;
        internal nint ClassReserved;
        internal uint Reserved;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] internal string DriverPath;
    }

    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    private static extern uint CM_Locate_DevNodeW(out uint node, string id, uint flags);
    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    private static extern uint CM_Get_DevNode_PropertyW(uint node, ref PropertyKey key, out uint type, [Out] byte[] data, ref uint size, uint flags);
    [DllImport("cfgmgr32.dll")]
    private static extern uint CM_Get_DevNode_Status(out uint status, out uint problem, uint node, uint flags);
    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    private static extern uint CM_Get_Device_ID_List_SizeW(out uint length, string filter, uint flags);
    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    private static extern uint CM_Get_Device_ID_ListW(string filter, [Out] byte[] ids, uint length, uint flags);

    [DllImport("newdev.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool UpdateDriverForPlugAndPlayDevicesW(nint window, string hardwareId, string inf, uint flags,
        [MarshalAs(UnmanagedType.Bool)] out bool restart);

    [DllImport("setupapi.dll", SetLastError = true)]
    private static extern nint SetupDiCreateDeviceInfoList(nint deviceClass, nint window);
    [DllImport("setupapi.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiDestroyDeviceInfoList(nint set);
    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiOpenDeviceInfoW(nint set, string id, nint window, uint flags, ref DeviceInfo device);
    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiGetDeviceInstallParamsW(nint set, ref DeviceInfo device, ref InstallParameters parameters);
    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiSetDeviceInstallParamsW(nint set, ref DeviceInfo device, ref InstallParameters parameters);
    [DllImport("setupapi.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiBuildDriverInfoList(nint set, ref DeviceInfo device, uint type);
    [DllImport("setupapi.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiCallClassInstaller(uint function, nint set, ref DeviceInfo device);
    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupGetInfDriverStoreLocationW(string inf, nint platform, string? locale,
        StringBuilder path, int size, nint required);
}
