using System.Globalization;
using System.Text;
using System.Text.Json;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

// State that the last native owner leaves standing in the owner directory,
// however its run ended: unconfirmed one-shot controls, the keyboard Driver mode
// and owned HyperBoost. Setup hands it back in a schema 2 record. A record that
// cannot be read refuses, and nothing here changes a byte the Service wrote.
public sealed partial class NativeHandbackTests
{
    private const string OneShotIdentity = "RZ09-0581|1532:02E0";
    private const string CleanStop = "a run that retired and drained";
    private const string RefusedStop = "a run ends retiring";
    private const string CrashInAWrite = "a run ends active over an unsettled row";
    private const string CrashAfterARestart = "a later run ends active over an unsettled row";

    // OWNER stands for the run that made the request until Owned names it.
    private static string OneShotEntry(int control, string enabled, string mode, bool blocking) =>
        $"{{\"Requested\":{{\"Control\":{control},\"Enabled\":{enabled},\"FunctionKeyMode\":{mode}}},\"ReconciliationRequired\":{(blocking ? "true" : "false")},\"Owner\":\"OWNER\"}}";
    private static string OneShotDocument(params string[] entries) =>
        $"{{\"Version\":2,\"Machine\":\"HOST\",\"Identity\":\"{OneShotIdentity}\",\"Entries\":[{string.Join(',', entries)}]}}";
    private static byte[] Owned(string document, string owner) => Bytes(document.Replace("OWNER", owner, StringComparison.Ordinal));
    // Two entries that block writes, an answered request and the advisory
    // microphone entry. All but the last are handed back.
    private static readonly string BlockingOneShot = OneShotDocument(OneShotEntry(0, "false", "null", true), OneShotEntry(1, "null", "1", true),
        OneShotEntry(2, "true", "null", false), OneShotEntry(3, "true", "null", true));

    // The owner nonce of a run, as Generation writes it.
    private static string NonceOf(string process) => NativeCanonical.Digest(Encoding.ASCII.GetBytes(process));
    private static string LastRun(Ended ended) => ended.End.GetProperty("runs").EnumerateArray().Last()[0].GetString()!;

    // Places what a family leaves and returns what it hands back.
    private static NativeHandbackStanding Place(Ended ended, string family)
    {
        void DriverModeRecord(string state, string prior) => ended.Epochs.Publish(Path.Combine(ended.Owner, WindowsNativeDriverModeHistory.Record.Name),
            DriverMode(state, prior, NonceOf(LastRun(ended)), sequence: 3));
        void OneShotRecord() => ended.Epochs.Publish(Path.Combine(ended.Owner, WindowsNativeOneShotHistory.Record.Name), Owned(BlockingOneShot, NonceOf(LastRun(ended))));
        var oneShot = new NativeHandbackOneShot(OneShotIdentity, false, 1, true);
        switch (family)
        {
            case "one-shot": OneShotRecord(); return new(oneShot, null, null);
            case "Driver mode acquire intent": DriverModeRecord("AcquireIntent", "Clear"); return new(null, NativeDriverModeState.AcquireIntent, null);
            case "Driver mode release intent": DriverModeRecord("ReleaseIntent", "Owned"); return new(null, NativeDriverModeState.ReleaseIntent, null);
            case "Driver mode owned": DriverModeRecord("Owned", "Owned"); return new(null, NativeDriverModeState.Owned, null);
            case "both": OneShotRecord(); DriverModeRecord("Owned", "Owned"); return new(oneShot, NativeDriverModeState.Owned, null);
            default: throw new ArgumentOutOfRangeException(nameof(family));
        }
    }

    // For Setup's rehearsals: the run of the current generation, ended here or
    // still going, with both records left by its owner.
    internal static NativeHandbackStanding LeaveStanding(WindowsNativeEpochFiles epochs, uint pid, long created, string end)
    {
        var record = NativeEpochRecord.Parse(epochs.ReadCurrent()!);
        AddUnsettledOwner(epochs, record, $"{pid}:{created}", progress: end == "crash" ? 2 : 5, terminal: end switch { "clean" => "Retired", "refused" => "Retiring", _ => "Active" });
        if (end == "clean")
        {
            string attempts = Path.Combine(epochs.Root, record.Epoch, "attempts");
            epochs.Publish(Path.Combine(attempts, $"drain-{pid}-{created}.bin"), NativeCanonical.Lines("OpenBlade.NativeTransportDrain.v1", record.Epoch,
                NativeCanonical.Digest(File.ReadAllBytes(Path.Combine(attempts, $"launch-{pid}-{created}.bin"))), pid.ToString(CultureInfo.InvariantCulture), created.ToString(CultureInfo.InvariantCulture)));
        }
        epochs.Publish(Path.Combine(epochs.Root, "owner", WindowsNativeDriverModeHistory.Record.Name), DriverMode("Owned", "Owned"));
        epochs.Publish(Path.Combine(epochs.Root, "owner", WindowsNativeOneShotHistory.Record.Name), Owned(BlockingOneShot, CrashedOwner));
        return new(new(OneShotIdentity, false, 1, true), NativeDriverModeState.Owned, null);
    }

