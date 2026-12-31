using System.Globalization;
using System.Text;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

// A sign of another version and a file in use win over damage, wherever in the
// store each of them is.
public sealed partial class NativeHandbackTests
{
    private static T WithAll<T>(IEnumerable<(string Path, byte[] Bytes)> changes, Func<T> look) =>
        changes.Aggregate(look, (inner, change) => () => With(change.Path, change.Bytes, inner))();
    private static byte[] Changed(byte[] bytes, string old, string now)
    {
        string text = Encoding.ASCII.GetString(bytes);
        Assert.Contains(old, text, StringComparison.Ordinal);
        return Encoding.ASCII.GetBytes(text.Replace(old, now, StringComparison.Ordinal));
    }
    private static byte[] Half(byte[] bytes) => bytes[..(bytes.Length / 2)];
    private static NativeStoreAnswer InUse(string path, Func<NativeStoreAnswer> look) { using var held = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.None); return look(); }
    private static string LaterVersion(string root) => Directory.GetDirectories(root).Select(path => Path.GetFileName(path)!).Single(name => File.Exists(Path.Combine(root, name, "attempts", "drain-32-104.bin")));

    // One record of each family is damaged, and one file of each other kind is from a
    // later version or in use. The damaged ones are those that lead to other files.
    [Fact]
    public async Task ASignInOneFileOutweighsDamageInAnyOther()
    {
        using var ended = await EveryRecord();
        string root = ended.Epochs.Root;
        string version = LaterVersion(root);
        // Of the version whose records are damaged below.
        string[] kinds = [.. Records(root).GroupBy(NoNames).Select(kind => kind.LastOrDefault(file => file.StartsWith(version, StringComparison.Ordinal)) ?? kind.Last())];
        var wrong = new List<string>();
        int asked = 0;
        foreach (string damaged in (string[])["root.bin", "selection-00000000000000000002-3.bin", Path.Combine(version, "origin.bin"), Path.Combine(version, "package.bin"), Path.Combine(version, "attempts", "launch-32-104.bin"),
            @"owner\owner-runs-00000000000000000001.bin", @"owner\thermal-mutation.journal", @"owner\thermal-history\checkpoint-00000000000000000001.bin"])
        {
            _ = With(Path.Combine(root, damaged), Half(File.ReadAllBytes(Path.Combine(root, damaged))), () =>
            {
                foreach (string sign in kinds.Where(kind => kind != damaged))
                {
                    string path = Path.Combine(root, sign);
                    void Expect(string expected, NativeStoreAnswer answer) { asked++; if (!Shown(answer).StartsWith(expected, StringComparison.Ordinal)) { wrong.Add($"{damaged} damaged, {expected} <- {Shown(answer)}"); } }
                    Expect($"Held {sign} Held ", InUse(path, () => Examine(ended.Epochs)));
                    if (Later(File.ReadAllBytes(path)) is { } later) { Expect($"AnotherVersion {sign} UnknownFormat ", With(path, later, () => Examine(ended.Epochs))); }
                }
                return true;
            });
        }
        Assert.True(wrong.Count == 0, $"{wrong.Count} of {asked}\n" + string.Join('\n', wrong));
        AssertAnswer("NotProven   Ended", Examine(ended.Epochs));

        // The record as a later version writes it. An image has no sign of its own.
        static byte[]? Later(byte[] whole) => NativeRecordFormat.NameOf(whole) is { } line ? [.. Encoding.ASCII.GetBytes(line[..(line.LastIndexOf('v') + 1)] + "9"), .. whole[line.Length..]]
            : whole.AsSpan().StartsWith("{\"request\""u8) || whole.AsSpan().StartsWith("{\"revision\""u8) ? [.. "{\"later\":1,"u8, .. whole[1..]] : null;
    }

    // The chain of the thermal history ends at the first damage. A later version's
    // rows and words behind it are still seen, here in chains that it wrote whole.
    [Fact]
    public async Task ALaterThermalHistoryBehindDamageIsAnotherVersions()
    {
        using var ended = await EveryRecord();
        string root = ended.Epochs.Root, history = @"owner\thermal-history", journal = Path.Combine(root, "owner", "thermal-mutation.journal");
        string Name(string kind, ulong n) => Path.Combine(history, WindowsNativeThermalHistory.Name(kind, n));
        string At(string kind, ulong n) => Path.Combine(root, Name(kind, n));
        string Number(long value) => value.ToString(CultureInfo.InvariantCulture);
        byte[] Checkpoint(ulong n, string before, byte[] segment, string contract = WindowsNativeThermalHistory.Contract) => NativeCanonical.Lines("OpenBlade.ThermalCheckpoint.v1", Number((long)n), before,
            NativeCanonical.Digest(segment), Number(segment.Length), Number(segment.Count(b => b == 10)), contract);
        byte[] Roll(ulong n, byte[] segment, byte[] checkpoint) => NativeCanonical.Lines("OpenBlade.ThermalRoll.v1", NativeCanonical.Digest(segment),
            NativeCanonical.Digest(WindowsNativeThermalHistory.Envelope(n, NativeCanonical.Digest(checkpoint), [])), NativeCanonical.Digest(checkpoint), WindowsNativeThermalHistory.Contract);
        byte[] Head(ulong n, byte[] checkpoint, byte[] rows) => WindowsNativeThermalHistory.Envelope(n, NativeCanonical.Digest(checkpoint), rows);
        void Expect(string expected, string about, params (string, byte[])[] store) => AssertAnswer(expected + " Ended", WithAll(store, () => Examine(ended.Epochs)), about);

        byte[] segment = File.ReadAllBytes(At("segment", 1)), checkpoint = File.ReadAllBytes(At("checkpoint", 1)), active = File.ReadAllBytes(journal);
        byte[] tail = active[(active.AsSpan().IndexOf("\n\n"u8) + 2)..];
        const string first = "{\"request\"", later = "{\"later\":1,\"request\"", word = "service-thermal-mutation-v1/rows-v9";
        byte[] laterRows = Changed(segment, first, later);
        string none = new('0', 64), rowsSeen = $"AnotherVersion {Name("segment", 1)} UnknownFormat", wordSeen = $"AnotherVersion {Name("checkpoint", 1)} UnknownFormat",
            journalSeen = @"AnotherVersion owner\thermal-mutation.journal UnknownFormat";

        // One roll.
        byte[] rowsCheckpoint = Checkpoint(1, none, laterRows), wordCheckpoint = Checkpoint(1, none, segment, word);
        byte[] rowsJournal = Head(1, rowsCheckpoint, tail), wordJournal = Head(1, wordCheckpoint, tail);
        (string, byte[])[] rows = [(At("segment", 1), laterRows), (At("checkpoint", 1), rowsCheckpoint), (At("roll", 1), Roll(1, laterRows, rowsCheckpoint))];
        (string, byte[])[] words = [(At("checkpoint", 1), wordCheckpoint), (At("roll", 1), Roll(1, segment, wordCheckpoint))];
        foreach (var (about, damage) in new (string, Func<byte[], byte[]>)[]
        {
            ("whole", bytes => bytes), ("cut in its head", bytes => bytes[..40]), ("zeros at its start", bytes => [.. new byte[12], .. bytes[12..]]),
            ("a head that names no roll", bytes => Changed(bytes, "Active.v1\n1\n", "Active.v1\n0\n")), ("a head that names another checkpoint", bytes => Changed(bytes, "Active.v1\n1\n" + (char)bytes[29], "Active.v1\n1\n" + (bytes[29] == '1' ? '2' : '1'))),
        })
        {
            Expect(rowsSeen, "later rows, the journal: " + about, [.. rows, (journal, damage(rowsJournal))]);
            Expect(wordSeen, "a later word, the journal: " + about, [.. words, (journal, damage(wordJournal))]);
        }
        Expect(rowsSeen, "later rows, checkpoint-1 cut", [rows[0], (At("checkpoint", 1), Half(rowsCheckpoint)), rows[2], (journal, rowsJournal)]);
        Expect($"AnotherVersion {Name("roll", 1)} UnknownFormat", "a later word in roll-1, the journal cut", (At("roll", 1), Changed(File.ReadAllBytes(At("roll", 1)), WindowsNativeThermalHistory.Contract, word)), (journal, active[..40]));

        // The journal's own rows, under a head that is not whole.
        Expect(@"Damaged owner\thermal-mutation.journal Broken", "no roll named", (journal, Changed(active, "Active.v1\n1\n", "Active.v1\n0\n")));
        byte[] laterActive = Changed(active, first, later);
        Expect(journalSeen, "zeros at the start", (journal, [.. new byte[12], .. laterActive[12..]]));
        Expect(journalSeen, "no roll named", (journal, Changed(laterActive, "Active.v1\n1\n", "Active.v1\n0\n")));
        Expect(journalSeen, "the empty line lost", (journal, Changed(laterActive, "\n\n{", "\n0\n{")));
        Expect(journalSeen, "zeros in the first row before any roll", (journal, [.. new byte[12], .. laterActive[(laterActive.AsSpan().IndexOf("\n\n"u8) + 14)..], .. laterActive[(laterActive.AsSpan().IndexOf("\n\n"u8) + 2)..]]));

        // Two rolls. The second one is made here from the journal's rows.
        byte[] second = Checkpoint(2, NativeCanonical.Digest(checkpoint), tail);
        foreach (var (kind, bytes) in new[] { ("segment", tail), ("checkpoint", second), ("roll", Roll(2, tail, second)) }) { File.WriteAllBytes(At(kind, 2), bytes); }
        (string, byte[]) two = (journal, Head(2, second, [])), half = (At("checkpoint", 2), Half(second));
        Expect("NotProven  ", "two rolls", two);
        Expect($"Damaged {Name("checkpoint", 2)} Differs", "two rolls, checkpoint-2 cut", two, half);
        foreach (string held in new[] { Name("segment", 2), Name("roll", 2), Name("segment", 1), Name("checkpoint", 1), Name("roll", 1) })
        { AssertAnswer($"Held {held} Held Ended", WithAll([two, half], () => InUse(Path.Combine(root, held), () => Examine(ended.Epochs)))); }
        foreach (var (seen, chain, before) in new[] { (rowsSeen, rows, rowsCheckpoint), (wordSeen, words, wordCheckpoint) })
        {
            byte[] over = Checkpoint(2, NativeCanonical.Digest(before), tail);
            (string, byte[])[] whole = [.. chain, (At("roll", 2), Roll(2, tail, over)), (journal, Head(2, over, []))];
            Expect(seen, "two rolls of a later version", [.. whole, (At("checkpoint", 2), over)]);
            Expect(seen, "the same, checkpoint-2 cut", [.. whole, (At("checkpoint", 2), Half(over))]);
            Expect(seen, "the same, segment-2 changed", [.. whole, (At("checkpoint", 2), over), (At("segment", 2), [.. tail[..^2], (byte)'x', 10])]);
        }
        foreach (string kind in new[] { "segment", "checkpoint", "roll" }) { File.Delete(At(kind, 2)); }

        // What a crash leaves of the next roll, and of its stages, is none of it.
        (string File, byte[] Whole)[] made = [(At("checkpoint", 2), second), (At("roll", 2), Roll(2, tail, second)), (At("segment", 2), tail), (At("checkpoint", 3), second),
            (journal + ".rollover", active), (journal + ".pending", active)];
        for (int part = 0; part <= 12; part++)
        {
            foreach (bool zeros in new[] { false, true })
            {
                foreach (var (file, whole) in made)
                {
                    byte[] cut = whole[..(whole.Length * part / 12)];
                    File.WriteAllBytes(file, zeros ? [.. cut, .. new byte[whole.Length - cut.Length]] : cut);
                }
                AssertAnswer("NotProven   Ended", Examine(ended.Epochs), $"{part} of 12, zeros: {zeros}");
            }
        }
        foreach (var (file, _) in made) { File.Delete(file); }
        AssertAnswer("NotProven   Ended", Examine(ended.Epochs));
    }

    // Nothing checks that a later version changes the version of a record that it makes longer.
    [Fact]
    public async Task MoreThanThisVersionReadsIsAnotherVersions()
    {
        using var ended = await EveryRecord();
        string root = ended.Epochs.Root, version = LaterVersion(root), drains = Path.Combine(version, "attempts", "drain-32-104.bin");
        string Owner(int sequence) => Path.Combine(root, "owner", $"owner-{sequence:D20}.bin");
        foreach (string file in new[] { "root.bin", "current.bin", Path.Combine(version, "submission.bin"), Path.Combine(version, "startup-policy.bin"), Path.Combine(version, "attempts", "custody.lock"),
            drains, @"owner\owner-00000000000000000006.bin", @"owner\keyboard-driver-mode.bin", @"owner\owner-runs-00000000000000000001.bin" })
        {
            byte[] whole = File.ReadAllBytes(Path.Combine(root, file));
            NativeStoreAnswer Ask(byte[] bytes) => WithAll([(Path.Combine(root, file), bytes), (Owner(5), Half(File.ReadAllBytes(Owner(5))))], () => Examine(ended.Epochs));
            Assert.StartsWith($"AnotherVersion {file} UnknownFormat ", Shown(Ask([.. whole, .. "later\n"u8])), StringComparison.Ordinal);
            // A line without an end is no line of any version, and neither is an empty one.
            foreach (byte[] bytes in new[] { "later"u8.ToArray(), file.Contains("owner-runs", StringComparison.Ordinal) ? [0] : "\n"u8.ToArray() })
            {
                var torn = With(Path.Combine(root, file), [.. whole, .. bytes], () => Examine(ended.Epochs));
                Assert.Equal((NativeStoreVerdict.Damaged, file, NativeSight.Broken), (torn.Verdict, torn.File!, torn.Sight!.Value));
            }
        }

        byte[] six = File.ReadAllBytes(Owner(6));
        string[] last = Encoding.ASCII.GetString(six).Split('\n')[1..^1];
        foreach (int count in new[] { NativeSealedOwnerRuns.MaximumRuns, NativeSealedOwnerRuns.MaximumRuns + 1 })
        {
            string predecessor = NativeCanonical.Digest(six), runs = @"owner\owner-runs-00000000000000000002.bin", launches = Path.Combine(version, "attempts", "launches-00000000000000000002.bin");
            var lines = new List<string>();
            for (int i = 0; i < count; i++)
            {
                string process = $"{1000 + i}:{2000 + i}";
                predecessor = NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.NativeOwner.v1", "Reserved", (7 + i).ToString(CultureInfo.InvariantCulture), predecessor, last[3], last[4], last[5], process, NonceOf(process)));
                lines.Add($"Reserved {process} {NonceOf(process)}");
            }
            string text = count.ToString(CultureInfo.InvariantCulture);
            foreach (var (file, bytes) in new[]
            {
                (runs, NativeCanonical.Lines("OpenBlade.NativeOwnerRuns.v1", ["2", "7", NativeCanonical.Digest(six), (6 + count).ToString(CultureInfo.InvariantCulture), predecessor, last[3], text, $"Generation {last[4]} {last[5]}", .. lines])),
                (launches, NativeCanonical.Lines("OpenBlade.NativeDrainedLaunches.v1", [version, "2", text, new string('5', 64), .. Enumerable.Range(0, count).Select(i => $"Drained {5000 + i}:{6000 + i}")])),
            })
            {
                File.WriteAllBytes(Path.Combine(root, file), bytes);
                string said = Shown(Examine(ended.Epochs)), beside = Shown(With(Path.Combine(root, "root.bin"), [], () => Examine(ended.Epochs)));
                File.Delete(Path.Combine(root, file));
                Assert.Equal(count == NativeSealedOwnerRuns.MaximumRuns, said.StartsWith("NotProven ", StringComparison.Ordinal));
                Assert.StartsWith(count == NativeSealedOwnerRuns.MaximumRuns ? "Damaged root.bin NoFirstLine " : $"AnotherVersion {file} UnknownFormat ", beside, StringComparison.Ordinal);
            }
        }
        Assert.Equal(NativeSealedOwnerRuns.MaximumRuns, NativeSealedLaunches.MaximumLaunches);
    }

    // The exemption of a version that was never selected ends with that version,
    // and with the first thing that ran in it.
    [Theory]
    [InlineData('0')]
    [InlineData('f')]
    public async Task AVersionThatWasNeverSelectedExcusesNothingElse(char id)
    {
        using var ended = await EveryRecord();
        string root = ended.Epochs.Root, epoch = new(id, 32), directory = Path.Combine(root, epoch);
        ended.Epochs.CreateDirectoryOnce(directory);
        ended.Epochs.Publish(Path.Combine(directory, "package.bin"), "OpenBl"u8.ToArray());
        AssertAnswer("NotProven   Ended", Examine(ended.Epochs));
        foreach (var (file, seen) in new[] { (@"owner\owner-00000000000000000006.bin", "Broken Unknown"), (@"owner\thermal-mutation.journal", "Broken Ended"), (Path.Combine(LaterVersion(root), "Committed.bin"), "Broken Ended") })
        { AssertAnswer($"Damaged {file} {seen}", With(Path.Combine(root, file), Half(File.ReadAllBytes(Path.Combine(root, file)))[..40], () => Examine(ended.Epochs))); }

        ended.Epochs.CreateDirectoryOnce(Path.Combine(directory, "attempts"));
        AssertAnswer("NotProven   Ended", Examine(ended.Epochs));
        foreach (string ran in new[] { "launch-5-7.bin", WindowsNativeAttemptHistory.StageName })
        {
            string file = Path.Combine(directory, "attempts", ran);
            ended.Epochs.Publish(file, "OpenBl"u8.ToArray());
            var answer = Examine(ended.Epochs);
            Assert.Equal((NativeStoreVerdict.Damaged, NativeRunState.Unknown), (answer.Verdict, answer.Run));
            Assert.StartsWith(epoch, answer.File, StringComparison.Ordinal);
            File.Delete(file);
        }
    }

    // Setup's Begin, ended at each of its boundaries, and then with each file of
    // the new version cut or zeroed.
    [Fact]
    public async Task ACutPreparationOfAVersionIsNeverDamaged()
    {
        int looked = 0;
        foreach (var boundary in Enum.GetValues<NativeEpochBoundary>())
        {
            using var ended = await AfterManaged(NativeHandbackResolution.OneShotKey);
            string root = ended.Epochs.Root;
            string[] before = [.. Directory.GetDirectories(root)];
            using var packages = await ManagedMailboxCorrectionTests.Packages(nonce: 'c', mutation: true, fan: true);
            using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(ended.Managed, packages, ended.Run with { Run = new string('c', 32), Process = NextProcess }, 'c');
            _ = Xunit.Record.Exception(() => WindowsNativeEpochTransaction.Begin(ended.Epochs.RetainFixtureView(), ReadsBothRecords(packages.Native), Guid.ParseExact(new string('c', 32), "N"),
                testCrashBoundary: reached => { if (reached == boundary) { throw new IOException("The power failed."); } }, managedTransfer: transfer, storage: ended.Storage).Dispose());
            Assert.Equal(NativeStoreVerdict.NotProven, Examine(ended.Epochs).Verdict);
            // From its selection on, Setup has written the version whole.
            if (Directory.GetFiles(root, "selection-00000000000000000002-*.bin").Length != 0) { continue; }
            foreach (string file in Directory.GetDirectories(root).Except(before, StringComparer.Ordinal).SelectMany(epoch => Directory.EnumerateFiles(epoch, "*", SearchOption.AllDirectories)))
            {
                byte[] whole = File.ReadAllBytes(file);
                foreach (byte[] bytes in new[] { [], Half(whole), new byte[whole.Length], [.. Half(whole), .. new byte[whole.Length - whole.Length / 2]] })
                {
                    looked++;
                    var answer = With(file, bytes, () => Examine(ended.Epochs));
                    Assert.True(answer.Verdict == NativeStoreVerdict.NotProven, $"{boundary} {Path.GetRelativePath(root, file)} {bytes.Length} of {whole.Length}: {Shown(answer)}");
                }
            }
        }
        Assert.Equal(168, looked);
    }
}
