using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service;

internal interface IGpuClockOffsetController
{
    GpuClockOffsetCapabilities? Query();

    GpuClockOffsetCapabilities Set(GpuClockOffsetSettings settings);

    // Whether this controller admits the one installed NVIDIA GPU by name: false
    // only after NVML reported exactly one NVIDIA GPU whose name it rejects, true
    // after it accepted that name, and null while neither is known. Reads only
    // the GPU identity, at most once on its own; Query and Set refresh the
    // result whenever they read the name. It never reads or writes offsets.
    bool? ReadInstalledGpuAdmission();
}

internal sealed class UnavailableGpuClockOffsetController : IGpuClockOffsetController
{
    internal static UnavailableGpuClockOffsetController Instance { get; } = new();

    public GpuClockOffsetCapabilities? Query() => null;

    public bool? ReadInstalledGpuAdmission() => null;

    public GpuClockOffsetCapabilities Set(GpuClockOffsetSettings settings) => throw new BladeWriteException(
        WriteSubmissionState.KnownNotApplied,
        "GPU clock tuning is unavailable.");
}

internal sealed partial class NvidiaGpuClockOffsetController : IGpuClockOffsetController
{
    private const int Success = 0;
    private const uint ClockOffsetStructVersion = (1u << 24) | 24u;
    private const int PerformanceStateZero = 0;
    private const int NvmlMemoryOffsetMultiplier = 2;
    private const string DefaultAdmittedDeviceName = "NVIDIA GeForce RTX 5090 Laptop GPU";

    private const int AdmissionUnknown = 0;
    private const int AdmissionAccepted = 1;
    private const int AdmissionRejected = 2;

    private readonly INvidiaNvmlClockOffsetApi api;
    private readonly bool admitNvidiaLaptopGpuForm;
    private int installedGpuAdmission = AdmissionUnknown;
    private int installedGpuAdmissionProbed;

    internal NvidiaGpuClockOffsetController()
        : this(NvidiaNvmlClockOffsetApi.Instance)
    {
    }

    internal NvidiaGpuClockOffsetController(INvidiaNvmlClockOffsetApi api)
        : this(api, admitNvidiaLaptopGpuForm: false)
    {
    }

    // One shared predicate: the exact validated name OR, for models whose factory
    // selects it, the NVIDIA laptop dGPU form "NVIDIA GeForce RTX <name> Laptop GPU".
    // The form is an OpenBlade guard (one NVIDIA laptop dGPU on the exactly admitted
    // laptop), not a vendor list; Synapse applies the envelope per product with no
    // GPU-name check. The single-GPU requirement and per-query/per-write recheck apply.
    internal NvidiaGpuClockOffsetController(
        INvidiaNvmlClockOffsetApi api,
        bool admitNvidiaLaptopGpuForm)
    {
        this.api = api ?? throw new ArgumentNullException(nameof(api));
        this.admitNvidiaLaptopGpuForm = admitNvidiaLaptopGpuForm;
    }

    internal static bool IsAdmittedDeviceName(string name, bool admitNvidiaLaptopGpuForm) =>
        string.Equals(name, DefaultAdmittedDeviceName, StringComparison.Ordinal)
        || admitNvidiaLaptopGpuForm && LaptopGpuName().IsMatch(name);

    [GeneratedRegex(
        @"^NVIDIA GeForce RTX [A-Za-z0-9]+( [A-Za-z0-9]+)* Laptop GPU\z",
        RegexOptions.CultureInvariant)]
    private static partial Regex LaptopGpuName();

    public GpuClockOffsetCapabilities? Query()
    {
        bool initialized = false;
        try
        {
            EnsureSuccess(api.Initialize(), "initialize NVIDIA NVML");
            initialized = true;
            nint device = OpenAdmittedDevice();
            return QueryCapabilities(device);
        }
        catch (Exception exception) when (IsAvailabilityFailure(exception))
        {
            DiagnosticTrace.TraceException(nameof(NvidiaGpuClockOffsetController), nameof(Query), exception);
            return null;
        }
        finally
        {
            if (initialized)
            {
                _ = api.Shutdown();
            }
        }
    }

