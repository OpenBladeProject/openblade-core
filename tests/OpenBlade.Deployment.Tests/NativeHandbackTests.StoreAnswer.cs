using System.Diagnostics;
using System.Globalization;
using System.Text;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Deployment.Tests;

// What the examination says of a native store that no reader accepts, over the
// stores that Setup and the native Service really leave.
public sealed partial class NativeHandbackTests
{
    private static readonly string NoReservation = Path.Combine(Path.GetTempPath(), "OpenBlade.NoFanStop-" + Guid.NewGuid().ToString("N"), "pending.json");
    private static NativeStoreAnswer Examine(WindowsNativeEpochFiles epochs, INativePackageAuthenticator? trust = null, string? fanStop = null)
    {
        using var view = epochs.RetainFixtureView();
        return WindowsNativeStoreExamination.Examine(view, trust ?? LocalDevNativePackageTrust.Default, fanStop ?? NoReservation);
    }
    private static string Shown(NativeStoreAnswer answer) => $"{answer.Verdict} {answer.File} {answer.Sight} {answer.Run}";
    private static void AssertAnswer(string expected, NativeStoreAnswer answer, string? about = null) =>
        Assert.True(Shown(answer) == expected, $"{about}\nExpected {expected}\nActual   {Shown(answer)} {answer.Error}");

    // A store with every kind of record: version A was retired, handed back and
    // sealed, and version B retired over a rolled journal and sealed launches.
    private static async Task<Ended> EveryRecord()
    {
        var ended = await AfterManaged(NativeHandbackResolution.OneShotKey);
        var epochs = ended.Epochs;
        string Owner(int sequence) => Path.Combine(ended.Owner, $"owner-{sequence:D20}.bin");
        byte[][] old = [.. Enumerable.Range(1, 4).Select(sequence => File.ReadAllBytes(Owner(sequence)))];
        string process = LastRun(ended);
        var first = ended.Record;

        var record = await Begin(ended);
        string attempts = Path.Combine(epochs.Root, record.Epoch, "attempts");
        void Drained(uint pid, long created)
        {
            NativeRecoveryTests.AddAttempt(epochs, record, pid, created, false);
            epochs.Publish(Path.Combine(attempts, $"drain-{pid}-{created}.bin"), NativeCanonical.Lines("OpenBlade.NativeTransportDrain.v1", record.Epoch,
                NativeCanonical.Digest(File.ReadAllBytes(Path.Combine(attempts, $"launch-{pid}-{created}.bin"))), $"{pid}", $"{created}"));
        }
        Drained(31, 103);
        byte[] launch = File.ReadAllBytes(Path.Combine(attempts, "launch-31-103.bin")), drain = File.ReadAllBytes(Path.Combine(attempts, "drain-31-103.bin"));
        epochs.Publish(Path.Combine(attempts, "launches-00000000000000000001.bin"), NativeCanonical.Lines("OpenBlade.NativeDrainedLaunches.v1", record.Epoch, "1", "1",
            NativeCanonical.Digest(Encoding.ASCII.GetBytes($"OpenBlade.NativeDrainedLaunchSet.v1\n{NativeCanonical.Digest(launch)}\n{NativeCanonical.Digest(drain)}\n")), "Drained 31:103"));
        File.Delete(Path.Combine(attempts, "launch-31-103.bin")); File.Delete(Path.Combine(attempts, "drain-31-103.bin"));
        Drained(32, 104);

        string previous = NativeCanonical.Digest(old[3]);
        foreach (var (phase, sequence) in new[] { ("Reserved", 5), ("Active", 6) })
        {
            byte[] bytes = NativeCanonical.Lines("OpenBlade.NativeOwner.v1", phase, sequence.ToString(CultureInfo.InvariantCulture), previous, record.Installation, record.Epoch, record.ServiceId, NextProcess, NonceOf(NextProcess));
            epochs.Publish(Owner(sequence), bytes);
            previous = NativeCanonical.Digest(bytes);
        }
        epochs.Publish(Path.Combine(ended.Owner, "owner-runs-00000000000000000001.bin"), NativeCanonical.Lines("OpenBlade.NativeOwnerRuns.v1", "1", "1", new string('0', 64), "4", NativeCanonical.Digest(old[3]),
            first.Installation, "1", $"Generation {first.Epoch} {first.ServiceId}", $"Retired {process} {NonceOf(process)}"));
        for (int sequence = 1; sequence <= 4; sequence++) { File.Delete(Owner(sequence)); }
        NativeThermalHistoryTests.Roll(epochs, Performance(NonceOf(NextProcess), 5), Performance(NonceOf(NextProcess), 5, "aaaaaaaa-bbbb-cccc-dddd-000000000002"));
        await Retire(ended);
        return ended;
    }

    private static string[] StoreSnapshot(WindowsNativeEpochFiles epochs) => [.. Directory.EnumerateFileSystemEntries(epochs.Root, "*", SearchOption.AllDirectories).Order(StringComparer.Ordinal)
        .Select(path => Directory.Exists(path) ? path : $"{path} {new FileInfo(path).Length} {File.GetLastWriteTimeUtc(path).Ticks}")];

