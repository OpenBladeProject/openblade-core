using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.Tray.Tests;

// A healthy laptop keeps its controls between two readings, and every real
// block turns them off. The Rust test
// native_write_block_frames_match_the_recorded_tray_input records what the
// native Service publishes; regenerate it with
// OPENBLADE_REGENERATE_NATIVE_WRITE_BLOCK_FRAMES.
public sealed partial class MainViewModelTests
{
    [Fact]
    public async Task NativeWriteBlockFrames_TurnTheControlsOnAndOff()
    {
        using var culture = new CultureScope("en-US");
        string path = Path.Combine(AppContext.BaseDirectory, "write-block-native-frames.json");
        JsonArray rows = JsonNode.Parse(await File.ReadAllTextAsync(path))!["frames"]!.AsArray();
        Assert.Equal(
            [
                "between readings on battery",
                "between readings on an unnamed charger",
                "another session",
                "a late status refresh",
                "a charger Windows does not confirm",
                "a laptop not read yet",
                "a change that was not confirmed",
                "a change nobody waits for any more",
                "a change worker that did not stop",
                "a GPU clock change in doubt",
                "a third failed reading",
                "a paused laptop control",
                "a Fan Stop recovery",
                "HyperBoost on an unnamed charger",
            ],
            rows.Select(row => (string)row!["name"]!));

        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot healthy = await DecodeNativeControlReadingAsync(rows[0]!);
        // The last confirmed settings have expired, and nothing blocks a change.
        Assert.Null(healthy.ConfirmedState);

        // Each row follows the healthy one, as it would in a running Tray.
        long revision = 0;
        foreach (JsonNode? row in rows)
        {
            string name = (string)row!["name"]!;
            bool usable = (bool)row["usable"]!;
            ServiceStatusSnapshot status = await DecodeNativeControlReadingAsync(row);
            await PushAsync(client, dispatcher, healthy with { Revision = ++revision });
            Assert.True(viewModel.CanControlHardware, name);

            await PushAsync(client, dispatcher, status with { Revision = ++revision });

            Assert.True(usable == viewModel.CanControlHardware, name);
            Assert.True(usable != viewModel.IsReadOnly, name);
            PerformancePreset preset = status.ActivePowerSource == PowerSource.Battery
                ? PerformancePreset.BatterySaver
                : PerformancePreset.Balanced;
            Assert.True(usable == viewModel.SetPerformanceCommand.CanExecute(preset), name);
            Assert.True(usable == string.IsNullOrEmpty(viewModel.HardwareControlUnavailableMessage), name);
            // Another session's view carries the Service's own flag, as the
            // managed Service's does; its control access turns the controls off.
            bool foreign = status.ControlAccess != SessionControlAccess.Active;
            Assert.True(status.WritesBlocked == (!usable && !foreign), name);
        }
        Assert.Equal(0, client.MutationCalls);
    }
}
