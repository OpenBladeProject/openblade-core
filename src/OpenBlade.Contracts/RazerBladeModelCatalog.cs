namespace OpenBlade.Contracts;

public enum BladeSupportBasis
{
    NotEstablished,
    SourceReviewed,
    PhysicallyValidated,
}

public sealed record RazerBladeModelInfo(
    string ModelNumber,
    string ProductName,
    int ModelYear)
{
    public string UsbVendorId { get; init; } = string.Empty;

    public string UsbProductId { get; init; } = string.Empty;

    // Model support and physical evidence are separate from per-feature admission.
    // Neither property authorizes a hardware operation.
    public BladeSupportBasis SupportBasis { get; init; }

    public bool IsOfficiallySupported => SupportBasis is
        BladeSupportBasis.SourceReviewed or BladeSupportBasis.PhysicallyValidated;

    public bool HasPhysicalValidation => SupportBasis == BladeSupportBasis.PhysicallyValidated;

    public string DisplayName => $"{ProductName} ({ModelYear})";
}

public static class RazerBladeModelCatalog
{
    public const string OpenBladeTargetModelNumber = "RZ09-0581";
    public const string Rz090528ModelNumber = "RZ09-0528";
    public const string Rz090484ModelNumber = "RZ09-0484";

    // Razer support Answer ID 5481: How to identify a Razer Blade model.
    private static readonly RazerBladeModelInfo[] Models =
    [
        new(OpenBladeTargetModelNumber, "Razer Blade 16", 2026)
        {
            UsbVendorId = "1532",
            UsbProductId = "02E0",
            SupportBasis = BladeSupportBasis.PhysicallyValidated,
        },
        new(Rz090528ModelNumber, "Razer Blade 16", 2025)
        {
            UsbVendorId = "1532",
            UsbProductId = "02C6",
            SupportBasis = BladeSupportBasis.PhysicallyValidated,
        },
        new(Rz090484ModelNumber, "Razer Blade 18", 2023) { UsbVendorId = "1532", UsbProductId = "02A0", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0483", "Razer Blade 16", 2023) { UsbVendorId = "1532", UsbProductId = "029F", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0482", "Razer Blade 14", 2023) { UsbVendorId = "1532", UsbProductId = "029D", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0530", "Razer Blade 14", 2025) { UsbVendorId = "1532", UsbProductId = "02C5", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0328", "Razer Blade 15 Base", 2020) { UsbVendorId = "1532", UsbProductId = "0255", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0508", "Razer Blade 14", 2024) { UsbVendorId = "1532", UsbProductId = "02B6", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0510", "Razer Blade 16", 2024) { UsbVendorId = "1532", UsbProductId = "02B7", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0509", "Razer Blade 18", 2024) { UsbVendorId = "1532", UsbProductId = "02B8", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0529", "Razer Blade 18", 2025) { UsbVendorId = "1532", UsbProductId = "02C7", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0370", "Razer Blade 14", 2021) { UsbVendorId = "1532", UsbProductId = "0270", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0427", "Razer Blade 14", 2022) { UsbVendorId = "1532", UsbProductId = "028C", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0421", "Razer Blade 15", 2022) { UsbVendorId = "1532", UsbProductId = "028A", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0423", "Razer Blade 17", 2022) { UsbVendorId = "1532", UsbProductId = "028B", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0330", "Razer Blade 15 Advanced", 2020) { UsbVendorId = "1532", UsbProductId = "0253", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0351", "Razer Blade 15 Base", 2020) { UsbVendorId = "1532", UsbProductId = "0268", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0369", "Razer Blade 15 Base", 2021) { UsbVendorId = "1532", UsbProductId = "026F", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0301", "Razer Blade 15 Advanced", 2019) { UsbVendorId = "1532", UsbProductId = "0245", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0300", "Razer Blade 15 Base", 2019) { UsbVendorId = "1532", UsbProductId = "0246", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0409", "Razer Blade 15 Advanced", 2021) { UsbVendorId = "1532", UsbProductId = "0276", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0406", "Razer Blade 17", 2021) { UsbVendorId = "1532", UsbProductId = "0279", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0287", "Razer Blade Pro 17", 2019) { UsbVendorId = "1532", UsbProductId = "0234", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0314", "Razer Blade Pro 17", 2019) { UsbVendorId = "1532", UsbProductId = "024C", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0313", "Razer Blade 15 Advanced", 2019) { UsbVendorId = "1532", UsbProductId = "024B", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0582", "Razer Blade 18", 2026) { UsbVendorId = "1532", UsbProductId = "02E1", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0485", "Razer Blade 15", 2023) { UsbVendorId = "1532", UsbProductId = "029E", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0410", "Razer Blade 15 Base", 2021) { UsbVendorId = "1532", UsbProductId = "027A", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0368", "Razer Blade Pro 17", 2021) { UsbVendorId = "1532", UsbProductId = "026E", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0367", "Razer Blade 15 Advanced", 2021) { UsbVendorId = "1532", UsbProductId = "026D", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0329", "Razer Blade Pro 17", 2020) { UsbVendorId = "1532", UsbProductId = "0256", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-03102", "Razer Blade Stealth 13", 2020) { UsbVendorId = "1532", UsbProductId = "0252", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0327", "Razer Blade Stealth 13", 2020) { UsbVendorId = "1532", UsbProductId = "0259", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0310", "Razer Blade Stealth 13", 2019) { UsbVendorId = "1532", UsbProductId = "024A", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-03135", "Razer Blade 15 Studio Edition", 2019) { UsbVendorId = "1532", UsbProductId = "024D", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0288", "Razer Blade 15 Advanced", 2019) { UsbVendorId = "1532", UsbProductId = "023A", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0281", "Razer Blade Stealth 13", 2019) { UsbVendorId = "1532", UsbProductId = "0239", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0270", "Razer Blade 15 Base", 2018) { UsbVendorId = "1532", UsbProductId = "023B", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0238", "Razer Blade 15 Advanced", 2018) { UsbVendorId = "1532", UsbProductId = "0233", SupportBasis = BladeSupportBasis.SourceReviewed },
        new("RZ09-0238", "Razer Blade 15 Advanced", 2018) { UsbVendorId = "1532", UsbProductId = "0240", SupportBasis = BladeSupportBasis.SourceReviewed },
    ];

