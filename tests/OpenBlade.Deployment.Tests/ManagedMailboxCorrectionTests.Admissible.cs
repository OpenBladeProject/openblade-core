using System.Security.AccessControl;
using System.Security.Principal;
using OpenBlade.Deployment;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

// Setup asks before it changes anything whether its managed Service will start
// beside the native records that are here. These compare that answer with the
// Service's own start on the same bytes, and prove that asking changes none.
public sealed partial class ManagedMailboxCorrectionTests
{
    [Theory]
    [InlineData("nothing recorded", true)]
    [InlineData("no writer locks", true)]
    [InlineData("interrupted creation", true)]
    [InlineData("interrupted creation with an entry", false)]
    [InlineData("interrupted creation with an owner record", false)]
    [InlineData("another root marker", false)]
    [InlineData("unknown reservation", false)]
    [InlineData("no handoff exclusion", false)]
    public void SetupKnowsWhetherAStoreWithoutAVersionAdmitsTheService(string stores, bool admitted)
    {
        bool interrupted = stores.StartsWith("interrupted", StringComparison.Ordinal);
        using var files = Handoff(); using var epochs = interrupted ? InterruptedCreation() : Bootstrap();
        string Native(string name) => Path.Combine(epochs.Root, name);
        switch (stores)
        {
            case "no writer locks": File.Delete(Native("writer.lock")); File.Delete(Path.Combine(files.Root, "writer.lock")); break;
            case "interrupted creation with an entry": File.WriteAllBytes(Native("old.reserved"), []); break;
            case "interrupted creation with an owner record": File.WriteAllBytes(Native("owner/owner-00000000000000000001.bin"), [1]); break;
            case "another root marker": File.WriteAllBytes(Native("root.bin"), "changed"u8.ToArray()); break;
            case "unknown reservation": File.WriteAllBytes(Native(new string('e', 32) + ".reserved"), []); break;
            case "no handoff exclusion": File.Delete(Path.Combine(files.Root, "exclusion.lock")); break;
        }
        SameVerdict(epochs, Storage(files), RefusingNativePackageAuthenticator.Instance, admitted, files);
        // Even where the Service had to create a lock, Setup accepts the result.
        if (admitted) { SameVerdict(epochs, Storage(files), RefusingNativePackageAuthenticator.Instance, admitted, files); }
    }

