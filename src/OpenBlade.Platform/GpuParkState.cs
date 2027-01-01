using System.Text.Json;
using System.Text.Json.Serialization;
using Microsoft.Win32;

namespace OpenBlade.Platform;

/// <summary>How far a change of the GPU's driver has come. Written before each step that it describes.</summary>
public enum GpuParkPhase
{
    /// <summary>Nothing was changed yet. The service lets go of the driver files when it sees this.</summary>
    Preparing,
    MeasuringNormal,
    Parking,
    MeasuringParked,
    Parked,
    Restoring,
    /// <summary>Windows needs a restart to finish. The startup task does the rest.</summary>
    RestartRequired,
    /// <summary>The original driver is not fully back. The startup task tries again.</summary>
    RecoveryRequired,
}

/// <summary>The exit code of OpenBlade.GpuPark.exe. Numbers are fixed: add new ones at the end.</summary>
public enum GpuParkOutcome
{
    Completed = 0,
    InvalidArguments = 2,
    /// <summary>The person closed the administrator prompt. Reported by the caller, never by the helper.</summary>
    Canceled = 3,
    Unavailable = 4,
    UnsupportedLaptop = 5,
    AlreadyRunning = 6,
    AlreadyParked = 7,
    /// <summary>There is not exactly one NVIDIA GPU that runs its normal, restorable driver.</summary>
    GpuNotReady = 8,
    SmartAppControlOn = 9,
    WindowsJustStarted = 10,
    PluggedIn = 11,
    BatteryLow = 12,
    DisplayConnected = 13,
    TrialRequired = 14,
    /// <summary>OpenBlade's service still kept the NVIDIA driver files to itself.</summary>
    DriverFilesInUse = 15,
    MeasurementInterrupted = 16,
    /// <summary>The trial worked technically, but parking saves nothing on this laptop.</summary>
    TrialNoSaving = 17,
    TrialUnclear = 18,
    /// <summary>Parking failed and the original driver is back.</summary>
    FailedAndRestored = 19,
    RestartRequired = 20,
    RecoveryRequired = 21,
}

/// <summary>One function of the NVIDIA card, with what is needed to give it its driver back.</summary>
/// <param name="OriginalD3ColdKeys">Where the setting for the deepest sleep was before parking, on or off.</param>
/// <param name="OriginalD3ColdOffKeys">Where it was off.</param>
public sealed record GpuParkDevice(
    string InstanceId,
    string HardwareId,
    bool IsGpu,
    string OriginalInf,
    string OriginalService,
    IReadOnlyList<string> OriginalD3ColdKeys,
    IReadOnlyList<string> OriginalD3ColdOffKeys);

/// <summary>The durable record of a change. It exists from before the first change until everything is back.</summary>
public sealed record GpuParkJournal(
    int SchemaVersion,
    GpuParkPhase Phase,
    DateTimeOffset UpdatedAt,
    IReadOnlyList<GpuParkDevice> Devices)
{
    public const int CurrentSchemaVersion = 1;
}

/// <summary>A trial that passed. It counts for this GPU with this BIOS version, as the firmware cuts the power.</summary>
public sealed record GpuParkTrial(
    int SchemaVersion,
    string HardwareId,
    string BiosVersion,
    double NormalWatts,
    double ParkedWatts,
    DateTimeOffset PassedAt)
{
    public const int CurrentSchemaVersion = 1;
}

/// <summary>What another program may conclude from the records, without changing anything.</summary>
public sealed record GpuParkRecords(GpuParkJournal? Journal, GpuParkTrial? Trial)
{
    /// <summary>A record exists but cannot be read. The GPU may or may not be parked.</summary>
    public bool JournalUnreadable { get; init; }

    /// <summary>The driver may be changing or parked, so nobody else may touch or hold it.</summary>
    public bool OwnsGpu => Journal is not null || JournalUnreadable;
}

/// <summary>The records in the machine data folder, which only administrators and the system can change.</summary>
public sealed class GpuParkStore(string directory)
{
    private const int MaximumBytes = 64 * 1024;
    private static readonly JsonSerializerOptions Options = new(JsonSerializerDefaults.Web)
    {
        RespectRequiredConstructorParameters = true,
        UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
        WriteIndented = true,
        Converters = { new JsonStringEnumConverter<GpuParkPhase>(allowIntegerValues: false) },
    };

