using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

/// <summary>One byte of a GET reply that managed code compares during a write.</summary>
/// <param name="Selector">Limits the field to replies for this zone or LED.</param>
/// <param name="Others">Values that the normal write does not show. The runs use each of them.</param>
internal sealed record TraceField(string Name, byte Class, byte Command, int Index, byte? Selector, params byte[] Others)
{
    internal bool IsIn(TraceRequest request) =>
        request.Is(Class, Command) && (Selector is null || request.Arguments.ElementAtOrDefault(1) == Selector);

    internal bool IsIn(TraceExchange exchange) => IsIn(exchange.Request) && exchange.Reply.Payload.Length > Index;
}

internal sealed record TraceExchange(TraceRequest Request, TraceReply Reply);

/// <summary>
/// Records what managed code does when a readback, a selector or a re-check disagrees during a write. Without
/// these entries a port could send every GET, drop every comparison, and still match the other areas.
/// </summary>
internal static class TraceConfirmations
{
    private sealed record Run(string Outcome, TraceBody Body, IReadOnlyList<TraceExchange> Exchanges)
    {
        internal TraceResult Result => new(Outcome, Body);
    }

    internal static async Task<List<(string, TraceResult)>> RecordAsync(ExperimentalBladeModel model, Func<string> newDirectory)
    {
        byte[] modes = await DecodedModesAsync(model, newDirectory());
        return [.. (await Task.WhenAll(TraceCases.ConfirmedWrites(model).Select(write => Task.Run(() => BreakAsync(write)))))
            .SelectMany(static item => item)];

        async Task<List<(string, TraceResult)>> BreakAsync(TraceWrite write)
        {
            var results = new List<(string, TraceResult)>();
            Run normal = await RunAsync(null);
            results.Add(($"unfaulted {write.Name}", normal.Result));
            if (normal.Body.Sets == 0)
            {
                return results;
            }
            Assert.True(normal.Outcome.StartsWith("ok", StringComparison.Ordinal), $"{model.ModelNumber} {write.Name}: {normal.Outcome}");
            await IgnoreSettersAsync(normal);
            foreach (TraceField field in Fields(model, modes, normal))
            {
                byte[] values = [.. normal.Exchanges.Where(field.IsIn).Select(item => item.Reply.Payload[field.Index]).Concat(field.Others).Distinct()];
                await ChangeRepliesAsync($"{write.Name} {field.Name}", normal, values.Select(value => (
                    $"{value:X2}",
                    (Func<TraceExchange, bool>)(item => field.IsIn(item) && item.Reply.Payload[field.Index] != value),
                    (Func<TraceReply, TraceReply>)(reply => reply with { Payload = With(reply.Payload, field.Index, value) }))));
            }
            foreach ((byte commandClass, byte command) in normal.Exchanges.Where(static item => !item.Request.IsSet)
                .Select(static item => (item.Request.Class, item.Request.Command)).Distinct())
            {
                await ChangeRepliesAsync($"{write.Name} read {commandClass:X2}/{command:X2}", normal,
                [
                    ("not-supported", item => item.Request.Is(commandClass, command) && item.Reply.Status == 2,
                        static reply => reply with { Status = 5 }),
                ]);
            }
            return results;

            // An acknowledged setter that changes nothing: the readback alone can tell.
            async Task IgnoreSettersAsync(Run unfaulted)
            {
                int[] setters = [.. unfaulted.Exchanges.Index().Where(static item => HasRegister(item.Item.Request)).Select(static item => item.Index)];
                results.Add(($"{write.Name} every setter ignored", (await RunAsync(ignore: static (request, _) => request.IsSet)).Result));
                foreach ((int number, int position) in setters.Length > 1 ? setters.Index() : [])
                {
                    TraceRequest setter = unfaulted.Exchanges[position].Request;
                    results.Add(($"{write.Name} setter {number + 1} {setter.Class:X2}/{setter.Command:X2} ignored",
                        (await RunAsync(ignore: (_, index) => index == position)).Result));
                }
            }

            // From one request on, a field keeps another value: a reply for another zone, a setting that did not
            // stick, or another controller that changed it between the baseline, the setters and the readbacks.
            async Task ChangeRepliesAsync(string name, Run unfaulted,
                IEnumerable<(string Value, Func<TraceExchange, bool> Differs, Func<TraceReply, TraceReply> Change)> changes)
            {
                var lines = new List<string>();
                foreach ((string value, Func<TraceExchange, bool> differs, Func<TraceReply, TraceReply> change) in changes)
                {
                    foreach (int position in unfaulted.Exchanges.Index().Where(item => differs(item.Item)).Select(static item => item.Index))
                    {
                        Run run = await RunAsync((item, index) => index >= position && differs(item) ? change(item.Reply) : item.Reply);
                        string from = $"{value} from {position + 1}";
                        if (IsPrefix(run, unfaulted))
                        {
                            lines.Add($"{from} last {run.Exchanges.Count} {run.Outcome}");
                            continue;
                        }
                        lines.Add($"{from} continues {run.Outcome}");
                        results.Add(($"{name} {from}", run.Result));
                    }
                }
                if (lines.Count > 0)
                {
                    results.Add((name, TraceResult.Summary("changed", [.. lines])));
                }
            }

            async Task<Run> RunAsync(Func<TraceExchange, int, TraceReply>? change = null, Func<TraceRequest, int, bool>? ignore = null)
            {
                await using TraceRig rig = await TraceRig.OpenAsync(model, TracePower.Full, newDirectory(), prepare: write.Prepare);
                await rig.PrepareAsync(write);
                _ = rig.Log.Take();
                var exchanges = new List<TraceExchange>();
                rig.Firmware.Ignore = request => ignore?.Invoke(request, exchanges.Count) == true;
                rig.Firmware.Intercept = (request, reply) =>
                {
                    var exchange = new TraceExchange(request, reply);
                    TraceReply sent = change?.Invoke(exchange, exchanges.Count) ?? reply;
                    exchanges.Add(exchange);
                    return sent;
                };
                string outcome = await rig.RunAsync(write);
                TraceExchange[] taken = [.. exchanges];
                string owner = rig.Port.OwnershipState == LightingRendererOwnershipState.None ? string.Empty : $" owner={rig.Port.OwnershipState}";
                return new($"{outcome}{owner}{rig.EndState}", rig.Log.Take(), taken);
            }
        }
    }