    private static WindowsNativeEpochFiles InterruptedCreation()
    {
        var files = WindowsNativeEpochFiles.CreatePrivateFixture();
        files.Publish(Path.Combine(files.Root, "root.bin"), NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent"));
        files.CrashBoundaryForTests = NativeFileBoundary.OwnerDirectoryCreated;
        Assert.Throws<IOException>(files.EnsureOwnerStore);
        files.CrashBoundaryForTests = null;
        return files;
    }

    // A handoff from the managed version to a first native one that stopped at
    // each of its records. The Service finishes every one of them at its start.
    [Theory]
    [InlineData("only the selection", true)]
    [InlineData("before the native version began", true)]
    [InlineData("preparation", true)]
    [InlineData("epoch-intent", true)]
    [InlineData("mapping", true)]
    [InlineData("history", true)]
    [InlineData("native-proof", true)]
    [InlineData("terminal-intent", true)]
    [InlineData("terminal", true)]
    [InlineData("no original exit", false)]
    [InlineData("another mapping", false)]
    [InlineData("another terminal-intent", false)]
    [InlineData("another terminal", false)]
    [InlineData("another run history", false)]
    [InlineData("the native mapping differs", false)]
    [InlineData("the native origin differs", false)]
    [InlineData("without the key", false)]
    public async Task SetupKnowsWhetherAnInterruptedHandoffAdmitsTheService(string stopped, bool admitted)
    {
        using var files = Handoff(); using var epochs = Bootstrap(); using var packages = await Packages();
        INativePackageAuthenticator trust = stopped == "without the key" ? RefusingNativePackageAuthenticator.Instance : LocalDevNativePackageTrust.Default;
        string At(string record) => ManagedMailboxRecovery.PathFor(files, ManagedMailboxRecovery.Selected(files)!, record);
        using (var transfer = SignedTransfer(files, packages, Run(), '6'))
        {
            if (stopped == "only the selection")
            {
                foreach (string path in new[] { At("selection"), At("request"), At("run"), Path.Combine(files.Root, "transfer-current.bin") }) { Assert.True(File.Exists(path)); File.Delete(path); }
            }
            else if (stopped != "before the native version began")
            {
                string last = At(stopped == "epoch-intent" ? "epoch-intent" : "mapping");
                var store = epochs.RetainFixtureView();
                void Stop(string path) { if (stopped == "preparation" ? Path.GetFileName(path) == "preparation.bin" : path == last) { throw new IOException("stopped"); } }
                store.PublishedForTests = Stop;
                transfer.FilesForTests.PublishedForTests = Stop;
                Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(store, packages.Native, Guid.ParseExact(new string('6', 32), "N"),
                    managedTransfer: transfer, storage: Storage(files)));
            }
        }
        string? resolved = stopped is "history" or "native-proof" or "terminal-intent" or "terminal" ? At(stopped)
            : stopped.StartsWith("another terminal", StringComparison.Ordinal) ? At("native-proof") : null;
        if (resolved is not null)
        {
            files.PublishedForTests = path => { if (path == resolved) { throw new IOException("stopped"); } };
            using (var native = ManagedMailboxNativeCustody.AcquireForTests(trust, epochs.RetainFixtureView()))
            { Assert.Throws<IOException>(() => ManagedMailboxRecovery.Resolve(files, native)); }
            files.PublishedForTests = null;
        }
        switch (stopped)
        {
            case "no original exit": File.Delete(At("original-exit")); break;
            case "another mapping": File.WriteAllBytes(At("mapping"), "another"u8.ToArray()); break;
            case "another terminal-intent" or "another terminal":
                files.PublishCustody(At(stopped["another ".Length..]), "another"u8.ToArray()); break;
            case "another run history": File.WriteAllBytes(ManagedMailboxHistory.RunPath(files, Run().Run), "another"u8.ToArray()); break;
            case "the native mapping differs":
                File.WriteAllBytes(Assert.Single(Directory.EnumerateFiles(epochs.Root, "managed-handoff.bin", SearchOption.AllDirectories)), "another"u8.ToArray()); break;
            case "the native origin differs":
                // The same version in another phase, which the native copy of the mapping does not name.
                var origin = NativeEpochRecord.Parse(File.ReadAllBytes(Assert.Single(Directory.EnumerateFiles(epochs.Root, "origin.bin", SearchOption.AllDirectories))));
                File.WriteAllBytes(At("epoch-intent"), NativeCanonical.Lines("OpenBlade.ManagedMailboxEpochIntent.v2",
                    NativeCanonical.Digest(ManagedMailboxRecovery.Selected(files)!.Encode()), Convert.ToBase64String((origin with { Phase = NativeEpochPhase.Unresolved }).Encode())));
                break;
        }
        SameVerdict(epochs, Storage(files), trust, admitted, files);
        // Once the Service has finished the handoff, Setup accepts its result.
        if (admitted) { SameVerdict(epochs, Storage(files), trust, admitted, files); }
    }

    // A handoff that an older managed version recorded in its own folder.
    [Theory]
    [InlineData("nothing", true)]
    [InlineData("complete", true)]
    [InlineData("an unreviewed build", false)]
    [InlineData("without its lock", false)]
    [InlineData("another terminal", false)]
    public async Task SetupKnowsWhetherAnOlderHandoffAdmitsTheService(string recorded, bool admitted)
    {
        using var files = Handoff(); using var legacy = Handoff(); using var epochs = Bootstrap();
        if (recorded != "nothing")
        {
            await LegacyHandoffAsync(files, legacy, epochs, recorded == "an unreviewed build" ? new string('a', 40) : ManagedMailboxLegacyRecovery.ExitBeforeBindingSource);
        }
        if (recorded == "without its lock") { File.Delete(Path.Combine(legacy.Root, "exclusion.lock")); }
        if (recorded == "another terminal") { legacy.PublishCustody(Path.Combine(legacy.Root, "legacy-terminal-v2.bin"), "another"u8.ToArray()); }
        using var current = Handoff();
        SameVerdict(epochs, Storage(current, legacy), LocalDevNativePackageTrust.Default, admitted, current, legacy);
        if (admitted) { SameVerdict(epochs, Storage(current, legacy), LocalDevNativePackageTrust.Default, admitted, current, legacy); }
    }

