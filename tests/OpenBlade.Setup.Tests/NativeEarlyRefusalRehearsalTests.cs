#if OPENBLADE_NATIVE_PACKAGE_TESTS
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using OpenBlade.Deployment;
using OpenBlade.Deployment.Tests;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Setup.Tests;

// An ordinary Setup asks, with the Service's own reader, whether its managed
// Service will start beside the native records on this computer. It refuses
// before its first change, or it installs a Service that starts.
public sealed class NativeEarlyRefusalRehearsalTests : IDisposable
{
    private const string Unreadable = "This version of OpenBlade cannot start on this computer, because it cannot read the records that another version left here. "
        + "Nothing was changed. Install the newest OpenBlade version. If this is already the newest version, report a problem on GitHub.";
    private const string Unchecked = "Setup could not check OpenBlade's records on this computer. Nothing was changed. "
        + "Restart the computer, then run this installer again. If this happens again, report a problem on GitHub.";
    private const string InUse = "Setup could not check the records of another OpenBlade version, because a program is using them. Nothing was changed. "
        + "Run this installer again. If this happens again, restart the computer and try again.";
    private const string Unfinished = "Setup has not finished setting aside the damaged records of another OpenBlade version. Nothing was changed. Run this installer again.";
    private static readonly NativeSetAsideNote Note = new("0123456789abcdef0123456789abcdef", "2026-12-30T10:00:00Z", "damaged:current.bin");
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    public static TheoryData<string, string, bool> Installs()
    {
        var data = new TheoryData<string, string, bool>();
        foreach (string records in (string[])["readable", "unreadable", "unknown key", "torn", "an interrupted native install", "an unknown entry", "a missing record", "others may change them", "set aside", "an unfinished move"])
        {
            foreach (string install in (string[])["first install", "update", "repair"])
            { data.Add(records, install, false); data.Add(records, install, true); }
        }
        return data;
    }

    [Theory]
    [MemberData(nameof(Installs))]
    public async Task AnInstallRefusesBeforeAnyChangeOrStartsItsService(string records, string install, bool graphical)
    {
        using var computer = await WithRecordsAsync(records, managed: install != "first install");
        string bundle = Guid.NewGuid().ToString("D");
        string release = install == "repair" ? "managed 1" : "managed 2";
        Task<int> InstallAsync() => graphical ? computer.InstallBundleAsync(release, bundle) : computer.InstallManagedAsync(release);
        var (before, process) = (computer.State(), computer.Windows.RunningProcessId);
        List<string> steps = [];
        computer.Windows.Reaching = steps.Add;

        if (records is "readable" or "set aside")
        {
            var native = computer.NativeRecords();
            Assert.Equal(0, await InstallAsync());
            computer.Windows.Reaching = null;
            computer.RequireOwner(LaptopOwner.Managed);
            using var started = computer.StartManaged();
            Assert.Equal(records == "set aside" ? Note : null, started.NativeHandbacks.SetAside);
            if (records == "set aside") { Assert.Equal(native, computer.NativeRecords()); }
            computer.RequireSavedDataUntouched();
            return;
        }

        string refusal = records switch { "others may change them" => Unchecked, "an unfinished move" => Unfinished, _ => Unreadable };
        Assert.Equal(refusal, (await Assert.ThrowsAsync<SetupNativeRecordsRefusedException>(InstallAsync)).Message);
        Assert.Empty(steps);
        Assert.Equal(before, computer.State());
        // The graphical installer then rolls its package back.
        computer.Windows.Reaching = null;
        if (graphical)
        {
            Assert.Equal(0, await computer.UninstallBundleAsync(bundle));
            Assert.Equal(before, computer.State());
        }
        // The installed Service started before the damage and keeps the laptop.
        Assert.Equal((process, false), (computer.Windows.RunningProcessId, computer.Windows.RunsBlocked));
        Assert.Equal(install != "first install", process is not null);
        // The Service that Setup would have installed says the same.
        Assert.Throws<NativeCustodyFenceException>(() => computer.StartManaged());
        Assert.Empty(computer.RecordWaits);
        computer.RequireSavedDataUntouched();
    }

    // The move can stop before the selection is moved. That one may name a later
    // version, but its installer cannot help.
    [Fact]
    public async Task AnUnfinishedMoveIsNamedBeforeTheVersionThatIsStillSelected()
    {
        using var computer = new RehearsedComputer();
        await computer.InstallNativeAsync('b');
        computer.Windows.Stop();
        Assert.Equal(0, await computer.UninstallAsync(setup: SetupBuild.Released));
        File.WriteAllBytes(Path.Combine(computer.Epochs.Root, NativeSetAsideNote.FileName), Note.Encode());
        var before = computer.State();
        Assert.Equal(Unfinished, (await Assert.ThrowsAsync<SetupNativeRecordsRefusedException>(() => computer.InstallManagedAsync("managed 2"))).Message);
        Assert.Equal(before, computer.State());
    }

