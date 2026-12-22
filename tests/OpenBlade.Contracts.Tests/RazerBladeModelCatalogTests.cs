using OpenBlade.Contracts;

namespace OpenBlade.Contracts.Tests;

public sealed class RazerBladeModelCatalogTests
{
    [Fact]
    public void Catalog_SeparatesOfficialSupportFromPhysicalValidation()
    {
        Assert.Equal(40, RazerBladeModelCatalog.All.Count);
        Assert.Equal(38, RazerBladeModelCatalog.All.Count(model => model.SupportBasis == BladeSupportBasis.SourceReviewed));
        Assert.All(RazerBladeModelCatalog.All, model => Assert.True(model.IsOfficiallySupported));
        Assert.Equal(new[] { "RZ09-0528", "RZ09-0581" }, RazerBladeModelCatalog.All
            .Where(model => model.HasPhysicalValidation)
            .Select(model => model.ModelNumber).Order(StringComparer.Ordinal));
        Assert.All(RazerBladeModelCatalog.All.Where(model => !model.HasPhysicalValidation),
            model => Assert.Equal(BladeSupportBasis.SourceReviewed, model.SupportBasis));

        var unknown = new RazerBladeModelInfo("RZ09-9999", "Unknown", 2026);
        Assert.False(unknown.IsOfficiallySupported);
        Assert.False(unknown.HasPhysicalValidation);
    }

    [Theory]
    [InlineData("RZ09-0483", true, "Supported", BladeSupportBasis.SourceReviewed, "Pending")]
    [InlineData("RZ09-0301", true, "Supported", BladeSupportBasis.SourceReviewed, "Pending")]
    [InlineData("RZ09-0528", true, "Supported", BladeSupportBasis.PhysicallyValidated, "Validated")]
    [InlineData("RZ09-0483", false, "NotEstablished", BladeSupportBasis.NotEstablished, "NotEstablished")]
    [InlineData("RZ09-9999", true, "NotEstablished", BladeSupportBasis.NotEstablished, "NotEstablished")]
    public void Diagnostics_KeepSupportAndPhysicalEvidenceSeparate(
        string modelNumber, bool detected, string status, BladeSupportBasis basis, string physicalValidation)
    {
        var diagnostics = new DiagnosticExperimentalSupport(modelNumber, "pinned source", detected, true, [])
        {
            FeatureEvidence = [new("Lighting", "SourceBackedExtrapolationWithoutRgbReadback", ["pinned source"])],
        };

        Assert.Equal(status, diagnostics.SupportStatus);
        Assert.Equal(basis, diagnostics.SupportBasis);
        Assert.Equal(physicalValidation, diagnostics.PhysicalValidation);
        Assert.True(diagnostics.WritesPaused);
        Assert.Equal("SourceBackedExtrapolationWithoutRgbReadback", Assert.Single(diagnostics.FeatureEvidence).Basis);
        Assert.Equal("NotEstablished", DiagnosticExperimentalSupport.NotDetected.SupportStatus);
    }

    [Theory]
    [InlineData("RZ09-0581")]
    [InlineData("RZ09-05819EN4")]
    [InlineData("rz09-05819en4")]
    public void Find_RecognizesSupportedModelFamilyAndFullSku(string modelNumber)
    {
        RazerBladeModelInfo model = Assert.IsType<RazerBladeModelInfo>(
            RazerBladeModelCatalog.Find(modelNumber));

        Assert.Equal("RZ09-0581", model.ModelNumber);
        Assert.Equal("Razer Blade 16", model.ProductName);
        Assert.Equal(2026, model.ModelYear);
        Assert.Equal("1532", model.UsbVendorId);
        Assert.Equal("02E0", model.UsbProductId);
        Assert.Equal("Razer Blade 16 (2026)", model.DisplayName);
    }

    [Theory]
    [InlineData("RZ09-0528")]
    [InlineData("RZ09-05289EN4")]
    [InlineData("rz09-05289en4")]
    public void Find_RecognizesRz090528FamilyAndFullSku(string modelNumber)
    {
        RazerBladeModelInfo model = Assert.IsType<RazerBladeModelInfo>(
            RazerBladeModelCatalog.Find(modelNumber));

        Assert.Equal("RZ09-0528", model.ModelNumber);
        Assert.Equal("Razer Blade 16", model.ProductName);
        Assert.Equal(2025, model.ModelYear);
        Assert.Equal("1532", model.UsbVendorId);
        Assert.Equal("02C6", model.UsbProductId);
        Assert.Equal("Razer Blade 16 (2025)", model.DisplayName);
    }

    [Fact]
    public void Find_RecognizesBlade18Identity()
    {
        RazerBladeModelInfo model = Assert.IsType<RazerBladeModelInfo>(
            RazerBladeModelCatalog.Find("RZ09-0484"));
        Assert.Equal("Razer Blade 18", model.ProductName);
        Assert.Equal(2023, model.ModelYear);
        Assert.Equal("1532", model.UsbVendorId);
        Assert.Equal("02A0", model.UsbProductId);
    }

