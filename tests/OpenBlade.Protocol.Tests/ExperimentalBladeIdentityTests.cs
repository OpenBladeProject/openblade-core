using System.Runtime.InteropServices;
using Microsoft.Win32;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

public sealed class ExperimentalBladeIdentityTests
{
    [Fact]
    public void EveryExperimentalProfileHasACatalogIdentityForApplicabilityReview()
    {
        foreach (ExperimentalBladeModel profile in ExperimentalBladeModels.All)
        {
            RazerBladeModelInfo model = Assert.Single(RazerBladeModelCatalog.All,
                candidate => candidate.UsbProductId == profile.ProductId.ToString("X4"));
            Assert.Equal("1532", model.UsbVendorId);
            Assert.Equal(profile.ModelNumber, model.ModelNumber);
        }
    }

    public static TheoryData<int> ModelIndices => new(Enumerable.Range(0, ExperimentalBladeModels.All.Count));

    [Theory]
    [MemberData(nameof(ModelIndices))]
    public void ExactDualRegistryIdentity_IsModelScopedWithoutInventedFirmwareValidation(int index)
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All[index];
        var registry = new Registry(model.ProductName);
        IHostIdentitySource identity = ExperimentalBladeModels.CreateIdentity(model, registry, new Platform());
        HostIdentityReadResult result = identity.ReadExactIdentity();
        Assert.NotNull(result.Evidence);
        Assert.Null(result.Failure);
        Assert.Equal(HostFirmwareCompatibility.ModelScoped, result.FirmwareCompatibility);
        Assert.Equal("unverified-local-firmware", result.Evidence.Value.BiosVersion);
    }

    public static TheoryData<int, string> IdentityMismatchCases
    {
        get
        {
            var cases = new TheoryData<int, string>();
            foreach (int index in Enumerable.Range(0, ExperimentalBladeModels.All.Count))
            {
                cases.Add(index, "SystemManufacturer");
                cases.Add(index, "SystemProductName");
            }
            return cases;
        }
    }

    [Theory]
    [MemberData(nameof(IdentityMismatchCases))]
    public void EitherRegistryMismatch_BlocksExperimentalIdentity(int index, string field)
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All[index];
        var registry = new Registry(model.ProductName) { MismatchedField = field };
        HostIdentityReadResult result = ExperimentalBladeModels.CreateIdentity(model, registry, new Platform()).ReadExactIdentity();
        Assert.Null(result.Evidence);
        Assert.Equal(HidSessionFailureKind.IdentityBlocked, result.Failure);
    }

    [Theory]
    [MemberData(nameof(ModelIndices))]
    public void NeighborModelProductName_DoesNotMatchPrefix(int index)
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All[index];
        HostIdentityReadResult result = ExperimentalBladeModels.CreateIdentity(model,
            new Registry(model.ProductName + "-other"), new Platform()).ReadExactIdentity();
        Assert.Null(result.Evidence);
    }

    [Theory]
    [InlineData(0x1532, 0x029F, 91, true)]
    [InlineData(0x1532, 0x02C6, 91, false)]
    [InlineData(0x1532, 0x029D, 91, false)]
    [InlineData(0x1111, 0x029F, 91, false)]
    [InlineData(0x1532, 0x029F, 90, false)]
    public void NativeDescriptor_RequiresExactModelPidVendorAndReportLength(int vendor, int product,
        int length, bool matches)
    {
        Assert.Equal(matches, ExperimentalBladeFactory.IsCandidateDescriptor(ExperimentalBladeModels.All[0],
            new((ushort)vendor, (ushort)product, 0xFF00, 3, (ushort)length)));
    }

    [Theory]
    [InlineData(0x0234, "Blade Pro 17 (2019)")]
    [InlineData(0x024C, "Blade Pro 17 (Fall 2019)")]
    [InlineData(0x024B, "Blade 15 Advanced Model - Late 2019")]
    [InlineData(0x0276, "Blade 15 Advanced Model (Mid 2021) - RZ09-0409")]
    [InlineData(0x0279, "Blade 17 (Mid 2021) - RZ09-0406")]
    [InlineData(0x0270, "Blade 14 - RZ09-0370")]
    [InlineData(0x028C, "Blade 14 (2022) - RZ09-0427")]
    [InlineData(0x028A, "Blade 15 (2022) - RZ09-0421")]
    [InlineData(0x028B, "Blade 17 (2022) - RZ09-0423")]
    [InlineData(0x0245, "Blade")]
    [InlineData(0x0246, "Blade 15 Mid 2019-Base")]
    [InlineData(0x0253, "Blade 15 Advanced Model (Early 2020) - RZ09-033")]
    [InlineData(0x0268, "Blade 15 Base Model (Late 2020)")]
    [InlineData(0x026F, "Blade 15 Base Model (Early 2021) - RZ09-0369")]
    public void EarlyProfiles_UseDmiExactNameAndRejectSiblingDescriptors(int product, string expectedName)
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == product);
        Assert.Equal(expectedName, model.ProductName);
        Assert.True(ExperimentalBladeFactory.IsCandidateDescriptor(model, new(0x1532, (ushort)product, 0xFF00, 3, 91)));
        foreach (ExperimentalBladeModel other in ExperimentalBladeModels.All.Where(item => item != model))
        {
            Assert.False(ExperimentalBladeFactory.IsCandidateDescriptor(model, new(0x1532, other.ProductId, 0xFF00, 3, 91)));
        }
        Assert.False(ExperimentalBladeFactory.IsCandidateDescriptor(model, new(0x1111, (ushort)product, 0xFF00, 3, 91)));
        Assert.False(ExperimentalBladeFactory.IsCandidateDescriptor(model, new(0x1532, (ushort)product, 0xFF00, 3, 90)));
    }

    // RZ09-0313 is admitted only for its exact product name from the issue 1081
    // identity report and BIOS 1.05 DMI table; the Late 2019 Studio Edition shares
    // that BIOS under another name and stays blocked, as do sibling spellings.
    [Theory]
    [InlineData("Blade 15 Studio Edition - Late 2019")]
    [InlineData("Blade 15 Advanced Model (Late 2019)")]
    [InlineData("Blade")]
    public void Rz090313_RejectsSiblingProductNames(string productName)
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == 0x024B);
        HostIdentityReadResult result = ExperimentalBladeModels.CreateIdentity(
            model, new Registry(productName), new Platform()).ReadExactIdentity();
        Assert.Null(result.Evidence);
        Assert.Equal(HidSessionFailureKind.IdentityBlocked, result.Failure);
    }

    private sealed class Registry(string productName) : IRegistryValueSource
    {
        internal string? MismatchedField { get; init; }

        public object? Read(RegistryHive hive, RegistryView view, string key, string valueName)
        {
            if (valueName == MismatchedField && key.Contains("SystemInformation", StringComparison.Ordinal))
            {
                return "wrong";
            }
            return valueName switch
            {
                "SystemManufacturer" => "Razer",
                "SystemProductName" => productName,
                "SystemSKU" => "regional-sku-diagnostic-only",
                "BIOSVersion" => "unverified-local-firmware",
                _ => null,
            };
        }
    }

    private sealed class Platform : IWindowsPlatformEvidenceSource
    {
        public WindowsPlatformEvidence Read() => new(true, true, new Version(10, 0, 26200), Architecture.X64);
    }
}