    // An uninstall starts no Service, so it does not read the records.
    [Theory]
    [InlineData("set aside", false)]
    [InlineData("an unfinished move", true)]
    [InlineData("readable", false)]
    [InlineData("unreadable", false)]
    [InlineData("unreadable", true)]
    [InlineData("unknown key", false)]
    [InlineData("torn", true)]
    public async Task AnUninstallIsNotStoppedByRecordsAndLeavesThem(string records, bool graphical)
    {
        string bundle = Guid.NewGuid().ToString("D");
        using var computer = await WithRecordsAsync(records, managed: true, graphical ? bundle : null);
        var native = computer.NativeRecords();
        int reads = computer.RecordReads;

        Assert.Equal(0, graphical ? await computer.UninstallBundleAsync(bundle) : await computer.UninstallAsync(setup: SetupBuild.Ordinary));

        Assert.Null(computer.Windows.RunningImage);
        Assert.Null(computer.Windows.ServicePath);
        Assert.Empty(computer.ProgramFilesEntries());
        Assert.Equal(native, computer.NativeRecords());
        Assert.Equal(reads, computer.RecordReads);
        computer.RequireSavedDataUntouched();
    }

    // A stopping Service holds its custody for a moment. That is not a record
    // that cannot be read: Setup waits as long as the Service would.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task ALockThatIsHeldIsWaitedForWithinABound(bool released)
    {
        using var computer = await WithRecordsAsync("readable", managed: true);
        var before = computer.State();
        FileStream held = computer.Epochs.AcquireWriter();
        computer.WaitingForRecords = () => { if (released && computer.RecordWaits.Count == 2) { held.Dispose(); } };
        try
        {
            if (released)
            {
                Assert.Equal(0, await computer.InstallManagedAsync("managed 2"));
                Assert.Equal(NativeCustodyAdmission.ContentionWaits.Take(2), computer.RecordWaits);
                computer.RequireOwner(LaptopOwner.Managed);
                return;
            }
            Assert.Equal(InUse, (await Assert.ThrowsAsync<SetupNativeRecordsRefusedException>(() => computer.InstallManagedAsync("managed 2"))).Message);
            Assert.Equal(NativeCustodyAdmission.ContentionWaits, computer.RecordWaits);
        }
        finally { held.Dispose(); }
        Assert.Equal(before, computer.State());
        Assert.Equal(0, await computer.InstallManagedAsync("managed 2"));
        computer.RequireOwner(LaptopOwner.Managed);
    }

    // The user can cancel while Setup waits.
    [Fact]
    public async Task ACanceledWaitChangesNothing()
    {
        using var computer = await WithRecordsAsync("readable", managed: true);
        var before = computer.State();
        using var stop = new CancellationTokenSource();
        using (computer.Epochs.AcquireWriter())
        {
            computer.ScriptsRecordWaits = false;
            int reads = computer.RecordReads;
            computer.ReadingRecords = () => { if (computer.RecordReads == reads + 2) { stop.Cancel(); } };
            await Assert.ThrowsAnyAsync<OperationCanceledException>(() => computer.InstallManagedAsync("managed 2", cancellation: stop.Token));
            Assert.Equal(reads + 2, computer.RecordReads);
        }
        Assert.Equal(before, computer.State());
    }

    // The managed version's keys do not matter to a native one.
    [Fact]
    public async Task ANativeInstallIsNotAskedForTheManagedVersion()
    {
        using var computer = await WithRecordsAsync("unknown key", managed: true);
        int reads = computer.RecordReads;
        Assert.Equal(0, await computer.InstallNativeAsync('c'));
        computer.RequireOwner(LaptopOwner.Native);
        Assert.Equal(reads, computer.RecordReads);
    }

    // Every computer today: no store, or an entry with that name that another
    // program created. Setup looks once whether there is one, as before, opens
    // no record, waits for nothing and takes the same steps as a release from
    // before the native backend.
    [Theory]
    [InlineData(nameof(NativeStorePresence.Absent))]
    [InlineData(nameof(NativeStorePresence.Foreign))]
    public async Task WithoutNativeRecordsNothingIsDifferent(string store)
    {
        var (ordinary, looks) = await LifeAsync(SetupBuild.Ordinary, Enum.Parse<NativeStorePresence>(store));
        var (released, _) = await LifeAsync(SetupBuild.Released, NativeStorePresence.Absent);
        Assert.Equal(released, ordinary);
        // One for each of the six runs, by the capture of the installed version.
        Assert.Equal(6, looks);
    }

