using System.Globalization;
using System.Text;
using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

/// <summary>
/// Freezes the exact feature reports that the managed backend sends to every source-reviewed laptop model.
/// The fixtures are the oracle for a native port of these models. They claim no physical validation.
/// </summary>
public sealed class WindowsModelCommandTraceTests : IDisposable
{
    private const string FixtureDirectory = "tests/OpenBlade.Protocol.Tests/Fixtures/WindowsModelCommandTraces";
    private const string Regenerate = "OPENBLADE_REGENERATE_MODEL_COMMAND_TRACES";
    private const long MaximumTotalBytes = 5 * 1024 * 1024;
    // Only a scenario that waits on its own manual clock runs into this.
    private static readonly TimeSpan StuckCase = TimeSpan.FromMinutes(2);
    private static readonly CancellationToken None = CancellationToken.None;
    private static readonly string[] Areas =
        ["discovery", "state", "presets", "custom", "fans", "battery", "hyperboost", "lighting", "frames", "admission", "acknowledgements", "recovery"];

    private readonly string scratch = Path.Combine(Path.GetTempPath(), "OpenBlade.ModelCommandTraces", Guid.NewGuid().ToString("N"));

    [Fact]
    public Task State_MatchesFrozenTraces() => CompareAsync("state", TraceCases.State);

    [Fact]
    public Task Presets_MatchFrozenTraces() => CompareAsync("presets", TraceCases.Presets);

    [Fact]
    public Task Custom_MatchesFrozenTraces() => CompareAsync("custom", TraceCases.Custom);

    [Fact]
    public Task Fans_MatchFrozenTraces() => CompareAsync("fans", TraceCases.Fans);

    [Fact]
    public Task Battery_MatchesFrozenTraces() => CompareAsync("battery", TraceCases.BatteryPolicy);

    [Fact]
    public Task HyperBoost_MatchesFrozenTraces() => CompareAsync("hyperboost", TraceCases.HyperBoost);

    [Fact]
    public Task Lighting_MatchesFrozenTraces() => CompareAsync("lighting", TraceCases.Lighting);

    [Fact]
    public Task Frames_MatchFrozenTraces() => CompareAsync("frames", TraceFrames.Cases);

    [Fact]
    public Task Admission_MatchesFrozenTraces() => CompareAsync("admission", TraceCases.Admission);

    [Fact]
    public Task Discovery_MatchesFrozenTraces() => CompareAsync("discovery", DiscoverAsync);

    [Fact]
    public Task Acknowledgements_MatchFrozenTraces() => CompareAsync("acknowledgements", AcknowledgeAsync);

    [Fact]
    public Task Recovery_MatchesFrozenTraces() => CompareAsync("recovery", RecoverAsync);