    // The ends that leave a record which was never written whole. Everything else
    // that Setup refuses is whole, or can be read as an unfinished step.
    private static readonly Dictionary<string, string> TornEnds = new(StringComparer.Ordinal)
    {
        ["an owner record is torn"] = @"Damaged owner\owner-00000000000000000002.bin Broken Unfinished",
        ["an owner record is torn in the middle"] = @"Damaged owner\owner-00000000000000000002.bin Broken Unfinished",
        ["an owner record is empty"] = @"Damaged owner\owner-00000000000000000004.bin NoFirstLine Unfinished",
        ["the journal of a run that ends active holds no bytes"] = @"Damaged owner\thermal-mutation.journal NoFirstLine Unfinished",
        ["a launch record is torn"] = @"Damaged EPOCH\attempts\launch-18-2.bin NoFirstLine Unfinished",
        ["a drain record is torn"] = @"Damaged EPOCH\attempts\drain-17-1.bin Broken Unfinished",
    };

    // No other end of a native Service is damage, and looking changes nothing.
    [Theory]
    [MemberData(nameof(EndNames))]
    public async Task OnlyTornRecordsAreDamagedInTheEndsOfANativeService(string name)
    {
        using var ended = await Generation(name);
        string[] before = StoreSnapshot(ended.Epochs);
        var answer = Examine(ended.Epochs);
        AssertAnswer(TornEnds.GetValueOrDefault(name, "NotProven   Unfinished").Replace("EPOCH", ended.Record.Epoch, StringComparison.Ordinal), answer);
        Assert.Equal(before, StoreSnapshot(ended.Epochs));
        if (ended.End.GetProperty("setup").GetString() != "retired") { return; }
        Assert.Equal(NativeStoreVerdict.NotProven, answer.Verdict);
        await Retire(ended);
        AssertAnswer("NotProven   Ended", Examine(ended.Epochs));
    }

    [Fact]
    public async Task AStoreWithEveryRecordIsWhole()
    {
        using var ended = await EveryRecord();
        string[] before = StoreSnapshot(ended.Epochs);
        AssertAnswer("NotProven   Ended", Examine(ended.Epochs));
        Assert.Equal(before, StoreSnapshot(ended.Epochs));
        Assert.Null(ReaderRefuses(ended));
        // A drain that an interrupted deletion left: its launch is in a sealed file.
        string drained = Directory.GetFiles(ended.Epochs.Root, "drain-32-104.bin", SearchOption.AllDirectories).Single(), left = drained.Replace("32-104", "31-103", StringComparison.Ordinal);
        File.WriteAllBytes(left, Encoding.ASCII.GetBytes(File.ReadAllText(drained).Replace("\n32\n104\n", "\n31\n103\n", StringComparison.Ordinal)));
        AssertAnswer("NotProven   Ended", Examine(ended.Epochs));
        File.Delete(left);
        // What a power loss leaves of a file that never got its name.
        foreach (string folder in new[] { "", "owner", ended.Record.Epoch, Path.Combine(ended.Record.Epoch, "attempts") })
        {
            string temporary = Path.Combine(ended.Epochs.Root, folder, "receipt-" + new string('e', 32) + ".tmp");
            File.WriteAllBytes(temporary, "OpenBl"u8.ToArray());
            AssertAnswer("NotProven   Ended", Examine(ended.Epochs), folder);
            File.Delete(temporary);
        }

        // The versions of these records that this store does not have, from the ones
        // it has: every format is looked at once.
        var records = Records(ended.Epochs.Root).Select(file => File.ReadAllBytes(Path.Combine(ended.Epochs.Root, file))).Where(bytes => NativeRecordFormat.NameOf(bytes) is not null)
            .GroupBy(bytes => NativeRecordFormat.NameOf(bytes)!).ToDictionary(group => group.Key, group => Encoding.ASCII.GetString(group.First()).Split('\n')[1..^1], StringComparer.Ordinal);
        foreach (var (from, to, fields) in new (string, string, Func<string[], string[]>)[]
        {
            ("NativeRetirementProof.v3", "NativeRetirementProof.v1", f => f[..6]), ("NativeRetirementProof.v3", "NativeRetirementProof.v2", f => f[..7]), ("NativeRetirementProof.v3", "NativeRetirementProof.v4", f => [.. f, f[^1]]),
            ("ManagedMailboxEpoch.v2", "ManagedMailboxEpoch.v1", f => f[..6]), ("NativeHandbackResolution.v2", "NativeHandbackResolution.v1", f => f[..6]),
            ("NativeStartupOwner.v2", "NativeStartupOwner.v1", f => [.. f[..5], @"C:\OpenBlade\OpenBlade.Service.exe"]), ("NativeTransportDrain.v1", "NativeStatusDrain.v2", f => f),
            ("NativePackage.v2", "NativeArtifactRecord.v2", f => Encoding.ASCII.GetString(Convert.FromBase64String(f[8])).Split('\n')[1..^1]), ("NativeArtifactRecord.v2", "NativeArtifactRecord.v1", f => f[..10]),
        })
        {
            string[] other = fields(records["OpenBlade." + from]);
            records.Add("OpenBlade." + to, other);
            var (sight, read) = NativeRecordFormat.Look(NativeCanonical.Lines("OpenBlade." + to, other), to[..to.LastIndexOf('.')]);
            Assert.True(sight is null && read.SequenceEqual(other), $"{to}: {sight}");
        }
        // A word that this version does not know outweighs a field before it that is broken.
        string[] both = [.. records["OpenBlade.NativeDriverMode.v1"]];
        both[1] = "x";
        Assert.Equal(NativeSight.Broken, NativeRecordFormat.Look(NativeCanonical.Lines("OpenBlade.NativeDriverMode.v1", both), "NativeDriverMode").Sight);
        both[3] = "Later";
        Assert.Equal(NativeSight.UnknownFormat, NativeRecordFormat.Look(NativeCanonical.Lines("OpenBlade.NativeDriverMode.v1", both), "NativeDriverMode").Sight);
        // No build admits a guardian yet, so its two records are another version's.
        foreach (string guardian in new[] { "NativeEpoch.v2", "NativePackage.v3" })
        {
            records.Add("OpenBlade." + guardian, []);
            Assert.Equal(NativeSight.UnknownFormat, NativeRecordFormat.Look(NativeCanonical.Lines("OpenBlade." + guardian, "word"), guardian[..^3]).Sight);
        }
        // Setup's two notes do not lie beside a version that runs.
        records.Add("OpenBlade.NativeSetAside.v1", []); records.Add("OpenBlade.NativeSetAsideDone.v1", []);
        Assert.Equal(NativeRecordFormat.KnownForTests.Order(StringComparer.Ordinal), records.Keys.Order(StringComparer.Ordinal));
    }

