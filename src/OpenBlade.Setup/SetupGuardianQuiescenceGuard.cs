using System.ComponentModel;
using System.Text.Json;

namespace OpenBlade.Setup;

public interface ISetupGuardianQuiescenceGuard
{
    void EnsureClear();

    // The running Service clears its own reservation when Setup stops it.
    // Nothing clears one that another Service process left.
    void EnsureNoForeignReservation(int? serviceProcessId);

    // For the installed Service, before Setup starts it again.
    void EnsureNoFanOwner();
}

// Observes only. A retained owner or unresolved reservation must be reconciled
// by its owner before Setup may replace its payload or remove its evidence.
internal sealed class SetupGuardianQuiescenceGuard(SetupPaths paths, ISetupProcessOperations processes,
    Func<string, FileAttributes> attributes) : ISetupGuardianQuiescenceGuard
{
    internal const string ProcessName = "OpenBlade.FanStop.Guardian";
    private const string ExecutableName = ProcessName + ".exe";
    private const string RestartFirst = " Restart the computer, then run Setup again.";
    // The graphical installer cuts a longer message, together with its outcome.
    private const string Pending = "Fan Stop has not finished." + RestartFirst + " If this message returns, report it on GitHub.";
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
        EnsureNoGuardian();
    });

    // A Service writes its reservation before it starts a guardian, and closes
    // it after it saw the guardian return the fans and end. So only a guardian
    // that runs under an open reservation can still own the fans.
    public void EnsureNoFanOwner() => Observe(() =>
    {
        if (HasReservation()) { EnsureNoGuardian(); }
    });

    private void EnsureNoGuardian()
    {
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
                    throw new InvalidOperationException("A Fan Stop process could not be identified." + RestartFirst);
                }
                string full = Path.GetFullPath(executable);
                if (!string.Equals(full, executable, StringComparison.OrdinalIgnoreCase) ||
                    full.StartsWith(@"\\", StringComparison.Ordinal) ||
                    !string.Equals(Path.GetFileName(full), ExecutableName, StringComparison.OrdinalIgnoreCase))
                {
                    throw new InvalidOperationException("A Fan Stop process runs from an unexpected file." + RestartFirst);
                }
                string parent = Path.GetDirectoryName(full)!;
                if (IsBeneath(full, paths.InstallDirectory) || IsBeneath(full, paths.NativeStoreDirectory) ||
                    SetupPaths.IsExactTransactionSiblingDirectory(parent, paths.ProgramFilesRoot))
                {
                    throw new InvalidOperationException("Fan Stop is still running." + RestartFirst);
                }
            }
        }
        finally
        {
            foreach (ISetupProcess candidate in candidates) { candidate.Dispose(); }
        }
    }

    private static void Observe(Action look)
    {
        try { look(); }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or Win32Exception or ArgumentException)
        {
            throw new InvalidOperationException("Setup could not check whether Fan Stop is still running." + RestartFirst, error);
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
                throw new InvalidOperationException("Setup found a link or a file where Fan Stop keeps its record, and did not change it. "
                    + "Report this at https://github.com/OpenBladeProject/openblade-core/issues.");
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