    // The version that Setup replaces still runs and holds its own exclusion
    // locks. That is no reason to wait: Setup stops it later.
    [Fact]
    public void SetupDoesNotWaitForTheManagedVersionThatItReplaces()
    {
        using var files = Handoff(); using var legacy = Handoff(); using var epochs = Bootstrap();
        using var running = files.AcquireServiceCustody(Path.Combine(files.Root, "exclusion.lock"));
        using var older = legacy.AcquireServiceCustody(Path.Combine(legacy.Root, "exclusion.lock"));
        Ask(epochs, Storage(files, legacy), RefusingNativePackageAuthenticator.Instance);
    }

    // The same while that version really runs: its whole admission is held.
    [Fact]
    public void SetupDoesNotWaitForARunningService()
    {
        using var data = new PrivateMachineData();
        data.CreateFolder(PrivateMachineData.LegacyHandoff);
        using (var legacy = WindowsNativeEpochFiles.OpenProtected(PrivateMachineData.LegacyHandoff))
        { legacy.PublishCustody(Path.Combine(legacy.Root, "exclusion.lock"), [1]); }
        var trust = RefusingNativePackageAuthenticator.Instance;
        using var running = PrivateMachineData.StartService(trust);
        AskProduct(trust);
        foreach (string folder in (string[])[PrivateMachineData.Handoff, PrivateMachineData.LegacyHandoff])
        { Assert.ThrowsAny<IOException>(() => File.OpenRead(Path.Combine(folder, "exclusion.lock")).Dispose()); }
    }

    // A stopping Service or another Setup holds a writer for a moment. Setup
    // waits for the locks that its Service would wait for, and for no other.
    [Theory]
    [InlineData("native", true)]
    [InlineData("anchor", true)]
    [InlineData("handoff", true)]
    [InlineData("legacy", false)]
    public async Task AStoreThatAnotherProcessIsUsingIsNotAnUnreadableOne(string name, bool waits)
    {
        using var data = new PrivateMachineData();
        PrivateMachineData.CreateHandoff();
        var trust = LocalDevNativePackageTrust.Default;
        if (name == "legacy") { await LegacyHandoffAsync(data); }
        using (var folder = WindowsNativeEpochFiles.OpenProtected(Folder(name)))
        using (folder.AcquireWriter())
        {
            var asked = Record.Exception(() => AskProduct(trust));
            var started = Record.Exception(() => PrivateMachineData.StartService(trust).Dispose());
            foreach (var held in (Exception?[])[asked, started])
            {
                if (waits) { Assert.Equal(NativeCustodyAdmission.Failure.Contention, NativeCustodyAdmission.Classify(held!, trust)); }
                else { Assert.Null(held); }
            }
        }
        AskProduct(trust);
    }

    // A lock that is there but that OpenBlade cannot take. The Service gives up
    // the handoff folder when it cannot take a writer lock, also with a record
    // in it that would stop it, and it never takes the older folder's writer
    // lock. An exclusion lock stops it. Setup must say the same of each.
    [Theory]
    [InlineData("anchor", "writer.lock", "folder", true)]
    [InlineData("anchor", "writer.lock", "more access", true)]
    [InlineData("anchor", "writer.lock", "nothing", false)]
    [InlineData("handoff", "writer.lock", "folder", true)]
    [InlineData("handoff", "writer.lock", "more access", true)]
    [InlineData("handoff", "writer.lock", "nothing", false)]
    [InlineData("handoff", "exclusion.lock", "folder", false)]
    [InlineData("handoff", "exclusion.lock", "more access", false)]
    [InlineData("handoff", "exclusion.lock", "missing", false)]
    [InlineData("handoff", "exclusion.lock", "nothing", true)]
    [InlineData("legacy", "writer.lock", "folder", true)]
    [InlineData("legacy", "writer.lock", "more access", true)]
    [InlineData("legacy", "exclusion.lock", "folder", false)]
    [InlineData("legacy", "exclusion.lock", "more access", false)]
    [InlineData("legacy", "exclusion.lock", "missing", false)]
    [InlineData("legacy", "exclusion.lock", "nothing", true)]
    [InlineData("native", "writer.lock", "folder", false)]
    [InlineData("native", "writer.lock", "more access", false)]
    public async Task SetupKnowsWhetherADamagedLockAdmitsTheService(string name, string file, string damage, bool admitted)
    {
        using var data = new PrivateMachineData();
        PrivateMachineData.CreateHandoff();
        if (name == "legacy") { await LegacyHandoffAsync(data); }
        if (name is "anchor" or "handoff" && file == "writer.lock") { File.WriteAllBytes(Path.Combine(PrivateMachineData.Handoff, "transfer-current.bin"), [1]); }
        string path = Path.Combine(Folder(name), file);
        switch (damage)
        {
            case "missing": File.Delete(path); break;
            case "folder": File.Delete(path); Directory.CreateDirectory(path); break;
            case "more access":
                if (!File.Exists(path)) { File.WriteAllBytes(path, []); }
                var entry = new FileInfo(path);
                var security = entry.GetAccessControl();
                security.AddAccessRule(new FileSystemAccessRule(new SecurityIdentifier(WellKnownSidType.BuiltinUsersSid, null), FileSystemRights.Read, AccessControlType.Allow));
                entry.SetAccessControl(security);
                break;
        }
        // For the native store, the Service fails to create the lock whose name
        // is taken, and Setup to open it. Both are a fence.
        SameProductVerdict(data, LocalDevNativePackageTrust.Default, admitted, sameReason: (name, damage) != ("native", "folder"));
    }