    // Setup's two notes about records that it set aside are read like the records,
    // but where one is damaged there is nothing to move.
    [Fact]
    public void ADamagedNoteOfAMoveIsNoDamagedRecord()
    {
        using var roots = new NativeFixtureRoots();
        using var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        const string first = NativeSetAsideNote.FileName, second = NativeSetAsideNote.DoneFileName;
        var note = new NativeSetAsideNote(new string('a', 32), "2026-12-30T10:00:00Z", "damaged:Retired.bin");
        NativeStoreAnswer With(byte[]? begun, byte[]? done)
        {
            foreach (var (name, bytes) in new[] { (first, begun), (second, done) })
            {
                string path = Path.Combine(files.Root, name);
                if (bytes is null) { File.Delete(path); } else { File.WriteAllBytes(path, bytes); }
            }
            return Examine(files);
        }
        byte[] one = note.Encode(), two = note.EncodeDone();
        AssertAnswer("NotProven   None", With(one, two));
        AssertAnswer("NotProven   None", With(one, null));
        AssertAnswer($"DamagedNote {first} Gone None", With(null, two));
        AssertAnswer($"DamagedNote {first} Differs None", With((note with { Reason = "other" }).Encode(), two));
        AssertAnswer($"DamagedNote {second} Broken None", With(one, NativeCanonical.Lines("OpenBlade.NativeSetAsideDone.v1", new string('b', 32), NativeCanonical.Digest(one))));
        foreach (var bad in new[] { note with { Id = "0123" }, note with { Time = "yesterday" }, note with { Reason = " " } })
        { AssertAnswer($"DamagedNote {first} Broken None", With(bad.Encode(), null), bad.ToString()); }
        AssertAnswer($"AnotherVersion {first} UnknownFormat None", With(NativeCanonical.Lines("OpenBlade.NativeSetAside.v2", note.Id, note.Time, note.Reason), two[..20]));
        AssertAnswer($"AnotherVersion {second} UnknownFormat None", With(one[..20], NativeCanonical.Lines("OpenBlade.NativeSetAsideDone.v2", note.Id)));
        for (int length = 0; length < one.Length; length++) { Assert.Equal((NativeStoreVerdict.DamagedNote, first), Of(With(one[..length], two))); Assert.Equal((NativeStoreVerdict.DamagedNote, first), Of(With(one[..length], null))); }
        for (int length = 0; length < two.Length; length++) { Assert.Equal((NativeStoreVerdict.DamagedNote, second), Of(With(one, two[..length]))); }
        Assert.Equal((NativeStoreVerdict.DamagedNote, first), Of(With(new byte[one.Length], two)));
        Assert.Equal((NativeStoreVerdict.DamagedNote, second), Of(With(one, new byte[two.Length])));
        // Also beside records that are damaged.
        File.WriteAllBytes(Path.Combine(files.Root, "root.bin"), []);
        Assert.Equal((NativeStoreVerdict.DamagedNote, first), Of(With(one[..^1], null)));
        Assert.Equal((NativeStoreVerdict.Damaged, "root.bin"), Of(With(one, null)));
        static (NativeStoreVerdict, string?) Of(NativeStoreAnswer answer) => (answer.Verdict, answer.File);
    }

    private static Exception? ReaderRefuses(Ended ended) => Xunit.Record.Exception(() =>
        ManagedMailboxNativeCustody.AcquireForReading(ended.Epochs.RetainFixtureView(), LocalDevNativePackageTrust.Default).Dispose());

    // Puts other bytes in a file of the store for as long as `look` runs.
    private static T With<T>(string path, byte[] bytes, Func<T> look)
    {
        byte[] whole = File.ReadAllBytes(path);
        File.WriteAllBytes(path, bytes);
        try { return look(); }
        finally { File.WriteAllBytes(path, whole); }
    }

    private static string NoNames(string file) => System.Text.RegularExpressions.Regex.Replace(System.Text.RegularExpressions.Regex.Replace(file, "[0-9a-f]{64}", "DIGEST"), "^[0-9a-f]{32}", "EPOCH");
    private static string[] Records(string root) => [.. Directory.EnumerateFiles(root, "*", SearchOption.AllDirectories).Select(path => Path.GetRelativePath(root, path)).Where(IsRecord).Order(StringComparer.Ordinal)];
    private static bool IsRecord(string file) => Path.GetFileName(file) != "writer.lock" && !file.EndsWith(".reserved", StringComparison.Ordinal);

