using System.Globalization;
using OpenBlade.Contracts;

namespace OpenBlade.Setup;

// Turns the OpenBlade Service off while its records are set aside, and on again.
// Every change of its start type is read back.
internal sealed class SetAsideServiceSwitch(ISetupServiceControl control, Func<CancellationToken, Task<SetupCandidateServiceObservation>> readInstalled)
{
    internal const uint Automatic = 2, Manual = 3, Disabled = 4;
    private const string Name = OpenBladeWindowsService.Name;
    private const int ServiceDoesNotExist = 1060, ServiceNotActive = 1062;

    internal static bool IsKnown(uint startType) => startType is Automatic or Manual or Disabled;

    // Null when Windows has no such Service.
    internal async Task<SetupCandidateServiceObservation?> ReadAsync(CancellationToken token) =>
        await control.ExistsAsync(Name, token) ? await readInstalled(token) : null;

    internal Task DisableAsync(CancellationToken token) => SetStartTypeAsync(Disabled, token);

    // Only a Service that is off gets its start type back. Another one was
    // configured since, by an installer or by the user.
    internal async Task RestoreAsync(uint startType, CancellationToken token)
    {
        if ((await ReadAsync(token))?.StartType == Disabled) { await SetStartTypeAsync(startType, token); }
    }

    private async Task SetStartTypeAsync(uint startType, CancellationToken token)
    {
        if (await ReadAsync(token) is not { } installed || installed.StartType == startType) { return; }
        await control.RunAsync(["config", Name, "start=", startType switch { Automatic => "auto", Manual => "demand", Disabled => "disabled", _ => throw new ArgumentOutOfRangeException(nameof(startType)) }], [], token);
        if ((await ReadAsync(token))?.StartType != startType) { throw new InvalidOperationException("Windows did not keep the start type of the OpenBlade service."); }
    }

    // The restart ends a Service that does not stop.
    internal async Task StopIfItStopsAsync(CancellationToken token)
    {
        try { await control.RunAsync(["stop", Name], [ServiceDoesNotExist, ServiceNotActive], token); }
        catch (Exception failure) when (failure is not OperationCanceledException) { DiagnosticTrace.TraceException(nameof(SetAsideServiceSwitch), nameof(StopIfItStopsAsync), failure); }
    }

    internal async Task RemoveAsync(CancellationToken token)
    {
        await control.RunAsync(["delete", Name], [ServiceDoesNotExist], token);
        await control.WaitForDeletionAsync(Name, TimeSpan.FromSeconds(30), token);
    }

    // For a person who has to know later what was removed.
    internal static string Describe(SetupCandidateServiceObservation removed, uint startType) => string.Create(CultureInfo.InvariantCulture,
        $"Setup removed this Windows service, because its program was set aside.\r\nName: {Name}\r\nCommand: {removed.CommandLine}\r\nAccount: {removed.Account}\r\nType: {removed.ServiceType}\r\nStart type: {startType}\r\n");
}
