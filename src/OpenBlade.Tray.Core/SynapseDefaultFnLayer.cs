using OpenBlade.Contracts;

namespace OpenBlade.Tray;

/// <summary>
/// Decodes the Razer-key report that every admitted Blade's Synapse product
/// maps as <c>razerKeyReportID</c>. Synapse's native mapping engine skips the
/// report-ID byte and treats every remaining nonzero byte as a held Razer key
/// ID, in any slot and for any report length; the shared SDK's default Fn
/// factory selects IDs 10 and 11 on SYSTEM devices. See
/// docs/synapse-default-fn-layer.md and docs/blade18-fn-decoder.md.
/// </summary>
public static class SynapseRazerKeyReport
{
    public const byte ReportId = 0x04;

    /// <summary>Raw Razer key IDs of the default Fn (Hypershift) layer.</summary>
    public const byte FunctionKeyId = 0x0A;

    public const byte AlternateFunctionKeyId = 0x0B;

    /// <summary>
    /// Bounds the snapshot this decoder accepts. Full-speed USB HID input
    /// reports are at most 64 bytes; anything longer is not this report.
    /// </summary>
    public const int MaximumLength = 64;

    public static bool IsReport(ReadOnlySpan<byte> report) =>
        report.Length is >= 2 and <= MaximumLength && report[0] == ReportId;

    public static bool IsFunctionHeld(ReadOnlySpan<byte> report) =>
        IsReport(report) && report[1..].ContainsAny(FunctionKeyId, AlternateFunctionKeyId);

    public static bool ContainsKey(ReadOnlySpan<byte> report, byte keyId) =>
        keyId != 0 && IsReport(report) && report[1..].Contains(keyId);
}

/// <summary>
/// Groups of Synapse default Fn-layer assignments that OpenBlade implements.
/// Each exact product defines its own subset.
/// </summary>
[Flags]
public enum SynapseDefaultFnShortcuts
{
    None = 0,

    /// <summary>Fn+F1 through Fn+F12: media, projection, brightness, Print Screen.</summary>
    FunctionRow = 1 << 0,

    /// <summary>Fn+Up, Left, Down, Right: Page Up, Home, Page Down, End.</summary>
    Navigation = 1 << 1,

    /// <summary>Fn+Delete: Insert.</summary>
    Insert = 1 << 2,

    /// <summary>Fn+P: next performance mode.</summary>
    Performance = 1 << 3,

    /// <summary>Fn+R: next fixed display refresh rate.</summary>
    RefreshRate = 1 << 4,

    /// <summary>Fn+T: touchpad toggle.</summary>
    Touchpad = 1 << 5,

    Legacy = FunctionRow | Navigation,
    LegacyWithInsert = Legacy | Insert,
    Modern = LegacyWithInsert | Performance | RefreshRate | Touchpad,

    /// <summary>
    /// Products 710 and 736: arrows, Fn+P, Fn+R and Fn+T. Keyboard Driver mode
    /// owns their function row, and they assign no Fn+Delete.
    /// </summary>
    DriverMode = Navigation | Performance | RefreshRate | Touchpad,
}

/// <param name="ModelNumber">Exact admitted model number.</param>
/// <param name="UsbProductId">Exact Razer USB product ID of the laptop keyboard.</param>
/// <param name="SynapseProductId">Synapse product whose pinned sources define the layer.</param>
/// <param name="Shortcuts">That product's default assignments OpenBlade implements.</param>
public sealed record SynapseDefaultFnLayerProfile(
    string ModelNumber,
    string UsbProductId,
    int SynapseProductId,
    SynapseDefaultFnShortcuts Shortcuts)
{
    /// <summary>
    /// An exact report length established for this model, or null when only
    /// Synapse's length-independent parser is pinned.
    /// </summary>
    public int? ReportLength { get; init; }

    public bool Allows(SynapseDefaultFnShortcuts shortcut) => (Shortcuts & shortcut) == shortcut;

    /// <summary>
    /// True when keyboard Driver mode owns this model's function row. The layer
    /// then leaves Fn+F1-F12 to the function-row backend, requires confirmed
    /// Driver mode, and shares report 4 with the model's own M-key, Gaming
    /// Mode, microphone and performance-button decoders.
    /// </summary>
    public bool DriverModeOwnsFunctionRow { get; init; }

    public bool AcceptsReportLength(int length) => ReportLength is { } exact
        ? length == exact
        : length is >= 2 and <= SynapseRazerKeyReport.MaximumLength;
}

/// <summary>
/// Exact-model default Fn layers. Every entry is backed by that model's own
/// pinned Synapse product sources in
/// evidence/source-reviewed-blades/2026-12-13-synapse-default-fn-layer.json:
/// report 4 is <c>razerKeyReportID</c>, the device category is SYSTEM, the
/// runtime builds defaults with the shared Fn factory, and the product's
/// Hypershift list defines the shortcuts. Products that add assignments
/// OpenBlade does not implement (Fn+B, Fn+V, Fn+Left Shift) keep those keys
/// passing through.
/// </summary>
public static class SynapseDefaultFnLayerCatalog
{
    private const string RazerVendorIdentity = "VID_1532&PID_";