    public bool? ReadInstalledGpuAdmission()
    {
        // One identity probe per controller: the GPU name is fixed hardware, and
        // a repeated NVML session on every capability read could wake an idle dGPU.
        if (InstalledGpuAdmission is null
            && Interlocked.Exchange(ref installedGpuAdmissionProbed, 1) == 0)
        {
            bool initialized = false;
            try
            {
                EnsureSuccess(api.Initialize(), "initialize NVIDIA NVML");
                initialized = true;
                _ = ReadAdmittedDeviceName(OpenAdmittedDevice());
            }
            catch (Exception exception) when (IsAvailabilityFailure(exception))
            {
                DiagnosticTrace.TraceException(
                    nameof(NvidiaGpuClockOffsetController),
                    nameof(ReadInstalledGpuAdmission),
                    exception);
            }
            finally
            {
                if (initialized)
                {
                    _ = api.Shutdown();
                }
            }
        }

        return InstalledGpuAdmission;
    }

    private bool? InstalledGpuAdmission => Volatile.Read(ref installedGpuAdmission) switch
    {
        AdmissionAccepted => true,
        AdmissionRejected => false,
        _ => null,
    };

    public GpuClockOffsetCapabilities Set(GpuClockOffsetSettings settings)
    {
        ArgumentNullException.ThrowIfNull(settings);
        if (!GpuClockOffsetSettings.IsWellFormed(settings))
        {
            throw new BladeWriteException(
                WriteSubmissionState.KnownNotApplied,
                "GPU clock offsets are invalid.");
        }

        bool initialized = false;
        bool coreMayHaveChanged = false;
        bool memoryMayHaveChanged = false;
        nint device = nint.Zero;
        GpuClockOffsetCapabilities? prior = null;
        try
        {
            EnsureSuccess(api.Initialize(), "initialize NVIDIA NVML");
            initialized = true;
            device = OpenAdmittedDevice();
            prior = QueryCapabilities(device);
            if (!prior.Supports(settings))
            {
                throw new BladeWriteException(
                    WriteSubmissionState.KnownNotApplied,
                    "GPU clock offsets are outside the ranges reported by the NVIDIA driver.");
            }

            NvmlClockOffset core = CreateWrite(
                NvmlClockType.Graphics,
                settings.CoreMegahertz);
            coreMayHaveChanged = true;
            EnsureSuccess(api.SetClockOffsets(device, ref core), "set the GPU core clock offset");

            NvmlClockOffset memory = CreateWrite(
                NvmlClockType.Memory,
                settings.MemoryMegahertz);
            memoryMayHaveChanged = true;
            EnsureSuccess(
                api.SetClockOffsets(device, ref memory),
                "set the GPU memory clock offset");

            GpuClockOffsetCapabilities confirmed = QueryCapabilities(device);
            if (confirmed.Current != settings)
            {
                throw new NvmlClockOffsetException(
                    status: -1,
                    "NVIDIA confirmed "
                    + $"Core={confirmed.Current.CoreMegahertz};"
                    + $"Memory={confirmed.Current.MemoryMegahertz} instead of "
                    + $"Core={settings.CoreMegahertz};"
                    + $"Memory={settings.MemoryMegahertz}.");
            }

            return confirmed;
        }
        catch (BladeWriteException)
        {
            throw;
        }
        catch (Exception exception) when (IsOperationalFailure(exception))
        {
            bool restored = prior is not null
                && TryRestore(
                    device,
                    prior.Current,
                    coreMayHaveChanged,
                    memoryMayHaveChanged);
            throw new BladeWriteException(
                restored || (!coreMayHaveChanged && !memoryMayHaveChanged)
                    ? WriteSubmissionState.KnownNotApplied
                    : WriteSubmissionState.Indeterminate,
                restored
                    ? $"GPU clock tuning failed and the previous offsets were restored. {exception.Message}"
                    : $"GPU clock tuning failed. {exception.Message}",
                exception);
        }
        finally
        {
            if (initialized)
            {
                _ = api.Shutdown();
            }
        }
    }

    private nint OpenAdmittedDevice()
    {
        EnsureSuccess(api.GetDeviceCount(out uint count), "enumerate NVIDIA GPUs");
        if (count != 1)
        {
            throw new NvmlClockOffsetException(
                status: -1,
                "GPU clock tuning requires exactly one NVIDIA GPU.");
        }

        EnsureSuccess(api.GetDeviceHandleByIndex(0, out nint device), "open NVIDIA GPU 0");
        return device;
    }

