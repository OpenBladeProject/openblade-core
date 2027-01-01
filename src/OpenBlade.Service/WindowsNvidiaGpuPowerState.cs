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
    private static readonly Guid SystemClass = new("4d36e97d-e325-11ce-bfc1-08002be10318");

    /// <summary>
    /// A parked GPU runs OpenBlade's own driver and is no display adapter any more. Windows still reports
    /// its D-state, so the fan curve and the cooling pad need not treat it as a GPU they cannot read.
    /// </summary>
    internal static FanStopGpuPowerState Read()
    {
        byte[]? data = ReadSingleAdapterProperty(0x1E /* power data */, out uint type, out bool absent);
        if (absent) { data = ReadSingleAdapterProperty(0x1E, out type, out _, parked: true); }
        return data is null ? FanStopGpuPowerState.Unknown : ClassifyPowerData(data, type);
    }

    /// <summary>The class-relative driver key of the one present NVIDIA display adapter, or null.</summary>
    internal static string? ReadDriverKey() =>
        ReadSingleAdapterProperty(0x09 /* driver */, out uint type, out _) is { } data && type == 1 /* REG_SZ */
            ? Encoding.Unicode.GetString(data).TrimEnd('\0') : null;

    /// <summary>Null unless exactly one NVIDIA display adapter is present and reports the property.</summary>
    /// <param name="absent">Windows listed every adapter and none is from NVIDIA.</param>
    /// <param name="parked">Look for a GPU on the user-mode driver host instead of a display adapter.</param>
    private static byte[]? ReadSingleAdapterProperty(uint property, out uint type, out bool absent, bool parked = false)
    {
        type = 0;
        absent = false;
        Guid deviceClass = parked ? SystemClass : DisplayClass;
        nint set = SetupDiGetClassDevs(ref deviceClass, null, 0, 2 /* present */);
        if (set == -1) { return null; }
        try
        {
            byte[]? result = null;
            for (uint index = 0; ; index++)
            {
                var info = new DeviceInfo { Size = Marshal.SizeOf<DeviceInfo>() };
                if (!SetupDiEnumDeviceInfo(set, index, ref info))
                {
                    if (Marshal.GetLastPInvokeError() != 259) { return null; }
                    absent = result is null;
                    return result;
                }
                var instance = new StringBuilder(512);
                if (!SetupDiGetDeviceInstanceId(set, ref info, instance, instance.Capacity, out _))
                { return null; }
                if (!instance.ToString().StartsWith(@"PCI\VEN_10DE&", StringComparison.OrdinalIgnoreCase)) { continue; }
                if (parked && !IsParkedGpu(ReadText(set, ref info, 0x01 /* hardware IDs */),
                        ReadText(set, ref info, 0x04 /* service */))) { continue; }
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

    /// <summary>PCI class 03 is a display controller. The card's audio function is not one.</summary>
    internal static bool IsParkedGpu(string hardwareIds, string service) =>
        service.TrimEnd('\0').Equals("WUDFRd", StringComparison.OrdinalIgnoreCase)
        && hardwareIds.Contains("&CC_03", StringComparison.OrdinalIgnoreCase);

    private static string ReadText(nint set, ref DeviceInfo info, uint property)
    {
        byte[] buffer = new byte[2048];
        return SetupDiGetDeviceRegistryProperty(set, ref info, property, out _, buffer, (uint)buffer.Length, out uint size)
            && size <= buffer.Length ? Encoding.Unicode.GetString(buffer, 0, (int)size) : string.Empty;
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
