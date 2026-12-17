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

    [Theory]
    [InlineData(0x024B, true, true)]
    [InlineData(0x024B, false, false)]
    [InlineData(0x024C, true, false)]
    [InlineData(0x0253, true, false)]
    public void GamingModeIsHostManagedOnlyForRz090313(int productId, bool enabled, bool expected)
    {
        DeviceCapabilities caps = ExperimentalBladePort.CreateCapabilities(Model((ushort)productId), enabled);
        Assert.Equal(expected, caps.HostManagedLaptopControls.Contains(OneShotLaptopControl.GamingMode));
        Assert.DoesNotContain(OneShotLaptopControl.GamingMode, caps.OneShotLaptopControls);
        Assert.DoesNotContain(OneShotLaptopControl.FunctionKeyPrimary, caps.HostManagedLaptopControls);
    }
}