    private GpuClockOffsetCapabilities QueryCapabilities(nint device)
    {
        string name = ReadAdmittedDeviceName(device);
        var capabilities = new GpuClockOffsetCapabilities(
            name,
            QueryRange(device, NvmlClockType.Graphics, "GPU core clock offset"),
            QueryRange(device, NvmlClockType.Memory, "GPU memory clock offset"));
        if (!capabilities.IsWellFormed)
        {
            throw new NvmlClockOffsetException(
                status: -1,
                "NVIDIA returned invalid GPU clock-offset capabilities.");
        }

        return capabilities;
    }

    private string ReadAdmittedDeviceName(nint device)
    {
        var name = new StringBuilder(128);
        EnsureSuccess(
            api.GetDeviceName(device, name, checked((uint)name.Capacity)),
            "read the NVIDIA GPU name");
        // The validated Blade SKUs use the default exact name; the source-reviewed
        // RZ09-0529 and RZ09-0530 admit the NVIDIA laptop dGPU form.
        // Recheck the current target for every query and write; a previous
        // successful query does not authorize another GPU selected later.
        bool admitted = IsAdmittedDeviceName(name.ToString(), admitNvidiaLaptopGpuForm);
        Volatile.Write(
            ref installedGpuAdmission,
            admitted ? AdmissionAccepted : AdmissionRejected);
        if (!admitted)
        {
            throw new NvmlClockOffsetException(
                status: -1,
                "GPU clock tuning is unavailable for this NVIDIA GPU.");
        }

        return name.ToString();
    }

    private GpuClockOffsetRange QueryRange(
        nint device,
        NvmlClockType type,
        string label)
    {
        NvmlClockOffset info = CreateWrite(type, currentMegahertz: 0);
        EnsureSuccess(api.GetClockOffsets(device, ref info), $"read the {label}");
        int divisor = type == NvmlClockType.Memory
            ? NvmlMemoryOffsetMultiplier
            : 1;
        if (info.MinimumMegahertz % divisor != 0
            || info.MaximumMegahertz % divisor != 0
            || info.CurrentMegahertz % divisor != 0)
        {
            throw new NvmlClockOffsetException(
                status: -1,
                $"NVIDIA returned an unrepresentable {label} value.");
        }

        var range = new GpuClockOffsetRange(
            info.MinimumMegahertz / divisor,
            info.MaximumMegahertz / divisor,
            info.CurrentMegahertz / divisor);
        if (!range.IsWellFormed)
        {
            throw new NvmlClockOffsetException(
                status: -1,
                $"NVIDIA returned an invalid {label} range.");
        }

        return range;
    }

    private bool TryRestore(
        nint device,
        GpuClockOffsetSettings prior,
        bool restoreCore,
        bool restoreMemory)
    {
        // Each restore write is attempted even if the other fails. The result is the
        // fresh readback, not the write status: a refused write that left the driver
        // at the prior offsets is known not to have applied.
        try
        {
            if (restoreCore)
            {
                NvmlClockOffset core = CreateWrite(
                    NvmlClockType.Graphics,
                    prior.CoreMegahertz);
                EnsureSuccess(
                    api.SetClockOffsets(device, ref core),
                    "restore the GPU core clock offset");
            }
        }
        catch
        {
            // The readback below decides the outcome.
        }

        try
        {
            if (restoreMemory)
            {
                NvmlClockOffset memory = CreateWrite(
                    NvmlClockType.Memory,
                    prior.MemoryMegahertz);
                EnsureSuccess(
                    api.SetClockOffsets(device, ref memory),
                    "restore the GPU memory clock offset");
            }
        }
        catch
        {
            // The readback below decides the outcome.
        }

        try
        {
            GpuClockOffsetCapabilities restored = QueryCapabilities(device);
            return restored.Current == prior;
        }
        catch
        {
            return false;
        }
    }

    private static NvmlClockOffset CreateWrite(
        NvmlClockType type,
        int currentMegahertz) => new()
        {
            Version = ClockOffsetStructVersion,
            Type = type,
            PerformanceState = PerformanceStateZero,
            // NVML exposes GDDR memory offsets at twice the editable P-state
            // delta reported by NVAPI and displayed by tuning applications.
            CurrentMegahertz = type == NvmlClockType.Memory
                ? checked(currentMegahertz * NvmlMemoryOffsetMultiplier)
                : currentMegahertz,
        };