    [Theory]
    [InlineData("RZ09-0301", "Razer Blade 15 Advanced", 2019, "0245")]
    [InlineData("RZ09-0300", "Razer Blade 15 Base", 2019, "0246")]
    [InlineData("RZ09-0409", "Razer Blade 15 Advanced", 2021, "0276")]
    [InlineData("RZ09-0406", "Razer Blade 17", 2021, "0279")]
    [InlineData("RZ09-0287", "Razer Blade Pro 17", 2019, "0234")]
    [InlineData("RZ09-0314", "Razer Blade Pro 17", 2019, "024C")]
    [InlineData("RZ09-0313", "Razer Blade 15 Advanced", 2019, "024B")]
    [InlineData("RZ09-0330", "Razer Blade 15 Advanced", 2020, "0253")]
    [InlineData("RZ09-0351", "Razer Blade 15 Base", 2020, "0268")]
    [InlineData("RZ09-0369", "Razer Blade 15 Base", 2021, "026F")]
    [InlineData("RZ09-0370", "Razer Blade 14", 2021, "0270")]
    [InlineData("RZ09-0427", "Razer Blade 14", 2022, "028C")]
    [InlineData("RZ09-0421", "Razer Blade 15", 2022, "028A")]
    [InlineData("RZ09-0423", "Razer Blade 17", 2022, "028B")]
    [InlineData("RZ09-0281", "Razer Blade Stealth 13", 2019, "0239")]
    [InlineData("RZ09-0288", "Razer Blade 15 Advanced", 2019, "023A")]
    [InlineData("RZ09-0270", "Razer Blade 15 Base", 2018, "023B")]
    [InlineData("RZ09-0310", "Razer Blade Stealth 13", 2019, "024A")]
    [InlineData("RZ09-03135", "Razer Blade 15 Studio Edition", 2019, "024D")]
    [InlineData("RZ09-03102", "Razer Blade Stealth 13", 2020, "0252")]
    [InlineData("RZ09-0329", "Razer Blade Pro 17", 2020, "0256")]
    [InlineData("RZ09-0327", "Razer Blade Stealth 13", 2020, "0259")]
    [InlineData("RZ09-0367", "Razer Blade 15 Advanced", 2021, "026D")]
    [InlineData("RZ09-0368", "Razer Blade Pro 17", 2021, "026E")]
    [InlineData("RZ09-0410", "Razer Blade 15 Base", 2021, "027A")]
    [InlineData("RZ09-0485", "Razer Blade 15", 2023, "029E")]
    [InlineData("RZ09-0582", "Razer Blade 18", 2026, "02E1")]
    public void Find_RecognizesAdditionalSourceReviewedIdentities(
        string modelNumber, string productName, int year, string productId)
    {
        RazerBladeModelInfo model = Assert.IsType<RazerBladeModelInfo>(
            RazerBladeModelCatalog.Find(modelNumber));

        Assert.Equal(modelNumber, model.ModelNumber);
        Assert.Equal(productName, model.ProductName);
        Assert.Equal(year, model.ModelYear);
        Assert.Equal("1532", model.UsbVendorId);
        Assert.Equal(productId, model.UsbProductId);
        Assert.Equal(BladeSupportBasis.SourceReviewed, model.SupportBasis);
        Assert.True(model.IsOfficiallySupported);
        Assert.False(model.HasPhysicalValidation);
    }

    [Theory]
    [InlineData(null)]
    [InlineData("")]
    [InlineData("RZ09-9999")]
    [InlineData("RZ09-0312")]
    [InlineData("RZ09-0357")]
    public void Find_RejectsMissingOrUnsupportedModels(string? modelNumber)
    {
        Assert.Null(RazerBladeModelCatalog.Find(modelNumber));
    }

    // Two laptops whose SKU begins with another laptop's number have the longer
    // number as their own.
    [Theory]
    [InlineData(" rz09-03135 ", "024D")]
    [InlineData("RZ09-03135EN2", "024D")]
    [InlineData("RZ09-03137EN2", "024B")]
    [InlineData("RZ09-03102EN2", "0252")]
    [InlineData("RZ09-03101EN2", "024A")]
    public void Find_PrefersTheLongerModelNumber(string sku, string productId)
    {
        Assert.Equal(productId, RazerBladeModelCatalog.Find(sku)?.UsbProductId);
    }

    // 1532:0233 and 1532:0240 are both RZ09-0238, so the number alone names neither.
    [Fact]
    public void Find_NamesNeitherLaptopWithTheNumberRz090238()
    {
        Assert.Equal(["0233", "0240"], RazerBladeModelCatalog.All
            .Where(model => model.ModelNumber == "RZ09-0238").Select(model => model.UsbProductId));
        Assert.Null(RazerBladeModelCatalog.Find("RZ09-0238"));
        Assert.Null(RazerBladeModelCatalog.Find("RZ09-02386EN2"));
        Assert.Equal(BladeSupportBasis.SourceReviewed, RazerBladeModelCatalog.FindSupportBasis("RZ09-02386EN2"));
    }