    // Each record cut and with zeros where the end was. Inside a line the format
    // alone decides, so only the ends of the lines go through the whole store.
    [Fact]
    public async Task EveryRecordCutAnywhereOrZeroedIsDamaged()
    {
        using var ended = await EveryRecord();
        string root = ended.Epochs.Root;
        var wrong = new List<string>();
        var unread = new SortedSet<string>(StringComparer.Ordinal);
        var clock = Stopwatch.StartNew();
        foreach (string file in Records(root))
        {
            string path = Path.Combine(root, file);
            byte[] whole = File.ReadAllBytes(path);
            var cuts = new SortedSet<int> { 0, 1, whole.Length / 2, whole.Length - 1 };
            if (NativeRecordFormat.NameOf(whole) is { } line && !file.EndsWith(".journal", StringComparison.Ordinal))
            {
                string name = line["OpenBlade.".Length..line.LastIndexOf('.')];
                Assert.Null(NativeRecordFormat.Look(whole, name).Sight);
                for (int length = 0; length < whole.Length; length++)
                {
                    if (length > 0 && whole[length - 1] == '\n') { cuts.Add(length); continue; }
                    if (NativeRecordFormat.Look(whole[..length], name).Sight is not (NativeSight.NoFirstLine or NativeSight.Broken)) { wrong.Add($"{file} cut at {length}"); }
                }
            }
            foreach (var (about, bytes) in cuts.Select(length => ($"cut at {length}", whole[..length]))
                .Append(("zeros", new byte[whole.Length])).Append(("zeros from the middle", [.. whole[..(whole.Length / 2)], .. new byte[whole.Length - whole.Length / 2]])))
            {
                var answer = With(path, bytes, () => Examine(ended.Epochs));
                if (answer.Verdict != NativeStoreVerdict.Damaged || answer.File != file) { wrong.Add($"{file} {about}: {Shown(answer)} {answer.Error?.Message}"); }
            }
            if (With(path, whole[..(whole.Length / 2)], () => ReaderRefuses(ended)) is null) { unread.Add(NoNames(file)); }
        }
        // The reader of a store that has ended looks at none of these. Damage there
        // is seen, and matters only when something else made the reader refuse.
        Assert.Equal([@"EPOCH\handback.json", @"EPOCH\managed-handoff.bin", @"EPOCH\retirement-proofs\DIGEST.bin", @"EPOCH\startup-owner.bin"], unread);
        AssertAnswer("NotProven   Ended", Examine(ended.Epochs));
        Assert.True(wrong.Count == 0, $"{clock.ElapsedMilliseconds} ms\n" + string.Join('\n', wrong));
    }

    // What is said when a record has one other digit, and when it is gone. A dash
    // means that nothing proves damage: no record names it, or a later version
    // could have written it.
    private const string ChangedOrGone = """
        EPOCH\Committed.bin | Differs EPOCH\startup-owner.bin | -
        EPOCH\Provisional.bin | Differs EPOCH\startup-owner.bin | -
        EPOCH\Retired.bin | Differs EPOCH\startup-owner.bin | -
        EPOCH\app\OpenBlade.Service.exe | Differs | Gone
        EPOCH\app\OpenBlade.SessionAgent.exe | Differs | Gone
        EPOCH\attempts\custody.lock | Broken | -
        EPOCH\attempts\drain-17-1.bin | Broken | -
        EPOCH\attempts\drain-32-104.bin | Broken | -
        EPOCH\attempts\exited-30-102.bin | Broken | -
        EPOCH\attempts\launch-17-1.bin | Differs | Gone
        EPOCH\attempts\launch-30-102.bin | Differs | -
        EPOCH\attempts\launch-32-104.bin | Differs | -
        EPOCH\attempts\launches-00000000000000000001.bin | - | -
        EPOCH\handback.json | AnotherVersion | Gone, -
        EPOCH\handback.resolved | AnotherVersion | -
        EPOCH\managed-handoff.bin | - | -
        EPOCH\origin.bin | Differs | Gone
        EPOCH\package.bin | Differs | Gone
        EPOCH\package.exe | Differs | Gone
        EPOCH\preparation.bin | | -
        EPOCH\release.json | Differs | Gone
        EPOCH\release.sig | Differs | Gone
        EPOCH\retirement-proofs\DIGEST.bin | Differs | -
        EPOCH\roles.bin | Differs | Gone
        EPOCH\startup-owner.bin | Differs | Gone
        EPOCH\startup-policy.bin | AnotherVersion | -
        EPOCH\submission.bin | Broken | -
        EPOCH\verification.bin | Differs | Gone
        current.bin | - | -
        owner\keyboard-driver-mode.bin | - | -
        owner\laptop-control-pending.json | - | -
        owner\owner-00000000000000000005.bin | Differs | Gone
        owner\owner-00000000000000000006.bin | - | -
        owner\owner-runs-00000000000000000001.bin | Broken | Gone owner\owner-00000000000000000004.bin
        owner\thermal-history\checkpoint-00000000000000000001.bin | AnotherVersion | Gone
        owner\thermal-history\roll-00000000000000000001.bin | AnotherVersion | -
        owner\thermal-history\segment-00000000000000000001.bin | Differs | Gone
        owner\thermal-mutation.journal | - | -
        root.bin | AnotherVersion | -
        selection-00000000000000000001-0.bin | Differs EPOCH\startup-owner.bin | -
        selection-00000000000000000001-1.bin | Differs EPOCH\startup-owner.bin | -
        selection-00000000000000000001-3.bin | Differs | Gone
        selection-00000000000000000002-0.bin | Differs EPOCH\startup-owner.bin | -
        selection-00000000000000000002-1.bin | Differs EPOCH\startup-owner.bin | -
        selection-00000000000000000002-3.bin | Differs EPOCH\startup-owner.bin | -
        """;

