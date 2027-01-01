using System.Text;
using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

/// <summary>
/// The first lighting operation after a service restart that finds a lighting recovery record of an earlier run.
/// The trace prints the record before and after the operation, because a port has to read and write the same file.
/// </summary>
internal static class TraceRestarts
{
    private static readonly CancellationToken None = CancellationToken.None;

    internal static async Task<List<(string, TraceResult)>> RecordAsync(ExperimentalBladeModel model, Func<string> newDirectory)
    {
        if (!TraceRig.UsesJournal(model))
        {
            return [];
        }
        var pending = new List<Task<(string, TraceResult)>>();
        string saved = Save(model, newDirectory(), new(LightingSettingsFactory.BreathingRandom(100), 0xFF));
        var valid = new List<(string Name, string Record)> { ("saved-record", saved) };
        if (model.ProductId == 0x02C7)
        {
            valid.Add(("saved-record-with-vapor-chamber", Save(model, newDirectory(),
                new(LightingSettingsFactory.BreathingRandom(100), 0xFF) { VaporChamber = LightingSettingsFactory.Static(TraceCases.Blue, 100) })));
        }
        foreach ((string name, string record) in valid)
        {
            foreach ((string shown, TraceEffect effect) in new (string, TraceEffect)[]
            {
                ("custom-frame", new(8)), ("saved-effect", new(2)), ("another-effect", new(1, 0, 1, TraceCases.Blue)),
            })
            {
                foreach (TraceWrite operation in Operations())
                {
                    pending.Add(RunAsync($"restart with {name} showing {shown} then {operation.Name}", record, effect, operation));
                }
            }
        }
        foreach ((string name, string record) in new[]
        {
            ("cleared-record", saved[..saved.IndexOf("\"pending\"", StringComparison.Ordinal)] + "\"pending\":false,\"baseline\":null}"),
            ("truncated-record", saved[..(saved.Length / 2)]),
            ("record-of-another-product", saved.Replace($"\"productId\":{model.ProductId}", "\"productId\":1", StringComparison.Ordinal)),
            ("record-of-a-newer-schema", saved.Replace("\"schemaVersion\":1", "\"schemaVersion\":9", StringComparison.Ordinal)),
            ("empty-record", string.Empty),
        })
        {
            Assert.NotEqual(saved, record);
            foreach (TraceWrite operation in Operations())
            {
                pending.Add(RunAsync($"restart with {name} showing custom-frame then {operation.Name}", record, new(8), operation));
            }
        }
        return [.. await Task.WhenAll(pending)];

        async Task<(string, TraceResult)> RunAsync(string name, string record, TraceEffect effect, TraceWrite operation)
        {
            string directory = newDirectory();
            Directory.CreateDirectory(directory);
            await File.WriteAllTextAsync(PathOf(model, directory), record, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            await using TraceRig rig = await TraceRig.OpenFactoryAsync(model, TracePower.Full, directory);
            rig.Firmware.Keyboard = effect;
            if (record.Contains("\"vaporChamber\":{", StringComparison.Ordinal))
            {
                rig.Firmware.VaporChamber = new(8);
            }
            rig.Log.StartOperation();
            rig.Log.Note($"journal {Text(record)}");
            rig.Log.Note($"got open owner={rig.Port.OwnershipState}");
            string outcome = await rig.RunAsync(operation);
            string left = await File.ReadAllTextAsync(PathOf(model, directory));
            rig.Log.Note($"journal {(left == record ? "unchanged" : Text(left))}");
            return (name, new($"{outcome} owner={rig.Port.OwnershipState}{rig.EndState}", rig.Log.Take()));
        }

        // Models share a trace, so the two members that name the model print as placeholders.
        string Text(string record) => record.Length == 0 ? "empty" : record
            .Replace($"\"modelNumber\":\"{model.ModelNumber}\"", "\"modelNumber\":\"<model>\"", StringComparison.Ordinal)
            .Replace($"\"productId\":{model.ProductId},", "\"productId\":<product>,", StringComparison.Ordinal);
    }

    private static IEnumerable<TraceWrite> Operations() =>
    [
        new("effect Breathing-random", port => port.SetLightingAsync(LightingSettingsFactory.BreathingRandom(100), None)),
        new("effect Off", port => port.SetLightingAsync(LightingSettingsFactory.Off(), None)),
        new("effect Fire", port => port.SetLightingAsync(LightingSettingsFactory.Fire(100), None)),
        new("effect Ambient", port => port.SetLightingAsync(LightingSettingsFactory.AmbientAwareness(AmbientAwarenessRegion.Full, 100), None)),
        // No frame of this run was shown, so only the record tells that a frame of the earlier run can remain.
        new("effect Ambient and relinquish", async port =>
        {
            await port.SetLightingAsync(LightingSettingsFactory.AmbientAwareness(AmbientAwarenessRegion.Full, 100), None);
            await port.RelinquishRendererAsync(None);
        }),
        new("independent brightness 50", port => port.SetIndependentLightingAsync(new(Brightness: 50), None)),
        new("relinquish", async port => await port.RelinquishRendererAsync(None)),
    ];

    /// <summary>Writes the record as an earlier run did, through the production journal.</summary>
    private static string Save(ExperimentalBladeModel model, string directory, ExperimentalLightingBaseline baseline)
    {
        TraceRig.CreateJournal(model, directory).SavePending(baseline);
        return File.ReadAllText(PathOf(model, directory));
    }

    private static string PathOf(ExperimentalBladeModel model, string directory) =>
        Path.Combine(directory, $"{model.ModelNumber}-1532-{model.ProductId:X4}.json");
}
