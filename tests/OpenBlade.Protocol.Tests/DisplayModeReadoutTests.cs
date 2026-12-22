using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

public sealed class DisplayModeReadoutTests
{
    [Fact]
    public void ExactModels_MatchTheReviewedTable()
    {
        // Model, product, guidance, panel labels, and whether 0D/8F bit 0x02 gates the panel.
        (string, int, NvidiaControlPanelGuidance, string?, string?, bool)[] expected =
        [
            ("RZ09-0330", 0x0253, NvidiaControlPanelGuidance.WithDynamicSwitchExceptDedicated, null, null, false),
            ("RZ09-0421", 0x028A, NvidiaControlPanelGuidance.WithDynamicSwitchExceptDedicated, null, null, false),
            ("RZ09-0423", 0x028B, NvidiaControlPanelGuidance.WithDynamicSwitchExceptDedicated, null, null, false),
            ("RZ09-0427", 0x028C, NvidiaControlPanelGuidance.WithDynamicSwitchExceptDedicated, null, null, false),
            ("RZ09-0484", 0x02A0, NvidiaControlPanelGuidance.Always, "3840x2400@120", "1920x1200@240", true),
            ("RZ09-0508", 0x02B6, NvidiaControlPanelGuidance.Never, null, null, false),
            ("RZ09-0510", 0x02B7, NvidiaControlPanelGuidance.Always, "3840x2400@120", "1920x1200@240", true),
            ("RZ09-0509", 0x02B8, NvidiaControlPanelGuidance.Always, null, null, false),
            ("RZ09-0529", 0x02C7, NvidiaControlPanelGuidance.WithDynamicSwitch, "3840x2400@240", "1920x1200@440", false),
        ];

        Assert.Equal(expected, ExperimentalBladeModels.All
            .Where(model => DisplayModeProtocol.Find(model.ProductId) is not null)
            .OrderBy(model => model.ProductId)
            .Select(model =>
            {
                DisplayModeContract contract = DisplayModeProtocol.Find(model.ProductId)!;
                return (model.ModelNumber, (int)model.ProductId, contract.Guidance,
                    Label(contract.HighResolutionMode), Label(contract.HighRefreshMode), contract.RequiresMiniLedPanel);
            }));
        Assert.Equal(expected.Length, DisplayModeProtocol.All.Count);
        // The two physically validated models keep their own backends and gain nothing here.
        Assert.Null(DisplayModeProtocol.Find(0x02E0));
        Assert.Null(DisplayModeProtocol.Find(0x02C6));

        static string? Label(NativePanelModeReadout? mode) =>
            mode is null ? null : $"{mode.WidthPixels}x{mode.HeightPixels}@{mode.RefreshRateHertz}";
    }

    [Theory]
    [InlineData("0200", FirmwareGpuMode.NvidiaOptimus)]
    [InlineData("0301", FirmwareGpuMode.DedicatedGpuOnly)]
    [InlineData("0302", FirmwareGpuMode.AdvancedOptimus)]
    [InlineData("0303", null)]
    [InlineData("02FF", null)]
    [InlineData("02", null)]
    [InlineData("020000", null)]
    [InlineData("", null)]
    public void GpuMode_ReadsTheSecondByteAndRejectsOtherValues(string payload, FirmwareGpuMode? expected)
    {
        bool decoded = DisplayModeProtocol.TryDecodeGpuMode(Convert.FromHexString(payload), out FirmwareGpuMode mode);

        Assert.Equal(expected is not null, decoded);
        if (expected is not null) { Assert.Equal(expected, mode); }
    }

    [Theory]
    [InlineData("0000", false)]
    [InlineData("0403", false)]
    [InlineData("0004", true)]
    [InlineData("000F", true)]
    [InlineData("0014", null)]
    [InlineData("04", null)]
    public void DynamicSwitch_UsesOnlyBit04OfTheSecondByte(string payload, bool? expected)
    {
        Assert.Equal(expected is not null,
            DisplayModeProtocol.TryDecodeDynamicSwitch(Convert.FromHexString(payload), out bool supported));
        Assert.Equal(expected ?? false, supported);
    }

    [Theory]
    [InlineData("00F1", (byte)1)]
    [InlineData("0100", (byte)0)]
    [InlineData("01", null)]
    public void SwitchInterface_UsesTheLowNibble(string payload, byte? expected)
    {
        Assert.Equal(expected is not null,
            DisplayModeProtocol.TryDecodeSwitchInterface(Convert.FromHexString(payload), out byte value));
        Assert.Equal(expected ?? 0, value);
    }