    public static TheoryData<string, string> StandingEnds()
    {
        var data = new TheoryData<string, string>();
        foreach (string family in new[] { "one-shot", "Driver mode acquire intent", "Driver mode release intent", "Driver mode owned", "both" })
        { foreach (string end in new[] { CleanStop, RefusedStop, CrashInAWrite, CrashAfterARestart }) { data.Add(family, end); } }
        return data;
    }

    // Setup hands the state back and closes the generation, which is what an
    // uninstall and a change to the managed version need. The managed custody
    // derives the same handback, and a new native generation is still refused
    // before it changes anything, because no native build can open these records.
    [Theory]
    [MemberData(nameof(StandingEnds))]
    public async Task StandingStateIsHandedBackByEveryEnd(string family, string end)
    {
        using var ended = await Generation(end);
        var standing = Place(ended, family);
        string[] owner = Snapshot(ended.Owner), attempts = Snapshot(ended.Attempts);
        using (var selection = await ended.Open())
        {
            // Without a destination nothing is lost and nothing is closed.
            Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, Assert.Throws<NativeRecoveryException>(() => selection.RetireRecoverableSelection(17, 1)).Reason);
            Assert.Equal(attempts, Snapshot(ended.Attempts));
            selection.RetireRecoverableSelection(17, 1, new WindowsNativeHandbackWriter(null));
            Assert.Equal(NativeEpochPhase.Retired, selection.Record.Phase);
        }
        Assert.Equal(owner, Snapshot(ended.Owner));
        Assert.Equal(ended.Retired(attempts), Snapshot(ended.Attempts));

        string path = Path.Combine(ended.Generation, "handback.json");
        byte[] record = File.ReadAllBytes(path);
        var handback = WindowsNativeHandback.Parse(record).Handback;
        Assert.StartsWith("{\"schema\":2,", Encoding.UTF8.GetString(record), StringComparison.Ordinal);
        bool crashed = end is CrashInAWrite or CrashAfterARestart;
        Assert.Equal((ended.Record.Epoch, standing, crashed), (handback.Epoch, handback.Standing, handback.HasRunItems));
        Assert.Equal(crashed ? 2 : null, handback.Pending?.Progress);
        // Only the items of the run join the proof, so it never changes again.
        string[] proof = ManagedMailboxNativeCustody.ParseRetirement(File.ReadAllBytes(Assert.Single(ended.Proofs)));
        Assert.Equal(crashed ? 9 : 8, proof.Length);
        if (crashed) { Assert.Equal((handback with { Standing = NativeHandbackStanding.None }).Commitment, proof[8]); }

