using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

public sealed partial class ExperimentalThermalExpansionTests
{
    [Theory]
    [InlineData(0x02A0, true, true)]
    [InlineData(0x02A0, false, false)]
    [InlineData(0x029F, true, false)]
    [InlineData(0x029D, true, false)]
    public void FunctionRowPrimaryIsExactBlade18HostIntentOnly(int productId, bool enabled, bool expected)
    {
        DeviceCapabilities caps = ExperimentalBladePort.CreateCapabilities(Model((ushort)productId), enabled);
        Assert.Equal(expected, caps.HostManagedLaptopControls.Contains(OneShotLaptopControl.FunctionKeyPrimary));
        Assert.DoesNotContain(OneShotLaptopControl.FunctionKeyPrimary, caps.OneShotLaptopControls);

    }

    // Host Gaming Mode is admitted per exact product whose own pinned sources
    // were reviewed for it. The other source-reviewed profiles below (0x024C,
    // 0x0253 and 0x0245) are not excluded for a device difference; this feature
    // has simply not been reviewed against their own pinned sources.
    [Theory]
    [InlineData(0x024B, true, true)]
    [InlineData(0x024B, false, false)]
    [InlineData(0x02A0, true, true)]
    [InlineData(0x0233, true, true)]
    [InlineData(0x0239, true, true)]
    [InlineData(0x023A, true, true)]
    [InlineData(0x023B, true, true)]
    [InlineData(0x0240, true, true)]
    [InlineData(0x024A, true, true)]
    [InlineData(0x024D, true, true)]
    [InlineData(0x0252, true, true)]
    [InlineData(0x0256, true, true)]
    [InlineData(0x0259, true, true)]
    [InlineData(0x026D, true, true)]
    [InlineData(0x026E, true, true)]
    [InlineData(0x027A, true, true)]
    [InlineData(0x029E, true, true)]
    [InlineData(0x029E, false, false)]
    // Product 737 uses the laptop's own Gaming Mode instead.
    [InlineData(0x02E1, true, false)]
    [InlineData(0x024C, true, false)]
    [InlineData(0x0253, true, false)]
    [InlineData(0x0245, true, false)]
    public void GamingModeIsHostManagedOnlyForReviewedProducts(int productId, bool enabled, bool expected)
    {
        DeviceCapabilities caps = ExperimentalBladePort.CreateCapabilities(Model((ushort)productId), enabled);
        Assert.Equal(expected, caps.HostManagedLaptopControls.Contains(OneShotLaptopControl.GamingMode));
        Assert.DoesNotContain(OneShotLaptopControl.GamingMode, caps.OneShotLaptopControls);
        if (productId != 0x02A0)
        {
            Assert.DoesNotContain(OneShotLaptopControl.FunctionKeyPrimary, caps.HostManagedLaptopControls);
        }
    }
}