    [Fact]
    public async Task ARecordThatChangedOrIsGoneIsDamagedOnlyWhenAnotherOneNamesIt()
    {
        using var ended = await EveryRecord();
        string root = ended.Epochs.Root, aside = Path.GetTempFileName();
        var seen = new SortedDictionary<string, (SortedSet<string> Changed, SortedSet<string> Gone)>(StringComparer.Ordinal);
        string About(string file, NativeStoreAnswer answer) => answer.Verdict switch
        {
            NativeStoreVerdict.NotProven => "-",
            NativeStoreVerdict.Damaged => $"{answer.Sight}{(answer.File == file ? "" : " " + NoNames(answer.File!))}",
            _ => $"{answer.Verdict}",
        };
        foreach (string file in Records(root))
        {
            string path = Path.Combine(root, file), key = NoNames(file);
            byte[] whole = File.ReadAllBytes(path);
            if (!seen.TryGetValue(key, out var entry)) { seen.Add(key, entry = (new(StringComparer.Ordinal), new(StringComparer.Ordinal))); }
            File.Move(path, aside, overwrite: true);
            try { entry.Gone.Add(About(file, Examine(ended.Epochs))); }
            finally { File.Move(aside, path); }
            // Every version of a record keeps its first line, so a later one is
            // recognized whatever a digest says of it, and whatever is damaged beside it.
            if (NativeRecordFormat.NameOf(whole) is { } line)
            {
                byte[] later = [.. Encoding.ASCII.GetBytes(line[..(line.LastIndexOf('v') + 1)] + "9"), .. whole[line.Length..]];
                var answer = With(path, later, () => With(Path.Combine(root, file == "current.bin" ? "root.bin" : "current.bin"), [], () => Examine(ended.Epochs)));
                Assert.Equal((NativeStoreVerdict.AnotherVersion, file, NativeSight.UnknownFormat), (answer.Verdict, answer.File!, answer.Sight!.Value));
            }
            // Two records in base64, where it depends on the place what a changed digit does.
            if (file.EndsWith("preparation.bin", StringComparison.Ordinal)) { continue; }
            byte[] other = [.. whole];
            // The signature is no text and may have no digit.
            int at = Math.Max(0, Array.FindLastIndex(other, b => b is >= (byte)'0' and <= (byte)'9' or >= (byte)'a' and <= (byte)'f'));
            other[at] = other[at] == (byte)'1' ? (byte)'2' : (byte)'1';
            entry.Changed.Add(About(file, With(path, other, () => Examine(ended.Epochs))));
        }
        // A launch without a drain beside it still names the version it started.
        string attempts = Path.Combine(root, Directory.GetFiles(root, "drain-32-104.bin", SearchOption.AllDirectories).Single()), started = attempts.Replace("drain-", "launch-", StringComparison.Ordinal);
        byte[] drain = File.ReadAllBytes(attempts);
        string[] launch = Encoding.ASCII.GetString(File.ReadAllBytes(started)).Split('\n');
        launch[2] = new string('0', 64);
        File.Delete(attempts);
        AssertAnswer($@"Damaged {Path.GetRelativePath(root, Path.GetDirectoryName(Path.GetDirectoryName(attempts))!)}\origin.bin Differs Ended", With(started, Encoding.ASCII.GetBytes(string.Join('\n', launch)), () => Examine(ended.Epochs)));
        File.WriteAllBytes(attempts, drain);
        // A row that ends as it should and is no JSON.
        string rows = Path.Combine(root, @"owner\thermal-mutation.journal");
        AssertAnswer(@"Damaged owner\thermal-mutation.journal Broken Ended", With(rows, Encoding.ASCII.GetBytes(File.ReadAllText(rows).Replace("{\"request\"", "{#request\"", StringComparison.Ordinal)), () => Examine(ended.Epochs)));
        // The record of a roll names the checkpoint of that roll.
        string history = @"owner\thermal-history", roll = Path.Combine(root, history, "roll-00000000000000000001.bin"), next = Path.Combine(root, history, "checkpoint-00000000000000000002.bin");
        string[] rolled = File.ReadAllText(roll).Split('\n');
        rolled[3] = new string('0', 64);
        AssertAnswer($@"Damaged {history}\roll-00000000000000000001.bin Differs Ended", With(roll, Encoding.ASCII.GetBytes(string.Join('\n', rolled)), () => Examine(ended.Epochs)));
        // What a cut roll left is no damage, unless a later version began it.
        File.WriteAllText(next, "OpenBlade.Therm");
        AssertAnswer("NotProven   Ended", Examine(ended.Epochs));
        File.WriteAllText(next, "OpenBlade.ThermalCheckpoint.v9\n");
        AssertAnswer($@"AnotherVersion {history}\checkpoint-00000000000000000002.bin UnknownFormat Ended", Examine(ended.Epochs));
        File.Delete(next);
        // The whole folder of a version that was selected.
        string generation = Path.Combine(root, ended.Record.Epoch), elsewhere = root + ".elsewhere";
        Directory.Move(generation, elsewhere);
        try { AssertAnswer($@"Damaged {ended.Record.Epoch}\package.bin Gone Ended", Examine(ended.Epochs)); }
        finally { Directory.Move(elsewhere, generation); }
        Assert.Equal(ChangedOrGone.ReplaceLineEndings("\n"), string.Join('\n', seen.Select(pair => $"{pair.Key} | {string.Join(", ", pair.Value.Changed.Reverse())} | {string.Join(", ", pair.Value.Gone.Reverse())}".Replace("|  |", "| |", StringComparison.Ordinal))));
    }