    public static IReadOnlyList<RazerBladeModelInfo> All { get; } = Array.AsReadOnly(Models);

    /// <summary>
    /// The model a SKU or model number names. Null when none matches, or when
    /// several USB products share the number: a caller that knows the USB product
    /// must use it, and any other caller must not guess.
    /// </summary>
    public static RazerBladeModelInfo? Find(string? modelNumber) => Find(Models, modelNumber);

    internal static RazerBladeModelInfo? Find(
        IReadOnlyList<RazerBladeModelInfo> models, string? modelNumber) =>
        FindAll(models, modelNumber) is [var model] ? model : null;

    /// <summary>
    /// The model with this number and USB product. Without a matching product, what
    /// every model with the number has in common: the USB product is empty when it
    /// differs, and the result is null when the name, year or support basis differs.
    /// For names and diagnostics, never for choosing commands, drivers or an Fn profile.
    /// </summary>
    public static RazerBladeModelInfo? Describe(string? modelNumber, string? usbProductId = null)
    {
        IReadOnlyList<RazerBladeModelInfo> models = FindAll(Models, modelNumber);
        return models.SingleOrDefault(model => string.Equals(
            model.UsbProductId, usbProductId, StringComparison.OrdinalIgnoreCase)) ?? Describe(models);
    }

    internal static RazerBladeModelInfo? Describe(IReadOnlyList<RazerBladeModelInfo> models) =>
        models.Count == 1 ? models[0]
        : models.Select(model => model with { UsbProductId = string.Empty }).Distinct().ToArray() is [var common]
            ? common : null;

    /// <summary>The support basis that every model with this number has.</summary>
    public static BladeSupportBasis FindSupportBasis(string? modelNumber) =>
        FindSupportBasis(FindAll(Models, modelNumber));

    internal static BladeSupportBasis FindSupportBasis(IReadOnlyList<RazerBladeModelInfo> models) =>
        models.Select(model => model.SupportBasis).Distinct().ToArray() is [var basis]
            ? basis : BladeSupportBasis.NotEstablished;

    // The most specific model number wins: RZ09-03102 beside RZ09-0310, and
    // RZ09-03135 (the Studio Edition) beside RZ09-0313. Rows with the same number are all returned.
    private static IReadOnlyList<RazerBladeModelInfo> FindAll(
        IReadOnlyList<RazerBladeModelInfo> models, string? modelNumber)
    {
        string candidate = modelNumber?.Trim() ?? string.Empty;
        RazerBladeModelInfo[] matches = [.. models.Where(model => candidate.StartsWith(
            model.ModelNumber, StringComparison.OrdinalIgnoreCase))];
        int length = matches.Select(model => model.ModelNumber.Length).DefaultIfEmpty().Max();
        return [.. matches.Where(model => model.ModelNumber.Length == length)];
    }
}
