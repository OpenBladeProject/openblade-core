using System.Globalization;
using System.Text;
using System.Text.Json;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// Sealed owner runs and launches, from the vectors the native Service's reader
// judges too (owner_seal_tests.rs, sealed_launches_tests.rs). The sealed files
// here are written by this class, not by the reader under test, and a history
// proves the same with and without them.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class NativeSealedHistoryTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    private static readonly string[] Phases = ["Reserved", "Active", "Retiring", "Retired"];
    private const string Drain = "OpenBlade.NativeTransportDrain.v1";

    private static JsonElement Vectors()
    {
        using var document = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "native-owner-runs-v1.json")));
        return document.RootElement.Clone();
    }
    private static string Text(long value) => value.ToString(CultureInfo.InvariantCulture);
    private static JsonElement? Optional(JsonElement item, string name) => item.TryGetProperty(name, out var value) ? value : null;

    private sealed record OwnerRecord(string Phase, string Installation, string Epoch, string Artifact, string Process, string Nonce, byte[] Bytes)
    {
        internal string Digest => NativeCanonical.Digest(Bytes);
    }

    // The records of a case; `changed` names one run's changes besides the case's own.
    private static List<OwnerRecord> Records(JsonElement vectors, JsonElement test, (string Run, JsonElement Change)? changed = null)
    {
        var records = new List<OwnerRecord>();
        int closed = test.GetProperty("runs").GetInt32();
        int split = Optional(test, "split")?.GetInt32() ?? int.MaxValue;
        int[] reserved = Reserved(test);
        string[] open = Optional(test, "open")?.EnumerateArray().Select(p => p.GetString()!).ToArray() ?? [];
        for (int run = 1; run <= closed + 1; run++)
        {
            var generation = vectors.GetProperty("generations")[run > split ? 1 : 0];
            JsonElement? change = changed is { } other && other.Run == Text(run) ? other.Change
                : Optional(test, "change") is { } changes ? Optional(changes, Text(run)) : null;
            string Field(string name, string value) => change is { } c && Optional(c, name) is { } v ? v.GetString()! : value;
            string installation = Field("installation", vectors.GetProperty("installation").GetString()!);
            string epoch = generation.GetProperty("epoch").GetString()!;
            string artifact = Field("artifact", generation.GetProperty("artifact").GetString()!);
            string process = Field("process", $"{run}:{1000 + run}");
            string nonce = Field("nonce", run.ToString("x64", CultureInfo.InvariantCulture));
            foreach (string phase in run > closed ? open : reserved.Contains(run) ? Phases[..1] : Phases)
            {
                string predecessor = records.Count == 0 ? new string('0', 64) : records[^1].Digest;
                records.Add(new(phase, installation, epoch, artifact, process, nonce, Encoding.ASCII.GetBytes(string.Join('\n',
                    "OpenBlade.NativeOwner.v1", phase, Text(records.Count + 1), predecessor, installation, epoch, artifact, process, nonce, ""))));
            }
        }
        return records;
    }
    // The closed runs that never became Active and are one record each.
    private static int[] Reserved(JsonElement test) => Optional(test, "reserved")?.EnumerateArray().Select(run => run.GetInt32()).ToArray() ?? [];
    private static string RecordName(int sequence) => $"owner-{sequence:D20}.bin";
    private static string SealedName(int number) => $"owner-runs-{number:D20}.bin";

    // Sealed file `number` over `count` runs of `records` from record `first` on.
    private static byte[] Seal(List<OwnerRecord> records, int number, int first, int count)
    {
        var text = new StringBuilder();
        void Line(string line) => text.Append(line).Append('\n');
        var runs = Enumerable.Range(first - 1, records.Count - first + 1).Where(at => records[at].Phase == "Reserved").Take(count).ToArray();
        // A closed run is four records, or its reservation alone.
        bool Whole(int at) => at + 3 < records.Count && records[at + 3].Phase == "Retired";
        int last = runs[^1] + (Whole(runs[^1]) ? 4 : 1);
        Line("OpenBlade.NativeOwnerRuns.v1"); Line(Text(number)); Line(Text(first));
        Line(first == 1 ? new string('0', 64) : records[first - 2].Digest);
        Line(Text(last)); Line(records[last - 1].Digest); Line(records[first - 1].Installation); Line(Text(count));
        string generation = "";
        foreach (int at in runs)
        {
            string next = $"Generation {records[at].Epoch} {records[at].Artifact}";
            if (next != generation) { Line(next); generation = next; }
            Line($"{(Whole(at) ? "Retired" : "Reserved")} {records[at].Process} {records[at].Nonce}");
        }
        return Encoding.ASCII.GetBytes(text.ToString());
    }

    private static Dictionary<string, byte[]> Files(JsonElement vectors, JsonElement test)
    {
        var records = Records(vectors, test);
        int[] counts = test.GetProperty("sealed").EnumerateArray().Select(v => v.GetInt32()).ToArray();
        int[] reserved = Reserved(test);
        // The records of the first runs.
        int Length(int runs) => Enumerable.Range(1, runs).Sum(run => reserved.Contains(run) ? 1 : 4);
        int through = Length(counts.Sum());
        bool Within(string name, int sequence) => Optional(test, name) is { } ranges
            && ranges.EnumerateArray().Any(range => range[0].GetInt32() <= sequence && sequence <= range[1].GetInt32());
        var files = new Dictionary<string, byte[]>();
        for (int sequence = 1; sequence <= records.Count; sequence++)
        {
            if (sequence <= through ? Within("covered", sequence) : !Within("missing", sequence)) { files.Add(RecordName(sequence), records[sequence - 1].Bytes); }
        }
        for (int number = 1; number <= counts.Length; number++) { files.Add(SealedName(number), Seal(records, number, 1 + Length(counts[..(number - 1)].Sum()), counts[number - 1])); }
        if (Optional(test, "stage") is { } stage)
        {
            files.Add("owner-runs.pending", stage.ValueKind == JsonValueKind.String ? Encoding.ASCII.GetBytes(stage.GetString()!)
                : Seal(records, counts.Length + 1, 1, stage.GetProperty("runs").GetInt32()));
        }
        if (Optional(test, "fault") is not { } fault) { return files; }
        string kind = fault.GetProperty("kind").GetString()!;
        int Number(string name) => fault.GetProperty(name).GetInt32();
        switch (kind)
        {
            case "change-record" or "change-sealed":
                Change(files, kind == "change-record" ? RecordName(Number("sequence")) : SealedName(Number("number")), fault); break;
            case "tear-record" or "tear-sealed":
                Tear(files, kind == "tear-record" ? RecordName(Number("sequence")) : SealedName(Number("number"))); break;
            case "remove-record" or "remove-sealed":
                Assert.True(files.Remove(kind == "remove-record" ? RecordName(Number("sequence")) : SealedName(Number("number")))); break;
            case "copy-sealed": files[SealedName(Number("number"))] = files[SealedName(Number("of"))]; break;
            case "renumber-sealed":
                Assert.True(files.Remove(SealedName(Number("number")), out byte[]? moved));
                string[] lines = Encoding.ASCII.GetString(moved!).Split('\n');
                lines[1] = Text(Number("to"));
                files.Add(SealedName(Number("to")), Encoding.ASCII.GetBytes(string.Join('\n', lines))); break;
            case "foreign-sealed":
                int at = Number("number");
                byte[] foreign = Seal(Records(vectors, test, (Text(Number("run")), fault.GetProperty("change"))), at, 1 + Length(counts[..(at - 1)].Sum()), counts[at - 1]);
                Assert.NotEqual(files[SealedName(at)], foreign);
                files[SealedName(at)] = foreign; break;
            case "file": files[fault.GetProperty("name").GetString()!] = Encoding.ASCII.GetBytes(fault.GetProperty("text").GetString()!); break;
            default: throw new InvalidOperationException(kind);
        }
        return files;
    }
    private static void Change(Dictionary<string, byte[]> files, string name, JsonElement fault)
    {
        string text = Encoding.ASCII.GetString(files[name]), from = fault.GetProperty("from").GetString()!;
        int at = text.IndexOf(from, StringComparison.Ordinal);
        Assert.True(at >= 0, name);
        files[name] = Encoding.ASCII.GetBytes(text[..at] + fault.GetProperty("to").GetString() + text[(at + from.Length)..]);
    }
    private static void Tear(Dictionary<string, byte[]> files, string name) => files[name] = files[name][..(files[name].Length / 2)];

    private static void Write(string directory, Dictionary<string, byte[]> files)
    {
        foreach (var (name, bytes) in files) { File.WriteAllBytes(Path.Combine(directory, name), bytes); }
    }

    // What loads in durable_owner.rs is walked here, and Setup finds a retired
    // owner exactly where a later native process finds a clean end. Setup
    // reads the state a seal leaves at each of its steps and changes nothing.
    [Fact]
    public void SharedSealedHistoriesAreJudgedAsTheNativeReaderJudgesThem()
    {
        var vectors = Vectors();
        int cases = 0, crashes = 0;
        foreach (var test in vectors.GetProperty("cases").EnumerateArray())
        {
            string name = test.GetProperty("name").GetString()!;
            using var files = ManagedMailboxCorrectionTests.Bootstrap();
            string directory = Path.Combine(files.Root, "owner");
            foreach (var generation in vectors.GetProperty("generations").EnumerateArray())
            { Directory.CreateDirectory(Path.Combine(files.Root, generation.GetProperty("epoch").GetString()!, "attempts")); }
            Write(directory, Files(vectors, test));
            var before = Directory.GetFiles(directory).ToDictionary(p => p, p => Path.GetFileName(p) == "writer.lock" ? [] : File.ReadAllBytes(p));
            bool loads = test.GetProperty("loads").GetBoolean();
            if (test.GetProperty("retired").GetBoolean())
            {
                Assert.True(loads, name);
                var records = Records(vectors, test);
                using var owner = NativeOwnerCustody.AcquireRetiredOwner(files);
                // The owners and the commitment are those of the record files alone.
                Assert.Equal(records.Where(r => r.Phase == "Active").Select(r => new NativeOwnerCustody.OwnerReference(r.Installation, r.Epoch, r.Artifact, r.Process, r.Nonce, r.Digest)), owner.References);
                Assert.Equal(NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.NativeOwnerHistory.v1", Text(records.Count), records[^1].Digest)), owner.Commitment);
            }
            else
            {
                var error = Assert.Throws<NativeRecoveryException>(() => NativeOwnerCustody.AcquireRetiredOwner(files));
                Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, error.Reason);
                Assert.True(loads == (error.InnerException?.Message == "Native ownership drain remains unresolved; enrollment was preserved."), name + ": " + error.InnerException?.Message);
            }
            Assert.Equal(before.Keys.Order(StringComparer.Ordinal), Directory.GetFiles(directory).Order(StringComparer.Ordinal));
            foreach (var (path, bytes) in before.Where(f => Path.GetFileName(f.Key) != "writer.lock")) { Assert.Equal(bytes, File.ReadAllBytes(path)); }
            cases++;
            if (Optional(test, "crash") is not null) { crashes++; }
        }
        Assert.Equal((73, 11), (cases, crashes));
        var known = vectors.GetProperty("known");
        Assert.Equal(known.GetProperty("text").GetString(), Encoding.ASCII.GetString(Seal(Records(vectors, known), 1, 1, known.GetProperty("sealed").GetInt32())));
    }

    [Fact]
    public void SealedOwnerFilesAreBounded()
    {
        var vectors = Vectors();
        using var files = ManagedMailboxCorrectionTests.Bootstrap();
        string directory = Path.Combine(files.Root, "owner");
        int bound = NativeSealedOwnerRuns.MaximumFiles;
        Assert.Equal(2048, bound);
        using var recipe = JsonDocument.Parse($$"""{"runs":{{bound + 1}}}""");
        var records = Records(vectors, recipe.RootElement);
        for (int number = 1; number <= bound; number++) { File.WriteAllBytes(Path.Combine(directory, SealedName(number)), Seal(records, number, 4 * number - 3, 1)); }
        for (int sequence = 4 * bound + 1; sequence <= records.Count; sequence++) { File.WriteAllBytes(Path.Combine(directory, RecordName(sequence)), records[sequence - 1].Bytes); }
        using (var owner = NativeOwnerCustody.AcquireRetiredOwner(files)) { Assert.Equal(bound + 1, owner.References.Length); }
        Assert.Equal(256, NativeSealedOwnerRuns.Records(Seal(records, 1, 1, 64), 1).Count);
        Assert.Throws<IOException>(() => NativeSealedOwnerRuns.Records(Seal(records, 1, 1, 65), 1));
        File.WriteAllBytes(Path.Combine(directory, SealedName(bound + 1)), "x"u8.ToArray());
        Assert.Contains("bound", Assert.Throws<NativeRecoveryException>(() => NativeOwnerCustody.AcquireRetiredOwner(files)).InnerException!.Message, StringComparison.Ordinal);
    }

    // A generation proves the same retirement with its launches sealed as
    // with every record file, and refuses what the native launcher refuses.
    [Fact]
    public async Task SharedSealedLaunchesProveWhatTheirRecordsProve()
    {
        using var epochs = ManagedMailboxCorrectionTests.Bootstrap(); using var managed = ManagedMailboxCorrectionTests.Handoff();
        using var packages = await ManagedMailboxCorrectionTests.Packages(mutation: true);
        var storage = new ManagedMailboxStorage(() => false, () => throw new InvalidOperationException("No legacy root"), () => managed.RetainFixtureView());
        var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
        using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(managed, packages, run, '6');
        NativeEpochRecord record;
        using (var tx = WindowsNativeEpochTransaction.Begin(epochs.RetainFixtureView(), packages.Native, Guid.ParseExact(new string('6', 32), "N"), managedTransfer: transfer, storage: storage))
        { record = tx.Record; tx.MarkStartupSubmitted(); }
        string directory = Path.Combine(epochs.Root, record.Epoch), attempts = Path.Combine(directory, "attempts");
        byte[] origin = File.ReadAllBytes(Path.Combine(directory, "origin.bin"));
        (byte[] Launch, byte[] Drain) Derive(uint pid, long created)
        {
            byte[] launch = NativeCanonical.Lines("OpenBlade.NativeServiceLaunch.v1", record.Epoch, NativeCanonical.Digest(origin), record.Request, record.Package, record.ServiceId,
                Text(pid), Text(created), "0", "LocalSystem-primary-session0", NativeStartupOwner.EncodePath(Path.Combine(directory, "app", "OpenBlade.Service.exe")));
            return (launch, NativeCanonical.Lines(Drain, record.Epoch, NativeCanonical.Digest(launch), Text(pid), Text(created)));
        }
        byte[] Prove(Dictionary<string, byte[]> files)
        {
            foreach (string path in Directory.GetFiles(attempts).Where(p => Path.GetFileName(p) != "custody.lock")) { File.Delete(path); }
            Write(attempts, files);
            using var owner = NativeOwnerCustody.AcquireRetiredOwner(epochs);
            byte[] proof = WindowsNativeAttemptHistory.RequireDrained(epochs, record, directory, packages.Native.Service, owner);
            foreach (var (name, bytes) in files) { Assert.Equal(bytes, File.ReadAllBytes(Path.Combine(attempts, name))); }
            return proof;
        }
        int cases = 0;
        foreach (var test in Vectors().GetProperty("launchCases").EnumerateArray())
        {
            string name = test.GetProperty("name").GetString()!;
            var whole = new Dictionary<string, byte[]>();
            var processes = Enumerable.Range(1, test.GetProperty("launches").GetInt32()).Select(n => (Pid: (uint)n, Created: 1000L + n)).OrderBy(p => $"{p.Pid}-{p.Created}.bin", StringComparer.Ordinal).ToArray();
            foreach (var (pid, created) in processes)
            {
                var (launch, drain) = Derive(pid, created);
                whole.Add($"launch-{pid}-{created}.bin", launch); whole.Add($"drain-{pid}-{created}.bin", drain);
            }
            byte[] expected = Prove(whole);
            var files = new Dictionary<string, byte[]>(whole);
            uint[] undrained = Optional(test, "undrained")?.EnumerateArray().Select(v => v.GetUInt32()).ToArray() ?? [];
            foreach (uint pid in undrained) { Assert.True(files.Remove($"drain-{pid}-{1000 + pid}.bin")); }
            // A sealed file holds drained launches only.
            var drained = processes.Where(p => !undrained.Contains(p.Pid)).ToArray();
            string[] covered = Optional(test, "covered")?.EnumerateArray().Select(v => v.GetString()!).ToArray() ?? [];
            int number = 0, first = 0;
            foreach (int count in test.GetProperty("sealed").EnumerateArray().Select(v => v.GetInt32()))
            {
                var part = drained[first..(first + count)]; first += count;
                foreach (string leaf in part.SelectMany(p => new[] { $"launch-{p.Pid}-{p.Created}.bin", $"drain-{p.Pid}-{p.Created}.bin" }).Except(covered)) { Assert.True(files.Remove(leaf)); }
                files.Add($"launches-{++number:D20}.bin", SealLaunches(record.Epoch, number, part, Derive));
            }
            if (Optional(test, "fault") is { } fault)
            {
                string leaf = Optional(fault, "name")?.GetString() ?? "";
                switch (fault.GetProperty("kind").GetString())
                {
                    case "change": Change(files, leaf, fault); break;
                    case "tear": Tear(files, leaf); break;
                    case "remove": Assert.True(files.Remove(leaf)); break;
                    case "copy": files[leaf] = files[fault.GetProperty("of").GetString()!]; break;
                    case "rename": Assert.True(files.Remove(leaf, out byte[]? moved)); files.Add(fault.GetProperty("to").GetString()!, moved!); break;
                    case "reseal":
                        int resealed = fault.GetProperty("number").GetInt32();
                        files[$"launches-{resealed:D20}.bin"] = SealLaunches(record.Epoch, resealed, [.. fault.GetProperty("launches").EnumerateArray().Select(n => (n.GetUInt32(), 1000L + n.GetInt64()))], Derive); break;
                    case "file": files[leaf] = Encoding.ASCII.GetBytes(fault.GetProperty("text").GetString()!); break;
                    default: throw new InvalidOperationException(name);
                }
            }
            if (test.GetProperty("drained").GetBoolean()) { Assert.True(expected.AsSpan().SequenceEqual(Prove(files)), name); }
            else
            {
                Exception? refusal = Record.Exception(() => Prove(files));
                Assert.True(refusal is IOException or InvalidDataException, name + ": " + refusal);
                // An undrained launch is the only refusal of a history that loads.
                Assert.True(test.GetProperty("loads").GetBoolean() == refusal!.Message.Contains("cannot authenticate metadata abandonment", StringComparison.Ordinal), name + ": " + refusal.Message);
            }
            cases++;
        }
        Assert.Equal(30, cases);
        // The bound on sealed files, whatever they hold.
        Dictionary<string, byte[]> Single(int count) => Enumerable.Range(1, count).ToDictionary(n => $"launches-{n:D20}.bin", n => SealLaunches(record.Epoch, n, [((uint)n, 1)], Derive));
        _ = Prove(Single(NativeSealedLaunches.MaximumFiles));
        Assert.Equal(NativeRecoveryReason.AttemptHistoryOverLimit, Assert.Throws<NativeRecoveryException>(() => Prove(Single(NativeSealedLaunches.MaximumFiles + 1))).Reason);
        // The original process may be sealed; one that never launched may not be claimed.
        var sealedOnly = new Dictionary<string, byte[]> { ["launches-00000000000000000001.bin"] = SealLaunches(record.Epoch, 1, [(17, 1)], Derive) };
        _ = Prove(sealedOnly);
        using (var owner = NativeOwnerCustody.AcquireRetiredOwner(epochs))
        {
            Assert.NotEmpty(WindowsNativeAttemptHistory.RequireDrained(epochs, record, directory, packages.Native.Service, owner, 17, 1));
            Assert.ThrowsAny<IOException>(() => WindowsNativeAttemptHistory.RequireDrained(epochs, record, directory, packages.Native.Service, owner, 18, 1));
        }
        // An owner run belongs to a sealed launch as it does to a launch record.
        string owned = Path.Combine(epochs.Root, "owner");
        byte[]? previous = null;
        for (int sequence = 1; sequence <= 4; sequence++)
        {
            previous = NativeCanonical.Lines("OpenBlade.NativeOwner.v1", Phases[sequence - 1], Text(sequence), previous is null ? new string('0', 64) : NativeCanonical.Digest(previous), record.Installation, record.Epoch, record.ServiceId, "17:1", new string('4', 64));
            File.WriteAllBytes(Path.Combine(owned, RecordName(sequence)), previous);
        }
        _ = Prove(sealedOnly);
        Assert.ThrowsAny<IOException>(() => Prove(new() { ["launches-00000000000000000001.bin"] = SealLaunches(record.Epoch, 1, [(18, 1)], Derive) }));
    }

    private static byte[] SealLaunches(string epoch, int number, (uint Pid, long Created)[] processes, Func<uint, long, (byte[] Launch, byte[] Drain)> derive)
    {
        string set = "OpenBlade.NativeDrainedLaunchSet.v1\n" + string.Concat(processes.Select(p => { var (launch, drain) = derive(p.Pid, p.Created); return NativeCanonical.Digest(launch) + "\n" + NativeCanonical.Digest(drain) + "\n"; }));
        return Encoding.ASCII.GetBytes($"OpenBlade.NativeDrainedLaunches.v1\n{epoch}\n{number}\n{processes.Length}\n{NativeCanonical.Digest(Encoding.ASCII.GetBytes(set))}\n"
            + string.Concat(processes.Select(p => $"Drained {p.Pid}:{p.Created}\n")));
    }

    [Fact]
    public void TheKnownSealedLaunchFileIsReadAsTheServiceWroteIt()
    {
        var known = Vectors().GetProperty("launchKnown");
        string Field(string name) => known.GetProperty(name).GetString()!;
        (byte[], byte[]) Derive(uint pid, long created)
        {
            byte[] launch = NativeCanonical.Lines("OpenBlade.NativeServiceLaunch.v1", Field("epoch"), NativeCanonical.Digest(Encoding.ASCII.GetBytes(Field("origin"))), Field("request"), Field("package"), Field("service"),
                Text(pid), Text(created), "0", "LocalSystem-primary-session0", NativeStartupOwner.EncodePath(Field("image")));
            return (launch, NativeCanonical.Lines(Drain, Field("epoch"), NativeCanonical.Digest(launch), Text(pid), Text(created)));
        }
        var processes = known.GetProperty("launches").EnumerateArray().Select(p => (p[0].GetUInt32(), p[1].GetInt64())).ToArray();
        int number = known.GetProperty("number").GetInt32();
        Assert.Equal(Field("text"), Encoding.ASCII.GetString(SealLaunches(Field("epoch"), number, processes, Derive)));
        Assert.Equal(2, NativeSealedLaunches.Read(Encoding.ASCII.GetBytes(Field("text")), number, Field("epoch"), Derive).Count);
        Assert.Equal(2048, NativeSealedLaunches.MaximumFiles);
    }

    [Theory]
    [InlineData("owner-runs-00000000000000000012.bin", 12)]
    [InlineData("owner-runs-00000000000000000000.bin", null)]
    [InlineData("owner-runs-12.bin", null)]
    [InlineData("owner-runs-+0000000000000000012.bin", null)]
    [InlineData("owner-runs-.bin", null)]
    [InlineData("owner-runs.pending", null)]
    [InlineData("owner-00000000000000000012.bin", null)]
    public void SealedFileNamesAreCanonical(string name, int? number) => Assert.Equal(number, NativeSealedOwnerRuns.Number(name));
}