    // The Service looks for a store in the older location before anything else.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public void SetupKnowsThatAnOlderStoreLocationStopsTheService(bool present)
    {
        using var data = new PrivateMachineData();
        if (present) { data.CreateFolder(WindowsNativeEpochFiles.LegacyProductRoot); }
        SameProductVerdict(data, RefusingNativePackageAuthenticator.Instance, !present);
    }

    private static string Folder(string name) => name switch
    {
        "native" => PrivateMachineData.Store,
        "anchor" => PrivateMachineData.Anchor,
        "handoff" => PrivateMachineData.Handoff,
        _ => PrivateMachineData.LegacyHandoff,
    };

    private static async Task LegacyHandoffAsync(PrivateMachineData data)
    {
        data.CreateFolder(PrivateMachineData.LegacyHandoff);
        using var current = Handoff(); using var epochs = PrivateMachineData.OpenStore();
        using var legacy = WindowsNativeEpochFiles.OpenProtected(PrivateMachineData.LegacyHandoff);
        legacy.PublishCustody(Path.Combine(legacy.Root, "exclusion.lock"), [1]);
        await LegacyHandoffAsync(current, legacy, epochs, ManagedMailboxLegacyRecovery.ExitBeforeBindingSource);
    }

    // Setup's question over the product roots, as its platform asks it.
    private static void AskProduct(INativePackageAuthenticator trust) => ManagedMailboxStartup.RequireAdmissible(() =>
    {
        WindowsNativeEpochFiles.RequireLegacyStoreAbsent();
        return ManagedMailboxNativeCustody.AcquireForReading(WindowsNativeEpochFiles.OpenProductForReading(PrivateMachineData.Store), trust);
    }, ManagedMailboxStorage.ProductForReading);

    private static void SameProductVerdict(PrivateMachineData data, INativePackageAuthenticator trust, bool admitted, bool sameReason = true)
    {
        var before = Snapshot(data.Root);
        var asked = Record.Exception(() => AskProduct(trust));
        Preserved(data.Root, before);
        var started = Record.Exception(() => PrivateMachineData.StartService(trust).Dispose());
        NativeCustodyAdmission.Failure? Verdict(Exception? error) => error is null ? null : NativeCustodyAdmission.Classify(error, trust);
        Assert.Equal((admitted, Verdict(started)), (asked is null, Verdict(asked)));
        if (sameReason) { Assert.Equal((started?.GetType(), started?.Message), (asked?.GetType(), asked?.Message)); }
    }