    private sealed class Trust(INativePackageAuthenticator inner) : INativePackageAuthenticator
    {
        internal Func<bool>? Knows { get; init; }
        internal Exception? Refusal { get; init; }
        public Task<IAuthenticatedNativePackage> OpenRetainedNativeAsync(FileStream package, byte[] manifest, byte[] signature, byte[] projection, CancellationToken token) => inner.OpenRetainedNativeAsync(package, manifest, signature, projection, token);
        public bool KnowsKey(Guid installation, string key) => Knows?.Invoke() ?? inner.KnowsKey(installation, key);
        public NativeSignedRelease AuthenticateKeptRelease(byte[] manifest, byte[] signature, byte[] projection) => Refusal is null ? inner.AuthenticateKeptRelease(manifest, signature, projection) : throw Refusal;
        public IAuthenticatedManagedPackage OpenCachedManaged(WindowsNativeEpochFiles files, string digest) => inner.OpenCachedManaged(files, digest);
        public IAuthenticatedManagedPackage OpenEnrolledManaged(WindowsNativeEpochFiles files, string digest) => inner.OpenEnrolledManaged(files, digest);
        public IAuthenticatedManagedPackage OpenCachedManagedHistorical(WindowsNativeEpochFiles files, string digest, byte[] projection) => inner.OpenCachedManagedHistorical(files, digest, projection);
        public bool IsAuthenticationFailure(Exception error) => inner.IsAuthenticationFailure(error);
    }

    // What is no damage, and stays none beside a record that is really damaged.
    [Fact]
    public async Task WhatCannotBeReadOrIsNotKnownIsNeverDamagedAlsoBesideDamage()
    {
        using var ended = await EveryRecord();
        string root = ended.Epochs.Root, epoch = Directory.GetDirectories(root).Select(path => Path.GetFileName(path)!).Single(name => File.Exists(Path.Combine(root, name, "attempts", "drain-32-104.bin")));
        string owner = @"owner\owner-00000000000000000006.bin", damaged = Path.Combine(root, "owner", "owner-00000000000000000005.bin");
        var wrong = new List<string>();
        void Never(string expected, Func<NativeStoreAnswer> look)
        {
            string alone = Shown(look()), beside = Shown(With(damaged, File.ReadAllBytes(damaged)[..100], look));
            foreach (string said in new[] { alone, beside }) { if (!said.StartsWith(expected + " ", StringComparison.Ordinal)) { wrong.Add($"{expected} <- {said}"); } }
        }
        NativeStoreAnswer Holding(string file) { using var held = new FileStream(Path.Combine(root, file), FileMode.Open, FileAccess.Read, FileShare.None); return Examine(ended.Epochs); }

        foreach (string file in new[] { "writer.lock", @"owner\writer.lock", Path.Combine(epoch, "attempts", "custody.lock"), Path.Combine(epoch, "package.bin"), Path.Combine(epoch, "package.exe"), "root.bin", @"owner\thermal-mutation.journal" })
        { Never($"Held {file} Held", () => Holding(file)); }

        foreach (string file in new[] { "current.bin", Path.Combine(epoch, "handback.json"), Path.Combine(epoch, "app", "OpenBlade.Service.exe") })
        {
            var entry = new FileInfo(Path.Combine(root, file));
            byte[] access = entry.GetAccessControl().GetSecurityDescriptorBinaryForm();
            var denied = entry.GetAccessControl();
            using (var me = System.Security.Principal.WindowsIdentity.GetCurrent()) { denied.AddAccessRule(new(me.User!, System.Security.AccessControl.FileSystemRights.ReadData, System.Security.AccessControl.AccessControlType.Deny)); }
            entry.SetAccessControl(denied);
            Never($"Unreadable {file} Unreadable", () => Examine(ended.Epochs));
            var restored = new System.Security.AccessControl.FileSecurity(); restored.SetSecurityDescriptorBinaryForm(access, System.Security.AccessControl.AccessControlSections.Access); entry.SetAccessControl(restored);
        }

        foreach (string file in new[] { "later.bin", Path.Combine(epoch, "later.bin"), Path.Combine(epoch, "app", "OpenBlade.Later.exe"), Path.Combine(epoch, "attempts", "later-1-1.bin"),
            Path.Combine(epoch, "retirement-proofs", "later.bin"), @"owner\later.bin", @"owner\thermal-history\later-00000000000000000001.bin" })
        {
            File.WriteAllBytes(Path.Combine(root, file), []);
            Never($"AnotherVersion {file} UnknownName", () => Examine(ended.Epochs));
            File.Delete(Path.Combine(root, file));
        }

        byte[] last = File.ReadAllBytes(Path.Combine(root, owner)), journal = File.ReadAllBytes(Path.Combine(root, @"owner\thermal-mutation.journal"));
        byte[] Text(byte[] bytes, string old, string now) => Encoding.ASCII.GetBytes(Encoding.ASCII.GetString(bytes).Replace(old, now, StringComparison.Ordinal));
        foreach (var (file, bytes) in new[]
        {
            (owner, Text(last, "\nActive\n", "\nPaused\n")), (owner, [.. last, .. new byte[17000]]),
            (@"owner\thermal-mutation.journal", Text(journal, "{\"request\"", "{\"later\":1,\"request\"")), ("current.bin", "OpenBlade.NativeLater.v1\nword\n"u8.ToArray()),
        }) { Never($"AnotherVersion {file} UnknownFormat", () => With(Path.Combine(root, file), bytes, () => Examine(ended.Epochs))); }

        // A key, a release or a domain that this build does not trust.
        string any = Directory.GetDirectories(root).Select(path => Path.GetFileName(path)!).Where(name => name != "owner").Order(StringComparer.Ordinal).First();
        Never($"UnknownRelease {Path.Combine(any, "package.bin")} UnknownRelease", () => Examine(ended.Epochs, RefusingNativePackageAuthenticator.Instance));
        foreach (var refusal in new Exception[] { new NativePackageTrustRefusedException("no"), new InvalidDataException("no"), new System.Security.Cryptography.CryptographicException("no") })
        { Never($"UnknownRelease {Path.Combine(any, "release.sig")} UnknownRelease", () => Examine(ended.Epochs, new Trust(LocalDevNativePackageTrust.Default) { Refusal = refusal })); }
        Assert.True(wrong.Count == 0, string.Join('\n', wrong));

        // An error that nobody expected is no answer at all.
        foreach (var trust in new[] { new Trust(LocalDevNativePackageTrust.Default) { Knows = () => throw new NotSupportedException() }, new Trust(LocalDevNativePackageTrust.Default) { Refusal = new NotSupportedException() } })
        { Assert.Throws<NotSupportedException>(() => With(damaged, [], () => Examine(ended.Epochs, trust))); }
        AssertAnswer("NotProven   Ended", Examine(ended.Epochs));
    }