    [Fact]
    public async Task DirectPort_OpensWithTheSameTraceAsTheFactory()
    {
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All)
        {
            await using TraceRig direct = await TraceRig.OpenAsync(model, TracePower.Full);
            await using TraceRig factory = await TraceRig.OpenFactoryAsync(model, TracePower.Full, NewDirectory());
            Assert.Equal(factory.Log.Take().Lines, direct.Log.Take().Lines);
        }
    }

    [Fact]
    public void Fixtures_ParseAndCoverEverySourceReviewedModel()
    {
        if (Environment.GetEnvironmentVariable(Regenerate) == "1")
        {
            return;
        }
        string directory = Path.Combine(FindRepositoryRoot(), FixtureDirectory);
        Assert.Equal(Areas.Order(StringComparer.Ordinal),
            Directory.GetFiles(directory).Select(static path => Path.GetFileNameWithoutExtension(path)!).Order(StringComparer.Ordinal));
        Assert.InRange(Directory.GetFiles(directory).Sum(static path => new FileInfo(path).Length), 1, MaximumTotalBytes);
        string[] models = [.. ExperimentalBladeModels.All.Select(static model => model.ProductId.ToString("X4", CultureInfo.InvariantCulture))];
        Assert.Equal(23, models.Length);
        foreach (string area in Areas)
        {
            (string name, IReadOnlyList<TraceFixture.Entry> entries) = TraceFixture.Parse(
                File.ReadAllText(Path.Combine(directory, $"{area}.txt"), new UTF8Encoding(false, throwOnInvalidBytes: true)));
            Assert.Equal(area, name);
            Assert.Empty(models.Except(entries.SelectMany(static entry => entry.Models)));
            foreach (IGrouping<string, TraceFixture.Entry> group in entries.GroupBy(static entry => entry.Case))
            {
                string[] listed = [.. group.SelectMany(static entry => entry.Models)];
                Assert.Equal(listed.Distinct(StringComparer.Ordinal), listed);
                Assert.Empty(listed.Except(models));
            }
            // A refused control sends no setter. This is the whole-catalog form of "unsupported means no write".
            // A recovery entry ends with the outcome of its resume, after the uncertain write.
            Assert.DoesNotContain(entries, entry => area != "recovery" && entry.Outcome.StartsWith("unavailable", StringComparison.Ordinal)
                && entry.Lines.Any(static line => line.StartsWith("S ", StringComparison.Ordinal)));
        }
    }

    public void Dispose()
    {
        if (Directory.Exists(scratch))
        {
            Directory.Delete(scratch, recursive: true);
        }
    }

    private string NewDirectory() => Path.Combine(scratch, Guid.NewGuid().ToString("N"));

    private Task CompareAsync(string area, Func<ExperimentalBladeModel, IEnumerable<TraceCase>> cases) =>
        CompareAsync(area, async model =>
        {
            var results = new List<(string, TraceResult)>();
            foreach (TraceCase item in cases(model))
            {
                if (item.AppliesTo?.Invoke(model) != false)
                {
                    results.Add((item.Name, await RunAsync(model, item)));
                }
            }
            return results;
        });

    private static async Task CompareAsync(string area,
        Func<ExperimentalBladeModel, Task<List<(string Case, TraceResult Result)>>> record)
    {
        List<(string Case, TraceResult Result)>[] results = await Task.WhenAll(
            ExperimentalBladeModels.All.Select(model => Task.Run(() => record(model))));
        var actual = new TraceArea(area);
        for (int index = 0; index < results.Length; index++)
        {
            Assert.Equal(results[index].Count, results[index].DistinctBy(static item => item.Case).Count());
            foreach ((string name, TraceResult result) in results[index])
            {
                actual.Add(name, ExperimentalBladeModels.All[index], result);
            }
        }
        string text = actual.Render();
        string path = Path.Combine(FindRepositoryRoot(), FixtureDirectory, $"{area}.txt");
        // Set this variable to rewrite the traces after a reviewed backend change, then review the
        // fixture diff before committing it.
        if (Environment.GetEnvironmentVariable(Regenerate) == "1")
        {
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            await File.WriteAllTextAsync(path, text, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }
        string expected = await File.ReadAllTextAsync(path);
        if (!string.Equals(expected, text, StringComparison.Ordinal))
        {
            Assert.Fail(DescribeDifference(area, expected, text));
        }
    }

    private static string DescribeDifference(string area, string expected, string actual)
    {
        string[] left = expected.Split('\n'), right = actual.Split('\n');
        int index = 0;
        while (index < left.Length && index < right.Length && left[index] == right[index])
        {
            index++;
        }
        string context = left.Take(Math.Min(index + 1, left.Length)).LastOrDefault(static line => line.StartsWith("case ", StringComparison.Ordinal)) ?? "header";
        return $"The {area} command traces differ from the frozen fixture at line {index + 1} ({context}).\n"
            + $"Frozen:  {left.ElementAtOrDefault(index) ?? "<end>"}\nManaged: {right.ElementAtOrDefault(index) ?? "<end>"}";
    }

    private async Task<TraceResult> RunAsync(ExperimentalBladeModel model, TraceCase item)
    {
        await using TraceRig rig = await TraceRig.OpenAsync(model, item.Power, item.Sku, item.Prepare, NewDirectory());
        rig.Log.StartOperation();
        item.PrepareRig?.Invoke(rig);
        string outcome;
        try
        {
            outcome = await TraceText.OutcomeAsync(() => item.Run(rig)).WaitAsync(StuckCase);
        }
        catch (TimeoutException)
        {
            throw new TimeoutException($"{model.ModelNumber} did not finish: {item.Name}\n{string.Join("\n", rig.Log.Take().Lines)}");
        }
        (string[] lines, int sets) = rig.Log.Take();
        if (outcome.StartsWith("unavailable", StringComparison.Ordinal))
        {
            Assert.True(sets == 0, $"{model.ModelNumber} wrote before refusing: {item.Name}");
        }
        string health = rig.Port.IsRecoverySessionHealthy || rig.Port.IsDisposed ? "" : " session-ended";
        return new($"{outcome}{rig.PauseState}{health}", lines);
    }

    private static async Task<List<(string, TraceResult)>> DiscoverAsync(ExperimentalBladeModel model)
    {
        var results = new List<(string, Task<TraceResult>)>
        {
            ("one collection", OpenAsync(model, [new(new(model))])),
            ("no collection", OpenAsync(model, [])),
            ("two collections, second answers", OpenAsync(model, [new(Silent(model)), new(new(model))])),
            ("two collections, first answers", OpenAsync(model, [new(new(model)), new(Silent(model))])),
            ("two collections, both answer", OpenAsync(model, [new(new(model)), new(new(model))])),
            ("three collections, none answers", OpenAsync(model, [new(Silent(model)), new(Silent(model)), new(Silent(model))])),
            ("collection with a lost reply", OpenAsync(model, [new(Faulty(model, static reply => reply with { Loss = TraceLoss.Reply }))])),
            ("collection with a refused request", OpenAsync(model, [new(Faulty(model, static reply => reply with { Loss = TraceLoss.Request }))])),
            ("collection answering the wrong selector", OpenAsync(model,
                [new(Faulty(model, static reply => reply with { Payload = [reply.Payload[0], 0, reply.Payload[2], reply.Payload[3]] }))])),
            ("collection answering the wrong profile", OpenAsync(model,
                [new(Faulty(model, static reply => reply with { Payload = [(byte)(reply.Payload[0] ^ 1), .. reply.Payload[1..]] }))])),
            ("collection with an unknown mode", OpenAsync(model,
                [new(Faulty(model, static reply => reply with { Payload = [reply.Payload[0], reply.Payload[1], 0x5A, 0x7F] }))])),
            ("foreign vendor, product and report length", OpenAsync(model,
            [
                new(null) { VendorId = 0x1533 }, new(null) { ProductId = 0x0F43 }, new(null) { FeatureLength = 65 }, new(new(model)),
            ])),
            ("operational open denied", OpenAsync(model, [new(new(model)) { DenyOperationalOpen = true }])),
            ("every open denied", OpenAsync(model, [new(new(model)) { DenyEveryOpen = true }])),
            ("descriptor changed before probing", OpenAsync(model, [new(new(model)) { VersionAfterFirstIdentityRead = 0x0300 }])),
            ("host identity unverified", OpenAsync(model, [new(new(model))], hostPresent: false)),
            ("command gate held elsewhere", OpenAsync(model, [new(new(model)), new(new(model))], gateHeld: true)),
            ("canceled before open", OpenAsync(model, [new(new(model))], canceled: true)),
            ("canceled during the first probe", OpenAsync(model, [new(new(model))], cancelOnRequest: true)),
            ("optional metadata not supported", OpenAsync(model, [new(Metadata(model, static request => new(5, request.Arguments)))], opens: 2)),
            ("optional metadata reply lost", OpenAsync(model,
                [new(Metadata(model, static request => new(2, request.Arguments, TraceLoss.Reply)))], opens: 2)),
            ("optional metadata value unknown", OpenAsync(model,
                [new(Metadata(model, static request => new(2, [.. Enumerable.Repeat((byte)0xEE, request.Arguments.Length)])))], opens: 2)),
            ("opened twice", OpenAsync(model, [new(new(model))], opens: 2)),
            ("transaction cycle", CycleAsync(model)),
        };
        await Task.WhenAll(results.Select(static item => item.Item2));
        return [.. results.Select(static item => (item.Item1, item.Item2.Result))];

        static TraceFirmware Silent(ExperimentalBladeModel model) =>
            Faulty(model, static reply => new(5, reply.Payload));
        static TraceFirmware Faulty(ExperimentalBladeModel model, Func<TraceReply, TraceReply> change) =>
            new(model) { Intercept = (_, reply) => change(reply) };
        static TraceFirmware Metadata(ExperimentalBladeModel model, Func<TraceRequest, TraceReply> reply) =>
            new(model) { Intercept = (request, normal) => request.Is(0x0D, 0x82) ? normal : reply(request) };
    }

    private static async Task<TraceResult> OpenAsync(ExperimentalBladeModel model, TraceCollection[] collections,
        bool hostPresent = true, bool gateHeld = false, bool canceled = false, bool cancelOnRequest = false, int opens = 1)
    {
        string scratch = Path.Combine(Path.GetTempPath(), "OpenBlade.ModelCommandTraces", Guid.NewGuid().ToString("N"));
        var log = new TraceLog(model) { RecordCollections = true };
        var native = new TraceNative(model, collections, log) { RecordHandles = true };
        using var cancellation = new CancellationTokenSource();
        if (canceled)
        {
            await cancellation.CancelAsync();
        }
        if (cancelOnRequest)
        {
            collections[0].Firmware!.Received = _ => cancellation.Cancel();
        }
        using var gate = new SemaphoreSlim(gateHeld ? 0 : 1, 1);
        var factory = new ExperimentalBladeFactory(model, new TraceIdentity(model.ProductName, null) { Present = hostPresent },
            native, new TraceGuard(), new TraceIo(native, log), static () => PowerSource.ExternalUnknown, gate,
            new ExperimentalLightingBaselineJournal(scratch, model.ModelNumber, model.ProductId, storageVerifier: static _ => { }));
        string outcome = string.Empty;
        for (int open = 0; open < opens; open++)
        {
            if (open > 0)
            {
                log.Note("do open again");
            }
            HidSessionResult<IProductionBatteryPort> opened = await factory.OpenAsync(cancellation.Token);
            outcome = opened.Failure is { } failure
                ? $"failed {failure}{(opened.Diagnostic is { } diagnostic ? $"/{diagnostic.Phase}" : "")}" : "ok";
            if (opened.Value is not null)
            {
                await opened.Value.DisposeAsync();
            }
        }
        return new(outcome, log.Take().Lines);
    }

    /// <summary>Records which IDs a long live session uses: fixed-width firmware families wrap at 1F.</summary>
    private static async Task<TraceResult> CycleAsync(ExperimentalBladeModel model)
    {
        await using TraceRig rig = await TraceRig.OpenAsync(model, TracePower.Full);
        for (int read = 0; read < 150; read++)
        {
            await rig.Port.QueryPerformanceFanStateAsync(None);
        }
        var runs = new List<string>();
        byte[] ids = [.. rig.Log.TransactionIds];
        for (int start = 0; start < ids.Length;)
        {
            int end = start;
            while (end + 1 < ids.Length && ids[end + 1] == ids[end] + 1)
            {
                end++;
            }
            runs.Add($"{ids[start]:X2}-{ids[end]:X2}");
            start = end + 1;
        }
        return new($"ok maximum={rig.Log.MaximumTransactionId:X2} ids={string.Join(',', runs.Distinct())}", []);
    }

    /// <summary>
    /// For each distinct setter of each write, which acknowledgement shapes the managed contract accepts. The setter
    /// is applied in every case, so a rejected acknowledgement leaves an uncertain write and a pause.
    /// </summary>
    private async Task<List<(string, TraceResult)>> AcknowledgeAsync(ExperimentalBladeModel model)
    {
        (string Name, Func<TraceRequest, TraceReply> Reply)[] shapes =
        [
            ("status-only", static _ => new(2, [])),
            ("shorter", static request => new(2, request.Arguments[..^1])),
            ("longer", static request => new(2, [.. request.Arguments, 0])),
            ("changed", static request => new(2, [.. request.Arguments[..^1], (byte)(request.Arguments[^1] ^ 1)])),
            ("full-payload", static _ => new(2, new byte[80])),
            ("new", static request => new(0, request.Arguments)),
            ("busy", static request => new(1, request.Arguments)),
            ("failure", static request => new(3, request.Arguments)),
            ("timeout", static request => new(4, request.Arguments)),
            ("not-supported", static request => new(5, request.Arguments)),
            ("wrong-transaction", static request => new(2, request.Arguments) { CorruptName = "wrong-transaction", Corrupt = static buffer => buffer[2] ^= 0x20 }),
            ("wrong-command", static request => new(2, request.Arguments) { CorruptName = "wrong-command", Corrupt = static buffer => buffer[8] ^= 1 }),
            ("bad-checksum", static request => new(2, request.Arguments) { CorruptName = "bad-checksum" }),
        ];
        var results = new List<(string, TraceResult)>();
        foreach (TraceWrite write in TraceCases.Writes(model))
        {
            var setters = new List<TraceRequest>();
            string normal = await RunAsync(null, setters);
            if (setters.Count == 0)
            {
                results.Add((write.Name, new(normal, [])));
                continue;
            }
            foreach (TraceRequest setter in setters.DistinctBy(static item => (item.Class, item.Command)))
            {
                var accepted = new List<string> { "echo" };
                var rejected = new List<string>();
                var scopes = new SortedSet<string>(StringComparer.Ordinal);
                foreach ((string shape, Func<TraceRequest, TraceReply> reply) in shapes)
                {
                    string outcome = await RunAsync((setter.SetNumber, reply), []);
                    if (outcome.StartsWith("ok", StringComparison.Ordinal))
                    {
                        accepted.Add(shape);
                    }
                    else
                    {
                        rejected.Add(shape);
                        scopes.Add(outcome[(outcome.LastIndexOf('=') + 1)..]);
                    }
                    Assert.True(outcome.StartsWith("ok", StringComparison.Ordinal)
                        || outcome.StartsWith("indeterminate", StringComparison.Ordinal) && outcome.Contains(" paused", StringComparison.Ordinal),
                        $"{model.ModelNumber} {write.Name} {shape}: {outcome}");
                }
                results.Add(($"{write.Name} {setter.Class:X2}/{setter.Command:X2}",
                    new($"accepted {string.Join(',', accepted)}; uncertain {(rejected.Count == 0 ? "none" : $"{string.Join(',', rejected)} paused={string.Join(',', scopes)}")}", [])));
            }

            async Task<string> RunAsync((int Number, Func<TraceRequest, TraceReply> Reply)? fault, List<TraceRequest> seen)
            {
                await using TraceRig rig = await TraceRig.OpenAsync(model, TracePower.Full, prepare: write.Prepare, journalDirectory: NewDirectory());
                if (write.Before is { } before)
                {
                    _ = await TraceText.OutcomeAsync(async () =>
                    {
                        await before(rig.Port);
                        return null;
                    });
                }
                int first = 0;
                rig.Firmware.Intercept = (request, reply) =>
                {
                    if (!request.IsSet)
                    {
                        return reply;
                    }
                    first = first == 0 ? request.SetNumber : first;
                    int number = request.SetNumber - first + 1;
                    seen.Add(request with { SetNumber = number });
                    return fault is { } injected && injected.Number == number ? injected.Reply(request) : reply;
                };
                string outcome = await TraceText.OutcomeAsync(async () =>
                {
                    await write.Run(rig.Port);
                    return null;
                });
                return outcome + rig.PauseState;
            }
        }
        return results;
    }

    /// <summary>One uncertain submission for each write kind, the resulting pause, and the read-only resume.</summary>
    private async Task<List<(string, TraceResult)>> RecoverAsync(ExperimentalBladeModel model)
    {
        var pending = new List<(string, Task<TraceResult?>)>();
        foreach (TraceWrite write in TraceCases.Writes(model))
        {
            pending.Add(($"{write.Name} first reply lost", RecoverAsync(model, write, 1)));
            pending.Add(($"{write.Name} second reply lost", RecoverAsync(model, write, 2)));
            if (write.Name is "preset" or "frame-animation" or "frame-uniform")
            {
                // Model 02A0 reads no reply to its frames, so only a refused request shows it a failure.
                pending.Add(($"{write.Name} first request refused by Windows", RecoverAsync(model, write, 1, loss: TraceLoss.Request)));
                pending.Add(($"{write.Name} second request refused by Windows", RecoverAsync(model, write, 2, loss: TraceLoss.Request)));
            }
        }
        TraceWrite preset = TraceCases.Writes(model).First();
        pending.Add(("preset second reply lost, resume declined", RecoverAsync(model, preset, 2, accept: false)));
        pending.Add(("preset second reply lost, resume unauthorized", RecoverAsync(model, preset, 2, authorized: false)));
        pending.Add(("preset second reply lost, resume unreadable", RecoverAsync(model, preset, 2, readableOnResume: false)));
        pending.Add(("preset second reply lost, unknown mode on resume", RecoverAsync(model, preset, 2, modeOnResume: 8)));
        await Task.WhenAll(pending.Select(static item => item.Item2));
        return [.. pending.Where(static item => item.Item2.Result is not null).Select(static item => (item.Item1, item.Item2.Result!))];
    }

    private async Task<TraceResult?> RecoverAsync(ExperimentalBladeModel model, TraceWrite write, int lostSet,
        TraceLoss loss = TraceLoss.Reply, bool accept = true, bool authorized = true, bool readableOnResume = true, byte? modeOnResume = null)
    {
        await using TraceRig rig = await TraceRig.OpenFactoryAsync(model, TracePower.Full, NewDirectory());
        write.Prepare?.Invoke(rig.Firmware);
        if (write.Before is { } before)
        {
            _ = await TraceText.OutcomeAsync(async () =>
            {
                await before(rig.Port);
                return null;
            });
        }
        rig.Log.StartOperation();
        int sets = 0;
        // A refused request never reaches the firmware; a lost reply leaves the write applied.
        rig.Firmware.Ignore = request => loss == TraceLoss.Request && request.IsSet && sets + 1 == lostSet;
        rig.Firmware.Intercept = (request, reply) => request.IsSet && ++sets == lostSet ? reply with { Loss = loss } : reply;
        string outcome = await WriteAsync();
        if (sets < lostSet || outcome == "ok")
        {
            // This model sends no such setter or reads no reply to it; the other areas record that sequence.
            return null;
        }
        Assert.True(rig.Factory!.IsWritesPaused, $"{model.ModelNumber} {write.Name}: {outcome}");
        rig.Log.Note($"got {outcome}{rig.PauseState}");
        rig.Firmware.Intercept = null;
        rig.Firmware.Ignore = null;
        await rig.Port.DisposeAsync();
        rig.Log.Note("do repeat on a new session");
        await rig.ReopenAsync();
        rig.Log.Note($"got {await WriteAsync()}{rig.PauseState}");
        await rig.Port.DisposeAsync();
        rig.Log.Note("do resume");
        if (!readableOnResume)
        {
            rig.Firmware.Intercept = static (request, _) => new(5, request.Arguments);
        }
        if (modeOnResume is { } mode)
        {
            rig.Firmware.Select(mode);
        }
        int setsBeforeResume = rig.Log.SetCount;
        string resumed = await TraceText.OutcomeAsync(async () => TraceText.Of(
            await rig.Factory!.ResumeWritesAsync(_ => accept, () => authorized, None)));
        Assert.Equal(setsBeforeResume, rig.Log.SetCount);
        return new($"{resumed}{rig.PauseState}", rig.Log.Take().Lines);

        Task<string> WriteAsync() => TraceText.OutcomeAsync(async () =>
        {
            await write.Run(rig.Port);
            return null;
        });
    }

    private static string FindRepositoryRoot()
    {
        string? directory = AppContext.BaseDirectory;
        while (directory is not null && !File.Exists(Path.Combine(directory, "OpenBlade.slnx")))
        {
            directory = Directory.GetParent(directory)?.FullName;
        }
        return directory ?? throw new DirectoryNotFoundException("Could not find OpenBlade.slnx.");
    }
}
