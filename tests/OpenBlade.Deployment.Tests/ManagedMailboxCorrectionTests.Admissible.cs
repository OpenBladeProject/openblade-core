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

    // A stopping Service or another Setup holds a writer for a moment.
    [Theory]
    [InlineData("native")]
    [InlineData("handoff")]
    public void AStoreThatAnotherProcessIsUsingIsNotAnUnreadableOne(string name)
    {
        using var files = Handoff(); using var epochs = Bootstrap();
        var trust = RefusingNativePackageAuthenticator.Instance;
        using (name == "native" ? epochs.AcquireWriter() : files.AcquireWriter())
        {
            var held = Record.Exception(() => Ask(epochs, Storage(files), trust));
            Assert.Equal(NativeCustodyAdmission.Failure.Contention, NativeCustodyAdmission.Classify(held!, trust));
        }
        Ask(epochs, Storage(files), trust);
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
        // The Service names the lock that it cannot open, and Setup only looks for it.
        string? Reason(Exception? error) => error?.Message.Contains("exclusion.lock", StringComparison.Ordinal) == true ? "Mailbox handoff storage is missing its custody lock." : error?.Message;
        Assert.Equal((admitted, started?.GetType(), Reason(started)), (asked is null, asked?.GetType(), Reason(asked)));
    }
}