        using (var selection = await ended.Open()) { selection.RetireRecoverableSelection(); }
        Assert.Equal(record, File.ReadAllBytes(path));
        using (var native = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, ended.Epochs.RetainFixtureView()))
        {
            Assert.Equal(KeyValuePair.Create(ended.Record.Epoch, handback.Commitment), Assert.Single(native.Handbacks));
            ManagedMailboxRecovery.Resolve(ended.Managed, native, _ => { });
        }
        await AssertNextGenerationIsRefused(ended, family == "one-shot" ? "one-time laptop-control record" : "keyboard Driver-mode record");
        Assert.Equal(owner, Snapshot(ended.Owner));
    }

    private static async Task AssertNextGenerationIsRefused(Ended ended, string? subject, IAuthenticatedNativePackage? incoming = null, string? refused = null)
    {
        incoming ??= ended.Packages.Native;
        string[] entries = [.. Directory.EnumerateFileSystemEntries(ended.Epochs.Root).Order(StringComparer.Ordinal)];
        var open = await Assert.ThrowsAsync<NativeRecoveryException>(() => WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, ended.Epochs.RetainFixtureView(), default, incoming: incoming, storage: ended.Storage));
        using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(ended.Managed, ended.Packages, ended.Run with { Run = new string('c', 32), Process = "30:102" }, 'c');
        var begin = Assert.Throws<NativeRecoveryException>(() => WindowsNativeEpochTransaction.Begin(ended.Epochs.RetainFixtureView(), incoming,
            Guid.ParseExact(new string('c', 32), "N"), managedTransfer: transfer, storage: ended.Storage));
        foreach (var refusal in new[] { open, begin })
        {
            Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, refusal.Reason);
            Assert.Contains(refused ?? $"left a {subject}, which this native version cannot open. It was not installed", refusal.Message, StringComparison.Ordinal);
        }
        Assert.Equal(entries, Directory.EnumerateFileSystemEntries(ended.Epochs.Root).Order(StringComparer.Ordinal));
    }

    // Setup stops after each file it publishes; the next run ends the same.
    [Theory]
    [InlineData(CleanStop)]
    [InlineData(CrashInAWrite)]
    public async Task AnInterruptedHandbackOfStandingStateGoesOn(string end)
    {
        using var ended = await Generation(end);
        var standing = Place(ended, "both");
        var published = new List<string>();
        for (int count = 0; ; count++)
        {
            Assert.True(count < 20);
            var view = ended.Epochs.RetainFixtureView();
            view.PublishedForTests = path => { published.Add(Path.GetRelativePath(ended.Generation, path)); throw new IOException("interrupted"); };
            var interrupted = await Record.ExceptionAsync(async () =>
            {
                using var selection = (await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, view, default))!;
                selection.RetireRecoverableSelection(17, 1, new WindowsNativeHandbackWriter(null));
            });
            view.Dispose();
            if (interrupted is null) { break; }
            Assert.True(published.Count == count + 1, interrupted.ToString());
        }
        Assert.Equal("handback.json", published[0]);
        Assert.Single(published, "handback.json");
        Assert.Equal(standing, WindowsNativeHandback.Parse(File.ReadAllBytes(Path.Combine(ended.Generation, "handback.json"))).Handback.Standing);
        using var native = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, ended.Epochs.RetainFixtureView());
        Assert.Single(native.Handbacks);
    }

    // After such a stop the Service can run again and settle what stood. Its
    // record of standing state is written anew, and one with items of a run is not.
    [Theory]
    [InlineData(CleanStop, true)]
    [InlineData(CrashInAWrite, false)]
    public async Task AnInterruptedRecordOfStandingStateIsReplacedOnlyWithoutRunItems(string end, bool replaced)
    {
        using var ended = await Generation(end);
        _ = Place(ended, "both");
        var view = ended.Epochs.RetainFixtureView();
        view.PublishedForTests = _ => throw new IOException("interrupted");
        using (var selection = (await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, view, default))!)
        { Assert.ThrowsAny<IOException>(() => selection.RetireRecoverableSelection(17, 1, new WindowsNativeHandbackWriter(null))); }
        view.Dispose();
        string path = Path.Combine(ended.Generation, "handback.json");
        byte[] first = File.ReadAllBytes(path);
        ended.Epochs.Publish(Path.Combine(ended.Owner, WindowsNativeOneShotHistory.Record.Name), Bytes(OneShotDocument()), replace: true);

        using var retry = await ended.Open();
        var refused = Record.Exception(() => retry.RetireRecoverableSelection(17, 1, new WindowsNativeHandbackWriter(null)));

        if (!replaced)
        {
            Assert.Equal(NativeRecoveryReason.RetirementPublicationFailed, Assert.IsType<NativeRecoveryException>(refused).Reason);
            Assert.Equal(first, File.ReadAllBytes(path));
            return;
        }
        Assert.Null(refused);
        Assert.Equal(new NativeHandbackStanding(null, NativeDriverModeState.Owned, null), WindowsNativeHandback.Parse(File.ReadAllBytes(path)).Handback.Standing);
    }

    private static void PlaceOneShot(WindowsNativeEpochFiles epochs, string kind, string run)
    {
        byte[] Bytes(string text) => Owned(text, run);
        string record = Path.Combine(epochs.Root, "owner", WindowsNativeOneShotHistory.Record.Name), stage = Path.Combine(epochs.Root, "owner", WindowsNativeOneShotHistory.Record.StageName);
        string animation = OneShotEntry(0, "true", "null", true), document = OneShotDocument(animation);
        switch (kind)
        {
            case "torn": epochs.Publish(record, Bytes(document[..^9])); break;
            case "next version": epochs.Publish(record, Bytes(document.Replace("\"Version\":2", "\"Version\":3", StringComparison.Ordinal))); break;
            case "first version": epochs.Publish(record, Bytes(document.Replace("\"Version\":2", "\"Version\":1", StringComparison.Ordinal).Replace(",\"Owner\":\"OWNER\"", "", StringComparison.Ordinal))); break;
            case "no owner": epochs.Publish(record, Bytes(document.Replace(",\"Owner\":\"OWNER\"", "", StringComparison.Ordinal))); break;
            case "owner of no run": epochs.Publish(record, Owned(OneShotDocument(animation.Replace("OWNER", new string('a', 64), StringComparison.Ordinal), OneShotEntry(3, "true", "null", true)), run)); break;
            case "owner in capitals": epochs.Publish(record, Owned(document, run.ToUpperInvariant())); break;
            case "unknown member": epochs.Publish(record, Bytes(document.Replace("\"Version\":2", "\"Version\":2,\"Extra\":1", StringComparison.Ordinal))); break;
            case "repeated member": epochs.Publish(record, Bytes(document.Replace("\"Control\":0", "\"Control\":0,\"Control\":2", StringComparison.Ordinal))); break;
            case "missing member": epochs.Publish(record, Bytes(document.Replace(",\"FunctionKeyMode\":null", "", StringComparison.Ordinal))); break;
            case "unknown control": epochs.Publish(record, Bytes(OneShotDocument(OneShotEntry(4, "true", "null", true)))); break;
            case "unknown mode": epochs.Publish(record, Bytes(OneShotDocument(OneShotEntry(1, "null", "2", false)))); break;
            case "mode and value": epochs.Publish(record, Bytes(OneShotDocument(OneShotEntry(1, "true", "1", true)))); break;
            case "mode of another control": epochs.Publish(record, Bytes(OneShotDocument(OneShotEntry(2, "null", "1", true)))); break;
            case "no requested value": epochs.Publish(record, Bytes(OneShotDocument(OneShotEntry(0, "null", "null", true)))); break;
            case "one control twice": epochs.Publish(record, Bytes(OneShotDocument(animation, OneShotEntry(0, "false", "null", false)))); break;
            case "blank machine": epochs.Publish(record, Bytes(document.Replace("HOST", " ", StringComparison.Ordinal))); break;
            case "blank identity": epochs.Publish(record, Bytes(document.Replace(OneShotIdentity, " ", StringComparison.Ordinal))); break;
            case "identity of two lines": epochs.Publish(record, Bytes(document.Replace(OneShotIdentity, "RZ09\\n1532", StringComparison.Ordinal))); break;
            case "oversize": epochs.Publish(record, [.. Bytes(document), .. Bytes(new string(' ', 8192))]); break;
            case "no bytes": File.WriteAllBytes(record, []); break;
            case "directory": Directory.CreateDirectory(record); break;
            case "stage": epochs.Publish(record, Bytes(document)); epochs.Publish(stage, Bytes(document)); break;
            case "stage oversize": epochs.Publish(record, Bytes(document)); epochs.Publish(stage, new byte[8193]); break;
            case "torn beside a stage": PlaceOneShot(epochs, "torn", run); epochs.Publish(stage, Bytes(document)); break;
            case "stage directory": Directory.CreateDirectory(stage); break;
            case "unread": epochs.Publish(record, Bytes(document)); break;
            case "settled": epochs.Publish(record, Bytes(OneShotDocument(OneShotEntry(0, "true", "null", false), OneShotEntry(3, "true", "null", true)))); break;
            case "microphone": epochs.Publish(record, Bytes(OneShotDocument(OneShotEntry(3, "true", "null", true)))); break;
            case "no entries": epochs.Publish(record, Bytes(OneShotDocument())); break;
            default: throw new ArgumentOutOfRangeException(nameof(kind));
        }
    }
    public static TheoryData<string, string> UnreadableOneShot()
    {
        var data = new TheoryData<string, string>();
        foreach (string kind in new[] { "torn", "next version", "first version", "no owner", "owner of no run", "owner in capitals", "unknown member", "repeated member", "missing member", "unknown control", "unknown mode", "mode and value", "mode of another control", "no requested value",
            "one control twice", "blank machine", "blank identity", "identity of two lines", "oversize", "no bytes", "directory", "torn beside a stage", "stage oversize", "stage directory" })
        { data.Add(kind, kind is "torn" or "oversize" or "stage oversize" ? CrashInAWrite : CleanStop); }
        return data;
    }

    // Unknown is never "nothing pending": uninstall, the managed version and a
    // new native one are all refused, and the record stays for whoever can read it.
    [Theory]
    [MemberData(nameof(UnreadableOneShot))]
    public async Task AOneShotRecordThatCannotBeReadRefusesAndIsKept(string kind, string end)
    {
        using var ended = await Generation(end);
        PlaceOneShot(ended.Epochs, kind, NonceOf(LastRun(ended)));
        await AssertUnreadable(ended, kind.StartsWith("stage", StringComparison.Ordinal) ? "a stage that the native service did not write" : "unknown, corrupt or names no Active owner");
    }

    // The native Service sends a setter only once the stage of its claim became the
    // record. A stage a power cut left was never renamed, so the record beside it
    // says everything, or its absence does. Setup leaves the stage alone.
    [Theory]
    [InlineData("one-shot", "whole", true)]
    [InlineData("one-shot", "torn", true)]
    [InlineData("one-shot", "empty", false)]
    [InlineData("Driver mode owned", "whole", true)]
    [InlineData("Driver mode acquire intent", "torn", true)]
    [InlineData("Driver mode owned", "whole", false)]
    public async Task AStageThatNeverBecameTheRecordSaysNothingAndIsKept(string family, string content, bool besideARecord)
    {
        using var ended = await Generation(CrashInAWrite);
        var standing = besideARecord ? Place(ended, family) : NativeHandbackStanding.None;
        (string, WindowsNativeHandback?) Custody()
        {
            using var owner = NativeOwnerCustody.AcquireRetiredOwner(ended.Epochs, exitedUnderCustody: ended.Record.Epoch);
            return (owner.Commitment, owner.Handback);
        }
        var before = Custody();
        var record = family == "one-shot" ? WindowsNativeOneShotHistory.Record : WindowsNativeDriverModeHistory.Record;
        byte[] whole = family == "one-shot" ? Bytes(OneShotDocument()) : DriverMode("Clear", "Clear", NonceOf(LastRun(ended)), sequence: 4);
        string stage = Path.Combine(ended.Owner, record.StageName);
        File.WriteAllBytes(stage, content switch { "whole" => whole, "torn" => whole[..9], _ => [] });
        string[] owner = Snapshot(ended.Owner);

        Assert.Equal(before, Custody());
        using (var selection = await ended.Open())
        {
            selection.RetireRecoverableSelection(17, 1, new WindowsNativeHandbackWriter(null));
            Assert.Equal(NativeEpochPhase.Retired, selection.Record.Phase);
        }
        Assert.Equal(owner, Snapshot(ended.Owner));
        Assert.Equal(standing, WindowsNativeHandback.Parse(File.ReadAllBytes(Path.Combine(ended.Generation, "handback.json"))).Handback.Standing);
    }

    // Only an Active owner writes the record, so one beside no run is unknown too.
    [Fact]
    public async Task AOneShotRecordWithoutAnActiveOwnerRefuses()
    {
        using var ended = await Generation("a process that never opened a run and drained");
        PlaceOneShot(ended.Epochs, "settled", new string('a', 64));
        await AssertUnreadable(ended, "names no Active owner");
    }

    private static async Task AssertUnreadable(Ended ended, string doubt)
    {
        static string[] Entries(string directory) => [.. Directory.EnumerateFileSystemEntries(directory).Order(StringComparer.Ordinal).Select(p => p + ":" + (File.Exists(p) ? Convert.ToBase64String(File.ReadAllBytes(p)) : "directory"))];
        string[] owner = Entries(ended.Owner), attempts = Entries(ended.Attempts), generation = Entries(ended.Generation);
        using (var selection = await ended.Open())
        {
            var refusal = Assert.Throws<NativeRecoveryException>(() => selection.RetireRecoverableSelection(17, 1, new WindowsNativeHandbackWriter(null)));
            Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, refusal.Reason);
            Assert.Contains("one-time laptop-control record", refusal.Message, StringComparison.Ordinal);
            Assert.Contains(doubt, refusal.Message, StringComparison.Ordinal);
            Assert.False(selection.RetirementMayHaveBegun);
        }
        var incoming = await Assert.ThrowsAsync<NativeRecoveryException>(() => WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, ended.Epochs.RetainFixtureView(), default, incoming: ended.Packages.Native));
        Assert.Contains("which this native version cannot open", incoming.Message, StringComparison.Ordinal);
        Assert.Equal(owner, Entries(ended.Owner));
        Assert.Equal(attempts, Entries(ended.Attempts));
        Assert.Equal(generation, Entries(ended.Generation));
    }

    // An entry that has no reading leaves nothing to hand back, so the generation
    // keeps its schema 1 form: no record and an unchanged proof. The record still
    // joins the owner commitment.
    [Theory]
    [InlineData("microphone")]
    [InlineData("no entries")]
    public async Task OneShotEntriesWithoutAReadingAreNotHandedBack(string kind)
    {
        using var ended = await Generation(CleanStop);
        string without;
        using (var owner = NativeOwnerCustody.AcquireRetiredOwner(ended.Epochs)) { without = owner.Commitment; }
        PlaceOneShot(ended.Epochs, kind, NonceOf(LastRun(ended)));
        using (var owner = NativeOwnerCustody.AcquireRetiredOwner(ended.Epochs))
        {
            Assert.Null(owner.Handback);
            Assert.Equal(NativeCanonical.Digest(NativeCanonical.Lines("OpenBlade.NativeOwnerOneShot.v1", without,
                NativeCanonical.Digest(File.ReadAllBytes(Path.Combine(ended.Owner, WindowsNativeOneShotHistory.Record.Name))))), owner.Commitment);
        }
        using (var selection = await ended.Open()) { selection.RetireRecoverableSelection(17, 1); }
        Assert.False(File.Exists(Path.Combine(ended.Generation, "handback.json")));
        Assert.StartsWith("OpenBlade.NativeRetirementProof.v3\n", File.ReadAllText(Assert.Single(ended.Proofs)), StringComparison.Ordinal);
    }

    // An answered request blocks nothing in native, but managed must know of it: it
    // never sends an exact repeat of its own answered requests either.
    [Fact]
    public async Task AnAnsweredOneShotRequestAloneIsHandedBack()
    {
        using var ended = await Generation(CleanStop);
        PlaceOneShot(ended.Epochs, "settled", NonceOf(LastRun(ended)));
        using var owner = NativeOwnerCustody.AcquireRetiredOwner(ended.Epochs);
        Assert.Equal(new NativeHandbackStanding(new(OneShotIdentity, true, null, null), null, null), owner.Handback!.Standing);
    }

    // Packaging refuses owned HyperBoost, so its producer is the inspected
    // artifact with the marker, as OwnedHyperBoostRowsRequireTheirProducingArtifact
    // has it. Any end leaves the entry with the last owner; a sealed row does not.
    [Theory]
    [InlineData(CleanStop, false)]
    [InlineData(RefusedStop, false)]
    [InlineData(CrashInAWrite, false)]
    [InlineData(CleanStop, true)]
    public async Task OwnedHyperBoostIsHandedBackByEveryEnd(string end, bool rolled)
    {
        using var ended = await Generation(end);
        string journal = Path.Combine(ended.Owner, "thermal-mutation.journal");
        byte[] rows = File.ReadAllBytes(journal);
        byte[] entry = Bytes(Encoding.UTF8.GetString(Performance(NonceOf(LastRun(ended)), 5, "aaaaaaaa-bbbb-cccc-eeee-000000000009")).Replace("\"destination\":1,", "\"destination\":100,", StringComparison.Ordinal));
        if (rolled) { NativeThermalHistoryTests.Roll(ended.Epochs, entry, []); } else { File.WriteAllBytes(journal, [.. entry, .. rows]); }
        // A performance change the last run confirmed after the entry ends it.
        bool confirmedLater = !rolled && end != CrashInAWrite;
        if (confirmedLater)
        {
            using (var left = NativeOwnerCustody.AcquireRetiredOwner(ended.Epochs, exitedUnderCustody: ended.Record.Epoch)) { Assert.Null(left.Handback); }
            File.WriteAllBytes(journal, [.. rows, .. entry]);
        }
        using var owner = NativeOwnerCustody.AcquireRetiredOwner(ended.Epochs, exitedUnderCustody: ended.Record.Epoch);
        if (rolled) { Assert.Null(owner.Handback); return; }
        var handback = owner.Handback!;
        Assert.Equal((ended.Record.Epoch, end == CrashInAWrite), (handback.Epoch, handback.HasRunItems));
        Assert.Equal(new NativeHandbackStanding(null, null, new("aaaaaaaa-bbbb-cccc-eeee-000000000009", "hyperBoost", 5, "S-1-5-21-111-222-333-1002", null, null, null)), handback.Standing);
        var service = ended.Packages.Native.Service;
        var producer = service with { Capabilities = service.Capabilities + ",service-hyperboost-v1" };
        NativeEpochRecord current;
        using (var selection = await ended.Open()) { current = selection.Record; }
        string proof = Encoding.ASCII.GetString(WindowsNativeAttemptHistory.RequireEnded(ended.Epochs, current, ended.Generation, producer, owner, 17, 1).Proof);
        Assert.StartsWith(end == CrashInAWrite ? "OpenBlade.NativeRetirementProof.v4\n" : "OpenBlade.NativeRetirementProof.v3\n", proof, StringComparison.Ordinal);
        new WindowsNativeHandbackWriter(null).Persist(ended.Epochs, handback);
        Assert.Equal(handback, WindowsNativeHandback.Parse(File.ReadAllBytes(Path.Combine(ended.Generation, "handback.json"))).Handback);
    }

    // A later native owner takes the owner directory over and settles what stood.
    // The earlier generation's record then is history. That holds for a readable
    // record of standing state beside a generation that had a run, and no other.
    [Fact]
    public async Task OnlyAReadableRecordOfStandingStateIsHistoryOnceItWasSettled()
    {
        using var ended = await Generation(CleanStop);
        _ = Place(ended, "Driver mode owned");
        using (var selection = await ended.Open()) { selection.RetireRecoverableSelection(17, 1, new WindowsNativeHandbackWriter(null)); }
        ended.Epochs.Publish(Path.Combine(ended.Owner, WindowsNativeDriverModeHistory.Record.Name), DriverMode("Clear", "Clear", NonceOf("17:1"), sequence: 4), replace: true);
        ManagedMailboxNativeCustody Custody() => ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, ended.Epochs.RetainFixtureView());
        using (var native = Custody()) { Assert.Empty(native.Handbacks); }

        string path = Path.Combine(ended.Generation, "handback.json");
        byte[] record = File.ReadAllBytes(path);
        var handback = WindowsNativeHandback.Parse(record).Handback;
        foreach (byte[] other in new[]
        {
            record[..^3],
            (handback with { Epoch = new string('9', 32) }).Serialize([]),
            (handback with { Pending = Item("performance", 2, performance: "Balanced") }).Serialize([]),
        })
        {
            File.WriteAllBytes(path, other);
            Assert.Throws<IOException>(Custody);
            Assert.Equal(other, File.ReadAllBytes(path));
        }
    }

    [Fact]
    public async Task ARecordOfStandingStateBesideAGenerationWithoutARunIsRefused()
    {
        using var ended = await Generation("a process that never opened a run and drained");
        using (var selection = await ended.Open()) { selection.RetireRecoverableSelection(17, 1); }
        new WindowsNativeHandbackWriter(null).Persist(ended.Epochs, new(ended.Record.Epoch, null, null, null, null, null) { Standing = new(null, NativeDriverModeState.Owned, null) });
        Assert.Throws<IOException>(() => ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, ended.Epochs.RetainFixtureView()));
    }

    // The vector names what each reader takes from the native records, the lines
    // each digest covers and the exact record bytes. The Service's store reads the
    // same file (ServiceControlRuntimeTests.NativeHandbackStanding.cs).
    [Theory]
    [InlineData("afterCrash")]
    [InlineData("afterCleanStop")]
    public void SchemaTwoMatchesItsKnownAnswerVector(string name)
    {
        JsonElement v = Vector("native-handback-record-v2.json").GetProperty(name);
        NativeHandbackEvidence[] evidence = [.. v.GetProperty("pendingOverrides").EnumerateArray()
            .Select(e => new NativeHandbackEvidence(e.GetProperty("userSid").GetString()!, e.GetProperty("sha256").GetString()!))];
        byte[] record = Bytes(v.GetProperty("record").GetString()!);
        var (handback, overrides, commitment) = WindowsNativeHandback.Parse(record);
        if (v.TryGetProperty("journal", out JsonElement journal))
        {
            string[] owner = [.. v.GetProperty("ownerReference").EnumerateArray().Select(e => e.GetString()!)];
            var reference = new NativeOwnerCustody.OwnerReference(owner[0], owner[1], owner[2], owner[3], owner[4], owner[5]);
            using var files = ManagedMailboxCorrectionTests.Bootstrap();
            Thermal(files, Bytes(string.Join('\n', journal.EnumerateArray().Select(e => e.GetString())) + "\n"));
            files.Publish(Path.Combine(files.Root, "owner", WindowsNativeDriverModeHistory.Record.Name), Bytes(v.GetProperty("driverModeRecord").GetString()!));
            files.Publish(Path.Combine(files.Root, "owner", WindowsNativeOneShotHistory.Record.Name), Bytes(v.GetProperty("oneShotRecord").GetString()!));
            var history = WindowsNativeThermalHistory.Read(files, [reference], reference);
            Assert.Equal(history.Handback! with
            {
                Standing = new(WindowsNativeOneShotHistory.Read(files, [reference]).Unmet(_ => false),
                    WindowsNativeDriverModeHistory.Read(files, [reference]).Standing, history.OwnedHyperBoost),
            }, handback);
        }
        static string Hash(byte[] bytes) => Convert.ToHexStringLower(System.Security.Cryptography.SHA256.HashData(bytes));
        foreach (var (lines, digest) in new[] { ("runLines", "run"), ("historyLines", "history"), ("recordLines", "commitment"), ("record", "recordSha256") })
        { Assert.Equal(v.GetProperty(digest).GetString(), Hash(Bytes(v.GetProperty(lines).GetString()!))); }
        Assert.Equal(v.GetProperty("run").GetString(), handback.RunCommitment);
        Assert.Equal(v.GetProperty("history").GetString(), handback.Commitment);
        Assert.Equal(v.GetProperty("commitment").GetString(), commitment);
        Assert.Equal(evidence, overrides);
        Assert.Equal(record, handback.Serialize(evidence));
    }

    // A record never says less than it holds: every mix of schema and members, and
    // every value that no reader produces, is refused. A reader that knows schema 1
    // alone wants exactly its eleven members, so it refuses this record too.
    [Fact]
    public void SchemaTwoRefusesWhatNoReaderProducesAndNamesALaterSchema()
    {
        JsonElement v = Vector("native-handback-record-v2.json").GetProperty("afterCrash");
        string text = v.GetProperty("record").GetString()!;
        var handback = WindowsNativeHandback.Parse(Bytes(text)).Handback;
        var hyperBoost = handback.Standing.OwnedHyperBoost!;
        var oneShot = handback.Standing.OneShot!;
        string[] members = [.. JsonDocument.Parse(text).RootElement.EnumerateObject().Select(member => member.Name)];
        Assert.Equal(["oneShot", "driverMode", "ownedHyperBoost"], members.Except(JsonDocument.Parse(Vector("native-handback-record-v1.json").GetProperty("fromJournal").GetProperty("record").GetString()!)
            .RootElement.EnumerateObject().Select(member => member.Name)));

        var later = Assert.Throws<InvalidDataException>(() => WindowsNativeHandback.Parse(Bytes(text.Replace("\"schema\":2", "\"schema\":3", StringComparison.Ordinal))));
        Assert.Equal("Native handback record has schema 3, which this version of OpenBlade cannot read.", later.Message);
        foreach (string bad in new[]
        {
            text.Replace("\"schema\":2", "\"schema\":1", StringComparison.Ordinal),
            text.Replace("\"driverMode\":\"Owned\",", "", StringComparison.Ordinal),
            text.Replace("\"driverMode\":\"Owned\"", "\"driverMode\":\"ReleaseIntent\"", StringComparison.Ordinal),
            text.Replace("\"functionKeyPrimary\":1", "\"functionKeyPrimary\":0", StringComparison.Ordinal),
            text.Replace("\"gamingMode\":true", "\"gamingMode\":true,\"microphone\":true", StringComparison.Ordinal),
        })
        { Assert.NotEqual(text, bad); Assert.Throws<InvalidDataException>(() => WindowsNativeHandback.Parse(Bytes(bad))); }
        // Consistent digests over a value that is still not one of these.
        foreach (var standing in new NativeHandbackStanding[]
        {
            new(oneShot with { FunctionKeyPrimary = 2 }, null, null),
            new(oneShot with { StartupAnimation = null, FunctionKeyPrimary = null, GamingMode = null }, null, null),
            new(oneShot with { Identity = "RZ09,0581" }, null, null),
            new(oneShot with { Identity = "" }, null, null),
            new(null, NativeDriverModeState.Clear, null),
            new(null, null, hyperBoost with { Progress = 4 }),
            new(null, null, hyperBoost with { Family = "performance", Performance = "Balanced" }),
            new(null, null, hyperBoost with { Performance = "Balanced" }),
        })
        { Assert.Throws<InvalidDataException>(() => WindowsNativeHandback.Parse((handback with { Standing = standing }).Serialize([]))); }
        // Schema 2 holds standing state, or it is not schema 2, whatever its digests say.
        string schemaOne = Encoding.UTF8.GetString((handback with { Standing = NativeHandbackStanding.None }).Serialize([]));
        string empty = schemaOne.Replace("\"schema\":1", "\"schema\":2", StringComparison.Ordinal)
            .Replace(",\"pendingOverrides\"", ",\"oneShot\":null,\"driverMode\":null,\"ownedHyperBoost\":null,\"pendingOverrides\"", StringComparison.Ordinal);
        Assert.Equal(members, JsonDocument.Parse(empty).RootElement.EnumerateObject().Select(member => member.Name));
        Assert.Throws<InvalidDataException>(() => WindowsNativeHandback.Parse(Bytes(empty)));
        // Schema 1 cannot name any, so a member it would drop refuses.
        Assert.Throws<InvalidDataException>(() => WindowsNativeHandback.Parse(Bytes(empty.Replace("\"schema\":2", "\"schema\":1", StringComparison.Ordinal)
            .Replace("\"driverMode\":null", "\"driverMode\":\"Owned\"", StringComparison.Ordinal))));
    }
}
