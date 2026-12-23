using System.ComponentModel;
using System.Text.Json;

namespace OpenBlade.Setup;

public interface ISetupGuardianQuiescenceGuard
{
    void EnsureClear();

    // The running Service clears its own reservation when Setup stops it.
    // Nothing clears one that another Service process left.
    void EnsureNoForeignReservation(int? serviceProcessId);
}

// Observes only. A retained owner or unresolved reservation must be reconciled
// by its owner before Setup may replace its payload or remove its evidence.
internal sealed class SetupGuardianQuiescenceGuard(SetupPaths paths, ISetupProcessOperations processes,
    Func<string, FileAttributes> attributes) : ISetupGuardianQuiescenceGuard
{
    internal const string ProcessName = "OpenBlade.FanStop.Guardian";
    private const string ExecutableName = ProcessName + ".exe";
    private const string Pending = "Fan-stop guardian ownership is pending. Setup cannot continue and keeps its process and evidence.";
    private readonly string store = Path.Combine(paths.MachineDataDirectory, "FanStopGuardian");
    private string PendingPath => Path.Combine(store, "pending.json");

    // The part of the Service's FanStopGuardianReservation that names its writer.
    private sealed record Reservation(int ServicePid, long ServiceStartUtcTicks);

    public void EnsureNoForeignReservation(int? serviceProcessId) => Observe(() =>
    {
        if (HasReservation() && !(serviceProcessId is { } id && IsReservedBy(id))) { throw new InvalidOperationException(Pending); }
    });

    public void EnsureClear() => Observe(() =>
    {
        if (HasReservation()) { throw new InvalidOperationException(Pending); }

        IReadOnlyList<ISetupProcess> candidates = processes.GetProcessesByName(ProcessName);
        try
        {
            foreach (ISetupProcess candidate in candidates)
            {
                // It ended after it was listed, as a guardian does when Setup stops its Service.
                if (!candidate.TryRetainLifetime()) { continue; }
                string? executable;
                try { executable = candidate.ExecutablePath; }
                catch (Exception failure) when (failure is InvalidOperationException or Win32Exception && !candidate.TryRetainLifetime()) { continue; }
                if (string.IsNullOrWhiteSpace(executable) || !Path.IsPathFullyQualified(executable))
                {
                    if (!candidate.TryRetainLifetime()) { continue; }
                    throw new InvalidOperationException("A fan-stop guardian process could not be identified.");
                }
                string full = Path.GetFullPath(executable);
                if (!string.Equals(full, executable, StringComparison.OrdinalIgnoreCase) ||
                    full.StartsWith(@"\\", StringComparison.Ordinal) ||
                    !string.Equals(Path.GetFileName(full), ExecutableName, StringComparison.OrdinalIgnoreCase))
                {
                    throw new InvalidOperationException("A fan-stop guardian process has an unexpected executable identity.");
                }
                string parent = Path.GetDirectoryName(full)!;
                if (IsBeneath(full, paths.InstallDirectory) || IsBeneath(full, paths.NativeStoreDirectory) ||
                    SetupPaths.IsExactTransactionSiblingDirectory(parent, paths.ProgramFilesRoot))
                {
                    throw new InvalidOperationException("The installed fan-stop guardian is still running. Restart the computer, then run Setup again.");
                }
            }
        }
        finally
        {
            foreach (ISetupProcess candidate in candidates) { candidate.Dispose(); }
        }
    });

    private static void Observe(Action look)
    {
        try { look(); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or Win32Exception or ArgumentException)
        {
            throw new InvalidOperationException("Setup could not establish that the fan-stop guardian is quiescent. Preserve its process and evidence.", error);
        }
    }

    private bool HasReservation()
    {
        foreach (string parent in new[] { paths.MachineDataRoot, paths.MachineDataDirectory, store })
        {
            FileAttributes? state = ReadIfPresent(parent);
            if (state is null) { break; }
            if ((state.Value & FileAttributes.ReparsePoint) != 0 || (state.Value & FileAttributes.Directory) == 0)
            {
                throw new InvalidOperationException("Fan-stop guardian evidence has an unexpected directory identity.");
            }
        }
        return ReadIfPresent(PendingPath) is not null;
    }

    // Windows reuses process numbers, so the start time has to agree as well.
    private bool IsReservedBy(int serviceProcessId)
    {
        Reservation? reservation;
        try
        {
            // The Service can still rename the file while Setup reads it.
            using var file = new FileStream(PendingPath, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            reservation = JsonSerializer.Deserialize<Reservation>(file);
        }
        catch (Exception failure) when (failure is IOException or UnauthorizedAccessException or JsonException) { return false; }
        if (reservation?.ServicePid != serviceProcessId) { return false; }
        using ISetupProcess service = processes.GetProcessById(serviceProcessId);
        return service.StartTimeUtc?.Ticks == reservation.ServiceStartUtcTicks;
    }

    private static bool IsBeneath(string path, string directory) =>
        path.StartsWith(directory + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase);

    private FileAttributes? ReadIfPresent(string path)
    {
        try { return attributes(path); }
        catch (FileNotFoundException) { return null; }
        catch (DirectoryNotFoundException) { return null; }
    }
}