    // The Service finishes an interrupted creation of its handoff folder. No
    // handoff can be in it, so for Setup it is the same as no folder.
    [Theory]
    [InlineData((int)ManagedBootstrapBoundary.IntentPublished)]
    [InlineData((int)ManagedBootstrapBoundary.DirectoryCreated)]
    [InlineData((int)ManagedBootstrapBoundary.ExclusionCreated)]
    [InlineData((int)ManagedBootstrapBoundary.RootPublished)]
    [InlineData((int)ManagedBootstrapBoundary.Completed)]
    [InlineData(null)]
    public void ReadingTheHandoffFolderCreatesNothing(int? boundary)
    {
        using var anchor = WindowsNativeEpochFiles.CreatePrivateFixture(); using var epochs = Bootstrap();
        if (boundary is { } stopped)
        {
            anchor.BootstrapCrashForTests = (ManagedBootstrapBoundary)stopped;
            Assert.Throws<IOException>(() => anchor.CreateOrOpenManagedHandoffChild());
            anchor.BootstrapCrashForTests = null;
        }
        var before = Snapshot(anchor.Root);
        var storage = new ManagedMailboxStorage(() => false, () => throw new InvalidOperationException("No legacy root"), anchor.OpenManagedHandoffChildForReading);
        Ask(epochs, storage, RefusingNativePackageAuthenticator.Instance);
        Preserved(anchor.Root, before);
        if (boundary == (int)ManagedBootstrapBoundary.Completed)
        {
            using var read = anchor.OpenManagedHandoffChildForReading();
            File.WriteAllBytes(Path.Combine(read.Root, "transfer-current.bin"), [1]);
            Assert.Throws<IOException>(() => Ask(epochs, storage, RefusingNativePackageAuthenticator.Instance));
            File.WriteAllBytes(Path.Combine(read.Root, "handoff-root.bin"), [1]);
        }
        Assert.NotNull(Record.Exception(() => anchor.OpenManagedHandoffChildForReading().Dispose()));
    }

    // The Service keeps the handoff folder's writer lock for as long as it judges
    // what is in it, so a record cannot change after it was read. So does Setup.
    [Fact]
    public void AskingKeepsTheHandoffFoldersWriterLockUntilItEnds()
    {
        using var data = new PrivateMachineData();
        PrivateMachineData.CreateHandoff();
        void Taken(bool held)
        {
            using var other = WindowsNativeEpochFiles.OpenProtected(PrivateMachineData.Handoff);
            var error = Record.Exception(() => other.AcquireExistingWriter()?.Dispose());
            Assert.Equal(held, error is not null && NativeCustodyAdmission.IsContention(error));
            Assert.Equal(held, error is not null);
        }
        using (WindowsNativeEpochFiles.OpenManagedHandoffForReading()) { Taken(true); }
        Taken(false);
        var trust = RefusingNativePackageAuthenticator.Instance;
        using (var native = ManagedMailboxNativeCustody.AcquireForReading(WindowsNativeEpochFiles.OpenProductForReading(PrivateMachineData.Store), trust))
        using (WindowsManagedMailboxRun.AcquireUnenrolledExclusion(native, ManagedMailboxStorage.ProductForReading, readOnly: true)) { Taken(true); }
        Taken(false);
    }

    private static void Ask(WindowsNativeEpochFiles epochs, ManagedMailboxStorage storage, INativePackageAuthenticator trust) =>
        ManagedMailboxStartup.RequireAdmissible(() => ManagedMailboxNativeCustody.AcquireForReading(epochs.RetainFixtureView(), trust), storage);

    private static void SameVerdict(WindowsNativeEpochFiles epochs, ManagedMailboxStorage storage, INativePackageAuthenticator trust, bool admitted,
        params WindowsNativeEpochFiles[] handoffs)
    {
        WindowsNativeEpochFiles[] stores = [epochs, .. handoffs];
        var before = stores.Select(store => Snapshot(store.Root)).ToArray();
        var asked = Record.Exception(() => Ask(epochs, storage, trust));
        foreach (var (store, content) in stores.Zip(before)) { Preserved(store.Root, content); }
        var started = Record.Exception(() => ManagedMailboxStartup.Open(() =>
        {
            var files = epochs.RetainFixtureView();
            try { files.RepairInterruptedOwnerBootstrap(); }
            catch { files.Dispose(); throw; }
            return ManagedMailboxNativeCustody.AcquireForTests(trust, files);
        }, native => WindowsManagedMailboxRun.AcquireLegacyExclusion(native, storage), _ => null,
            native => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(native, storage)).Dispose());
        Assert.Equal((admitted, started?.GetType(), started?.Message), (asked is null, asked?.GetType(), asked?.Message));
    }
}
