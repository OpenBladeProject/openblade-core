using System.Globalization;
using System.Security.AccessControl;
using System.Text;
using System.Text.Json;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

// The ends a native Service can leave (native-unclean-ends-v1.json), each as a
// real generation that Setup retires or refuses. The Service's readers judge the
// same file: owner_continuity_tests.rs what a later start finds, and
// sealed_launches_tests.rs its launches.
public sealed partial class NativeHandbackTests
{
    internal static JsonElement Ends()
    {
        using var document = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "native-unclean-ends-v1.json")));
        return document.RootElement.Clone();
    }
    public static TheoryData<string> EndNames() => [.. Ends().GetProperty("cases").EnumerateArray().Select(end => end.GetProperty("name").GetString()!)];
    public static TheoryData<string> EndsWithAnExit() => [.. Ends().GetProperty("cases").EnumerateArray()
        .Where(end => end.GetProperty("exits").GetArrayLength() != 0).Select(end => end.GetProperty("name").GetString()!)];

    // A generation whose Service processes ended as `End` says.
    internal sealed class Ended : IDisposable
    {
        internal required WindowsNativeEpochFiles Epochs { get; init; }
        internal required WindowsNativeEpochFiles Managed { get; init; }
        internal required ManagedMailboxCorrectionTests.SignedPair Packages { get; init; }
        internal required ManagedMailboxStorage Storage { get; init; }
        internal required ManagedMailboxRun Run { get; init; }
        internal required IDisposable Transfer { get; init; }
        internal required NativeEpochRecord Record { get; init; }
        internal required JsonElement End { get; init; }
        internal string Generation => Path.Combine(Epochs.Root, Record.Epoch);
        internal string Attempts => Path.Combine(Generation, "attempts");
        internal string Owner => Path.Combine(Epochs.Root, "owner");
        internal string[] Proofs => Directory.Exists(Path.Combine(Generation, "retirement-proofs")) ? Directory.GetFiles(Path.Combine(Generation, "retirement-proofs")) : [];
        internal Task<WindowsNativeInstalledSelection> Open() => WindowsNativeInstalledSelection.OpenAsync(LocalDevNativePackageTrust.Default, Epochs.RetainFixtureView(), default);
        // The attempts Setup leaves: what was there, and an exit for each process the case names.
        internal string[] Retired(string[] before) => [.. before.Concat(End.GetProperty("exits").EnumerateArray().Select(exit =>
        {
            string[] process = exit.GetString()!.Split(':');
            byte[] launch = File.ReadAllBytes(Path.Combine(Attempts, $"launch-{process[0]}-{process[1]}.bin"));
            return $"exited-{process[0]}-{process[1]}.bin:" + Convert.ToBase64String(WindowsNativeAttemptHistory.Exited(Record.Epoch, launch, process[0], process[1]));
        })).Order(StringComparer.Ordinal)];
        public void Dispose() { Transfer.Dispose(); Packages.Dispose(); Managed.Dispose(); Epochs.Dispose(); }
    }

    internal static async Task<Ended> Generation(string name)
    {
        var vectors = Ends();
        var end = vectors.GetProperty("cases").EnumerateArray().Single(e => e.GetProperty("name").GetString() == name);
        var epochs = ManagedMailboxCorrectionTests.Bootstrap(); var managed = ManagedMailboxCorrectionTests.Handoff();
        var packages = await ManagedMailboxCorrectionTests.Packages(mutation: true, fan: true);
        var run = new ManagedMailboxRun(new string('1', 32), "17:100", new string('2', 64), new string('3', 64), new string('4', 32));
        var transfer = ManagedMailboxCorrectionTests.SignedTransfer(managed, packages, run, '6');
        var storage = new ManagedMailboxStorage(() => false, () => throw new InvalidOperationException("No legacy root"), () => managed.RetainFixtureView());
        NativeEpochRecord record;
        using (var tx = WindowsNativeEpochTransaction.Begin(epochs.RetainFixtureView(), packages.Native, Guid.ParseExact(new string('6', 32), "N"), managedTransfer: transfer, storage: storage))
        {
            record = tx.Record; tx.MarkStartupSubmitted();
            NativeRecoveryTests.AddAttempt(epochs, record, 17, 1, false);
            tx.CommitAfterBoundReadiness(new string('e', 64));
        }
        string attempts = Path.Combine(epochs.Root, record.Epoch, "attempts"), owner = Path.Combine(epochs.Root, "owner");
        foreach (var launch in end.GetProperty("launches").EnumerateArray())
        {
            string process = launch[0].GetString()!, leaf = process.Replace(':', '-') + ".bin";
            uint pid = uint.Parse(process.Split(':')[0], CultureInfo.InvariantCulture); long created = long.Parse(process.Split(':')[1], CultureInfo.InvariantCulture);
            if (pid != 17) { NativeRecoveryTests.AddAttempt(epochs, record, pid, created, false); }
            if (launch[1].GetBoolean())
            {
                epochs.Publish(Path.Combine(attempts, "drain-" + leaf), NativeCanonical.Lines("OpenBlade.NativeTransportDrain.v1", record.Epoch,
                    NativeCanonical.Digest(File.ReadAllBytes(Path.Combine(attempts, "launch-" + leaf))), process.Split(':')[0], process.Split(':')[1]));
            }
        }
        static string Nonce(string process) => NativeCanonical.Digest(Encoding.ASCII.GetBytes(process));
        byte[]? previous = null; int sequence = 0;
        foreach (var open in end.GetProperty("runs").EnumerateArray())
        {
            foreach (string phase in open[1].GetString()!.Split(' '))
            {
                previous = NativeCanonical.Lines("OpenBlade.NativeOwner.v1", phase, (++sequence).ToString(CultureInfo.InvariantCulture), previous is null ? new string('0', 64) : NativeCanonical.Digest(previous),
                    record.Installation, record.Epoch, record.ServiceId, open[0].GetString()!, Nonce(open[0].GetString()!));
                epochs.Publish(Path.Combine(owner, $"owner-{sequence:D20}.bin"), previous);
            }
        }
        string rows = string.Concat(end.GetProperty("journal").EnumerateArray().Select((entry, at) => vectors.GetProperty("journals").GetProperty(entry[1].GetString()!).GetString()!
            .Replace("OWNER", Nonce(entry[0].GetString()!), StringComparison.Ordinal).Replace("REQUEST", $"aaaaaaaa-bbbb-cccc-dddd-{at + 1:D12}", StringComparison.Ordinal)));
        if (rows.Length != 0) { Thermal(epochs, Encoding.UTF8.GetBytes(rows)); }
        if (end.TryGetProperty("files", out var files))
        {
            foreach (var file in files.EnumerateArray())
            {
                string path = Path.Combine(file[0].GetString() switch
                {
                    "owner" => owner,
                    "attempts" => attempts,
                    "handoff" => managed.Root,
                    "staging" => epochs.Staging!,
                    var other => throw new InvalidDataException(other),
                }, file[1].GetString()!);
                Directory.CreateDirectory(Path.GetDirectoryName(path)!);
                File.WriteAllText(path, file[2].GetString()!);
            }
        }
        return new Ended { Epochs = epochs, Managed = managed, Packages = packages, Storage = storage, Run = run, Transfer = transfer, Record = record, End = end };
    }

    [Theory]
    [MemberData(nameof(EndNames))]
    public async Task SetupRetiresOrRefusesEachEnd(string name)
    {
        using var ended = await Generation(name);
        await AssertEnd(ended);
    }

    // Earlier builds made the attempts folder with the access of the native
    // root. Every reader takes such a generation as it is, and it stays so.
    [Theory]
    [InlineData("two runs that retired and drained")]
    [InlineData("a crashed writer and a reader that did not drain")]
    [InlineData("a start is cut inside its launch record after a crashed writer")]
    [InlineData("a start is cut before the first byte of the file that seals older launches")]
    [InlineData("a run drained but is still active")]
    public async Task AGenerationWithAListableAttemptsFolderEndsTheSame(string name)
    {
        using var ended = await Generation(name);
        ManagedMailboxCorrectionTests.MakeListable(ended.Attempts);
        var before = DescriptorOf(ended.Attempts).GetSddlForm(AccessControlSections.All);
        await AssertEnd(ended);
        Assert.Equal(before, DescriptorOf(ended.Attempts).GetSddlForm(AccessControlSections.All));
    }

    private static async Task AssertEnd(Ended ended)
    {
        string[] attempts = Snapshot(ended.Attempts), owner = Snapshot(ended.Owner), generation = Snapshot(ended.Generation);
        string setup = ended.End.GetProperty("setup").GetString()!;
        using (var selection = await ended.Open())
        {
            // However the Service ended, only Setup's own records keep the epoch from starting again.
            Assert.False(selection.CanNoLongerStart);
            if (setup != "retired")
            {
                Assert.Equal(Enum.Parse<NativeRecoveryReason>(setup), Assert.Throws<NativeRecoveryException>(() => selection.RetireRecoverableSelection(17, 1, new WindowsNativeHandbackWriter(null))).Reason);
                Assert.NotEqual(NativeEpochPhase.Retired, selection.Record.Phase);
                Assert.False(selection.RetirementMayHaveBegun);
                Assert.Equal(attempts, Snapshot(ended.Attempts));
                Assert.Equal(owner, Snapshot(ended.Owner));
                Assert.Equal(generation, Snapshot(ended.Generation));
                Assert.Empty(ended.Proofs);
                return;
            }
            selection.RetireRecoverableSelection(17, 1, new WindowsNativeHandbackWriter(null));
            Assert.Equal(NativeEpochPhase.Retired, selection.Record.Phase);
        }
        // Setup adds an exit for each process that left no drain, and changes no record of the Service.
        Assert.Equal(ended.Retired(attempts), Snapshot(ended.Attempts));
        Assert.Equal(owner, Snapshot(ended.Owner));
        Assert.Single(ended.Proofs);
        string? slot = ended.End.TryGetProperty("handback", out var expected) ? expected.GetString() : null;
        string path = Path.Combine(ended.Generation, "handback.json");
        Assert.Equal(slot is not null, File.Exists(path));
        if (slot is not null)
        {
            var handback = WindowsNativeHandback.Parse(File.ReadAllBytes(path)).Handback;
            Assert.Equal([slot], new (string Slot, bool Holds)[] { ("pending", handback.Pending is not null), ("ownedFan", handback.OwnedFan is not null),
                ("liveTemporaryCharge", handback.LiveTemporaryCharge is not null), ("abandonedPrepared", handback.AbandonedPrepared is not null), ("stagedJournal", handback.StagedJournal is not null) }
                .Where(item => item.Holds).Select(item => item.Slot));
        }
        // Later readers find the same generation ended, and the way is open.
        using (var selection = await ended.Open()) { selection.RetireRecoverableSelection(); }
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, ended.Epochs.RetainFixtureView()))
        {
            Assert.Equal(slot is null ? [] : [ended.Record.Epoch], native.Handbacks.Select(pair => pair.Key));
            ManagedMailboxRecovery.Resolve(ended.Managed, native, _ => { });
        }
        using var later = ManagedMailboxCorrectionTests.SignedTransfer(ended.Managed, ended.Packages, ended.Run with { Run = new string('c', 32), Process = "30:102" }, 'c');
        using var next = WindowsNativeEpochTransaction.Begin(ended.Epochs.RetainFixtureView(), ended.Packages.Native, Guid.ParseExact(new string('c', 32), "N"), managedTransfer: later, storage: ended.Storage);
        Assert.Equal(2, next.Record.Ordinal);
    }

    // Setup ends after each record it publishes, and each later run opens the
    // generation as a real run does and goes on from there. The result is that
    // of one run.
    [Theory]
    [MemberData(nameof(EndsWithAnExit))]
    public async Task SetupInterruptedAfterEachRecordGoesOn(string name)
    {
        using var ended = await Generation(name);
        string[] attempts = Snapshot(ended.Attempts);
        var published = new List<string>();
        for (int count = 0; ; count++)
        {
            Assert.True(count < 20, name);
            var view = ended.Epochs.RetainFixtureView();
            view.PublishedForTests = path => { published.Add(Path.GetRelativePath(ended.Generation, path)); throw new IOException("interrupted"); };
            var interrupted = await Record.ExceptionAsync(async () =>
            {
                using var selection = (await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, view, default))!;
                // Its launcher refuses the epoch over an exit as over the retirement.
                Assert.Equal(published.Any(path => path == "Retired.bin" || path.StartsWith("attempts", StringComparison.Ordinal)), selection.CanNoLongerStart);
                selection.RetireRecoverableSelection(17, 1, new WindowsNativeHandbackWriter(null));
                Assert.Equal(NativeEpochPhase.Retired, selection.Record.Phase);
            });
            view.Dispose();
            if (interrupted is null) { Assert.Equal(count, published.Count); break; }
            Assert.True(published.Count == count + 1, interrupted.ToString());
        }
        Assert.Equal(ended.Retired(attempts), Snapshot(ended.Attempts));
        // No exit is published twice, and all of them come before the retirement.
        int exits = ended.End.GetProperty("exits").GetArrayLength();
        Assert.Equal(exits, published.Count(path => path.StartsWith("attempts", StringComparison.Ordinal)));
        Assert.Equal(exits, published.Distinct(StringComparer.Ordinal).Count(path => path.StartsWith("attempts", StringComparison.Ordinal)));
        Assert.True(published.IndexOf("Retired.bin") > published.FindLastIndex(path => path.StartsWith("attempts", StringComparison.Ordinal)));
        using var native = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, ended.Epochs.RetainFixtureView());
        ManagedMailboxRecovery.Resolve(ended.Managed, native, _ => { });
    }

    // An exit says that Setup closed this generation, and no native start is
    // possible after it. So a handback that cannot be written leaves none, of
    // the writer as of any reader.
    [Fact]
    public async Task AHandbackThatCannotBeWrittenLeavesNoExit()
    {
        using var ended = await Generation("a crashed writer and a reader that did not drain");
        string resolution = WindowsNativeHandbackStorage.ResolutionPath(ended.Epochs, ended.Record.Epoch);
        File.WriteAllText(resolution, "of another record");
        string[] attempts = Snapshot(ended.Attempts), generation = Snapshot(ended.Generation);
        using (var selection = await ended.Open())
        {
            foreach (var handback in new[] { null, new WindowsNativeHandbackWriter(null) })
            {
                Assert.Equal(handback is null ? NativeRecoveryReason.FirmwareOwnerUnresolved : NativeRecoveryReason.RetirementPublicationFailed,
                    Assert.Throws<NativeRecoveryException>(() => selection.RetireRecoverableSelection(17, 1, handback)).Reason);
                Assert.Equal(attempts, Snapshot(ended.Attempts));
                Assert.Equal(generation, Snapshot(ended.Generation));
                Assert.Empty(ended.Proofs);
            }
        }
        // The same generation can still be closed.
        File.Delete(resolution);
        await AssertEnd(ended);
    }

    // The Service seals a settled journal only. A sealed segment with a row in
    // doubt was not made by it, and the proven end of the writer explains the
    // rows after the last roll, not this one.
    [Theory]
    [InlineData("a run ends active with everything settled", true)]
    [InlineData("a run ends active over an unsettled row", false)]
    [InlineData("a run ends active over a row it never submitted", false)]
    public async Task ASealedSegmentInDoubtIsRefusedWhateverEnded(string name, bool settled)
    {
        using var ended = await Generation(name);
        NativeThermalHistoryTests.Roll(ended.Epochs, File.ReadAllBytes(Path.Combine(ended.Owner, "thermal-mutation.journal")), []);
        string[] attempts = Snapshot(ended.Attempts), generation = Snapshot(ended.Generation);
        if (settled) { await AssertEnd(ended); return; }
        using var selection = await ended.Open();
        Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved,
            Assert.Throws<NativeRecoveryException>(() => selection.RetireRecoverableSelection(17, 1, new WindowsNativeHandbackWriter(null))).Reason);
        Assert.Equal(attempts, Snapshot(ended.Attempts));
        Assert.Equal(generation, Snapshot(ended.Generation));
        Assert.Empty(ended.Proofs);
    }

    // Held custody is the only proof that a process ended. While a process of
    // the generation holds it, nothing is classified, whatever its launch says.
    [Fact]
    public async Task AnUndrainedLaunchUnderHeldCustodyIsNotAnExit()
    {
        using var ended = await Generation("a retired writer and readers that did not drain");
        string[] attempts = Snapshot(ended.Attempts);
        using var selection = await ended.Open();
        using (new FileStream(Path.Combine(ended.Attempts, "custody.lock"), FileMode.Open, FileAccess.Read, FileShare.Read))
        { Assert.Equal(NativeRecoveryReason.ActiveOrUnknownCustody, Assert.Throws<NativeRecoveryException>(() => selection.RetireRecoverableSelection(17, 1)).Reason); }
        Assert.Equal(attempts, Snapshot(ended.Attempts));
        // A reader without that custody gets the refusal it always got.
        using var owner = NativeOwnerCustody.AcquireRetiredOwner(ended.Epochs);
        Assert.Equal(NativeRecoveryReason.MissingAttemptDrain, Assert.Throws<NativeRecoveryException>(
            () => WindowsNativeAttemptHistory.RequireDrained(ended.Epochs, ended.Record, ended.Generation, ended.Packages.Native.Service, owner)).Reason);
    }

    // The attempts Setup may not read as drained, exited or both.
    [Theory]
    [InlineData("exited-18-2.bin", "OpenBlade.NativeAttemptExited.v1\n", "MissingAttemptDrain")]
    [InlineData("exited-18-2.bin", "", "UnknownAttemptHistory")]
    [InlineData("exited-21-5.bin", "OpenBlade.NativeAttemptExited.v1\n", "MissingAttemptDrain")]
    [InlineData("exited-17-1.bin", "OpenBlade.NativeAttemptExited.v1\n", "MissingAttemptDrain")]
    public async Task AWrongExitRecordIsNeverCompleted(string leaf, string text, string refusal)
    {
        using var ended = await Generation("a start failed after a clean run");
        File.WriteAllText(Path.Combine(ended.Attempts, leaf), text);
        string[] attempts = Snapshot(ended.Attempts);
        using var selection = await ended.Open();
        Assert.Equal(Enum.Parse<NativeRecoveryReason>(refusal), Assert.Throws<NativeRecoveryException>(() => selection.RetireRecoverableSelection(17, 1)).Reason);
        Assert.Equal(attempts, Snapshot(ended.Attempts));
        Assert.Empty(ended.Proofs);
    }

    // Setup built before these records refuses them; it never misreads one.
    [Theory]
    [InlineData("a run after a reservation", "FirmwareOwnerUnresolved")]
    [InlineData("a reservation alone and drained", "FirmwareOwnerUnresolved")]
    [InlineData("a cut inside the reservation", "FirmwareOwnerUnresolved")]
    [InlineData("a start is cut inside its launch record", "UnknownAttemptHistory")]
    public async Task APredecessorRefusesWhatItDoesNotKnow(string name, string refusal)
    {
        using var ended = await Generation(name);
        // It refuses any journal, so the records alone decide here.
        File.Delete(Path.Combine(ended.Owner, "thermal-mutation.journal"));
        Assert.Equal(Enum.Parse<NativeRecoveryReason>(refusal), Assert.Throws<NativeRecoveryException>(() =>
        {
            using var owner = PinnedPredecessorThermalTrustLifecycle.AcquireRetiredOwner(ended.Epochs);
            _ = PinnedPredecessorThermalAttemptHistory.RequireDrained(ended.Epochs, ended.Record, ended.Generation, ended.Packages.Native.Service, owner.Commitment);
        }).Reason);
    }
}
