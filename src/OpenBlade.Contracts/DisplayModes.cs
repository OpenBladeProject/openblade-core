namespace OpenBlade.Contracts;

/// <summary>Values of the firmware GPU mode byte (0D/89), as Synapse's own files name them.</summary>
public enum FirmwareGpuMode
{
    NvidiaOptimus = 0,
    DedicatedGpuOnly = 1,
    AdvancedOptimus = 2,
}

/// <summary>
/// The GPU mode the firmware reports. It may be the stored choice rather than the
/// mode Windows is running in, so never present it as the active mode.
/// </summary>
/// <param name="Mode">The reported mode.</param>
/// <param name="ChangesInNvidiaControlPanel">
/// Synapse sends owners of this exact model, in this state, to NVIDIA Control Panel.
/// </param>
public sealed record GpuModeReadout(FirmwareGpuMode Mode, bool ChangesInNvidiaControlPanel)
{
    internal bool IsWellFormed => Enum.IsDefined(Mode);
}

/// <summary>
/// The native panel mode the firmware reports, with the exact model's own Synapse
/// labels. It may be the stored choice rather than the current Windows mode.
/// </summary>
public sealed record NativePanelModeReadout(int WidthPixels, int HeightPixels, int RefreshRateHertz)
{
    internal bool IsWellFormed =>
        WidthPixels is > 0 and <= 16_384
        && HeightPixels is > 0 and <= 16_384
        && RefreshRateHertz is > 0 and <= 1_000;
}