    // Only the four codes that another program causes are a lock; a disk that
    // cannot be read is an error of its own.
    [Theory]
    [InlineData(32, true)]
    [InlineData(33, true)]
    [InlineData(303, true)]
    [InlineData(742, true)]
    [InlineData(5, false)]
    [InlineData(23, false)]
    [InlineData(1117, false)]
    [InlineData(1392, false)]
    public void AReadThatWindowsRefusesSaysNothingAboutTheRecord(int code, bool held)
    {
        Exception[] errors = [new System.ComponentModel.Win32Exception(code), new IOException("read", new System.ComponentModel.Win32Exception(code)), .. code is 32 or 33 or 23 or 1117 or 1392 ? [new IOException("read", unchecked((int)0x80070000) | code)] : (Exception[])[]];
        foreach (var error in errors) { Assert.Equal((held ? NativeSight.Held : NativeSight.Unreadable, false), (WindowsNativeStoreExamination.Unread("file", error).Sight, WindowsNativeStoreExamination.Unread("file", error).Unfinished)); }
    }

    // A crash can leave anything of a version that was never selected, and Setup
    // clears it. Once something of it ran, it is a record like any other.
    [Fact]
    public async Task AVersionThatWasNeverSelectedIsNoDamage()
    {
        using var ended = await EveryRecord();
        string epoch = new('d', 32), directory = Path.Combine(ended.Epochs.Root, epoch);
        ended.Epochs.CreateDirectoryOnce(directory);
        ended.Epochs.Publish(Path.Combine(directory, "package.bin"), "OpenBl"u8.ToArray());
        AssertAnswer("NotProven   Ended", Examine(ended.Epochs));
        ended.Epochs.Publish(Path.Combine(directory, "verification.bin"), "OpenBlade.NativeVerification.v9\n"u8.ToArray());
        AssertAnswer($@"AnotherVersion {epoch}\verification.bin UnknownFormat Ended", Examine(ended.Epochs));
        File.Delete(Path.Combine(directory, "verification.bin"));
        ended.Epochs.Publish(Path.Combine(directory, "submission.bin"), "OpenBl"u8.ToArray());
        AssertAnswer($@"Damaged {epoch}\submission.bin NoFirstLine Unknown", Examine(ended.Epochs));
    }

    // Both facts stand beside the damage and change nothing in it.
    [Fact]
    public async Task TheAnswerSaysWhetherARunOrAFanStopReservationIsOpen()
    {
        using var ended = await EveryRecord();
        string root = ended.Epochs.Root, reservation = Path.GetTempFileName(), torn = @"Damaged current.bin NoFirstLine";
        File.WriteAllBytes(Path.Combine(root, "current.bin"), []);
        Assert.Equal(NativeFanStopReservation.None, Examine(ended.Epochs).FanStop);
        var open = Examine(ended.Epochs, fanStop: reservation);
        Assert.Equal(NativeFanStopReservation.Open, open.FanStop);
        AssertAnswer($"{torn} Ended", open);
        File.Delete(reservation);
        // A name that Windows refuses to look up.
        Assert.Equal(NativeFanStopReservation.Unknown, Examine(ended.Epochs, fanStop: Path.Combine(root, "a\"b", "pending.json")).FanStop);

        string selection = Path.Combine(root, "selection-00000000000000000002-3.bin"), exited = Directory.GetFiles(root, "exited-30-102.bin", SearchOption.AllDirectories).Single();
        // The last record of the selection or of the owner is not whole.
        Assert.Equal(NativeRunState.Unknown, With(selection, [], () => Examine(ended.Epochs)).Run);
        Assert.Equal(NativeRunState.Unknown, With(Path.Combine(root, "owner", "owner-00000000000000000006.bin"), [], () => Examine(ended.Epochs)).Run);
        // The owner's last record is still active and nothing says that it ended.
        string aside = Path.GetTempFileName(); File.Move(exited, aside, overwrite: true);
        AssertAnswer($"{torn} Unfinished", Examine(ended.Epochs));
        File.Move(aside, exited); File.Delete(selection);
        AssertAnswer($"{torn} Unfinished", Examine(ended.Epochs));
    }

