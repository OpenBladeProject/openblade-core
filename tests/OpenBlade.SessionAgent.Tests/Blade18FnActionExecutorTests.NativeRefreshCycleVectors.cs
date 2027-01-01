using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Display;
using OpenBlade.Session;

namespace OpenBlade.SessionAgent.Tests;

// Fn+R's refresh-rate cycle. Each row runs the real managed executor over one
// display state and records the option it writes, with the power source it
// expects, and whether it failed. The native Session Agent replays the same
// rows (session_native::display_query::refresh_write::tests::refresh_cycle).
public sealed partial class Blade18FnActionExecutorTests
{
    private const string NativeRefreshCycles = "refresh-cycle-vectors.json";
    private const string RegenerateNativeRefreshCycles = "OPENBLADE_REGENERATE_NATIVE_REFRESH_CYCLE_VECTORS";

    private const string NativeRefreshCycleComment =
        "Recorded by Blade18FnActionExecutorTests.NativeRefreshCycleVectors; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_REFRESH_CYCLE_VECTORS set to this directory. state is what the display query "
        + "returned and powerSource the source the action expects; expect.writes lists each requested power source "
        + "and option, and expect.failed whether the action ended in an error.";

    private static readonly DisplayRefreshOption[] CycleOptions =
        [Fixed("fixed-60", 60), Fixed("fixed-120", 120), Fixed("fixed-240", 240)];

    private static readonly (string Name, ServiceStatusSnapshot Status, DisplaySettingsSnapshot State)[] NativeRefreshCycleRows =
    [
        ("the first of three", Status(), CycleState("fixed-60", CycleOptions)),
        ("the second of three", Status(), CycleState("fixed-120", CycleOptions)),
        ("the last wraps", Status(), CycleState("fixed-240", CycleOptions)),
        ("the offered order is kept", Status(),
            CycleState("fixed-60", [Fixed("fixed-240", 240), Fixed("fixed-60", 60), Fixed("fixed-120", 120)])),
        ("a dynamic option is skipped", Status(),
            CycleState("fixed-60", [Fixed("fixed-60", 60), Dynamic("dynamic-60-240", 60, 240), Fixed("fixed-240", 240)])),
        ("a dynamic rate starts over", Status(),
            CycleState("dynamic-60-240", [Dynamic("dynamic-60-240", 60, 240), .. CycleOptions])),
        ("an unclassified rate starts over", Status(), CycleState(null, CycleOptions)),
        ("an unoffered rate starts over", Status(), CycleState("fixed-75", CycleOptions)),
        ("the key's case matters", Status(), CycleState("FIXED-60", CycleOptions)),
        ("one fixed option", Status(),
            CycleState("dynamic-60-240", [Fixed("fixed-60", 60), Dynamic("dynamic-60-240", 60, 240)])),
        ("no option", Status(), CycleState(null, [])),
        ("no internal display", Status(), CycleState("fixed-60", CycleOptions) with { IsAvailable = false }),
        ("on battery", Status(PowerSource.Battery), CycleState("fixed-60", CycleOptions)),
        ("on USB-C", Status(PowerSource.UsbC), CycleState("fixed-60", CycleOptions)),
        ("on unclassified external power",
            Status(PowerSource.ExternalUnknown) with { ExternalPowerPresent = true }, CycleState("fixed-60", CycleOptions)),
    ];

    private static readonly JsonSerializerOptions NativeRefreshCycleJson = new()
    {
        Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping,
        PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
    };

    [Fact]
    public async Task NativeRefreshCycleVectors_MatchTheManagedExecutor()
    {
        var rows = new List<string>();
        foreach ((string name, ServiceStatusSnapshot status, DisplaySettingsSnapshot state) in NativeRefreshCycleRows)
        {
            var applier = new RecordingDisplayProfileApplier(state);
            var executor = new Blade18FnActionExecutor(
                new RecordingServiceClient(status), applier, new RecordingTouchpadController());
            Exception? failure = await Record.ExceptionAsync(
                () => executor.ExecuteAsync(Blade18FnShortcut.RefreshRate, CancellationToken.None));
            var row = new JsonObject
            {
                ["name"] = name,
                ["powerSource"] = (int)PowerSourcePolicy.ProfileSource(status),
                ["state"] = new JsonObject
                {
                    ["isAvailable"] = state.IsAvailable,
                    ["currentRefreshKey"] = state.CurrentRefreshKey,
                    ["refreshOptions"] = JsonSerializer.SerializeToNode(state.RefreshOptions, NativeRefreshCycleJson),
                },
                ["expect"] = new JsonObject
                {
                    ["writes"] = new JsonArray([.. applier.RefreshWrites.Select(
                        static write => (JsonNode?)new JsonArray((int)write.PowerSource, write.Key))]),
                    ["failed"] = failure is not null,
                },
            };
            rows.Add(row.ToJsonString(NativeRefreshCycleJson));
        }

        // One row per line keeps the shared file reviewable in a diff.
        string text = "{\n\"comment\":" + JsonSerializer.Serialize(NativeRefreshCycleComment, NativeRefreshCycleJson)
            + ",\n\"rows\":[\n" + string.Join(",\n", rows) + "\n]\n}\n";
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeRefreshCycles);
        if (!string.IsNullOrEmpty(output))
        {
            File.WriteAllText(Path.Combine(output, NativeRefreshCycles), text, new UTF8Encoding(false));
            return;
        }

        Assert.Equal(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, NativeRefreshCycles)), text);
    }

    private static DisplaySettingsSnapshot CycleState(string? current, DisplayRefreshOption[] options) =>
        DisplayState("fixed-60") with { CurrentRefreshKey = current, RefreshOptions = options };
}
