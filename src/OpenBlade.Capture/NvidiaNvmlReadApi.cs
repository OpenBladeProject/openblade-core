using System.Runtime.InteropServices;
using System.Text;

namespace OpenBlade.Capture;

internal interface INvidiaNvmlReadApi
{
    int Initialize();

    int Shutdown();

    int GetDeviceCount(out uint count);

    int GetDeviceHandleByIndex(uint index, out nint device);

    int GetDeviceName(nint device, StringBuilder name, uint length);
}

/// <summary>NVML identity, utilization, and temperature reads. No setter is imported.</summary>
internal sealed class NvidiaNvmlReadApi : INvidiaNvmlReadApi
{
    private static readonly NvidiaNvmlReadApi Instance = new();

    private NvidiaNvmlReadApi()
    {
    }

    internal static string ReadDriverVersion()
    {
        if (NvmlInit() != 0)
        {
            return string.Empty;
        }
        try
        {
            // NVIDIA documents an 80-byte buffer, including its terminator:
            // https://docs.nvidia.com/deploy/nvml-api/api/group__nvmlSystemQueries.html
            var version = new StringBuilder(80);
            return NvmlSystemGetDriverVersion(version, 80) == 0 ? version.ToString() : string.Empty;
        }
        finally
        {
            _ = NvmlShutdown();
        }
    }

    internal static uint? ReadExactRz090528GpuUtilization()
    {
        if (NvmlInit() != 0)
        {
            return null;
        }

        try
        {
            if (NvmlDeviceGetCount(out uint count) != 0 || count != 1
                || NvmlDeviceGetHandleByIndex(0, out nint device) != 0)
            {
                return null;
            }

            var name = new StringBuilder(96);
            if (NvmlDeviceGetName(device, name, 96) != 0
                || name.ToString() != Rz090528StockLoadBaseline.ExpectedGpuName)
            {
                return null;
            }

            return NvmlDeviceGetUtilizationRates(device, out var value) == 0 && value.Gpu <= 100
                ? value.Gpu : null;
        }
        finally { _ = NvmlShutdown(); }
    }

    internal static StockGpuTelemetry ReadExactRz090528GpuTelemetry() => StockGpuTelemetryReader.Read(
        Instance,
        handle => { int status = NvmlDeviceGetUtilizationRates(handle, out var value); return (status, value.Gpu); },
        handle => { int status = NvmlDeviceGetTemperature(handle, 0, out uint value); return (status, value); });

    public int Initialize() => NvmlInit();

    public int Shutdown() => NvmlShutdown();

    public int GetDeviceCount(out uint count) => NvmlDeviceGetCount(out count);

    public int GetDeviceHandleByIndex(uint index, out nint device) =>
        NvmlDeviceGetHandleByIndex(index, out device);

    public int GetDeviceName(nint device, StringBuilder name, uint length) =>
        NvmlDeviceGetName(device, name, length);

    [StructLayout(LayoutKind.Sequential)]
    private struct NvmlUtilization
    {
        internal uint Gpu;
        internal uint Memory;
    }

    [DllImport("nvml.dll", EntryPoint = "nvmlInit_v2", CallingConvention = CallingConvention.Cdecl)]
    private static extern int NvmlInit();

    [DllImport("nvml.dll", EntryPoint = "nvmlShutdown", CallingConvention = CallingConvention.Cdecl)]
    private static extern int NvmlShutdown();

    [DllImport("nvml.dll", EntryPoint = "nvmlDeviceGetCount_v2", CallingConvention = CallingConvention.Cdecl)]
    private static extern int NvmlDeviceGetCount(out uint count);

    [DllImport("nvml.dll", EntryPoint = "nvmlDeviceGetHandleByIndex_v2", CallingConvention = CallingConvention.Cdecl)]
    private static extern int NvmlDeviceGetHandleByIndex(uint index, out nint device);

    [DllImport("nvml.dll", EntryPoint = "nvmlDeviceGetName",
        CallingConvention = CallingConvention.Cdecl, CharSet = CharSet.Ansi)]
    private static extern int NvmlDeviceGetName(nint device, StringBuilder name, uint length);

    [DllImport("nvml.dll", EntryPoint = "nvmlDeviceGetTemperature", CallingConvention = CallingConvention.Cdecl)]
    private static extern int NvmlDeviceGetTemperature(nint device, uint sensor, out uint temperature);

    [DllImport("nvml.dll", EntryPoint = "nvmlDeviceGetUtilizationRates", CallingConvention = CallingConvention.Cdecl)]
    private static extern int NvmlDeviceGetUtilizationRates(nint device, out NvmlUtilization utilization);

    [DllImport("nvml.dll", EntryPoint = "nvmlSystemGetDriverVersion",
        CallingConvention = CallingConvention.Cdecl, CharSet = CharSet.Ansi)]
    private static extern int NvmlSystemGetDriverVersion(StringBuilder version, uint length);
}