    [Fact]
    public void NativePanelMode_UsesTheModelsOwnLabelsAndRejectsOtherValues()
    {
        DisplayModeContract blade18 = DisplayModeProtocol.Find(0x02B7)!;
        DisplayModeContract blade18Dual = DisplayModeProtocol.Find(0x02C7)!;

        Assert.Equal(new(3840, 2400, 120), DisplayModeProtocol.DecodeNativePanelMode(blade18, [0]));
        Assert.Equal(new(1920, 1200, 240), DisplayModeProtocol.DecodeNativePanelMode(blade18, [1]));
        Assert.Equal(new(3840, 2400, 240), DisplayModeProtocol.DecodeNativePanelMode(blade18Dual, [0]));
        Assert.Equal(new(1920, 1200, 440), DisplayModeProtocol.DecodeNativePanelMode(blade18Dual, [1]));
        Assert.Null(DisplayModeProtocol.DecodeNativePanelMode(blade18, [2]));
        Assert.Null(DisplayModeProtocol.DecodeNativePanelMode(blade18, []));
        Assert.Null(DisplayModeProtocol.DecodeNativePanelMode(blade18, [0, 0]));
        Assert.Null(DisplayModeProtocol.DecodeNativePanelMode(DisplayModeProtocol.Find(0x02B8)!, [0]));
    }

    [Theory]
    [InlineData(0x02A0, FirmwareGpuMode.DedicatedGpuOnly, null, true)]
    [InlineData(0x02B8, FirmwareGpuMode.NvidiaOptimus, false, true)]
    [InlineData(0x02B6, FirmwareGpuMode.AdvancedOptimus, true, false)]
    [InlineData(0x02C7, FirmwareGpuMode.DedicatedGpuOnly, true, true)]
    [InlineData(0x02C7, FirmwareGpuMode.AdvancedOptimus, false, false)]
    [InlineData(0x0253, FirmwareGpuMode.AdvancedOptimus, true, true)]
    [InlineData(0x0253, FirmwareGpuMode.DedicatedGpuOnly, true, false)]
    [InlineData(0x0253, FirmwareGpuMode.AdvancedOptimus, null, false)]
    public void ControlPanelGuidance_FollowsTheExactModelsSynapsePage(
        int productId, FirmwareGpuMode mode, bool? dynamicSwitch, bool expected) =>
        Assert.Equal(expected, DisplayModeProtocol.ChangesInNvidiaControlPanel(
            DisplayModeProtocol.Find(productId)!, mode, dynamicSwitch));

    [Theory]
    [InlineData(0x02A0, null, false)]
    [InlineData(0x02A0, false, false)]
    [InlineData(0x02A0, true, true)]
    [InlineData(0x02B7, null, false)]
    [InlineData(0x02B7, true, true)]
    [InlineData(0x02C7, null, true)]
    [InlineData(0x02B8, true, false)]
    [InlineData(0x02B6, true, false)]
    [InlineData(0x029F, true, false)]
    public void NativePanelMode_IsAdmittedOnlyWhereThePanelIsEstablished(int productId, bool? miniLedPanel, bool admitted)
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == productId);

        DeviceCapabilities capabilities = ExperimentalBladePort.WithNativePanelModeAdmission(
            DeviceCapabilities.Unavailable(), model, miniLedPanel);

        Assert.Equal(admitted ? DeviceFeatureAccess.ReadOnly : null, capabilities.NativePanelModeAccess);
    }

    [Fact]
    public void Evidence_ListsEachReadoutWithItsOwnPinnedFiles()
    {
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All)
        {
            ExperimentalFeatureEvidence[] evidence = [.. ExperimentalBladePort.DisplayModeFeatureEvidence(model)];
            string[] expected = DisplayModeProtocol.Find(model.ProductId) switch
            {
                null => [],
                { HighResolutionMode: null } => ["GpuModeReadout"],
                { RequiresMiniLedPanel: true } => ["GpuModeReadout", "NativePanelModeReadoutOnMiniLedPanels"],
                _ => ["GpuModeReadout", "NativePanelModeReadout"],
            };
            Assert.Equal(expected, evidence.Select(item => item.Feature));
        }
    }
}
