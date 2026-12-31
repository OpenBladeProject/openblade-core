using System.Collections.Immutable;
using System.Globalization;
using System.Text;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

// Native A leaves records in the owner directory, managed takes over what stands,
// and a later native B is installed over them and ends too. Managed gets each item
// once, wherever a step stops, and B is refused over a record that it cannot read or
// that is in doubt. Packaging refuses the features that write these records, so B is
// the package with its Service's identity as such a build would have it.
public sealed partial class NativeHandbackTests
{
    private const string DriverModeBuild = "service-keyboard-driver-mode-v1", DriverModeFormat = "keyboard-driver-mode-record-v1",
        OneShotBuild = "service-one-shot-laptop-controls-v1", OneShotFormat = "laptop-control-record-v2";
    private const string NextProcess = "30:102";

    private sealed class Staged(IAuthenticatedNativePackage package, NativeArtifact service) : IAuthenticatedNativePackage
    {
        public INativePackageAuthenticator Authenticator => package.Authenticator;
        public string Installation => package.Installation;
        public string SourceRevision => package.SourceRevision;
        public long Sequence => package.Sequence;
        public byte[] Manifest => package.Manifest;
        public byte[] Signature => package.Signature;
        public byte[] Record => package.Record;
        public byte[] Inventory => package.Inventory;
        public byte[] VerificationProjection => package.VerificationProjection;
        public ImmutableArray<byte> ServiceImage => package.ServiceImage;
        public ImmutableArray<byte> AgentImage => package.AgentImage;
        public ImmutableArray<byte> GuardianImage => package.GuardianImage;
        public NativeArtifact Service => service;
        public NativeArtifact Agent => package.Agent;
        public NativeArtifact? Guardian => package.Guardian;
        public void CopyPackageTo(Stream destination) => package.CopyPackageTo(destination);
        public void Dispose() { }
    }
    private static IAuthenticatedNativePackage With(IAuthenticatedNativePackage package, string capabilities, string features) =>
        new Staged(package, package.Service with { Capabilities = package.Service.Capabilities + capabilities, Features = package.Service.Features + features });
    // For Setup's rehearsals too: a build that reads both records.
    internal static IAuthenticatedNativePackage ReadsBothRecords(IAuthenticatedNativePackage package) =>
        With(package, $",{DriverModeBuild},{OneShotBuild}", $",{DriverModeFormat},{OneShotFormat}");

    private static async Task<NativeEpochRecord> Begin(Ended ended, WindowsNativeEpochFiles? files = null, char request = 'c', string process = NextProcess)
    {
        // Another build, as the same one could not name other features.
        using var packages = await ManagedMailboxCorrectionTests.Packages(nonce: request, mutation: true, fan: true);
        using var transfer = ManagedMailboxCorrectionTests.SignedTransfer(ended.Managed, packages, ended.Run with { Run = new string(request, 32), Process = process }, request);
        using var next = WindowsNativeEpochTransaction.Begin(files ?? ended.Epochs.RetainFixtureView(), ReadsBothRecords(packages.Native), Guid.ParseExact(new string(request, 32), "N"), managedTransfer: transfer, storage: ended.Storage);
        next.MarkStartupSubmitted();
        string[] ids = process.Split(':');
        NativeRecoveryTests.AddAttempt(ended.Epochs, next.Record, uint.Parse(ids[0], CultureInfo.InvariantCulture), long.Parse(ids[1], CultureInfo.InvariantCulture), false);
        next.CommitAfterBoundReadiness(new string('e', 64));
        return next.Record;
    }

    // The owner records of one more run, up to `terminal`.
    private static void Run(Ended ended, NativeEpochRecord record, string process, string terminal = "Retired")
    {
        string[] files = [.. Directory.GetFiles(ended.Owner, "owner-*.bin").Order(StringComparer.Ordinal)];
        byte[]? previous = files.Length == 0 ? null : File.ReadAllBytes(files[^1]);
        int sequence = files.Length;
        string[] phases = ["Reserved", "Active", "Retiring", "Retired"];
        foreach (string phase in phases[..(Array.IndexOf(phases, terminal) + 1)])
        {
            previous = NativeCanonical.Lines("OpenBlade.NativeOwner.v1", phase, (++sequence).ToString(CultureInfo.InvariantCulture), previous is null ? new string('0', 64) : NativeCanonical.Digest(previous),
                record.Installation, record.Epoch, record.ServiceId, process, NonceOf(process));
            ended.Epochs.Publish(Path.Combine(ended.Owner, $"owner-{sequence:D20}.bin"), previous);
        }
    }

