using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

/// <summary>When the exact model's Synapse page sends the owner to NVIDIA Control Panel.</summary>
internal enum NvidiaControlPanelGuidance
{
    Never,
    Always,

    // Only when 0D/8A reports dynamic display switching (Advanced Optimus).
    WithDynamicSwitch,

    // The same, but Synapse shows no link while the dedicated GPU mode is selected.
    WithDynamicSwitchExceptDedicated,
}

/// <param name="ProductId">USB product ID, which is also the Synapse product number.</param>
/// <param name="Guidance">NVIDIA Control Panel guidance of this model's own Synapse page.</param>
/// <param name="HighResolutionMode">Label of panel byte 0 (UHD), or null without a panel mode.</param>
/// <param name="HighRefreshMode">Label of panel byte 1 (FHD), or null without a panel mode.</param>
/// <param name="RequiresMiniLedPanel">The panel mode exists only when 0D/8F reports bit 0x02.</param>
internal sealed record DisplayModeContract(
    ushort ProductId,
    NvidiaControlPanelGuidance Guidance,
    NativePanelModeReadout? HighResolutionMode = null,
    NativePanelModeReadout? HighRefreshMode = null,
    bool RequiresMiniLedPanel = false);

/// <summary>
/// Read-only GPU mode and native panel mode queries of nine exact models, from
/// each model's own Synapse files. Pins, offsets and open questions are in
/// evidence/source-reviewed-blades/2026-12-22-gpu-and-panel-mode-readouts.json.
/// The same files define the setters 0D/09 and 0D/0E. OpenBlade has no path that
/// sends them, because recovery from a dark display is not established.
/// </summary>
internal static class DisplayModeProtocol
{
    internal const byte CommandClass = 0x0D;
    internal const byte GpuModeCommandId = 0x89;
    internal const byte GpuSwitchSupportCommandId = 0x8A;
    internal const byte GpuSwitchInterfaceCommandId = 0x8B;
    internal const byte NativePanelModeCommandId = 0x8E;
    internal const int GpuPayloadLength = 2;
    internal const int NativePanelModePayloadLength = 1;

    // 0D/8A byte 1: 1 microsoft_hybrid, 2 dGPU only, 4 dynamic_display_switch, 8 iGPU only.
    internal const byte DynamicDisplaySwitchBit = 0x04;
    private const byte GpuSwitchSupportDefinedBits = 0x0F;

    private static readonly NativePanelModeReadout Uhd120 = new(3840, 2400, 120);
    private static readonly NativePanelModeReadout Fhd240 = new(1920, 1200, 240);

    internal static IReadOnlyList<DisplayModeContract> All { get; } =
    [
        // Products 595, 650, 651 and 652 decide from the firmware (or the serial's SKU
        // letter, which OpenBlade does not read) and show no link in dedicated mode.
        new(0x0253, NvidiaControlPanelGuidance.WithDynamicSwitchExceptDedicated),
        new(0x028A, NvidiaControlPanelGuidance.WithDynamicSwitchExceptDedicated),
        new(0x028B, NvidiaControlPanelGuidance.WithDynamicSwitchExceptDedicated),
        new(0x028C, NvidiaControlPanelGuidance.WithDynamicSwitchExceptDedicated),
        // Series 9 and 10 products 672, 695 and 696 are fixed to Advanced Optimus.
        new(0x02A0, NvidiaControlPanelGuidance.Always, Uhd120, Fhd240, RequiresMiniLedPanel: true),
        // Product 694 sets specificDDSSetting to "not a DDS SKU".
        new(0x02B6, NvidiaControlPanelGuidance.Never),
        new(0x02B7, NvidiaControlPanelGuidance.Always, Uhd120, Fhd240, RequiresMiniLedPanel: true),
        new(0x02B8, NvidiaControlPanelGuidance.Always),
        // Product 711 always shows the panel mode, with its own refresh labels.
        new(0x02C7, NvidiaControlPanelGuidance.WithDynamicSwitch,
            new(3840, 2400, 240), new(1920, 1200, 440)),
    ];

    internal static DisplayModeContract? Find(int productId) =>
        All.FirstOrDefault(contract => contract.ProductId == productId);

    internal static bool TryDecodeGpuMode(ReadOnlySpan<byte> payload, out FirmwareGpuMode mode)
    {
        // Byte 0 is a count that Synapse calls "total"; byte 1 is the mode.
        mode = payload.Length == GpuPayloadLength ? (FirmwareGpuMode)payload[1] : default;
        return payload.Length == GpuPayloadLength && Enum.IsDefined(mode);
    }

    internal static bool TryDecodeDynamicSwitch(ReadOnlySpan<byte> payload, out bool supported)
    {
        supported = false;
        if (payload.Length != GpuPayloadLength || (payload[1] & ~GpuSwitchSupportDefinedBits) != 0)
        {
            return false;
        }

        supported = (payload[1] & DynamicDisplaySwitchBit) != 0;
        return true;
    }

    internal static bool TryDecodeSwitchInterface(ReadOnlySpan<byte> payload, out byte value)
    {
        value = payload.Length == GpuPayloadLength ? (byte)(payload[1] & 0x0F) : default;
        return payload.Length == GpuPayloadLength;
    }

    internal static NativePanelModeReadout? DecodeNativePanelMode(
        DisplayModeContract contract, ReadOnlySpan<byte> payload) => payload switch
        {
            [0] => contract.HighResolutionMode,
            [1] => contract.HighRefreshMode,
            _ => null,
        };

    // An unread or rejected 0D/8A never claims the NVIDIA Control Panel route.
    internal static bool ChangesInNvidiaControlPanel(
        DisplayModeContract contract, FirmwareGpuMode mode, bool? dynamicSwitch) => contract.Guidance switch
        {
            NvidiaControlPanelGuidance.Always => true,
            NvidiaControlPanelGuidance.WithDynamicSwitch => dynamicSwitch == true,
            NvidiaControlPanelGuidance.WithDynamicSwitchExceptDedicated =>
                dynamicSwitch == true && mode != FirmwareGpuMode.DedicatedGpuOnly,
            _ => false,
        };
}
