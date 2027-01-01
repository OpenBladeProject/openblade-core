using System.Buffers.Binary;
using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;

namespace OpenBlade.Tray.Tests;

public sealed partial class MainViewModelTests
{
    // What the native Service publishes on a source-reviewed laptop, recorded and
    // compared by the Rust test the_recorded_reviewed_statuses_are_the_published_ones.
    // Its capability record offers no preset and no fan mode.
    private static async Task<ServiceStatusSnapshot> NativeReviewedStatusAsync(string name, long revision)
    {
        JsonNode recorded = JsonNode.Parse(
            File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "reviewed-status.json")))!;
        byte[] payload = Encoding.UTF8.GetBytes(new JsonObject
        {
            ["frame"] = "statusEvent",
            ["version"] = OpenBladeIpc.ProtocolVersion,
            ["status"] = recorded[name]!.DeepClone(),
        }.ToJsonString());
        byte[] frame = new byte[sizeof(int) + payload.Length];
        BinaryPrimitives.WriteInt32LittleEndian(frame, payload.Length);
        payload.CopyTo(frame, sizeof(int));
        using var stream = new MemoryStream(frame);
        ServiceStatusSnapshot status = Assert.IsType<ServiceStatusEvent>(
            await IpcMessageCodec.ReadServerFrameAsync(stream, CancellationToken.None)).Status;
        Assert.True(status.DeviceVerified);
        Assert.Empty(status.Capabilities!.PerformancePresets);
        Assert.Empty(status.Capabilities.FanModes);
        return WithSavedMaximum(status) with
        {
            Revision = revision,
            ActivePowerSource = PowerSource.PluggedIn,
        };
    }

    // The saved settings no reading below reports.
    private static ServiceStatusSnapshot WithSavedMaximum(ServiceStatusSnapshot status) => status with
    {
        DesiredState = status.DesiredState with
        {
            Performance = status.DesiredState.Performance with { Value = PerformancePreset.Balanced },
            Fans = status.DesiredState.Fans with { Value = FanMode.Maximum },
            FanControl = null,
        },
        Profiles = status.Profiles with
        {
            PluggedIn = status.Profiles.PluggedIn with
            {
                Performance = PerformancePreset.Balanced,
                Fans = FanMode.Maximum,
                FanControl = null,
            },
        },
    };

    [Fact]
    public async Task NativeReviewedStatus_ShowsWhatWasReadAndNeverTheSavedSettings()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        var changed = new List<string?>();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName);
        async Task ShowsAsync(string name, long revision, string performance, string fans, TrayIconState icon)
        {
            changed.Clear();
            await PushAsync(client, dispatcher, await NativeReviewedStatusAsync(name, revision));
            Assert.Equal(performance, viewModel.ActivePerformanceLabel);
            Assert.Equal(fans, viewModel.ActiveFanModeLabel);
            Assert.Contains(performance, viewModel.TrayHoverLabelText, StringComparison.Ordinal);
            Assert.Equal(icon, viewModel.TrayIconState);
            Assert.False(viewModel.HasThermalProfileDifference);
            Assert.False(viewModel.IsPerformanceVisible);
            Assert.False(viewModel.IsFanControlVisible);
            // Why the controls are off, beside a check that still reads the laptop.
            Assert.Equal(
                ControlsOffPresentation.Message(ControlsOffReason.ChangesNotSupported),
                viewModel.ControlsOffMessage);
            Assert.True(viewModel.ShowHardwareControlStateCheck);
            // The labels are computed, so only their own notifications update a binding.
            Assert.Contains(nameof(MainViewModel.ActivePerformanceLabel), changed);
            Assert.Contains(nameof(MainViewModel.ActiveFanModeLabel), changed);
            Assert.Contains(nameof(MainViewModel.TrayHoverLabelText), changed);
        }

        // Nothing read yet, then readings, the last one expired.
        await ShowsAsync("expired", 1, "Unknown", "Unknown", TrayIconState.GenericError);
        await ShowsAsync("hyperBoost", 2, "HyperBoost", "Automatic fans", TrayIconState.AcHyperBoost);
        await ShowsAsync("performanceManual", 3, "Performance", "Fixed speed fans", TrayIconState.AcPerformance);
        await ShowsAsync("silentAutomatic", 4, "Silent", "Automatic fans", TrayIconState.AcSilent);
        await ShowsAsync("expired", 5, "Unknown", "Unknown", TrayIconState.AcSilent);
    }

    // A record that offers some presets and fan modes keeps the saved value where
    // the reading is not one of them, or where nothing was read.
    [Theory]
    [InlineData(PerformancePreset.Silent, FanMode.Automatic, "Silent", "Automatic fans")]
    [InlineData(PerformancePreset.Turbo, FanMode.Fixed, "Balanced", "Maximum fans")]
    [InlineData(null, null, "Balanced", "Maximum fans")]
    public async Task RecordThatOffersControls_KeepsTheSavedSettingsForAnotherReading(
        PerformancePreset? performance,
        FanMode? fans,
        string performanceLabel,
        string fanLabel)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = WithSavedMaximum(CreateStatus(
            verified: true,
            blocked: true,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                PerformancePresets = new HashSet<PerformancePreset> { PerformancePreset.Balanced, PerformancePreset.Silent },
                FanModes = new HashSet<FanMode> { FanMode.Automatic, FanMode.Maximum },
            }));
        await PushAsync(client, dispatcher, status with
        {
            ActivePowerSource = PowerSource.PluggedIn,
            ConfirmedState = new ConfirmedDeviceState(performance, fans, null, null),
        });

        Assert.Equal(performanceLabel, viewModel.ActivePerformanceLabel);
        Assert.Equal(fanLabel, viewModel.ActiveFanModeLabel);
        Assert.Contains(performanceLabel, viewModel.TrayHoverLabelText, StringComparison.Ordinal);
    }
}
