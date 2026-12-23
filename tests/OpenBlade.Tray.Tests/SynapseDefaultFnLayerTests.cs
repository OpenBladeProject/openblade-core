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
    public void EveryAdmittedModelHasExactlyOneFnLayerProfile()
    {
        foreach (RazerBladeModelInfo model in RazerBladeModelCatalog.All)
        {
            Assert.Single(
                SynapseDefaultFnLayerCatalog.All,
                profile => profile.UsbProductId == model.UsbProductId);
        }
        Assert.Equal(RazerBladeModelCatalog.All.Count, SynapseDefaultFnLayerCatalog.All.Count);
    }

    [Theory]
    [InlineData("RZ09-0581", "02E0", 736)]
    [InlineData("RZ09-0528", "02C6", 710)]
    public void DriverModeModelsLeaveTheirFunctionRowToDriverMode(
        string model, string productId, int synapseProduct)
    {
        SynapseDefaultFnLayerProfile profile = SynapseDefaultFnLayerCatalog.Find(model)!;
        Assert.True(profile.DriverModeOwnsFunctionRow);
        Assert.Equal(productId, profile.UsbProductId);
        Assert.Equal(synapseProduct, profile.SynapseProductId);
        Assert.Equal(SynapseDefaultFnShortcuts.DriverMode, profile.Shortcuts);
        Assert.False(profile.Allows(SynapseDefaultFnShortcuts.FunctionRow));
        Assert.False(profile.Allows(SynapseDefaultFnShortcuts.Insert));
        Assert.True(profile.Allows(SynapseDefaultFnShortcuts.Navigation));
        Assert.True(profile.Allows(
            SynapseDefaultFnShortcuts.Performance
            | SynapseDefaultFnShortcuts.RefreshRate
            | SynapseDefaultFnShortcuts.Touchpad));
        Assert.Same(profile, SynapseDefaultFnLayerCatalog.FindByUsbProductId(productId.ToLowerInvariant()));
    }

    [Fact]
    public void OnlyDriverModeModelsLeaveTheirFunctionRow()
    {
        Assert.Equal(
            [RazerBladeModelCatalog.Rz090528ModelNumber, RazerBladeModelCatalog.OpenBladeTargetModelNumber],
            SynapseDefaultFnLayerCatalog.All
                .Where(profile => profile.DriverModeOwnsFunctionRow)
                .Select(profile => profile.ModelNumber));
        Assert.All(
            SynapseDefaultFnLayerCatalog.All.Where(profile => !profile.DriverModeOwnsFunctionRow),
            profile => Assert.True(profile.Allows(SynapseDefaultFnShortcuts.FunctionRow)));
    }

    [Fact]
    public void ProfilesBindTheAdmittedHidIdentityAndOneSynapseProductEach()
    {
        foreach (SynapseDefaultFnLayerProfile profile in SynapseDefaultFnLayerCatalog.All)
        {
            RazerBladeModelInfo model = Assert.Single(
                RazerBladeModelCatalog.All,
                candidate => candidate.UsbProductId == profile.UsbProductId);
            Assert.Equal("1532", model.UsbVendorId);
            Assert.Equal(model.ModelNumber, profile.ModelNumber);
            // Every product defines the arrow defaults; Driver mode owns the
            // RZ09-0581 and RZ09-0528 function row instead of this layer.
            Assert.True(profile.Allows(SynapseDefaultFnShortcuts.Navigation), profile.ModelNumber);
            Assert.Equal(
                !profile.DriverModeOwnsFunctionRow,
                profile.Allows(SynapseDefaultFnShortcuts.FunctionRow));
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
    [InlineData("RZ09-0281", false, true)]
    [InlineData("RZ09-0288", false, true)]
    [InlineData("RZ09-0270", false, false)]
    [InlineData("RZ09-0310", false, true)]
    [InlineData("RZ09-03135", false, false)]
    [InlineData("RZ09-03102", false, true)]
    [InlineData("RZ09-0329", false, false)]
    [InlineData("RZ09-0327", false, true)]
    [InlineData("RZ09-0367", false, true)]
    [InlineData("RZ09-0368", false, false)]
    [InlineData("RZ09-0410", false, false)]
    [InlineData("RZ09-0485", true, true)]
    [InlineData("RZ09-0582", true, false)]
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
    public void ASharedModelNumberSelectsNoProfileUntilTheUsbProductIsKnown()
    {
        // 0233 and 0240 are both RZ09-0238, and the status names only the number.
        Assert.Null(SynapseDefaultFnLayerCatalog.Find("RZ09-0238"));
        Assert.Equal(563, SynapseDefaultFnLayerCatalog.FindByUsbProductId("0233")!.SynapseProductId);
        Assert.Equal(576, SynapseDefaultFnLayerCatalog.FindByUsbProductId("0240")!.SynapseProductId);
    }

    [Fact]
    public void FindUsesTheCatalogModelNormalizationAndExcludesSeparateOwners()
    {
        Assert.Equal("RZ09-0483", SynapseDefaultFnLayerCatalog.Find(" rz09-0483x4 ")?.ModelNumber);
        Assert.Equal(
            RazerBladeModelCatalog.OpenBladeTargetModelNumber,
            SynapseDefaultFnLayerCatalog.Find(RazerBladeModelCatalog.OpenBladeTargetModelNumber)?.ModelNumber);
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
    public void ProfiledUsbProductIdsCoverEveryLaptopKeyboard()
    {
        Assert.True(SynapseDefaultFnLayerCatalog.IsProfiledUsbProductId("029F"));
        Assert.True(SynapseDefaultFnLayerCatalog.IsProfiledUsbProductId("02a0"));
        Assert.True(SynapseDefaultFnLayerCatalog.IsProfiledUsbProductId("02E0"));
        Assert.True(SynapseDefaultFnLayerCatalog.IsProfiledUsbProductId("02C6"));
        Assert.False(SynapseDefaultFnLayerCatalog.IsProfiledUsbProductId("0F43"));
        Assert.False(SynapseDefaultFnLayerCatalog.IsProfiledUsbProductId(null));
        Assert.Null(SynapseDefaultFnLayerCatalog.FindByUsbProductId(null));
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
        Assert.True(Rz09_0581PerformanceShortcutRawHidInput.TryCreateTrigger(
            [0x04, 0x0A, 0xD3, 0x00],
            ref functionPressed,
            ref dedicatedPressed,
            out _));
        Assert.True(functionPressed);
    }
}
