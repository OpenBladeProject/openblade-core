using System.Text;
using System.Text.Json;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// The v2 thermal records: a split roll, which carries the rows of what is still live into
// the next journal, and a compaction, which takes replaced curve steps out of one. The
// Rust reader (thermal_history.rs v2_*) consumes the same vector, which derives from the
// documented grammar and from neither reader. No service, pipe or firmware is involved.
[System.Runtime.Versioning.SupportedOSPlatform("windows")]
public sealed class NativeThermalHistoryV2Tests : IDisposable
{
    private const string Journal = "thermal-mutation.journal", Stage = Journal + ".rollover", RowStage = Journal + ".pending";
    private static readonly string[] Kinds = ["segment", "checkpoint", "roll"];
    private readonly NativeFixtureRoots fixtures = new();
    private readonly JsonDocument document = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "thermal-history-v2.json")));
    private readonly WindowsNativeEpochFiles files = ManagedMailboxCorrectionTests.Bootstrap();
    // Two generations, whose runs wrote the rows. The first one's process exit was proven.
    private readonly NativeOwnerCustody.OwnerReference[] owners;
    private readonly NativeEpochRecord[] records;

    public NativeThermalHistoryV2Tests()
    {
        string[] nonces = [.. Vector.GetProperty("owners").EnumerateArray().Select(nonce => nonce.GetString()!)];
        owners = [.. nonces.Select((nonce, n) => new NativeOwnerCustody.OwnerReference(new string('1', 32), new string((char)('2' + n), 32), new string('3', 64) + "-service", $"{17 + n}:1", nonce, new string('f', 64)))];
        records = [.. owners.Select(owner => new NativeEpochRecord(NativeEpochPhase.Retired, owner.Epoch, new string('0', 64), 1, owner.Installation, new string('a', 64), new string('b', 32), owner.Service, new string('c', 64) + "-agent", new string('0', 64), new string('d', 64)))];
    }

    public void Dispose()
    {
        document.Dispose();
        files.Dispose();
        fixtures.Dispose();
    }

    private JsonElement Vector => document.RootElement;

    // The files of one state of the vector, by their names below the owner directory.
    private SortedDictionary<string, byte[]> Files(JsonElement state) => new(state.EnumerateObject().ToDictionary(file => file.Name, file =>
        Encoding.ASCII.GetBytes(string.Concat(file.Value.EnumerateArray().Select((part, n) => n == 0 ? part.GetString()! : Vector.GetProperty("rows").GetProperty(part.GetString()!).GetString() + "\n")))), StringComparer.Ordinal);

    private void Place(SortedDictionary<string, byte[]> state)
    {
        string owner = Path.Combine(files.Root, "owner"), history = Path.Combine(owner, "thermal-history");
        foreach (string name in new[] { Journal, Stage, RowStage }) { File.Delete(Path.Combine(owner, name)); }
        if (Directory.Exists(history)) { Directory.Delete(history, recursive: true); }
        foreach (var (name, bytes) in state)
        {
            string path = Path.Combine(owner, name);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllBytes(path, bytes);
        }
    }

    private WindowsNativeThermalHistory Read(SortedDictionary<string, byte[]> state, bool exited = true)
    {
        Place(state);
        return WindowsNativeThermalHistory.Read(files, owners, exited ? owners[0] : null);
    }

    private void Refused(SortedDictionary<string, byte[]> state, string what)
    {
        Assert.True(Record.Exception(() => Read(state)) is IOException or InvalidDataException, what);
        Assert.True(Record.Exception(() => Read(state, exited: false)) is IOException or InvalidDataException, what);
        // Reading changes nothing, and neither does refusing.
        foreach (var (name, bytes) in state) { Assert.Equal(bytes, File.ReadAllBytes(Path.Combine(files.Root, "owner", name))); }
    }

    // What both generations' proofs commit to.
    private string[] Generations(WindowsNativeThermalHistory history) => [.. records.Where(record => history.Epochs.Contains(record.Epoch)).Select(record => history.Generation(record, Service(record), owners,
        owners.ToDictionary(owner => owner.Process.Replace(':', '-') + ".bin", _ => 0, StringComparer.Ordinal)))];

    private static NativeArtifact Service(NativeEpochRecord record) => new(record.ServiceId, "service", "target", "source", "features", "compiler", "release", 1, new string('e', 64), "none", 2,
        "service-thermal-mutation-v1,service-fan-mutation-v2,service-battery-policy-v1,service-temporary-charge-v1,service-hyperboost-v1");

    private static bool SecondFormat(SortedDictionary<string, byte[]> state) => state.Values.Any(bytes => Encoding.ASCII.GetString(bytes) is var text
        && text.StartsWith("OpenBlade.Thermal", StringComparison.Ordinal) && text.Split('\n')[0].EndsWith(".v2", StringComparison.Ordinal));

    private static void AssertReaders(WindowsNativeThermalHistory history, NativeEpochRecord record, bool second, string name)
    {
        var service = Service(record);
        Assert.Equal(second ? "thermal record in a newer format" : null, history.NotReadBy(service));
        Assert.Null(history.NotReadBy(service with { Features = "features,thermal-history-record-v2" }));
        Assert.True(!second || history.NotReadBy(service with { Features = "thermal-history-record-v20" }) is not null, name);
    }

    [Fact]
    public void V2HistoriesMatchTheNativeReader()
    {
        int refused = 0;
        foreach (var c in Vector.GetProperty("histories").EnumerateArray())
        {
            string name = c.GetProperty("name").GetString()!;
            var state = Files(c.GetProperty("files"));
            if (!c.GetProperty("accepted").GetBoolean()) { Refused(state, name); refused++; continue; }
            Exception? failure = Record.Exception(() => Read(state));
            Assert.True(failure is null, $"{name}: {failure}");
            var history = Read(state);
            AssertReaders(history, records[0], SecondFormat(state), name);
            // Held fans still name the run that must hand them back, and only its proven end reads them.
            bool held = history.Handback!.OwnedFan is not null;
            Assert.Equal(held, Record.Exception(() => Read(state, exited: false)) is not null);
        }
        Assert.True(refused > 40);
    }

    // The files that each operation leaves up to each one. All but the last are whole; the
    // last is any part of what a write leaves.
    private IEnumerable<(string[] Names, SortedDictionary<string, byte[]> State)> States(JsonElement operation)
    {
        var before = Files(operation.GetProperty("before"));
        var after = Files(operation.GetProperty("after"));
        var written = after.Where(file => file.Key != Journal && !before.ContainsKey(file.Key))
            .OrderBy(file => Array.FindIndex(Kinds, kind => Path.GetFileName(file.Key).StartsWith(kind, StringComparison.Ordinal)))
            .Append(new(Stage, after[Journal])).ToArray();
        for (int left = 1; left <= written.Length; left++)
        {
            var state = new SortedDictionary<string, byte[]>(before, StringComparer.Ordinal);
            foreach (var (name, bytes) in written[..left]) { state.Add(name, bytes); }
            yield return ([.. written[..left].Select(file => file.Key)], state);
        }
    }

    [Fact]
    public void V2OperationsMatchTheNativeReaderAtEveryCut()
    {
        var operations = Vector.GetProperty("operations").EnumerateArray().ToArray();
        Assert.True(operations.Length > 20);
        foreach (var operation in operations)
        {
            string name = operation.GetProperty("name").GetString()!;
            var before = Read(Files(operation.GetProperty("before")));
            var after = Read(Files(operation.GetProperty("after")));
            bool compaction = operation.GetProperty("kind").GetString() == "compaction";
            // Neither changes what a run leaves, and a roll moves rows without changing them.
            Assert.Equal(before.Handback, after.Handback);
            Assert.Equal(before.OwnedHyperBoost, after.OwnedHyperBoost);
            Assert.Equal(!compaction, Generations(before).SequenceEqual(Generations(after)));
            bool second = SecondFormat(Files(operation.GetProperty("after")));
            var commitments = new HashSet<string>(StringComparer.Ordinal) { before.Commitment, after.Commitment };
            foreach (var (names, state) in States(operation))
            {
                string last = names[^1];
                byte[] whole = state[last];
                foreach (byte[] cut in new[] { [], whole[..1], whole[..^1], whole, new byte[whole.Length] })
                {
                    state[last] = cut;
                    var history = Read(state);
                    Assert.Equal(before.Handback, history.Handback);
                    Assert.Equal(before.OwnedHyperBoost, history.OwnedHyperBoost);
                    // The proof of the run that ended must still hold once somebody finishes the operation.
                    Assert.Equal(Generations(after), Generations(history));
                    Assert.True(commitments.Add(history.Commitment), $"{name}: {names.Length} {cut.Length}");
                    // A segment alone may be a full roll's, whose records every build reads, unless fans are held.
                    bool either = !compaction && names.Length == 1 && before.Handback!.OwnedFan is null;
                    AssertReaders(history, records[0], either ? SecondFormat(state) : second, name);
                }
                state[last] = whole;
                Assert.True(Record.Exception(() => Read(state, exited: false)) is IOException, name);
                // Up to the whole journal a segment may be a full roll's, which only held fans refuse.
                int longer = names.Length == 1 && last != Stage && before.Handback!.OwnedFan is null ? state[Journal].Length + 1 - whole.Length : 1;
                Refused(new(state, StringComparer.Ordinal) { [last] = [.. whole, .. new byte[longer]] }, $"{name}: a longer last file");
                Refused(new(state, StringComparer.Ordinal) { [RowStage] = [] }, $"{name}: a row's stage");
                foreach (string earlier in names[..^1])
                {
                    byte[] changed = [.. state[earlier]];
                    changed[^1] ^= 1;
                    Refused(new(state, StringComparer.Ordinal) { [earlier] = changed }, $"{name}: a changed {earlier}");
                    var missing = new SortedDictionary<string, byte[]>(state, StringComparer.Ordinal);
                    missing.Remove(earlier);
                    Refused(missing, $"{name}: no {earlier}");
                }
            }
        }
    }

    // A full roll over something live is a v1 one, also where a split roll could start. No cut of it asks for a
    // build that reads the v2 records, not even one whose segment is so short that a split roll leaves it too.
    [Fact]
    public void AFullRollOverSomethingLiveIsReadAsOne()
    {
        foreach (var c in Vector.GetProperty("full").EnumerateArray())
        {
            string name = c.GetProperty("name").GetString()!;
            var before = Read(Files(c.GetProperty("before")));
            _ = Read(Files(c.GetProperty("after")));
            foreach (var (names, state) in States(c))
            {
                byte[] whole = state[names[^1]];
                foreach (byte[] cut in new[] { [], whole[..1], whole[..^1], whole })
                {
                    state[names[^1]] = cut;
                    var history = Read(state);
                    Assert.Equal(before.Handback, history.Handback);
                    Assert.Equal(Generations(before), Generations(history));
                    AssertReaders(history, records[0], second: false, name);
                }
            }
        }
    }

    [Fact]
    public void NoFileStandsBesideAJournalThatNoV2OperationStartsFrom()
    {
        var idle = Vector.GetProperty("idle").EnumerateArray().ToArray();
        Assert.True(idle.Length >= 8);
        foreach (var c in idle)
        {
            string name = c.GetProperty("name").GetString()!;
            var state = Files(c.GetProperty("before"));
            _ = Read(state);
            state.Add(c.GetProperty("kind").GetString() == "roll" ? "thermal-history/segment-00000000000000000001.bin" : Stage, []);
            Refused(state, name);
        }
    }

    // The name is what Cargo.toml brings into every build that reads the journal, and the
    // record version it stands for is the one that this reader takes.
    [Fact]
    public void TheFormatNameIsTheBuilds()
    {
        string manifest = File.ReadAllText(Path.Combine(AppContext.BaseDirectory, "openblade-windows-host.Cargo.toml"));
        Assert.Contains($"\n{WindowsNativeThermalHistory.SecondFormat} = []", manifest.ReplaceLineEndings("\n"), StringComparison.Ordinal);
        Assert.Contains($"\"{WindowsNativeThermalHistory.SecondFormat}\"", manifest.ReplaceLineEndings("\n").Split('\n').Single(line => line.StartsWith("service-thermal-mutation-v1 = [", StringComparison.Ordinal)), StringComparison.Ordinal);
    }
}