    private static async Task<(List<string> Life, int Looks)> LifeAsync(SetupBuild setup, NativeStorePresence store)
    {
        using var computer = new RehearsedComputer { ObservedStore = store };
        string bundle = Guid.NewGuid().ToString("D");
        List<string> life = [];
        computer.Windows.Reaching = life.Add;
        string folder = Path.GetDirectoryName(computer.ProgramFiles)!;
        // The rehearsal marks the Service of a released Setup in its content.
        void Record(int result) => life.AddRange([$"exit {result}", .. computer.State().OrderBy(entry => entry.Key, StringComparer.Ordinal)
            .Select(entry => entry.Key + " " + (entry.Key == "Windows" ? entry.Value : Encoding.UTF8.GetString(Convert.FromHexString(entry.Value)))
                .Replace(RehearsedComputer.EndsWhenBlocked, string.Empty, StringComparison.Ordinal).Replace(bundle, "bundle", StringComparison.Ordinal).Replace(folder, "computer", StringComparison.Ordinal))]);
        Record(await computer.InstallManagedAsync("managed 1", setup));
        Record(await computer.InstallManagedAsync("managed 2", setup));
        Record(await computer.InstallManagedAsync("managed 2", setup));
        Record(await computer.UninstallAsync(setup: setup));
        Record(await computer.InstallBundleAsync("managed 3", bundle, setup));
        Record(await computer.UninstallBundleAsync(bundle, setup));
        Assert.Equal((0, 0), (computer.RecordReads, computer.RecordWaits.Count));
        return (life, computer.StoreLooks);
    }

    // A computer that had a native version, and then maybe a managed one. The
    // records are damaged after that managed version started.
    private static async Task<RehearsedComputer> WithRecordsAsync(string records, bool managed, string? bundle = null)
    {
        var computer = new RehearsedComputer();
        try
        {
            bool interrupted = records == "an interrupted native install";
            if (!interrupted)
            {
                await computer.InstallNativeAsync('b');
                Assert.Equal(0, await computer.UninstallAsync());
            }
            if (managed) { Assert.Equal(0, bundle is null ? await computer.InstallManagedAsync("managed 1") : await computer.InstallBundleAsync("managed 1", bundle)); }
            if (interrupted)
            {
                using var package = await WindowsNativeEpochTests.Package(computer.Epochs, nonce: 'b', schema: 2);
                Assert.Throws<IOException>(() => WindowsNativeEpochTransaction.Begin(computer.Epochs, package, Guid.NewGuid(),
                    testCrashBoundary: boundary => { if (boundary == NativeEpochBoundary.OriginWritten) { throw new IOException("power failure"); } }));
            }
            string current = Path.Combine(computer.Epochs.Root, "current.bin");
            switch (records)
            {
                case "unreadable": File.WriteAllBytes(current, [1]); break;
                case "torn": File.WriteAllBytes(current, File.ReadAllBytes(current)[..^20]); break;
                case "an unknown entry": File.WriteAllBytes(Path.Combine(computer.Epochs.Root, "later-version.bin"), [1]); break;
                case "a missing record": File.Delete(Path.Combine(computer.Epochs.Root, "root.bin")); break;
                case "others may change them":
                    var record = new FileInfo(current);
                    FileSecurity security = record.GetAccessControl();
                    security.AddAccessRule(new(new SecurityIdentifier(WellKnownSidType.WorldSid, null), FileSystemRights.Modify, AccessControlType.Allow));
                    record.SetAccessControl(security);
                    break;
                case "set aside":
                    foreach (string entry in Directory.GetDirectories(computer.Epochs.Root)) { Directory.Delete(entry, recursive: true); }
                    foreach (string entry in Directory.GetFiles(computer.Epochs.Root)) { File.Delete(entry); }
                    File.WriteAllBytes(Path.Combine(computer.Epochs.Root, NativeSetAsideNote.FileName), Note.Encode());
                    File.WriteAllBytes(Path.Combine(computer.Epochs.Root, NativeSetAsideNote.DoneFileName), Note.EncodeDone());
                    break;
                case "an unfinished move":
                    File.Delete(current);
                    File.WriteAllBytes(Path.Combine(computer.Epochs.Root, NativeSetAsideNote.FileName), Note.Encode());
                    break;
                case "unknown key": computer.ManagedTrust = RefusingNativePackageAuthenticator.Instance; break;
            }
            return computer;
        }
        catch { computer.Dispose(); throw; }
    }
}
#endif