    // The installed store, over the product's own folders.
    [Fact]
    public void TheInstalledStoreIsExaminedWhereTheServiceReadsIt()
    {
        using var data = new PrivateMachineData();
        var trust = RefusingNativePackageAuthenticator.Instance;
        NativeStoreAnswer Ask() => WindowsNativeStoreExamination.Examine(trust);
        AssertAnswer("NotProven   None", Ask());
        string record = Path.Combine(PrivateMachineData.Store, "root.bin");
        byte[] whole = File.ReadAllBytes(record);
        File.WriteAllBytes(record, whole[..^1]);
        AssertAnswer("Damaged root.bin Broken None", Ask());
        Assert.NotNull(Xunit.Record.Exception(() => ManagedMailboxNativeCustody.AcquireForService(trust)));
        using (var store = PrivateMachineData.OpenStore())
        using (store.AcquireWriter()) { AssertAnswer("Held writer.lock Held Unknown", Ask()); }
        Directory.CreateDirectory(Path.Combine(PrivateMachineData.Anchor, "FanStopGuardian"));
        File.WriteAllBytes(Path.Combine(PrivateMachineData.Anchor, "FanStopGuardian", "pending.json"), []);
        Assert.Equal((NativeStoreVerdict.Damaged, NativeFanStopReservation.Open), (Ask().Verdict, Ask().FanStop));
        // An error that nobody expected leaves here as well.
        string epoch = Path.Combine(PrivateMachineData.Store, new string('d', 32));
        using (var store = PrivateMachineData.OpenStore())
        {
            store.CreateDirectoryOnce(epoch);
            store.Publish(Path.Combine(epoch, "verification.bin"), NativeCanonical.Lines("OpenBlade.NativeVerification.v1", nameof(NativeTrustDomain.LocalDev), Guid.Empty.ToString("D"), "key", new string('1', 64), "AAAA", new string('2', 64)));
        }
        Assert.Equal(NativeStoreVerdict.UnknownRelease, Ask().Verdict);
        Assert.Throws<NotSupportedException>(() => WindowsNativeStoreExamination.Examine(new Trust(trust) { Knows = () => throw new NotSupportedException() }));
        // An older store beside it makes the location itself uncertain.
        data.CreateFolder(WindowsNativeEpochFiles.LegacyProductRoot);
        Assert.Equal(NativeStoreVerdict.Unreadable, Ask().Verdict);
        Directory.Delete(WindowsNativeEpochFiles.LegacyProductRoot);
        Directory.Delete(PrivateMachineData.Store, recursive: true);
        AssertAnswer("NotProven   None", Ask());
    }

    // The order of the one decision, and that a step which a crash can cut proves nothing.
    [Fact]
    public void OnlyTheJudgeDecidesWhatIsDamage()
    {
        NativeSight[] damage = [NativeSight.NoFirstLine, NativeSight.Broken, NativeSight.Differs, NativeSight.Gone];
        (NativeSight Sight, NativeStoreVerdict Verdict)[] others = [(NativeSight.UnknownFormat, NativeStoreVerdict.AnotherVersion), (NativeSight.UnknownName, NativeStoreVerdict.AnotherVersion),
            (NativeSight.UnknownRelease, NativeStoreVerdict.UnknownRelease), (NativeSight.Held, NativeStoreVerdict.Held), (NativeSight.Unreadable, NativeStoreVerdict.Unreadable)];
        Assert.Equal(Enum.GetValues<NativeSight>().Order(), damage.Concat(others.Select(other => other.Sight)).Order());
        NativeStoreAnswer Judge(params NativeStoreSight[] sights) => NativeStoreAnswer.Judge(sights, NativeRunState.None, NativeFanStopReservation.None);
        Assert.Equal(NativeStoreVerdict.NotProven, Judge().Verdict);
        foreach (var sight in damage)
        {
            Assert.Equal((NativeStoreVerdict.Damaged, "a"), (Judge(new NativeStoreSight("a", sight)).Verdict, Judge(new NativeStoreSight("a", sight), new("b", sight)).File));
            Assert.Equal(NativeStoreVerdict.NotProven, Judge(new NativeStoreSight("a", sight, Unfinished: true)).Verdict);
            foreach (var other in others) { Assert.Equal((other.Verdict, "b"), (Judge(new("a", sight), new("b", other.Sight, Unfinished: true)).Verdict, Judge(new("a", sight), new("b", other.Sight)).File)); }
        }
        for (int at = 1; at < others.Length; at++) { Assert.Equal(others[at - 1].Verdict, Judge(new("a", others[at].Sight), new("b", others[at - 1].Sight)).Verdict); }
    }
}