    private static readonly SynapseDefaultFnLayerProfile[] Profiles =
    [
        new("RZ09-0287", "0234", 564, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-0301", "0245", 581, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-0300", "0246", 582, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-0313", "024B", 587, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-0314", "024C", 588, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-0330", "0253", 595, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-0328", "0255", 597, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-0351", "0268", 616, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-0369", "026F", 623, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-0370", "0270", 624, SynapseDefaultFnShortcuts.LegacyWithInsert),
        new("RZ09-0409", "0276", 630, SynapseDefaultFnShortcuts.LegacyWithInsert),
        new("RZ09-0406", "0279", 633, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-0421", "028A", 650, SynapseDefaultFnShortcuts.Modern),
        new("RZ09-0423", "028B", 651, SynapseDefaultFnShortcuts.Modern),
        new("RZ09-0427", "028C", 652, SynapseDefaultFnShortcuts.Modern),
        new("RZ09-0482", "029D", 669, SynapseDefaultFnShortcuts.Modern),
        new("RZ09-0483", "029F", 671, SynapseDefaultFnShortcuts.Modern),
        // The pinned native-decoder review established fifteen key slots.
        new(RazerBladeModelCatalog.Rz090484ModelNumber, "02A0", 672, SynapseDefaultFnShortcuts.Modern)
        {
            ReportLength = 16,
        },
        new("RZ09-0508", "02B6", 694, SynapseDefaultFnShortcuts.Modern),
        new("RZ09-0510", "02B7", 695, SynapseDefaultFnShortcuts.Modern),
        new("RZ09-0509", "02B8", 696, SynapseDefaultFnShortcuts.Modern),
        new("RZ09-0530", "02C5", 709, SynapseDefaultFnShortcuts.Modern),
        new(RazerBladeModelCatalog.Rz090528ModelNumber, "02C6", 710, SynapseDefaultFnShortcuts.DriverMode)
        {
            DriverModeOwnsFunctionRow = true,
        },
        new("RZ09-0529", "02C7", 711,
            SynapseDefaultFnShortcuts.Modern & ~SynapseDefaultFnShortcuts.Insert),
        new(RazerBladeModelCatalog.OpenBladeTargetModelNumber, "02E0", 736, SynapseDefaultFnShortcuts.DriverMode)
        {
            DriverModeOwnsFunctionRow = true,
        },
        // 0233 and 0240 share one number. Status carries only the number, so neither
        // profile is chosen for them yet.
        new("RZ09-0238", "0233", 563, SynapseDefaultFnShortcuts.LegacyWithInsert),
        new("RZ09-0238", "0240", 576, SynapseDefaultFnShortcuts.LegacyWithInsert),
        new("RZ09-0281", "0239", 569, SynapseDefaultFnShortcuts.LegacyWithInsert),
        new("RZ09-0288", "023A", 570, SynapseDefaultFnShortcuts.LegacyWithInsert),
        new("RZ09-0270", "023B", 571, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-0310", "024A", 586, SynapseDefaultFnShortcuts.LegacyWithInsert),
        new("RZ09-03135", "024D", 589, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-03102", "0252", 594, SynapseDefaultFnShortcuts.LegacyWithInsert),
        new("RZ09-0329", "0256", 598, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-0327", "0259", 601, SynapseDefaultFnShortcuts.LegacyWithInsert),
        new("RZ09-0367", "026D", 621, SynapseDefaultFnShortcuts.LegacyWithInsert),
        new("RZ09-0368", "026E", 622, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-0410", "027A", 634, SynapseDefaultFnShortcuts.Legacy),
        new("RZ09-0485", "029E", 670, SynapseDefaultFnShortcuts.Modern),
        new("RZ09-0582", "02E1", 737,
            SynapseDefaultFnShortcuts.Modern & ~SynapseDefaultFnShortcuts.Insert),
    ];

    public static IReadOnlyList<SynapseDefaultFnLayerProfile> All { get; } = Array.AsReadOnly(Profiles);

    public static SynapseDefaultFnLayerProfile? Find(string? modelNumber) =>
        // The catalog resolves the number to one USB product, or to none if several share it.
        FindByUsbProductId(RazerBladeModelCatalog.Find(modelNumber)?.UsbProductId);

    /// <summary>
    /// The profile whose laptop keyboard is this USB product. Its report 4
    /// belongs to this layer even before status verifies the model, so it must
    /// never reach another model's decoder.
    /// </summary>
    public static SynapseDefaultFnLayerProfile? FindByUsbProductId(string? productId) =>
        productId is null
            ? null
            : Profiles.FirstOrDefault(profile => string.Equals(
                profile.UsbProductId, productId, StringComparison.OrdinalIgnoreCase));

    public static bool IsProfiledUsbProductId(string? productId) =>
        FindByUsbProductId(productId) is not null;

    /// <summary>
    /// True when a Raw Input device path names exactly this profile's Razer
    /// USB product. Every collection and interface of that product is the
    /// laptop keyboard; Synapse's report-ID map is device-wide.
    /// </summary>
    public static bool IsProfileDevicePath(string? path, SynapseDefaultFnLayerProfile? profile) =>
        profile is not null
        && TryReadRazerProductId(path, out string productId)
        && string.Equals(productId, profile.UsbProductId, StringComparison.OrdinalIgnoreCase);

    public static bool TryReadRazerProductId(string? path, out string productId)
    {
        productId = string.Empty;
        if (string.IsNullOrEmpty(path))
        {
            return false;
        }

        int start = path.IndexOf(RazerVendorIdentity, StringComparison.OrdinalIgnoreCase);
        if (start < 0
            || path.IndexOf(RazerVendorIdentity, start + 1, StringComparison.OrdinalIgnoreCase) >= 0)
        {
            return false;
        }

        start += RazerVendorIdentity.Length;
        int end = start + 4;
        if (end > path.Length
            || path.AsSpan(start, 4).ContainsAnyExcept(HexDigits)
            || end < path.Length && path[end] is not ('&' or '#' or '\\'))
        {
            return false;
        }

        productId = path.Substring(start, 4).ToUpperInvariant();
        return true;
    }

    private static readonly System.Buffers.SearchValues<char> HexDigits =
        System.Buffers.SearchValues.Create("0123456789ABCDEFabcdef");
}
