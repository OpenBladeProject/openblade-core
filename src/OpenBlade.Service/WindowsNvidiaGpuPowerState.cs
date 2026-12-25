using System.Buffers.Binary;
using System.Runtime.InteropServices;
using System.Text;

namespace OpenBlade.Service;

internal enum FanStopGpuPowerState { Unknown, PoweredOn, PoweredDown }

// Unlike workload counters, this is Windows' latest reported device D-state.
// The read-only CM_POWER_DATA property does not open NVML or the GPU device.
// https://learn.microsoft.com/windows-hardware/drivers/ddi/wdm/ns-wdm-cm_power_data_s
internal static class WindowsNvidiaGpuPowerState
{
    private static readonly Guid DisplayClass = new("4d36e968-e325-11ce-bfc1-08002be10318");

    internal static FanStopGpuPowerState Read() =>
        ReadSingleAdapterProperty(0x1E /* power data */, out uint type) is { } data
            ? ClassifyPowerData(data, type) : FanStopGpuPowerState.Unknown;

    /// <summary>The class-relative driver key of the one present NVIDIA display adapter, or null.</summary>
    internal static string? ReadDriverKey() =>
        ReadSingleAdapterProperty(0x09 /* driver */, out uint type) is { } data && type == 1 /* REG_SZ */
            ? Encoding.Unicode.GetString(data).TrimEnd('\0') : null;

    /// <summary>Null unless exactly one NVIDIA display adapter is present and reports the property.</summary>
    private static byte[]? ReadSingleAdapterProperty(uint property, out uint type)
    {
        type = 0;
        Guid deviceClass = DisplayClass;
        nint set = SetupDiGetClassDevs(ref deviceClass, null, 0, 2 /* present */);
        if (set == -1) { return null; }
        try
        {
            byte[]? result = null;
            for (uint index = 0; ; index++)
            {
                var info = new DeviceInfo { Size = Marshal.SizeOf<DeviceInfo>() };
                if (!SetupDiEnumDeviceInfo(set, index, ref info))
                { return Marshal.GetLastPInvokeError() == 259 ? result : null; }
                var instance = new StringBuilder(512);
                if (!SetupDiGetDeviceInstanceId(set, ref info, instance, instance.Capacity, out _))
                { return null; }
                if (!instance.ToString().StartsWith(@"PCI\VEN_10DE&", StringComparison.OrdinalIgnoreCase)) { continue; }
                if (result is not null) { return null; }
                byte[] buffer = new byte[512];
                if (!SetupDiGetDeviceRegistryProperty(set, ref info, property, out type,
                        buffer, (uint)buffer.Length, out uint size) || size > buffer.Length)
                { return null; }
                result = buffer[..(int)size];
            }
        }
        finally { _ = SetupDiDestroyDeviceInfoList(set); }
    }

    internal static FanStopGpuPowerState Classify(uint deviceState) => deviceState switch
    {
        1 => FanStopGpuPowerState.PoweredOn, // PowerDeviceD0
        4 => FanStopGpuPowerState.PoweredDown, // PowerDeviceD3 (no D3cold claim)
        _ => FanStopGpuPowerState.Unknown,
    };

    internal static FanStopGpuPowerState ClassifyPowerData(ReadOnlySpan<byte> data, uint type) =>
        type == 3 && data.Length == 56 && BinaryPrimitives.ReadUInt32LittleEndian(data) == data.Length
            ? Classify(BinaryPrimitives.ReadUInt32LittleEndian(data[4..])) : FanStopGpuPowerState.Unknown;

    [StructLayout(LayoutKind.Sequential)]
    private struct DeviceInfo { internal int Size; internal Guid ClassGuid; internal uint DevInst; internal nuint Reserved; }

    [DllImport("setupapi.dll", EntryPoint = "SetupDiGetClassDevsW", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern nint SetupDiGetClassDevs(ref Guid deviceClass, string? enumerator, nint parent, uint flags);
    [DllImport("setupapi.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiEnumDeviceInfo(nint set, uint index, ref DeviceInfo info);
    [DllImport("setupapi.dll", EntryPoint = "SetupDiGetDeviceInstanceIdW", CharSet = CharSet.Unicode, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiGetDeviceInstanceId(nint set, ref DeviceInfo info, StringBuilder value, int capacity, out int required);
    [DllImport("setupapi.dll", EntryPoint = "SetupDiGetDeviceRegistryPropertyW", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiGetDeviceRegistryProperty(nint set, ref DeviceInfo info, uint property,
        out uint type, [Out] byte[] buffer, uint length, out uint required);
    [DllImport("setupapi.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool SetupDiDestroyDeviceInfoList(nint set);
}
