using OpenBlade.Contracts;

namespace OpenBlade.Tray.Tests;

public sealed class SynapseDefaultFnLayerTests
{
    [Theory]
    [InlineData(0x0A)]
    [InlineData(0x0B)]
    public void FnIsHeldInEverySlotOfEveryVendorParsedLength(byte key)
    {
        for (int length = 2; length <= SynapseRazerKeyReport.MaximumLength; length++)
        {
            for (int slot = 1; slot < length; slot++)
            {
                byte[] report = new byte[length];
                report[0] = SynapseRazerKeyReport.ReportId;
                report[slot] = key;
                Assert.True(SynapseRazerKeyReport.IsFunctionHeld(report));
            }
        }
    }

    [Fact]
    public void FnIsNotHeldOutsideTheRazerKeyReport()
    {
        Assert.False(SynapseRazerKeyReport.IsFunctionHeld([]));
        Assert.False(SynapseRazerKeyReport.IsFunctionHeld([0x04]));
        Assert.False(SynapseRazerKeyReport.IsFunctionHeld([0x04, 0x00, 0x13]));
        Assert.False(SynapseRazerKeyReport.IsFunctionHeld([0x05, 0x0A, 0x00]));
        // The report-ID byte is not a key slot.
        Assert.False(SynapseRazerKeyReport.IsFunctionHeld([0x0A, 0x00, 0x00]));
        byte[] oversized = new byte[SynapseRazerKeyReport.MaximumLength + 1];
        oversized[0] = SynapseRazerKeyReport.ReportId;
        oversized[1] = SynapseRazerKeyReport.FunctionKeyId;
        Assert.False(SynapseRazerKeyReport.IsFunctionHeld(oversized));
    }

    [Fact]
    public void ContainsKeyTreatsTheReportAsAnUnorderedSet()
    {
        Assert.True(SynapseRazerKeyReport.ContainsKey([0x04, 0x0A, 0xD3], 0xD3));
        Assert.True(SynapseRazerKeyReport.ContainsKey([0x04, 0xD3, 0x0A], 0xD3));
        Assert.False(SynapseRazerKeyReport.ContainsKey([0x04, 0x0A, 0x00], 0x00));
        Assert.False(SynapseRazerKeyReport.ContainsKey([0x01, 0xD3, 0x00], 0xD3));
    }

    [Fact]
    public void EveryAdmittedModelHasExactlyOneFnLayerOwner()
    {
        foreach (RazerBladeModelInfo model in RazerBladeModelCatalog.All)
        {
            bool profiled = SynapseDefaultFnLayerCatalog.All.Any(
                profile => profile.ModelNumber == model.ModelNumber);
            bool separate = SynapseDefaultFnLayerCatalog.SeparatelyOwnedModels
                .ContainsKey(model.ModelNumber);
            Assert.True(profiled ^ separate, model.ModelNumber);
        }
        Assert.Equal(
            RazerBladeModelCatalog.All.Count,
            SynapseDefaultFnLayerCatalog.All.Count
                + SynapseDefaultFnLayerCatalog.SeparatelyOwnedModels.Count);
    }

    [Fact]
    public void ProfilesBindTheAdmittedHidIdentityAndOneSynapseProductEach()
    {
        foreach (SynapseDefaultFnLayerProfile profile in SynapseDefaultFnLayerCatalog.All)
        {
            RazerBladeModelInfo model = Assert.Single(
                RazerBladeModelCatalog.All,
                candidate => candidate.ModelNumber == profile.ModelNumber);
            Assert.Equal("1532", model.UsbVendorId);
            Assert.Equal(model.UsbProductId, profile.UsbProductId);
            Assert.True(profile.Allows(SynapseDefaultFnShortcuts.Legacy), profile.ModelNumber);
        }
        Assert.Equal(
            SynapseDefaultFnLayerCatalog.All.Count,
            SynapseDefaultFnLayerCatalog.All.Select(profile => profile.SynapseProductId).Distinct().Count());
    }

    [Theory]
    [InlineData("RZ09-0483", true, true)]
    [InlineData("RZ09-0370", false, true)]
    [InlineData("RZ09-0287", false, false)]
    [InlineData("RZ09-0529", true, false)]
    [InlineData("RZ09-0484", true, true)]
    public void ProfilesFollowTheirProductsDefaultAssignments(
        string modelNumber,
        bool performanceRefreshAndTouchpad,
        bool insert)
    {
        SynapseDefaultFnLayerProfile profile = Assert.IsType<SynapseDefaultFnLayerProfile>(
            SynapseDefaultFnLayerCatalog.Find(modelNumber));
        Assert.Equal(performanceRefreshAndTouchpad, profile.Allows(SynapseDefaultFnShortcuts.Performance));
        Assert.Equal(performanceRefreshAndTouchpad, profile.Allows(SynapseDefaultFnShortcuts.RefreshRate));
        Assert.Equal(performanceRefreshAndTouchpad, profile.Allows(SynapseDefaultFnShortcuts.Touchpad));
        Assert.Equal(insert, profile.Allows(SynapseDefaultFnShortcuts.Insert));
    }

    [Fact]
    public void FindUsesTheCatalogModelNormalizationAndExcludesSeparateOwners()
    {
        Assert.Equal("RZ09-0483", SynapseDefaultFnLayerCatalog.Find(" rz09-0483x4 ")?.ModelNumber);
        Assert.Null(SynapseDefaultFnLayerCatalog.Find(RazerBladeModelCatalog.OpenBladeTargetModelNumber));
        Assert.Null(SynapseDefaultFnLayerCatalog.Find(RazerBladeModelCatalog.Rz090528ModelNumber));
        Assert.Null(SynapseDefaultFnLayerCatalog.Find("RZ09-9999"));
        Assert.Null(SynapseDefaultFnLayerCatalog.Find(null));
    }