    public static string DefaultDirectory => Path.Combine(
        Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData), "OpenBlade", "GpuPark");

    public string Directory { get; } = directory;

    private const string JournalName = "journal.json";
    private const string TrialName = "trial.json";

    /// <summary>Every file this store writes, the temporary ones included.</summary>
    public static IReadOnlyList<string> FileNames { get; } =
        [JournalName, TrialName, TemporaryName(JournalName), TemporaryName(TrialName)];

    private string JournalPath => Path.Combine(Directory, JournalName);

    private string TrialPath => Path.Combine(Directory, TrialName);

    private static string TemporaryName(string name) => $".{name}.tmp";

    public GpuParkRecords Read()
    {
        GpuParkJournal? journal = ReadFile<GpuParkJournal>(JournalPath, out bool journalUnreadable);
        if (journal is not null && !IsWellFormed(journal)) { (journal, journalUnreadable) = (null, true); }
        GpuParkTrial? trial = ReadFile<GpuParkTrial>(TrialPath, out _);
        if (trial is { SchemaVersion: not GpuParkTrial.CurrentSchemaVersion }) { trial = null; }
        return new GpuParkRecords(journal, trial) { JournalUnreadable = journalUnreadable };
    }

    public void SaveJournal(GpuParkPhase phase, IReadOnlyList<GpuParkDevice> devices, DateTimeOffset now) =>
        Write(JournalPath, new GpuParkJournal(GpuParkJournal.CurrentSchemaVersion, phase, now, devices));

    public void DeleteJournal() => File.Delete(JournalPath);

    public void SaveTrial(GpuParkTrial trial) => Write(TrialPath, trial);

    private static bool IsWellFormed(GpuParkJournal journal) =>
        journal is { SchemaVersion: GpuParkJournal.CurrentSchemaVersion, Devices.Count: <= 16 }
        && Enum.IsDefined(journal.Phase)
        && journal.Devices.All(device => device is
        {
            InstanceId.Length: > 0, HardwareId.Length: > 0, OriginalInf: not null,
            OriginalService: not null, OriginalD3ColdKeys: not null,
            OriginalD3ColdOffKeys: not null,
        });

    private static T? ReadFile<T>(string path, out bool unreadable) where T : class
    {
        unreadable = false;
        try
        {
            using var file = new FileStream(path, FileMode.Open, FileAccess.Read,
                FileShare.ReadWrite | FileShare.Delete);
            if (file.Length is <= 0 or > MaximumBytes) { throw new InvalidDataException("Invalid record size."); }
            return JsonSerializer.Deserialize<T>(file, Options)
                ?? throw new InvalidDataException("The record is empty.");
        }
        catch (Exception exception) when (exception is FileNotFoundException or DirectoryNotFoundException)
        {
            return null;
        }
        catch (Exception exception) when (exception is
            JsonException or InvalidDataException or IOException or UnauthorizedAccessException)
        {
            unreadable = true;
            return null;
        }
    }

    private void Write<T>(string path, T value)
    {
        // A crash leaves the previous record or the new one, never half of one.
        string temporary = Path.Combine(Directory, TemporaryName(Path.GetFileName(path)));
        using (var file = new FileStream(temporary, FileMode.Create, FileAccess.Write, FileShare.None,
                   4096, FileOptions.WriteThrough))
        {
            JsonSerializer.Serialize(file, value, Options);
            file.Flush(flushToDisk: true);
        }
        File.Move(temporary, path, overwrite: true);
    }
}

/// <summary>
/// The laptops whose own firmware tables were reviewed for parking. On RZ09-0581 the GPU's PCIe slot declares a
/// power resource that Windows can switch off by itself (docs/gpu-park.md). Other models need their own review.
/// </summary>
public static class GpuParkModels
{
    private const string ProductName = "Blade 16 - RZ09-0581";
    private const string BiosKey = @"HARDWARE\DESCRIPTION\System\BIOS";

    /// <summary>Both of Windows' records must name the model.</summary>
    public static bool IsThisLaptopSupported()
    {
        using RegistryKey? bios = Registry.LocalMachine.OpenSubKey(BiosKey);
        using RegistryKey? system = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Control\SystemInformation");
        return IsSupported(bios?.GetValue("SystemManufacturer") as string, bios?.GetValue("SystemProductName") as string)
            && IsSupported(system?.GetValue("SystemManufacturer") as string, system?.GetValue("SystemProductName") as string);
    }

    public static string ReadBiosVersion()
    {
        using RegistryKey? bios = Registry.LocalMachine.OpenSubKey(BiosKey);
        return bios?.GetValue("BIOSVersion") as string ?? string.Empty;
    }

    public static bool IsSupported(string? manufacturer, string? product) =>
        string.Equals(manufacturer, "Razer", StringComparison.Ordinal)
        && string.Equals(product, ProductName, StringComparison.Ordinal);
}
