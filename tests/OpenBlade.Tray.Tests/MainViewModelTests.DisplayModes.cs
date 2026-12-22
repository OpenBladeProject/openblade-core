using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.Tray.Tests;

public sealed partial class MainViewModelTests
{
    private static ServiceStatusSnapshot CreateDisplayModeStatus(
        GpuModeReadout? gpu, NativePanelModeReadout? panel, bool panelAdmitted = true, long revision = 1)
    {
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        return status with
        {
            Capabilities = status.Capabilities! with
            {
                GpuModeAccess = DeviceFeatureAccess.ReadOnly,
                NativePanelModeAccess = panelAdmitted ? DeviceFeatureAccess.ReadOnly : null,
            },
            GpuMode = gpu,
            NativePanelMode = panel,
            Revision = revision,
            // The message never changes, so only the new fields can move the page.
            Message = "Display mode status",
        };
    }

    [Fact]
    public async Task DisplayModes_ShowTheReportedValuesAndNotifyWhenOnlyTheyChange()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        Assert.False(viewModel.ShowDisplayModes);

        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, CreateDisplayModeStatus(null, null));
        Assert.True(viewModel.ShowDisplayModes);
        Assert.True(viewModel.ShowGpuMode);
        Assert.True(viewModel.ShowNativePanelMode);
        Assert.Equal("Unknown", viewModel.GpuModeText);
        Assert.Equal("Unknown", viewModel.NativePanelModeText);
        Assert.True(viewModel.IsGpuModeUnknown);
        Assert.True(viewModel.IsNativePanelModeUnknown);
        Assert.False(viewModel.HasGpuModeReading);
        Assert.False(viewModel.HasNativePanelModeReading);
        Assert.Equal("OpenBlade doesn’t have a reading for this setting.", viewModel.GpuModeDescription);
        Assert.Equal(viewModel.GpuModeDescription, viewModel.NativePanelModeDescription);

        var changed = new List<string?>();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName);
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, CreateDisplayModeStatus(
            new GpuModeReadout(FirmwareGpuMode.AdvancedOptimus, ChangesInNvidiaControlPanel: true),
            new NativePanelModeReadout(3840, 2400, 120), revision: 2));
        Assert.Equal("Advanced Optimus", viewModel.GpuModeText);
        Assert.EndsWith("Change it in NVIDIA Control Panel.", viewModel.GpuModeDescription, StringComparison.Ordinal);
        Assert.Equal("3840 × 2400, 120 Hz", viewModel.NativePanelModeText);
        Assert.EndsWith("OpenBlade can’t change it.", viewModel.NativePanelModeDescription, StringComparison.Ordinal);
        Assert.True(viewModel.HasGpuModeReading);
        Assert.True(viewModel.HasNativePanelModeReading);
        Assert.Contains(nameof(MainViewModel.HasGpuModeReading), changed);
        Assert.Contains(nameof(MainViewModel.IsGpuModeUnknown), changed);
        Assert.Contains(nameof(MainViewModel.HasNativePanelModeReading), changed);
        Assert.Contains(nameof(MainViewModel.IsNativePanelModeUnknown), changed);
        Assert.Contains(nameof(MainViewModel.GpuModeText), changed);
        Assert.Contains(nameof(MainViewModel.GpuModeDescription), changed);
        Assert.Contains(nameof(MainViewModel.NativePanelModeText), changed);
        Assert.Contains(nameof(MainViewModel.NativePanelModeDescription), changed);
    }

    [Theory]
    [InlineData(FirmwareGpuMode.NvidiaOptimus, "NVIDIA Optimus")]
    [InlineData(FirmwareGpuMode.DedicatedGpuOnly, "Dedicated GPU only")]
    public async Task GpuMode_WithoutSynapseGuidanceDoesNotNameNvidiaControlPanel(FirmwareGpuMode mode, string expected)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();

        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, CreateDisplayModeStatus(
            new GpuModeReadout(mode, ChangesInNvidiaControlPanel: false), null, panelAdmitted: false));

        Assert.Equal(expected, viewModel.GpuModeText);
        Assert.DoesNotContain("NVIDIA Control Panel", viewModel.GpuModeDescription, StringComparison.Ordinal);
        Assert.False(viewModel.ShowNativePanelMode);
        Assert.True(viewModel.ShowDisplayModes);
    }
}