    [Fact]
    public void OnlyTheBlade18PinsAReportLength()
    {
        SynapseDefaultFnLayerProfile blade18 = SynapseDefaultFnLayerCatalog.Find("RZ09-0484")!;
        Assert.True(blade18.AcceptsReportLength(16));
        Assert.False(blade18.AcceptsReportLength(15));
        Assert.Single(SynapseDefaultFnLayerCatalog.All, profile => profile.ReportLength is not null);

        SynapseDefaultFnLayerProfile blade16 = SynapseDefaultFnLayerCatalog.Find("RZ09-0483")!;
        Assert.False(blade16.AcceptsReportLength(1));
        Assert.True(blade16.AcceptsReportLength(2));
        Assert.True(blade16.AcceptsReportLength(64));
        Assert.False(blade16.AcceptsReportLength(65));
    }

    [Theory]
    [InlineData(@"\\?\HID#VID_1532&PID_029F&MI_02&Col01#8&1&0&0000#{4d1e55b2}", "029F")]
    [InlineData(@"\\?\hid#vid_1532&pid_029f&mi_00#7&2&0&0000#{884b96c3}", "029F")]
    [InlineData(@"\\?\HID#VID_1532&PID_02A0#7&2&0&0000", "02A0")]
    [InlineData(@"HID\VID_1532&PID_02A0\7&2", "02A0")]
    [InlineData(@"VID_1532&PID_02A0", "02A0")]
    public void ReadsTheExactRazerProductId(string path, string expected)
    {
        Assert.True(SynapseDefaultFnLayerCatalog.TryReadRazerProductId(path, out string productId));
        Assert.Equal(expected, productId);
    }

    [Theory]
    [InlineData(null)]
    [InlineData("")]
    [InlineData(@"\\?\HID#VID_046D&PID_C52B&MI_00#7&2")]
    [InlineData(@"\\?\HID#VID_1532&PID_029F0&MI_00#7&2")]
    [InlineData(@"\\?\HID#VID_1532&PID_02G0&MI_00#7&2")]
    [InlineData(@"\\?\HID#VID_1532&PID_02")]
    [InlineData(@"\\?\HID#VID_1532&PID_029F#VID_1532&PID_02A0")]
    public void RejectsPathsWithoutOneExactRazerProductId(string? path)
    {
        Assert.False(SynapseDefaultFnLayerCatalog.TryReadRazerProductId(path, out string productId));
        Assert.Empty(productId);
    }

    [Fact]
    public void ProfiledUsbProductIdsExcludeSeparatelyOwnedKeyboards()
    {
        Assert.True(SynapseDefaultFnLayerCatalog.IsProfiledUsbProductId("029F"));
        Assert.True(SynapseDefaultFnLayerCatalog.IsProfiledUsbProductId("02a0"));
        Assert.False(SynapseDefaultFnLayerCatalog.IsProfiledUsbProductId("02E0"));
        Assert.False(SynapseDefaultFnLayerCatalog.IsProfiledUsbProductId("02C6"));
        Assert.False(SynapseDefaultFnLayerCatalog.IsProfiledUsbProductId(null));
    }

    [Fact]
    public void ProfileDevicePathMatchesOnlyThatProfilesProduct()
    {
        SynapseDefaultFnLayerProfile blade16 = SynapseDefaultFnLayerCatalog.Find("RZ09-0483")!;
        Assert.True(SynapseDefaultFnLayerCatalog.IsProfileDevicePath(
            @"\\?\HID#VID_1532&PID_029F&MI_02&Col01#8&1", blade16));
        Assert.False(SynapseDefaultFnLayerCatalog.IsProfileDevicePath(
            @"\\?\HID#VID_1532&PID_02A0&MI_02&Col01#8&1", blade16));
        Assert.False(SynapseDefaultFnLayerCatalog.IsProfileDevicePath(
            @"\\?\HID#VID_1532&PID_029F&MI_02&Col01#8&1", null));
    }

    [Fact]
    public void FnLayerSpecialKeysUseTheHeldKeySet()
    {
        bool fn = false;
        Span<bool> pressed = stackalloc bool[5];
        Assert.True(RazerBladeFnLayerSpecialKeyInput.TryCreateTrigger(
            [0x04, 0x03, 0x0A, 0x00], ref fn, pressed, out SpecialKeySlot slot));
        Assert.True(fn);
        Assert.Equal(SpecialKeySlot.M3, slot);
        Assert.False(RazerBladeFnLayerSpecialKeyInput.TryCreateTrigger(
            [0x04, 0x0B, 0x03, 0x00], ref fn, pressed, out _));
        Assert.False(RazerBladeFnLayerSpecialKeyInput.TryCreateTrigger(
            [0x04, 0x03, 0x00, 0x00], ref fn, pressed, out _));
        Assert.False(fn);
    }

    [Fact]
    public void DedicatedPerformanceKeyIsRecognizedInAnySlot()
    {
        bool functionPressed = false;
        bool dedicatedPressed = false;
        bool functionPPressed = false;
        Assert.True(Rz09_0581PerformanceShortcutRawHidInput.TryCreateTrigger(
            [0x04, 0x0A, 0xD3, 0x00],
            ref functionPressed,
            ref dedicatedPressed,
            ref functionPPressed,
            out _));
        Assert.True(functionPressed);
    }
}
