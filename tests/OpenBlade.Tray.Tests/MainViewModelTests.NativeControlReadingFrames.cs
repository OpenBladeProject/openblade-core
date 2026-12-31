using System.Buffers.Binary;
using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.Tray.Tests;

// The Tray enables the battery and laptop controls only once the Service has
// read them. The Rust test
// native_control_reading_frames_match_the_recorded_tray_input records what the
// native Service publishes after start, before any request that changes a
// setting; regenerate it with OPENBLADE_REGENERATE_NATIVE_CONTROL_READING_FRAMES.
public sealed partial class MainViewModelTests
{
    private const string NativeControlReadingFrames = "control-reading-native-frames.json";

    [Fact]
    public async Task NativeControlReadingFramesEnableTheBatteryAndLaptopControls()
    {
        string path = Path.Combine(AppContext.BaseDirectory, NativeControlReadingFrames);
        JsonArray rows = JsonNode.Parse(File.ReadAllText(path))!["frames"]!.AsArray();
        Assert.Equal(
            ["subscription after start", "first observation"],
            rows.Select(row => (string)row!["name"]!).ToArray());
        ServiceStatusSnapshot subscription = await DecodeNativeControlReadingAsync(rows[0]!);
        ServiceStatusSnapshot observed = await DecodeNativeControlReadingAsync(rows[1]!);
        foreach (ServiceStatusSnapshot status in (ServiceStatusSnapshot[])[subscription, observed])
        {
            Assert.Equal(new ConfirmedBatteryState(true, 65, false), status.ConfirmedState?.Battery);
            Assert.False(status.StartupAnimationEnabled);
            Assert.Equal(FunctionKeyPrimaryMode.MultimediaKeys, status.FunctionKeyPrimary);
            Assert.True(status.GamingModeEnabled);
        }

        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(observed);
        await WaitUntilAsync(() => viewModel.CanEditGamingMode);

        Assert.True(viewModel.CanAdjustChargeLimit);
        Assert.True(viewModel.CanChangeBatteryProtection);
        Assert.True(viewModel.ToggleFullChargeCommand.CanExecute(true));
        Assert.True(viewModel.CanEditStartupAnimation);
        Assert.True(viewModel.CanEditFunctionKeyPrimary);
        Assert.Equal(0, client.MutationCalls);
    }

    // Without either battery reading the Service publishes no battery, as the
    // managed Service does. The laptop controls have readings of their own.
    [Fact]
    public async Task ANativeStatusWithoutABatteryReadingOffersNoBatteryControl()
    {
        string path = Path.Combine(AppContext.BaseDirectory, NativeControlReadingFrames);
        JsonArray rows = JsonNode.Parse(File.ReadAllText(path))!["frames"]!.AsArray();
        ServiceStatusSnapshot known = await DecodeNativeControlReadingAsync(rows[1]!);
        ServiceStatusSnapshot unread = known with
        {
            ConfirmedState = known.ConfirmedState! with { Battery = null },
        };

        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(unread);
        await WaitUntilAsync(() => viewModel.CanEditGamingMode);

        Assert.False(viewModel.CanAdjustChargeLimit);
        Assert.False(viewModel.CanChangeBatteryProtection);
        Assert.False(viewModel.ToggleFullChargeCommand.CanExecute(true));
        Assert.True(viewModel.CanEditStartupAnimation);
        Assert.True(viewModel.CanEditFunctionKeyPrimary);

        client.Publish(known);
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);
        Assert.True(viewModel.CanChangeBatteryProtection);
        Assert.True(viewModel.ToggleFullChargeCommand.CanExecute(true));
        Assert.Equal(0, client.MutationCalls);
    }

    private static async Task<ServiceStatusSnapshot> DecodeNativeControlReadingAsync(JsonNode row)
    {
        byte[] json = Encoding.UTF8.GetBytes((string)row["frame"]!);
        byte[] framed = new byte[json.Length + 4];
        BinaryPrimitives.WriteInt32LittleEndian(framed, json.Length);
        json.CopyTo(framed, 4);
        using var stream = new MemoryStream(framed, writable: false);
        ServiceStatusEvent decoded = Assert.IsType<ServiceStatusEvent>(
            await IpcMessageCodec.ReadServerFrameAsync(stream, CancellationToken.None));
        return decoded.Status;
    }
}