    private static void EnsureSuccess(int status, string action)
    {
        if (status != Success)
        {
            throw new NvmlClockOffsetException(
                status,
                $"Unable to {action}; NVIDIA NVML returned status {status}.");
        }
    }

    private static bool IsAvailabilityFailure(Exception exception) =>
        exception is DllNotFoundException
            or EntryPointNotFoundException
            or BadImageFormatException
            or NvmlClockOffsetException;

    private static bool IsOperationalFailure(Exception exception) =>
        IsAvailabilityFailure(exception);
}

internal sealed class NvmlClockOffsetException(int status, string message)
    : Exception(message)
{
    internal int Status { get; } = status;
}

internal enum NvmlClockType
{
    Graphics = 0,
    Memory = 2,
}

[StructLayout(LayoutKind.Sequential)]
internal struct NvmlClockOffset
{
    public uint Version;
    public NvmlClockType Type;
    public int PerformanceState;
    public int CurrentMegahertz;
    public int MinimumMegahertz;
    public int MaximumMegahertz;
}

internal interface INvidiaNvmlClockOffsetApi
{
    int Initialize();

    int Shutdown();

    int GetDeviceCount(out uint count);

    int GetDeviceHandleByIndex(uint index, out nint device);

    int GetDeviceName(nint device, StringBuilder name, uint length);

    int GetClockOffsets(nint device, ref NvmlClockOffset info);

    int SetClockOffsets(nint device, ref NvmlClockOffset info);
}

internal sealed class NvidiaNvmlClockOffsetApi : INvidiaNvmlClockOffsetApi
{
    internal static NvidiaNvmlClockOffsetApi Instance { get; } = new();

    public int Initialize() => NvmlInit();

    public int Shutdown() => NvmlShutdown();

    public int GetDeviceCount(out uint count) => NvmlDeviceGetCount(out count);

    public int GetDeviceHandleByIndex(uint index, out nint device) =>
        NvmlDeviceGetHandleByIndex(index, out device);

    public int GetDeviceName(nint device, StringBuilder name, uint length) =>
        NvmlDeviceGetName(device, name, length);

    public int GetClockOffsets(nint device, ref NvmlClockOffset info) =>
        NvmlDeviceGetClockOffsets(device, ref info);

    public int SetClockOffsets(nint device, ref NvmlClockOffset info) =>
        NvmlDeviceSetClockOffsets(device, ref info);

    [DllImport("nvml.dll", EntryPoint = "nvmlInit_v2", CallingConvention = CallingConvention.Cdecl)]
    private static extern int NvmlInit();

    [DllImport("nvml.dll", EntryPoint = "nvmlShutdown", CallingConvention = CallingConvention.Cdecl)]
    private static extern int NvmlShutdown();

    [DllImport(
        "nvml.dll",
        EntryPoint = "nvmlDeviceGetCount_v2",
        CallingConvention = CallingConvention.Cdecl)]
    private static extern int NvmlDeviceGetCount(out uint count);

    [DllImport(
        "nvml.dll",
        EntryPoint = "nvmlDeviceGetHandleByIndex_v2",
        CallingConvention = CallingConvention.Cdecl)]
    private static extern int NvmlDeviceGetHandleByIndex(uint index, out nint device);

    [DllImport(
        "nvml.dll",
        EntryPoint = "nvmlDeviceGetName",
        CallingConvention = CallingConvention.Cdecl,
        CharSet = CharSet.Ansi)]
    private static extern int NvmlDeviceGetName(nint device, StringBuilder name, uint length);

    [DllImport(
        "nvml.dll",
        EntryPoint = "nvmlDeviceGetClockOffsets",
        CallingConvention = CallingConvention.Cdecl)]
    private static extern int NvmlDeviceGetClockOffsets(
        nint device,
        ref NvmlClockOffset info);

    [DllImport(
        "nvml.dll",
        EntryPoint = "nvmlDeviceSetClockOffsets",
        CallingConvention = CallingConvention.Cdecl)]
    private static extern int NvmlDeviceSetClockOffsets(
        nint device,
        ref NvmlClockOffset info);
}