    private static async Task Retire(Ended ended, WindowsNativeEpochFiles? view = null)
    {
        using var selection = (await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, view ?? ended.Epochs.RetainFixtureView(), default, storage: ended.Storage))!;
        selection.RetireRecoverableSelection(handback: new WindowsNativeHandbackWriter(null));
        Assert.Equal(NativeEpochPhase.Retired, selection.Record.Phase);
    }

    // What a managed start gets: the standing items of the handback that custody
    // binds it to, without those that it finished. finish names what it finishes now.
    private static NativeHandbackStanding Managed(Ended ended, params string[] finish)
    {
        using var native = ManagedMailboxNativeCustody.AcquireForTests(LocalDevNativePackageTrust.Default, ended.Epochs.RetainFixtureView());
        ManagedMailboxRecovery.Resolve(ended.Managed, native, _ => { });
        if (native.Handbacks.Count == 0) { return NativeHandbackStanding.None; }
        var (epoch, history) = Assert.Single(native.Handbacks);
        var (handback, _, commitment) = WindowsNativeHandback.Parse(File.ReadAllBytes(WindowsNativeHandbackStorage.RecordPath(ended.Epochs, epoch)));
        Assert.Equal(history, handback.Commitment);
        var outcomes = NativeHandbackResolution.Read(ended.Epochs, handback, commitment);
        bool Open(string key) => !outcomes.TryGetValue(key, out string? outcome) || outcome == NativeHandbackResolution.Unresolved;
        var left = handback.Standing;
        var given = new NativeHandbackStanding(Open(NativeHandbackResolution.OneShotKey) ? left.OneShot : null, Open(NativeHandbackResolution.DriverModeKey) ? left.DriverMode : null,
            Open(NativeHandbackResolution.OwnedHyperBoostKey) ? left.OwnedHyperBoost : null);
        if (finish.Length != 0) { FinishStanding(ended.Epochs, epoch, finish); }
        return given;
    }
    // What the managed Service writes once it took each of these items over.
    internal static void FinishStanding(WindowsNativeEpochFiles epochs, string epoch, params string[] keys)
    {
        var (handback, _, commitment) = WindowsNativeHandback.Parse(File.ReadAllBytes(WindowsNativeHandbackStorage.RecordPath(epochs, epoch)));
        var outcomes = NativeHandbackResolution.Read(epochs, handback, commitment);
        foreach (string key in keys) { outcomes[key] = key == NativeHandbackResolution.OneShotKey ? NativeHandbackResolution.Imported : "reported"; }
        epochs.Publish(WindowsNativeHandbackStorage.ResolutionPath(epochs, epoch), NativeHandbackResolution.Encode(handback, commitment, outcomes), replace: true);
    }

    private static readonly NativeHandbackOneShot AllThree = new(OneShotIdentity, false, 1, true);
    private static readonly string[] BothKeys = [NativeHandbackResolution.OneShotKey, NativeHandbackResolution.DriverModeKey];

    // A ends with both records and managed finished `finished` of them.
    private static async Task<Ended> AfterManaged(params string[] finished)
    {
        var ended = await Generation(CleanStop);
        _ = Place(ended, "both");
        await Retire(ended);
        Assert.Equal(new NativeHandbackStanding(AllThree, NativeDriverModeState.Owned, null), Managed(ended, finished));
        return ended;
    }

    // One request of B beside the ones that A left.
    private static void Request(Ended ended, string process = NextProcess) => ended.Epochs.Publish(Path.Combine(ended.Owner, WindowsNativeOneShotHistory.Record.Name),
        Owned(BlockingOneShot.Replace(OneShotEntry(0, "false", "null", true), OneShotEntry(0, "false", "null", true).Replace("OWNER", NonceOf(process), StringComparison.Ordinal), StringComparison.Ordinal), NonceOf(LastRun(ended))), replace: true);

    // B ends at each step of its run. It hands back what its own run left, also a
    // request that A made in the same words, and nothing that managed already took.
    [Theory]
    [InlineData("Reserved", false)]
    [InlineData("Active", false)]
    [InlineData("Retiring", false)]
    [InlineData("Retired", false)]
    [InlineData("Active", true)]
    [InlineData("Retiring", true)]
    [InlineData("Retired", true)]
    public async Task WhatManagedTookOverIsNotHandedBackByALaterVersion(string terminal, bool requested)
    {
        using var ended = await AfterManaged(BothKeys);
        Assert.True(Managed(ended).IsEmpty);
        var next = await Begin(ended);
        Run(ended, next, NextProcess, terminal);
        if (requested) { Request(ended); }

        await Retire(ended);

        Assert.Equal(requested ? new(AllThree with { FunctionKeyPrimary = null, GamingMode = null }, null, null) : NativeHandbackStanding.None, Managed(ended, requested ? [NativeHandbackResolution.OneShotKey] : []));
        Assert.True(Managed(ended).IsEmpty);
    }

    // B's own Driver mode is B's, whatever became of A's.
    [Fact]
    public async Task ALaterVersionHandsBackItsOwnDriverMode()
    {
        using var ended = await AfterManaged(BothKeys);
        Run(ended, await Begin(ended), NextProcess);
        ended.Epochs.Publish(Path.Combine(ended.Owner, WindowsNativeDriverModeHistory.Record.Name), DriverMode("Owned", "Owned", NonceOf(NextProcess), sequence: 7), replace: true);
        await Retire(ended);
        Assert.Equal(new(null, NativeDriverModeState.Owned, null), Managed(ended));
    }

    // Managed never got to it, or only to a part: the later version hands it back.
    [Theory]
    [InlineData]
    [InlineData(NativeHandbackResolution.DriverModeKey)]
    [InlineData(NativeHandbackResolution.OneShotKey)]
    public async Task WhatManagedDidNotFinishIsHandedBackByALaterVersion(params string[] finished)
    {
        using var ended = await Generation(CleanStop);
        _ = Place(ended, "both");
        // The Service read its requests back before it ended, so nothing is in doubt.
        ended.Epochs.Publish(Path.Combine(ended.Owner, WindowsNativeOneShotHistory.Record.Name), Owned(BlockingOneShot.Replace("\"ReconciliationRequired\":true", "\"ReconciliationRequired\":false", StringComparison.Ordinal), NonceOf(LastRun(ended))), replace: true);
        await Retire(ended);
        _ = Managed(ended, finished);
        Run(ended, await Begin(ended), NextProcess);
        await Retire(ended);
        Assert.Equal(new NativeHandbackStanding(finished.Contains(NativeHandbackResolution.OneShotKey) ? null : AllThree,
            finished.Contains(NativeHandbackResolution.DriverModeKey) ? null : NativeDriverModeState.Owned, null), Managed(ended));
    }

    // A third version sees through the second one: what managed took from A stays
    // taken, and what it took from B as well.
    [Fact]
    public async Task EveryLaterVersionKnowsWhatWasTakenOver()
    {
        using var ended = await AfterManaged(BothKeys);
        Run(ended, await Begin(ended), NextProcess);
        Request(ended);
        await Retire(ended);
        Assert.NotNull(Managed(ended, NativeHandbackResolution.OneShotKey).OneShot);
        Run(ended, await Begin(ended, request: 'd', process: "31:103"), "31:103");
        await Retire(ended);
        Assert.True(Managed(ended).IsEmpty);
    }

    // Setup stops after each file that it publishes, in the end of A, the start of B
    // and the end of B. Managed starts after each stop. It is fenced or gets what is
    // open, and what it finished never comes back.
    [Theory]
    [InlineData("the end of A")]
    [InlineData("the start of B")]
    [InlineData("the end of B")]
    public async Task AStopAtEachStepNeverHandsBackTwice(string stopped)
    {
        var a = new NativeHandbackStanding(AllThree, NativeDriverModeState.Owned, null);
        var b = new NativeHandbackStanding(AllThree with { FunctionKeyPrimary = null, GamingMode = null }, null, null);
        int stops = 0;
        for (bool finished = false; !finished; stops++)
        {
            Assert.True(stops < 40);
            using var ended = await Generation(CleanStop);
            _ = Place(ended, "both");
            int left = stops;
            var view = ended.Epochs.RetainFixtureView();
            view.PublishedForTests = _ => { if (left-- == 0) { throw new IOException("interrupted"); } };
            WindowsNativeEpochFiles View(string step) => step == stopped ? view : ended.Epochs.RetainFixtureView();
            void AfterAStop(Exception? stop, NativeHandbackStanding open)
            {
                finished = stop is null;
                if (stop is not null) { Assert.Equal("interrupted", stop.GetBaseException().Message); }
                NativeHandbackStanding given;
                try { given = Managed(ended); }
                catch (IOException) { return; }
                Assert.Equal(open, given);
            }

            var stop = await Record.ExceptionAsync(() => Retire(ended, View("the end of A")));
            if (stopped == "the end of A") { AfterAStop(stop, a); if (stop is not null) { await Retire(ended); } }
            // Managed took the import over and stopped before it could say so.
            Assert.Equal(a, Managed(ended));
            Assert.Equal(a, Managed(ended, BothKeys));
            Assert.True(Managed(ended).IsEmpty);

            stop = await Record.ExceptionAsync(() => Begin(ended, View("the start of B")));
            if (stopped == "the start of B")
            {
                AfterAStop(stop, NativeHandbackStanding.None);
                using var owner = NativeOwnerCustody.AcquireRetiredOwner(ended.Epochs);
                Assert.Equal((ended.Record.Epoch, a), (owner.Handback!.Epoch, owner.Handback.Standing));
                continue;
            }
            Assert.Null(stop);
            Run(ended, NativeEpochRecord.Parse(ended.Epochs.ReadCurrent()!), NextProcess);
            Request(ended);
            stop = await Record.ExceptionAsync(() => Retire(ended, View("the end of B")));
            if (stopped == "the end of B") { AfterAStop(stop, b); if (stop is not null) { await Retire(ended); } }
            Assert.Equal(b, Managed(ended));
            Assert.Equal(b, Managed(ended, NativeHandbackResolution.OneShotKey));
            Assert.True(Managed(ended).IsEmpty);
        }
        Assert.True(stops > 3);
    }

    // What says that managed took something over is as strict as the records.
    [Theory]
    [InlineData("a torn resolution")]
    [InlineData("the resolution of another record")]
    [InlineData("a torn handback")]
    [InlineData("the handback of another generation")]
    public async Task AnUnreadableTakeoverRefusesTheLaterEnd(string kind)
    {
        using var ended = await AfterManaged(BothKeys);
        Run(ended, await Begin(ended), NextProcess);
        string record = WindowsNativeHandbackStorage.RecordPath(ended.Epochs, ended.Record.Epoch), resolution = WindowsNativeHandbackStorage.ResolutionPath(ended.Epochs, ended.Record.Epoch);
        var handback = WindowsNativeHandback.Parse(File.ReadAllBytes(record)).Handback;
        switch (kind)
        {
            case "a torn resolution": File.WriteAllBytes(resolution, File.ReadAllBytes(resolution)[..^3]); break;
            case "the resolution of another record": File.WriteAllBytes(record, (handback with { Standing = handback.Standing with { DriverMode = null } }).Serialize([])); break;
            case "a torn handback": File.WriteAllBytes(record, File.ReadAllBytes(record)[..^3]); break;
            default: File.WriteAllBytes(record, (handback with { Epoch = NativeEpochRecord.Parse(ended.Epochs.ReadCurrent()!).Epoch }).Serialize([])); break;
        }
        string[] store = Snapshot(ended.Epochs.Root), owner = Snapshot(ended.Owner), generation = Snapshot(ended.Generation);
        Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, (await Assert.ThrowsAsync<NativeRecoveryException>(() => Retire(ended))).Reason);
        Assert.Equal(store, Snapshot(ended.Epochs.Root));
        Assert.Equal(owner, Snapshot(ended.Owner));
        Assert.Equal(generation, Snapshot(ended.Generation));
    }

    // HyperBoost that A left on names A in the journal, which B extends.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task OwnedHyperBoostFollowsTheSameRule(bool reported)
    {
        using var ended = await AfterManaged(reported ? [.. BothKeys, NativeHandbackResolution.OwnedHyperBoostKey] : BothKeys);
        Run(ended, await Begin(ended), NextProcess);
        string journal = Path.Combine(ended.Owner, "thermal-mutation.journal");
        File.AppendAllText(journal, Encoding.UTF8.GetString(Performance(NonceOf(LastRun(ended)), 5, "aaaaaaaa-bbbb-cccc-eeee-000000000009")).Replace("\"destination\":1,", "\"destination\":100,", StringComparison.Ordinal));
        using (var owner = NativeOwnerCustody.AcquireRetiredOwner(ended.Epochs)) { Assert.Equal(reported, owner.Handback?.Standing.OwnedHyperBoost is null); }
        // The journal is one that only a build with HyperBoost reads.
        using (var owner = NativeOwnerCustody.AcquireRetiredOwner(ended.Epochs))
        {
            var service = ReadsBothRecords(ended.Packages.Native).Service;
            Assert.Contains("left a HyperBoost record, which this native version cannot open", Assert.Throws<NativeRecoveryException>(() => NativeOwnerCustody.RequireInheritable(ended.Epochs, owner, service)).Message, StringComparison.Ordinal);
            NativeOwnerCustody.RequireInheritable(ended.Epochs, owner, service with { Capabilities = service.Capabilities + ",service-hyperboost-v1" });
        }
    }

    // A journal that a compaction changed is one that only a build with the v2 reader opens.
    [Fact]
    public async Task AJournalInTheSecondFormatNeedsABuildThatNamesIt()
    {
        using var ended = await AfterManaged(BothKeys);
        Run(ended, await Begin(ended), NextProcess);
        string journal = Path.Combine(ended.Owner, "thermal-mutation.journal");
        var service = ReadsBothRecords(ended.Packages.Native).Service;
        using (var owner = NativeOwnerCustody.AcquireRetiredOwner(ended.Epochs)) { NativeOwnerCustody.RequireInheritable(ended.Epochs, owner, service); }
        File.WriteAllBytes(journal, [.. NativeCanonical.Lines("OpenBlade.ThermalActive.v2", "0", new string('0', 64), "1", new string('a', 64), WindowsNativeThermalHistory.Contract), 10, .. File.ReadAllBytes(journal)]);
        using (var owner = NativeOwnerCustody.AcquireRetiredOwner(ended.Epochs))
        {
            var refused = Assert.Throws<NativeRecoveryException>(() => NativeOwnerCustody.RequireInheritable(ended.Epochs, owner, service));
            Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, refused.Reason);
            Assert.Contains("left a thermal record in a newer format, which this native version cannot open", refused.Message, StringComparison.Ordinal);
            NativeOwnerCustody.RequireInheritable(ended.Epochs, owner, service with { Features = service.Features + "," + WindowsNativeThermalHistory.SecondFormat });
        }
    }

    // The build must name both: that it writes the record, and its format.
    [Theory]
    [InlineData("one-shot", "", "one-time laptop-control record")]
    [InlineData("one-shot", OneShotBuild, "one-time laptop-control record")]
    [InlineData("one-shot", OneShotFormat, "one-time laptop-control record")]
    [InlineData("one-shot", "laptop-control-record-v3", "one-time laptop-control record")]
    [InlineData("one-shot", DriverModeBuild + "," + DriverModeFormat, "one-time laptop-control record")]
    [InlineData("Driver mode owned", DriverModeBuild, "keyboard Driver-mode record")]
    [InlineData("Driver mode owned", DriverModeFormat, "keyboard Driver-mode record")]
    [InlineData("Driver mode owned", OneShotBuild + "," + OneShotFormat, "keyboard Driver-mode record")]
    public async Task ABuildThatDoesNotNameTheRecordIsRefused(string family, string names, string subject)
    {
        using var ended = await Generation(CleanStop);
        _ = Place(ended, family);
        await Retire(ended);
        _ = Managed(ended, BothKeys);
        string build = string.Join(',', names.Split(',').Where(name => name.StartsWith("service-", StringComparison.Ordinal))), format = string.Join(',', names.Split(',').Except(build.Split(',')));
        if (names == "laptop-control-record-v3") { build = OneShotBuild; }
        await AssertNextGenerationIsRefused(ended, subject, With(ended.Packages.Native, "," + build, "," + format));
        // The same store takes a build that names them.
        using var open = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, ended.Epochs.RetainFixtureView(), default, incoming: ReadsBothRecords(ended.Packages.Native), storage: ended.Storage);
        Assert.NotNull(open);
    }

    private const string Observes = "private-service-custody-v1,service-mailbox-observation-v1", NoMailbox = "private-service-custody-v1";

    // An observation build opens an empty owner history only (owner_history.rs). A run
    // that changed nothing leaves owner records and no journal.
    [Theory]
    [InlineData("a journal", true)]
    [InlineData("owner records alone", true)]
    [InlineData("a sealed run", true)]
    [InlineData("stages alone", false)]
    [InlineData("nothing", false)]
    public async Task ABuildThatOnlyObservesNeedsAnEmptyHistory(string left, bool refused)
    {
        using var ended = await Generation(CleanStop);
        await Retire(ended);
        _ = Managed(ended);
        var service = ended.Packages.Native.Service with { Capabilities = Observes };
        if (left == "a journal") { await AssertNextGenerationIsRefused(ended, "control record", new Staged(ended.Packages.Native, service)); return; }
        foreach (string path in Directory.GetFileSystemEntries(ended.Owner))
        {
            string name = Path.GetFileName(path);
            if (name == "writer.lock" || left == "owner records alone" && name.StartsWith("owner-", StringComparison.Ordinal)) { continue; }
            if (File.Exists(path)) { File.Delete(path); } else { Directory.Delete(path, recursive: true); }
        }
        if (left == "stages alone") { foreach (string stage in new[] { NativeOwnerCustody.RecordStageName, NativeSealedOwnerRuns.StageName }) { File.WriteAllBytes(Path.Combine(ended.Owner, stage), [1]); } }
        if (left == "a sealed run") { File.WriteAllBytes(Path.Combine(ended.Owner, NativeSealedOwnerRuns.Name(1)), [1]); }
        var refusal = Record.Exception(() => NativeOwnerCustody.RequireOpenableForIncoming(ended.Epochs, service));
        Assert.Equal(refused ? "An earlier native version of OpenBlade left a control record" : null, refusal?.Message.Split(", which", StringSplitOptions.None)[0]);
    }

    // A build without a mailbox role never opens the owner directory. It repairs a
    // version that ended in the middle of a change, and managed still gets the change
    // once, from the version that left it.
    [Theory]
    [InlineData("one-shot")]
    [InlineData("Driver mode owned")]
    [InlineData("Driver mode clear")]
    [InlineData("Driver mode acquire intent")]
    [InlineData("both")]
    public async Task ABuildWithoutAMailboxRoleRepairsOverEachRecord(string family)
    {
        using var ended = await Generation(CrashInAWrite);
        if (family == "Driver mode clear") { ended.Epochs.Publish(Path.Combine(ended.Owner, WindowsNativeDriverModeHistory.Record.Name), DriverMode("Clear", "Clear", NonceOf(LastRun(ended)))); }
        else { _ = Place(ended, family); }
        using var source = WindowsNativeEpochFiles.CreatePrivateFixture();
        using var repair = await WindowsNativeEpochTests.Package(source, nonce: 'c', schema: 2);
        Assert.False(repair.Service.RequiresMailboxHandoff);
        WindowsNativeEpochFiles files = ended.Epochs.RetainFixtureView();
        using (var selection = (await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, files, default, incoming: repair, storage: ended.Storage))!)
        { selection.RetireRecoverableSelection(handback: new WindowsNativeHandbackWriter(null)); }
        var standing = Managed(ended);
        Assert.Equal(family == "Driver mode clear", standing.IsEmpty);
        // The same over the closed version, which is where a second try starts.
        using (var selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, ended.Epochs.RetainFixtureView(), default, incoming: repair, storage: ended.Storage)) { Assert.NotNull(selection); }
        using (var next = WindowsNativeEpochTransaction.Begin(ended.Epochs.RetainFixtureView(), repair, Guid.ParseExact(new string('c', 32), "N"), storage: ended.Storage))
        {
            next.MarkStartupSubmitted();
            NativeRecoveryTests.AddAttempt(ended.Epochs, next.Record, 30, 102, false);
            next.CommitAfterBoundReadiness(new string('e', 64));
        }
        await Retire(ended);
        Assert.Equal(standing, Managed(ended, [.. NativeHandbackResolution.StandingKeys.Where(key => key != NativeHandbackResolution.OwnedHyperBoostKey)]));
        Assert.True(Managed(ended).IsEmpty);
    }

    // Each of the two markers reads its own HyperBoost rows and not the other's. A build
    // without a mailbox role reads none and is not asked.
    [Theory]
    [InlineData(true, "service-thermal-hyperboost-exit-v1", "service-hyperboost-v1")]
    [InlineData(false, "service-hyperboost-v1", "service-thermal-hyperboost-exit-v1")]
    public async Task HyperBoostRowsNeedTheBuildThatWritesThem(bool exit, string marker, string other)
    {
        using var ended = await Generation(CleanStop);
        await Retire(ended);
        _ = Managed(ended);
        var service = ended.Packages.Native.Service;
        string nonce = NonceOf(LastRun(ended));
        int[] chain = exit ? [0, 80, 81, 82, 83, 1, 2, 3, 4, 5] : [0, 1, 2, 3, 4, 5];
        using (var before = NativeOwnerCustody.AcquireRetiredOwner(ended.Epochs)) { NativeOwnerCustody.RequireInheritable(ended.Epochs, before, service); }
        File.AppendAllText(Path.Combine(ended.Owner, "thermal-mutation.journal"), Encoding.UTF8.GetString([.. chain.SelectMany(progress => PerformanceRow(nonce, exit ? 3 : 100, progress, "aaaaaaaa-bbbb-cccc-eeee-000000000009"))]));
        using var owner = NativeOwnerCustody.AcquireRetiredOwner(ended.Epochs);
        void Ask(NativeArtifact incoming) => NativeOwnerCustody.RequireInheritable(ended.Epochs, owner, incoming);
        foreach (string markers in new[] { "", "," + other })
        {
            Assert.Contains("left a HyperBoost record, which this native version cannot open",
                Assert.Throws<NativeRecoveryException>(() => Ask(service with { Capabilities = service.Capabilities + markers })).Message, StringComparison.Ordinal);
        }
        Ask(service with { Capabilities = service.Capabilities + "," + marker });
        Ask(service with { Capabilities = NoMailbox });
    }

    // The installed Service may still be writing when Setup opens the store, so names
    // alone are asked there. Once it stopped, everything is, before the first record
    // of its retirement. A refusal leaves the generation able to start.
    [Theory]
    [InlineData("one-shot", null)]
    [InlineData("one-shot torn", "unknown, corrupt or names no Active owner")]
    [InlineData("one-shot unread", "has not confirmed an earlier one-time laptop-control change")]
    [InlineData("Driver mode owned", null)]
    [InlineData("Driver mode acquire intent", "has not confirmed an earlier keyboard Driver-mode change")]
    [InlineData("Driver mode release intent", "has not confirmed an earlier keyboard Driver-mode change")]
    public async Task ARecordInDoubtIsRefusedOnceTheServiceStopped(string family, string? refusal)
    {
        using var ended = await Generation(CleanStop);
        if (family.StartsWith("one-shot", StringComparison.Ordinal)) { PlaceOneShot(ended.Epochs, family switch { "one-shot" => "settled", "one-shot torn" => "torn", _ => "unread" }, NonceOf(LastRun(ended))); }
        else { _ = Place(ended, family); }
        string[] owner = Snapshot(ended.Owner), attempts = Snapshot(ended.Attempts), generation = Snapshot(ended.Generation);
        using (var selection = (await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, ended.Epochs.RetainFixtureView(), default, incoming: ReadsBothRecords(ended.Packages.Native), storage: ended.Storage))!)
        {
            var refused = Record.Exception(() => selection.RetireRecoverableSelection(17, 1, new WindowsNativeHandbackWriter(null)));
            if (refusal is null) { Assert.Null(refused); Assert.Equal(NativeEpochPhase.Retired, selection.Record.Phase); return; }
            Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, Assert.IsType<NativeRecoveryException>(refused).Reason);
            Assert.Contains(refusal, refused.Message, StringComparison.Ordinal);
            Assert.False(selection.RetirementMayHaveBegun);
            Assert.False(selection.CanNoLongerStart);
        }
        Assert.Equal(owner, Snapshot(ended.Owner));
        Assert.Equal(attempts, Snapshot(ended.Attempts));
        Assert.Equal(generation, Snapshot(ended.Generation));
        // An uninstall and the managed version do not ask.
        if (family != "one-shot torn") { await Retire(ended); }
    }

    // Over a generation that is closed already, Setup is refused as it opens the
    // store and Begin before it reserves anything, until managed took the change over.
    [Theory]
    [InlineData("one-shot", NativeHandbackResolution.OneShotKey)]
    [InlineData("Driver mode acquire intent", NativeHandbackResolution.DriverModeKey)]
    [InlineData("Driver mode release intent", NativeHandbackResolution.DriverModeKey)]
    public async Task AnUnconfirmedChangeIsInDoubtUntilManagedTookItOver(string family, string key)
    {
        using var ended = await Generation(CleanStop);
        _ = Place(ended, family);
        await Retire(ended);
        _ = Managed(ended, BothKeys.Single(other => other != key));
        await AssertNextGenerationIsRefused(ended, null, ReadsBothRecords(ended.Packages.Native), " change, so this version was not installed.");
        _ = Managed(ended, key);
        using (var open = await WindowsNativeInstalledSelection.OpenForSetupAsync(LocalDevNativePackageTrust.Default, ended.Epochs.RetainFixtureView(), default, incoming: ReadsBothRecords(ended.Packages.Native), storage: ended.Storage))
        { Assert.NotNull(open); }
        Assert.Equal(2, (await Begin(ended, request: 'd', process: "31:103")).Ordinal);
    }

    // The names that Setup looks for are the ones that Cargo puts into a build with
    // the feature, and packaging still refuses each such build by name.
    [Theory]
    [InlineData(DriverModeBuild, DriverModeFormat)]
    [InlineData(OneShotBuild, OneShotFormat)]
    public void TheFeatureThatWritesARecordNamesItsFormat(string feature, string format)
    {
        var record = new[] { WindowsNativeDriverModeHistory.Record, WindowsNativeOneShotHistory.Record }.Single(record => record.Feature == feature);
        Assert.Equal(format, record.Format);
        // A changed format takes a new version, and the name ends in it. The Rust writers
        // have the same check beside their own version.
        string version = feature == OneShotBuild ? "v" + WindowsNativeOneShotHistory.Version.ToString(CultureInfo.InvariantCulture) : NativeDriverModeRecord.Header.Split('.')[^1];
        Assert.Equal(version, format.Split('-')[^1]);
        string[] cargo = File.ReadAllLines(Path.Combine(AppContext.BaseDirectory, "openblade-windows-host.Cargo.toml"));
        Assert.Contains($"\"{format}\"", Assert.Single(cargo, line => line.StartsWith(feature + " = [", StringComparison.Ordinal)), StringComparison.Ordinal);
        Assert.Contains(format + " = []", cargo);
        Assert.Single(cargo, line => !line.StartsWith('#') && line.Contains($"\"{format}\"", StringComparison.Ordinal));
    }
}
