using System.Text.Json.Serialization;

namespace OpenBlade.Contracts;

public enum DiscreteGpuBlockState
{
    /// <summary>This laptop has no single NVIDIA GPU whose driver files are registered.</summary>
    Unavailable,
    Off,
    PluggedIn,
    /// <summary>On battery, but the GPU is awake or has only just gone to sleep.</summary>
    WaitingForSleep,
    Blocking,
    AllowedAppOpen,
}

/// <summary>How OpenBlade keeps the NVIDIA GPU from using power.</summary>
public enum DiscreteGpuMethod
{
    /// <summary>Keeps apps from opening the GPU on battery. The driver stays as it is.</summary>
    BlockApps,
    /// <summary>Replaces the GPU's driver until the user brings it back or restarts Windows.</summary>
    Park,
}

/// <summary>What the user can do with the Park method right now.</summary>
public enum DiscreteGpuParkState
{
    /// <summary>This laptop model has no reviewed way to cut the GPU's power.</summary>
    Unsupported,
    /// <summary>No trial has passed with this BIOS version.</summary>
    TrialRequired,
    Ready,
    /// <summary>A driver change or a trial is running, or was cut off.</summary>
    Changing,
    Parked,
    RestartRequired,
    RecoveryRequired,
}

/// <summary>Whether apps are kept off the NVIDIA GPU on battery, and which may still use it.</summary>
public sealed record DiscreteGpuBlockSettings
{
    public const int MaximumAllowedApps = 32;
    public const int MaximumAllowedAppPathLength = 1024;
    // A full list and the open app's path, with every character escaped, still fit one IPC frame.
    public const int MaximumAllowedAppCharacters = 8 * 1024;

    public static DiscreteGpuBlockSettings Default { get; } = new();

    /// <summary>Whether the block runs on battery. It has no effect while <see cref="Method"/> is Park.</summary>
    public bool Enabled { get; init; }

    public DiscreteGpuMethod Method { get; init; }

    /// <summary>Normalized executable paths. The block lifts while any of them runs.</summary>
    public IReadOnlyList<string> AllowedApps { get; init; } = [];

    public static bool IsWellFormed(DiscreteGpuBlockSettings? value)
    {
        if (value?.AllowedApps is not { Count: <= MaximumAllowedApps } apps || !Enum.IsDefined(value.Method))
        {
            return false;
        }
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        int characters = 0;
        foreach (string app in apps)
        {
            if (!IsNormalizedExecutablePath(app) || !seen.Add(app)
                || (characters += app.Length) > MaximumAllowedAppCharacters)
            {
                return false;
            }
        }
        return true;
    }

    private static bool IsNormalizedExecutablePath(string? path)
    {
        try
        {
            return path is { Length: <= MaximumAllowedAppPathLength } && string.Equals(path,
                ApplicationProfileDefinition.NormalizeExecutablePath(path), StringComparison.Ordinal);
        }
        catch (Exception exception) when (exception is
            ArgumentException or NotSupportedException or PathTooLongException)
        {
            return false;
        }
    }
}

public sealed record DiscreteGpuBlockStatus(
    DiscreteGpuBlockSettings Settings,
    DiscreteGpuBlockState State)
{
    /// <summary>The allowed app that is keeping the block lifted, if that is the reason.</summary>
    [JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)]
    public string? OpenAllowedApp { get; init; }

    public DiscreteGpuParkState Park { get; init; }

    [JsonIgnore]
    public bool IsWellFormed => DiscreteGpuBlockSettings.IsWellFormed(Settings)
        && Enum.IsDefined(State)
        && Enum.IsDefined(Park)
        && (OpenAllowedApp is not null) == (State == DiscreteGpuBlockState.AllowedAppOpen)
        && (OpenAllowedApp is null
            || Settings.AllowedApps.Contains(OpenAllowedApp, StringComparer.OrdinalIgnoreCase));
}

public sealed record SetDiscreteGpuBlockRequest(
    int Version, Guid RequestId, [property: JsonRequired] DiscreteGpuBlockSettings Settings)
    : ServiceRequest(Version, RequestId);

public sealed record ReadDiscreteGpuBlockRequest(int Version, Guid RequestId)
    : ServiceRequest(Version, RequestId);