    private static bool IsPrefix(Run run, Run unfaulted) => run.Exchanges.Count <= unfaulted.Exchanges.Count
        && run.Exchanges.Zip(unfaulted.Exchanges).All(static pair => pair.First.Request.Class == pair.Second.Request.Class
            && pair.First.Request.Command == pair.Second.Request.Command
            && pair.First.Request.TransactionId == pair.Second.Request.TransactionId
            && pair.First.Request.Arguments.AsSpan().SequenceEqual(pair.Second.Request.Arguments));

    // Frame rows and the older custom-frame activation change nothing that a GET reports.
    private static bool HasRegister(TraceRequest request) =>
        request.IsSet && !request.Is(0x03, 0x0B) && !(request.Is(0x03, 0x0A) && request.Arguments[0] == 5);

    private static byte[] With(byte[] payload, int index, byte value)
    {
        byte[] changed = [.. payload];
        changed[index] = value;
        return changed;
    }

    private static IEnumerable<TraceField> Fields(ExperimentalBladeModel model, byte[] modes, Run normal)
    {
        const byte keyboard = 5, vaporChamber = 38, logo = LogoLightingProtocol.LogoLedId;
        byte target = TraceCases.SecondTarget(model);
        foreach ((string name, byte command) in new (string, byte)[] { ("mode", 0x82), ("target", 0x81), ("level", 0x87) })
        {
            yield return new($"{name}-profile", 0x0D, command, 0, null, 0, 1);
            yield return new($"{name}-selector-1", 0x0D, command, 1, 1, 2);
            yield return new($"{name}-selector-2", 0x0D, command, 1, 2, 1);
        }
        yield return new("mode", 0x0D, 0x82, 2, null, Unseen(0x0D, 0x82, 2, modes));
        yield return new("mode-1", 0x0D, 0x82, 2, 1, Unseen(0x0D, 0x82, 2, modes));
        yield return new("mode-2", 0x0D, 0x82, 2, 2, Unseen(0x0D, 0x82, 2, modes));
        yield return new("fan-flag", 0x0D, 0x82, 3, null, 0, 1);
        yield return new("fan-flag-1", 0x0D, 0x82, 3, 1, 0, 1);
        yield return new("fan-flag-2", 0x0D, 0x82, 3, 2, 0, 1);
        foreach (byte zone in new byte[] { 1, 2 })
        {
            yield return new($"target-{zone}", 0x0D, 0x81, 2, zone, target);
            yield return new($"level-{zone}", 0x0D, 0x87, 2, zone, Unseen(0x0D, 0x87, 2, [2, 0, 1]));
        }
        yield return new("range-class", 0x0D, 0x83, 0, null, 1);
        yield return new("range-maximum", 0x0D, 0x83, 10, null, 40);
        yield return new("adapter", 0x07, 0x8C, 0, null, 0);
        yield return new("power-mode-control", 0x07, 0x8F, 0, null, 0, 2, 4, 8);
        yield return new("charge-policy", 0x07, 0x92, 0, null, 0xC6);
        yield return new("mcu-version", 0x00, 0x87, 0, null, 0);
        yield return new("touchpad", 0x00, 0xD9, 2, null, 0, 1);
        yield return new("startup", 0x0F, 0x98, 1, null, 0, 1);
        yield return new("panel", 0x0D, 0x8F, 0, null, 1);
        yield return new("brightness-storage", 0x03, 0x83, 0, null, 0, 1);
        yield return new("brightness-region", 0x03, 0x83, 1, null, logo);
        yield return new("brightness", 0x03, 0x83, 2, null, 0x33);
        foreach ((string name, byte region) in new[] { ("effect", keyboard), ("vapor-chamber", vaporChamber) })
        {
            yield return new($"{name}-storage", 0x0F, 0x82, 0, region, 0, 1);
            yield return new($"{name}-region", 0x0F, 0x82, 1, region, region == keyboard ? vaporChamber : keyboard);
            yield return new(name, 0x0F, 0x82, 2, region, 0, 3);
            yield return new($"{name}-parameter", 0x0F, 0x82, 3, region, 1);
            yield return new($"{name}-color", 0x0F, 0x82, 6, region, 0x33);
        }
        yield return new("color-effect", 0x03, 0x8A, 0, null, 0, 3);
        yield return new("color-first", 0x03, 0x8A, 1, null, 0x33);
        yield return new("color-second", 0x03, 0x8A, 2, null, 0x33);
        foreach ((string name, byte led) in new[] { ("logo", logo), ("vapor-chamber-power", vaporChamber) })
        {
            yield return new($"{name}-storage", 0x03, 0x80, 0, led, 0, 1);
            yield return new($"{name}-led", 0x03, 0x80, 1, led, keyboard);
            yield return new(name, 0x03, 0x80, 2, led, 0, 1);
        }
        yield return new("logo-effect-storage", 0x03, 0x82, 0, null, 0, 1);
        yield return new("logo-effect-led", 0x03, 0x82, 1, null, keyboard);
        yield return new("logo-effect", 0x03, 0x82, 2, null, 0, 2);

        byte[] Unseen(byte commandClass, byte command, int index, byte[] candidates) => [.. candidates.Except(
            normal.Exchanges.Where(item => item.Request.Is(commandClass, command)).Select(item => item.Reply.Payload[index])).Take(1)];
    }

    /// <summary>Raw modes that this model decodes, so that a changed mode reaches the comparison behind the decoder.</summary>
    private static async Task<byte[]> DecodedModesAsync(ExperimentalBladeModel model, string directory)
    {
        await using TraceRig rig = await TraceRig.OpenAsync(model, TracePower.Full, directory);
        var decoded = new List<byte>();
        foreach (byte mode in new byte[] { 5, 1, 2, 0, 6, 4 })
        {
            rig.Firmware.Select(mode);
            string outcome = await rig.RunAsync($"decode mode {mode}", async () =>
                TraceText.Of(await rig.Port.QueryPerformanceFanStateAsync(CancellationToken.None)));
            if (outcome.StartsWith("ok", StringComparison.Ordinal))
            {
                decoded.Add(mode);
            }
        }
        return [.. decoded];
    }
}