    [Theory]
    [InlineData("RZ09-0238", null, "")]
    [InlineData("RZ09-02386EN2", null, "")]
    [InlineData("RZ09-02386EN2", "0233", "0233")]
    [InlineData("RZ09-02386EN2", "0240", "0240")]
    [InlineData("RZ09-02386EN2", "0245", "")]
    [InlineData("RZ09-0581", "0240", "02E0")]
    public void Describe_KeepsTheUsbProductUnknownUntilItIsGiven(
        string modelNumber, string? usbProductId, string expectedProductId)
    {
        RazerBladeModelInfo model = Assert.IsType<RazerBladeModelInfo>(
            RazerBladeModelCatalog.Describe(modelNumber, usbProductId));

        Assert.Equal(modelNumber[..9], model.ModelNumber);
        Assert.Equal(expectedProductId, model.UsbProductId);
        Assert.Equal("1532", model.UsbVendorId);
        Assert.True(model.IsOfficiallySupported);
        if (modelNumber.StartsWith("RZ09-0238", StringComparison.Ordinal))
        {
            Assert.Equal("Razer Blade 15 Advanced (2018)", model.DisplayName);
            Assert.False(model.HasPhysicalValidation);
        }
    }

    [Fact]
    public void Describe_IsNullWhenLaptopsWithOneNumberDiffer()
    {
        RazerBladeModelInfo row = RazerBladeModelCatalog.Find("RZ09-0313")!;
        RazerBladeModelInfo sibling = row with { UsbProductId = "024D" };

        Assert.Equal(row with { UsbProductId = string.Empty }, RazerBladeModelCatalog.Describe([row, sibling]));
        Assert.Null(RazerBladeModelCatalog.Describe([row, sibling with { ProductName = "Other" }]));
        Assert.Null(RazerBladeModelCatalog.Describe([row, sibling with { ModelYear = 2000 }]));
        Assert.Null(RazerBladeModelCatalog.Describe(
            [row, sibling with { SupportBasis = BladeSupportBasis.PhysicallyValidated }]));
        Assert.Null(RazerBladeModelCatalog.Describe("RZ09-9999", "0233"));
        Assert.Null(RazerBladeModelCatalog.Describe(null, null));
    }

    // Rows for this test only: what happens when two laptops share a number, and
    // when one of them has a longer number.
    [Theory]
    [InlineData("RZ09-0310", "RZ09-03102", "RZ09-03102EN2", "0252")]
    [InlineData("RZ09-0310", "RZ09-03102", " rz09-03101 ", "024A")]
    [InlineData("RZ09-0310", "RZ09-0310", "RZ09-03102EN2", null)]
    [InlineData("RZ09-0313", "RZ09-03135", "RZ09-03135EN2", "024D")]
    [InlineData("RZ09-0313", "RZ09-03135", "RZ09-03137EN2", "024B")]
    [InlineData("RZ09-0313", "RZ09-0313", "RZ09-03137EN2", null)]
    public void Find_NeverChoosesBetweenLaptopsWithOneNumber(
        string firstNumber, string secondNumber, string sku, string? expectedProductId)
    {
        RazerBladeModelInfo[] rows = firstNumber == "RZ09-0310"
            ? [Row(firstNumber, "024A"), Row(secondNumber, "0252")]
            : [Row(firstNumber, "024B"), Row(secondNumber, "024D")];

        Assert.Equal(expectedProductId, RazerBladeModelCatalog.Find(rows, sku)?.UsbProductId);

        static RazerBladeModelInfo Row(string number, string productId) =>
            new(number, number, 2020) { UsbVendorId = "1532", UsbProductId = productId };
    }

    [Fact]
    public void FindSupportBasis_IsKnownOnlyWhenEveryLaptopWithTheNumberAgrees()
    {
        RazerBladeModelInfo row = RazerBladeModelCatalog.Find("RZ09-0313")!;
        RazerBladeModelInfo sibling = row with { UsbProductId = "024D" };

        Assert.Equal(BladeSupportBasis.SourceReviewed, RazerBladeModelCatalog.FindSupportBasis([row, sibling]));
        Assert.Equal(BladeSupportBasis.NotEstablished, RazerBladeModelCatalog.FindSupportBasis(
            [row, sibling with { SupportBasis = BladeSupportBasis.PhysicallyValidated }]));
        Assert.Equal(BladeSupportBasis.NotEstablished, RazerBladeModelCatalog.FindSupportBasis("RZ09-9999"));
    }

    [Theory]
    [InlineData("RZ09-03137")]
    [InlineData("rz09-03137")]
    [InlineData("RZ09-03138")]
    public void Find_ResolvesRz090313AdvancedSkus(string modelNumber)
    {
        RazerBladeModelInfo model = Assert.IsType<RazerBladeModelInfo>(
            RazerBladeModelCatalog.Find(modelNumber));

        Assert.Equal("RZ09-0313", model.ModelNumber);
        Assert.Equal("024B", model.UsbProductId);
    }
}
