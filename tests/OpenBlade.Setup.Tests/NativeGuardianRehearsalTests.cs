#if OPENBLADE_NATIVE_PACKAGE_TESTS
using System.ComponentModel;
using System.Diagnostics;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using OpenBlade.Deployment.Tests;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Setup.Tests;

// The life of a native package that carries the Fan Stop guardian, through the
// real Setup, and every way a guardian can stop a Setup run. A product refuses
// such a package, so each test admits it for itself. RehearsedComputer explains
// what is real, and NativeLifecycleRehearsalTests rehearses the rest.
public sealed class NativeGuardianRehearsalTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    private const string Guardian = "OpenBlade.FanStop.Guardian.exe";
    internal const string StillRunning = "Fan Stop is still running. Restart the computer, then run Setup again.";
    internal const string Pending = "Fan Stop has not finished. Restart the computer, then run Setup again. If this message returns, report it on GitHub.";
    private const string Unidentified = "A Fan Stop process could not be identified. Restart the computer, then run Setup again.";
    private const string Unknown = "Setup could not check whether Fan Stop is still running. Restart the computer, then run Setup again.";

    // Two images, three, three again, two again, and the managed version. The
    // epochs before the current one stay readable to both readers as well.
    [Fact]
    public async Task EitherPackageVersionFollowsTheOtherAndTheManagedVersionFollowsBoth()
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var computer = new RehearsedComputer();
        Assert.Equal(0, await computer.InstallManagedAsync("managed 1"));
        List<bool> epochs = [];
        foreach (var (build, guardian) in new[] { ('b', false), ('c', true), ('d', true), ('d', true), ('e', false), ('f', true) })
        {
            Assert.Equal(0, await computer.InstallNativeAsync(build, guardian: guardian));
            epochs.Add(guardian);
            computer.RequireOwner(LaptopOwner.Native);
            Assert.Equal((NativeEpochPhase.Committed, epochs.Count), (computer.Selected!.Phase, computer.Selected.Ordinal));
            await RequireBothReadersAsync(computer, epochs);
            computer.Windows.Restart();
            computer.RequireOwner(LaptopOwner.Native);
        }

        Assert.Equal(0, await computer.InstallManagedAsync("managed 2", SetupBuild.WithNativeSupport));

        computer.RequireOwner(LaptopOwner.Managed);
        Assert.Equal(NativeEpochPhase.Retired, computer.Selected!.Phase);
        await RequireBothReadersAsync(computer, epochs);
        computer.RequireSavedDataUntouched();
    }

    // Setup ends at each of its writes while it moves between the package
    // versions. Never may both backends take control, and Setup run again
    // finishes the change.
    [Theory]
    [InlineData(false, true)]
    [InlineData(true, true)]
    [InlineData(true, false)]
    public async Task SetupRunAgainFinishesAnUpgradeThatEndedAtAnyWrite(bool from, bool to)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        var complete = new SetupInterruption();
        using (var computer = new RehearsedComputer())
        {
            Assert.Equal(0, await computer.InstallNativeAsync('b', guardian: from));
            computer.Interruption = complete;
            Assert.Equal(0, await computer.InstallNativeAsync('c', guardian: to));
        }
        // Both epochs' records, both moves and what Setup registers in Windows.
        foreach (string write in (string[])["Retired.bin", "Reserved", "PackageWritten", "origin.bin", "Provisional.bin", "current.bin", "OpenJournal", "MoveDirectory", "service-start", "Committed.bin", "DeleteDirectory", "DeleteFile"])
        { Assert.Contains(write, complete.Writes); }

        // Each write has a computer of its own.
        var unfinished = new string?[complete.Writes.Count];
        await Parallel.ForAsync(0, unfinished.Length, new ParallelOptions { MaxDegreeOfParallelism = 4 }, async (write, _) =>
        {
            try { await FinishAfterEndAsync(write); }
            catch (Exception failure) { unfinished[write] = $"{write} {complete.Writes[write]}: {failure}"; }
        });
        // Assert.Empty would cut the reasons short.
        Assert.True(unfinished.All(reason => reason is null), string.Join(Environment.NewLine, unfinished.OfType<string>()));

        async Task FinishAfterEndAsync(int write)
        {
            using var computer = new RehearsedComputer();
            Assert.Equal(0, await computer.InstallNativeAsync('b', guardian: from));
            var interruption = computer.Interruption = new SetupInterruption(write);
            // Setup reports no failure to clean up after it has committed.
            var end = await Record.ExceptionAsync(() => computer.InstallNativeAsync('c', guardian: to));
            Assert.True(interruption.Ended, "Setup failed by itself: " + end);
            Assert.Equal(complete.Writes.Take(write), interruption.Writes);
            computer.Interruption = null;
            Assert.NotEqual(LaptopOwner.Managed, computer.Owner());
            computer.Windows.Stop();

            Assert.Equal(0, await computer.InstallNativeAsync('c', guardian: to));

            computer.RequireOwner(LaptopOwner.Native);
            Assert.Equal(to, computer.Selected!.GuardianId is not null);
            Assert.Equal(["OpenBlade"], computer.ProgramFilesEntries());
            computer.RequireSavedDataUntouched();
        }
    }

    // No Service runs that could end these guardians, so Setup refuses before
    // its first change. The same computer takes the same command once the
    // guardian is gone.
    [Theory]
    [InlineData("install")]
    [InlineData("update")]
    [InlineData("repair")]
    [InlineData("return to managed")]
    [InlineData("uninstall")]
    [InlineData("uninstall and remove data")]
    public async Task AGuardianThatNothingEndsStopsSetupBeforeAnyChange(string command)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var computer = new RehearsedComputer();
        await PrepareAsync(computer, command);
        computer.Windows.Stop();

        foreach (var (guardian, message) in new (Func<string?>, string)[]
        {
            (() => EpochGuardian(computer, computer.Selected!.Epoch), StillRunning),
            (() => EpochGuardian(computer, EarlierEpoch(computer)), StillRunning),
            (() => Path.Combine(computer.InstallDirectory, Guardian), StillRunning),
            (() => Path.Combine(computer.ProgramFiles, "OpenBlade.rollback." + new string('a', 32), Guardian), StillRunning),
            (() => "", Unidentified),
            (() => throw new Win32Exception(5), Unknown),
        })
        {
            computer.Windows.Guardians.Add(new(guardian));
            await RequireRefusedUnchangedAsync(message);
            Assert.Single(computer.Windows.Guardians);
            computer.Windows.Guardians.Clear();
        }
        string reservation = Reserve(computer);
        await RequireRefusedUnchangedAsync(Pending);
        File.Delete(reservation);
        // Another program's process of that name is no reason to stop.
        computer.Windows.Guardians.Add(new(() => Path.Combine(computer.ProgramFiles, "Other", Guardian)));

        Assert.Equal(0, await RunAsync(computer, command));

        RequireDone(computer, command);

        async Task RequireRefusedUnchangedAsync(string message)
        {
            var before = computer.State();
            Assert.Equal(message, (await Assert.ThrowsAsync<InvalidOperationException>(() => RunAsync(computer, command))).Message);
            Assert.Equal(before, computer.State());
            Assert.Equal(0, computer.Windows.GuardiansHeld);
        }
    }

    // The Service runs, but the reservation is not its own: another number, a
    // number that Windows gave to a later process, or nothing Setup can read.
    // Only its writer would clear it, so stopping this Service cannot help.
    [Theory]
    [InlineData("install")]
    [InlineData("update")]
    [InlineData("repair")]
    [InlineData("return to managed")]
    [InlineData("uninstall")]
    [InlineData("uninstall and remove data")]
    public async Task AReservationOfAnotherServiceStopsSetupBeforeAnyChange(string command)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var computer = new RehearsedComputer();
        await PrepareAsync(computer, command);
        string reservation = Reserve(computer);
        string own = File.ReadAllText(reservation);
        computer.Windows.Restart();
        string restarted = File.ReadAllText(Reserve(computer));

        foreach (string text in new[] { own, ReservationText(computer, laterBy: 1), restarted[..^1], "", "null" })
        {
            File.WriteAllText(reservation, text);
            var before = computer.State();
            Assert.Equal(Pending, (await Assert.ThrowsAsync<InvalidOperationException>(() => RunAsync(computer, command))).Message);
            Assert.Equal(before, computer.State());
            Assert.NotNull(computer.Windows.RunningImage);
        }
        File.Delete(reservation);

        Assert.Equal(0, await RunAsync(computer, command));

        RequireDone(computer, command);
    }

    // The guardian of an active Fan Stop returns the fans to Automatic and ends
    // when its Service stops, or a moment later. Windows may list it longer.
    [Theory]
    [InlineData("install", "at once")]
    [InlineData("install", "later")]
    [InlineData("update", "at once")]
    [InlineData("update", "still listed")]
    [InlineData("repair", "later")]
    [InlineData("return to managed", "at once")]
    [InlineData("uninstall", "still listed")]
    [InlineData("uninstall and remove data", "later")]
    public async Task AGuardianThatEndsWithItsServiceDoesNotStopSetup(string command, string ends)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var computer = new RehearsedComputer();
        await PrepareAsync(computer, command);
        string reservation = Reserve(computer);
        string image = command == "install" ? Path.Combine(computer.InstallDirectory, Guardian) : EpochGuardian(computer, computer.Selected!.Epoch);
        RehearsedGuardian guardian = null!;
        int looks = 0;
        guardian = new(() =>
        {
            if (++looks == 2) { guardian.HasEnded = true; }
            return image;
        })
        {
            ServiceStopped = () =>
            {
                File.Move(reservation, Path.Combine(computer.GuardianStore, new string('1', 32) + ".completed.json"));
                guardian.HasEnded = ends != "later";
                if (ends == "at once") { computer.Windows.Guardians.Clear(); }
            },
        };
        computer.Windows.Guardians.Add(guardian);

        Assert.Equal(0, await RunAsync(computer, command));

        Assert.True(guardian.HasEnded);
        Assert.Equal(ends == "later" ? 2 : 0, looks);
        Assert.Equal(0, computer.Windows.GuardiansHeld);
        RequireDone(computer, command);
    }

    // Setup had to stop the Service to learn that its guardian stays. It has
    // replaced and retired nothing by then, and ends no guardian. The version
    // that was there comes back with its sign-in tasks, but its Service only
    // when that guardian has returned the fans. How long Setup waits is in
    // SetupGuardianQuiescenceGuardTests.
    [Theory]
    [InlineData("install")]
    [InlineData("update")]
    [InlineData("repair")]
    [InlineData("return to managed")]
    [InlineData("uninstall")]
    [InlineData("uninstall and remove data")]
    public async Task AGuardianThatOutlivesItsServiceStopsSetupBeforeItReplacesAnything(string command)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var computer = new RehearsedComputer();
        await PrepareAsync(computer, command);
        computer.GuardianExitTimeout = TimeSpan.Zero;
        string reservation = Reserve(computer);
        string epoch = computer.Selected!.Epoch;
        computer.Windows.Guardians.Add(new(() => command == "install" ? Path.Combine(computer.InstallDirectory, Guardian) : EpochGuardian(computer, epoch)));
        var (files, store) = (computer.InstalledFiles(), Store());
        string[] leftovers = [];

        await RequireRefusedAsync(Pending);
        File.Delete(reservation);
        await RequireRefusedAsync(StillRunning);

        computer.Windows.Guardians.Clear();
        Assert.Equal(0, await RunAsync(computer, command));
        RequireDone(computer, command);

        async Task RequireRefusedAsync(string message)
        {
            if (computer.Windows.RunningImage is null) { computer.Windows.Start(); }
            var refusal = await Assert.ThrowsAnyAsync<Exception>(() => RunAsync(computer, command));
            Assert.Contains(message, refusal.ToString(), StringComparison.Ordinal);
            bool ownsFans = File.Exists(reservation);
            Assert.Equal(ownsFans, refusal.ToString().Contains("OpenBlade was not started again, because Fan Stop may still control the fans.", StringComparison.Ordinal));
            Assert.Equal(!ownsFans, refusal.ToString().Contains(command.StartsWith("uninstall", StringComparison.Ordinal)
                ? "OpenBlade is running again." : "The previous version of OpenBlade was restored.", StringComparison.Ordinal));
            Assert.Single(computer.Windows.Guardians);
            Assert.Equal(0, computer.Windows.GuardiansHeld);
            Assert.Equal(files, computer.InstalledFiles());
            Assert.Equal(store, Store());
            // The guardian also keeps every copy that Setup had prepared. The
            // run that follows it removes them.
            if (!command.StartsWith("uninstall", StringComparison.Ordinal)) { leftovers = [.. leftovers, "installing"]; }
            Assert.Equal(leftovers, computer.PayloadLeftovers());
            computer.RequireOwner(command == "install" ? LaptopOwner.Managed : LaptopOwner.Native, running: !ownsFans, leftovers: leftovers.Length);
            Assert.True(computer.Windows.HasStartMenuShortcut);
        }

        // What the Service itself records when it stops is not Setup's.
        Dictionary<string, string> Store() => computer.State().Where(file => file.Key.Contains(Path.GetFileName(computer.Epochs.Root), StringComparison.Ordinal)
            && !file.Key.Contains(@"\attempts\", StringComparison.Ordinal)).ToDictionary();
    }

    // The Service's own exit gets its thirty seconds whatever the guardian took.
    [Theory]
    [InlineData("update")]
    [InlineData("uninstall")]
    public async Task TheWaitForAGuardianIsNotTakenFromTheServicesExit(string command)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var computer = new RehearsedComputer();
        await PrepareAsync(computer, command);
        string image = EpochGuardian(computer, computer.Selected!.Epoch);
        var sinceStop = new Stopwatch();
        RehearsedGuardian guardian = null!;
        guardian = new(() =>
        {
            if (sinceStop.Elapsed >= TimeSpan.FromSeconds(3)) { guardian.HasEnded = true; }
            return image;
        })
        { ServiceStopped = sinceStop.Start };
        computer.Windows.Guardians.Add(guardian);
        computer.Windows.ExitBudgets.Clear();

        Assert.Equal(0, await RunAsync(computer, command));

        Assert.True(guardian.HasEnded);
        Assert.NotEmpty(computer.Windows.ExitBudgets);
        Assert.All(computer.Windows.ExitBudgets, budget => Assert.InRange(budget, TimeSpan.FromSeconds(27.5), TimeSpan.FromSeconds(30)));
    }

    // The graphical installer's Setup refuses, and Burn rolls the package back
    // while the guardian still runs. The version that was there stays, and the
    // next run installs over it.
    [Theory]
    [InlineData("command line", false)]
    [InlineData("command line", true)]
    [InlineData("installer", false)]
    [InlineData("installer", true)]
    public async Task ABurnRollbackAfterARefusalKeepsTheInstalledVersion(string installedBy, bool serviceRuns)
    {
        using var computer = new RehearsedComputer { GuardianExitTimeout = TimeSpan.Zero };
        string earlier = Guid.NewGuid().ToString("D"), refused = Guid.NewGuid().ToString("D");
        Assert.Equal(0, installedBy == "installer" ? await computer.InstallBundleAsync("managed 1", earlier) : await computer.InstallManagedAsync("managed 1"));
        if (!serviceRuns) { computer.Windows.Stop(); }
        computer.Windows.Guardians.Add(new(() => Path.Combine(computer.InstallDirectory, Guardian)));
        var files = computer.InstalledFiles();
        var refusal = await Assert.ThrowsAnyAsync<Exception>(() => computer.InstallBundleAsync("managed 2", refused));
        Assert.Contains(StillRunning, refusal.ToString(), StringComparison.Ordinal);

        Assert.Equal(0, await computer.UninstallBundleAsync(refused));

        Assert.Equal(files, computer.InstalledFiles());
        // The copy that a running guardian protects waits for the next run.
        computer.RequireOwner(LaptopOwner.Managed, running: serviceRuns, leftovers: serviceRuns ? 1 : 0);
        Assert.Equal((installedBy != "installer", installedBy == "installer" ? earlier : null), (computer.Windows.Exists(), computer.Windows.BundleMarker));
        Assert.Equal(0, computer.Windows.GuardiansHeld);
        computer.Windows.Guardians.Clear();
        Assert.Equal(0, await computer.InstallBundleAsync("managed 2", refused));
        computer.RequireOwner(LaptopOwner.Managed);
        Assert.Equal(["OpenBlade"], computer.ProgramFilesEntries());
    }

    // Setup asks again before every change that follows. The Service is never
    // started and no file is removed once a guardian runs.
    [Theory]
    [InlineData("update", "lighting-identity", "files")]
    [InlineData("update", "uninstaller", "service")]
    [InlineData("uninstall", "lighting-identity", "files")]
    public async Task AGuardianThatAppearsLaterStopsTheNextChange(string command, string step, string kept)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var computer = new RehearsedComputer();
        await PrepareAsync(computer, command);
        computer.Windows.Stop();
        var (files, service) = (computer.InstalledFiles(), computer.Windows.ServicePath);
        string image = EpochGuardian(computer, computer.Selected!.Epoch);
        computer.Windows.Reaching = reached =>
        {
            if (reached == step && computer.Windows.Guardians.Count == 0) { computer.Windows.Guardians.Add(new(() => image)); }
        };

        var refusal = await Assert.ThrowsAnyAsync<Exception>(() => RunAsync(computer, command));

        Assert.Contains(StillRunning, refusal.ToString(), StringComparison.Ordinal);
        Assert.Single(computer.Windows.Guardians);
        Assert.Equal(0, computer.Windows.GuardiansHeld);
        Assert.Null(computer.Windows.RunningImage);
        if (kept == "files") { Assert.Equal(files, computer.InstalledFiles()); } else { Assert.Equal(service, computer.Windows.ServicePath); }
        computer.Windows.Reaching = null;
        computer.Windows.Guardians.Clear();
        Assert.Equal(0, await RunAsync(computer, command));
        RequireDone(computer, command);
    }

    // The epochs stay with every file, the guardian's image included, with or
    // without the saved data. The guardian's own history is saved data.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task AnUninstallKeepsEveryEpochAndOnlyRemovingDataRemovesTheGuardiansHistory(bool removeData)
    {
        NativePackageRecipe.AdmitGuardianForTest();
        using var computer = new RehearsedComputer();
        await PrepareAsync(computer, "uninstall");
        string history = Path.Combine(computer.GuardianStore, new string('1', 32) + ".completed.json");
        File.Move(Reserve(computer), history);
        computer.Windows.Stop();
        string[] epochs = [.. Directory.EnumerateFiles(computer.Epochs.Root, "package.bin", SearchOption.AllDirectories).Select(path => Path.GetDirectoryName(path)!)];
        Assert.Equal(2, epochs.Length);
        var before = EpochFiles();

        Assert.Equal(0, await computer.UninstallAsync(removeData));

        computer.RequireOwner(LaptopOwner.None, running: false);
        var after = EpochFiles();
        Assert.All(before, file => Assert.Equal(file.Value, after[file.Key]));
        Assert.All(epochs, epoch =>
        {
            Assert.True(File.Exists(Path.Combine(epoch, "Retired.bin")));
            Assert.True(File.Exists(Path.Combine(epoch, "app", Guardian)));
        });
        Assert.Equal(!removeData, File.Exists(history));
        Assert.Equal(!removeData, Directory.Exists(computer.GuardianStore));
        await RequireBothReadersAsync(computer, [true, true]);
        // Either product can be installed over what stays.
        Assert.Equal(0, await computer.InstallManagedAsync("managed 2"));
        computer.RequireOwner(LaptopOwner.Managed);
        Assert.Equal(0, await computer.InstallNativeAsync('d', guardian: true));
        computer.RequireOwner(LaptopOwner.Native);
        await RequireBothReadersAsync(computer, [true, true, true]);

        // The current phase of an epoch is written beside it, never into it.
        Dictionary<string, string> EpochFiles() => epochs.SelectMany(epoch => Directory.EnumerateFiles(epoch, "*", SearchOption.AllDirectories))
            .ToDictionary(path => path, path => Convert.ToHexString(File.ReadAllBytes(path)));
    }

    // Setup's Program opens the package with this reader before it looks at the
    // computer. A package or an epoch that got past it is refused as well.
    [Fact]
    public async Task ProductionRefusesAPackageWithTheGuardianAtSetupsEntry()
    {
        Assert.False(NativePackageRecipe.AdmitsGuardian);
        using var computer = new RehearsedComputer();
        await computer.InstallManagedAsync("managed 1");
        var before = computer.State();

        var refused = await Assert.ThrowsAsync<InvalidDataException>(() => computer.InstallNativeAsync('b', guardian: true));

        Assert.Contains("size of the admitted version", refused.Message, StringComparison.Ordinal);
        Assert.Equal(before, computer.State());

        NativePackageRecipe.AdmitGuardianForTest();
        var package = await NativeGuardianPackageTests.Package(computer.Epochs);
        NativePackageRecipe.AdmitGuardianForTest(false);
        var restored = await Assert.ThrowsAsync<SetupPreviousVersionRestoredException>(() => computer.InstallNativeAsync('b', package));
        Assert.Equal("A native package with the Fan Stop guardian is not admitted.", restored.InnerException!.Message);
        Assert.Null(computer.Selected);
        computer.RequireOwner(LaptopOwner.Managed);

        NativePackageRecipe.AdmitGuardianForTest();
        Assert.Equal(0, await computer.InstallNativeAsync('b', guardian: true));
        NativePackageRecipe.AdmitGuardianForTest(false);
        before = computer.State();
        foreach (var command in new Func<Task<int>>[]
        {
            () => computer.InstallNativeAsync('c'),
            () => computer.InstallManagedAsync("managed 2", SetupBuild.WithNativeSupport),
            () => computer.UninstallAsync(),
        })
        {
            await Assert.ThrowsAnyAsync<Exception>(command);
            Assert.Equal(before, computer.State());
        }
    }

    // The two readers of an installed epoch. Custody opens the selection as
    // Setup does. The native reader's table and layouts are the ones that
    // native_package/guardian_role_tests.rs writes to native-package-v3.json
    // and reads back, so every retained epoch is held to that file.
    private static async Task RequireBothReadersAsync(RehearsedComputer computer, IReadOnlyList<bool> guardians)
    {
        using (var selection = await WindowsNativeInstalledSelection.OpenForSetupAsync(Deployment.LocalDevNativePackageTrust.Default, computer.Epochs.RetainFixtureView(), CancellationToken.None))
        {
            Assert.Equal(computer.Selected, selection!.Record);
            Assert.Equal(guardians[^1], selection.Record.GuardianId is not null);
        }

        using var data = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "native-package-v3.json")));
        JsonElement[] recipes = [.. data.RootElement.GetProperty("recipes").EnumerateArray()];
        string[] records = [.. Directory.EnumerateFiles(computer.Epochs.Root, "selection-*.bin").GroupBy(path => Path.GetFileName(path)[..30]).Order(Comparer<IGrouping<string, string>>.Create((a, b) => string.CompareOrdinal(a.Key, b.Key)))
            .Select(ordinal => ordinal.Order(StringComparer.Ordinal).Last())];
        Assert.Equal(guardians.Count, records.Length);
        foreach (var (record, guardian) in records.Zip(guardians)) { RequireNativeLayout(computer.Epochs.Root, record, recipes[guardian ? 1 : 0]); }
    }

    private static void RequireNativeLayout(string store, string selection, JsonElement recipe)
    {
        JsonElement[] images = [.. recipe.GetProperty("images").EnumerateArray()];
        string[] epoch = Fields(File.ReadAllBytes(selection), recipe.GetProperty("epochHeader").GetString()!, recipe.GetProperty("epochFields").GetInt32());
        string directory = Path.Combine(store, epoch[1]), app = Path.Combine(directory, "app");
        byte[] package = File.ReadAllBytes(Path.Combine(directory, "package.bin")), roles = File.ReadAllBytes(Path.Combine(directory, "roles.bin"));
        string[] fields = Fields(package, recipe.GetProperty("packageHeader").GetString()!, recipe.GetProperty("packageFields").GetInt32());
        Assert.Equal((recipe.GetProperty("name").GetString(), epoch[5], Digest(roles)), (fields[10], Digest(package), fields[7]));
        byte[] header = recipe.GetProperty("inventoryHeader").GetBytesFromBase64();
        // The build's revision and version follow the header, then one digest for each image.
        const int build = 28;
        Assert.Equal(header, roles[..header.Length]);
        Assert.Equal(header.Length + build + images.Length * SHA256.HashSizeInBytes, roles.Length);
        Assert.Equal(images.Select(image => image.GetProperty("file").GetString()).Order(StringComparer.Ordinal),
            Directory.EnumerateFileSystemEntries(app).Select(Path.GetFileName).Order(StringComparer.Ordinal));
        string[] ids = images.Length == 3 ? [epoch[7], epoch[8], epoch[11]] : [epoch[7], epoch[8]];
        foreach (var ((image, id), index) in images.Zip(ids).Select((pair, index) => (pair, index)))
        {
            string[] artifact = Fields(Convert.FromBase64String(fields[image.GetProperty("recordField").GetInt32()]), "OpenBlade.NativeArtifactRecord.v2", 11);
            byte[] installed = File.ReadAllBytes(Path.Combine(app, image.GetProperty("file").GetString()!));
            Assert.Equal((id, image.GetProperty("role").GetString(), installed.Length.ToString(), Digest(installed)), (artifact[0], artifact[1], artifact[7], artifact[8]));
            Assert.Equal(artifact[8], Convert.ToHexStringLower(roles.AsSpan(header.Length + build + index * SHA256.HashSizeInBytes, SHA256.HashSizeInBytes)));
        }

        static string Digest(byte[] bytes) => Convert.ToHexStringLower(SHA256.HashData(bytes));
        static string[] Fields(byte[] record, string header, int count)
        {
            string[] lines = Encoding.ASCII.GetString(record).Split('\n');
            Assert.Equal((header, count + 2, ""), (lines[0], lines.Length, lines[^1]));
            return lines[1..^1];
        }
    }

    internal static string EpochGuardian(RehearsedComputer computer, string epoch) => Path.Combine(computer.Epochs.Root, epoch, "app", Guardian);
    private static string EarlierEpoch(RehearsedComputer computer) =>
        Path.GetFileName(Path.GetDirectoryName(Directory.EnumerateFiles(computer.Epochs.Root, "Retired.bin", SearchOption.AllDirectories).First()))!;

    // What the Service writes before it starts a guardian. It renames the file
    // once that guardian's work is done. Without a running Service it is stale.
    internal static string Reserve(RehearsedComputer computer)
    {
        string path = Path.Combine(computer.GuardianStore, "pending.json");
        Directory.CreateDirectory(computer.GuardianStore);
        File.WriteAllText(path, ReservationText(computer));
        return path;
    }

    private static string ReservationText(RehearsedComputer computer, long laterBy = 0) => JsonSerializer.Serialize(new
    {
        OperationId = Guid.NewGuid(),
        ServicePid = computer.Windows.RunningProcessId ?? 1,
        ServiceStartUtcTicks = (computer.Windows.RunningSinceUtc?.Ticks ?? 1) + laterBy,
    });

    // A computer on which the command makes sense, with an epoch before the
    // current one. A first install over the managed version comes after a
    // native version that was replaced.
    internal static async Task PrepareAsync(RehearsedComputer computer, string command)
    {
        await computer.InstallNativeAsync('b', guardian: true);
        Assert.Equal(0, command == "install" ? await computer.InstallManagedAsync("managed 1", SetupBuild.WithNativeSupport) : await computer.InstallNativeAsync('c', guardian: true));
    }

    internal static Task<int> RunAsync(RehearsedComputer computer, string command) => command switch
    {
        "install" or "update" => computer.InstallNativeAsync('d', guardian: true),
        "repair" => computer.InstallNativeAsync('c', guardian: true),
        "return to managed" => computer.InstallManagedAsync("managed 2", SetupBuild.WithNativeSupport),
        "managed update" => computer.InstallManagedAsync("managed 2"),
        "uninstall" => computer.UninstallAsync(),
        "uninstall and remove data" => computer.UninstallAsync(removeData: true),
        _ => throw new ArgumentOutOfRangeException(nameof(command)),
    };

    internal static void RequireDone(RehearsedComputer computer, string command)
    {
        LaptopOwner owner = command.StartsWith("uninstall", StringComparison.Ordinal) ? LaptopOwner.None
            : command == "return to managed" ? LaptopOwner.Managed : LaptopOwner.Native;
        computer.RequireOwner(owner, running: owner != LaptopOwner.None);
        Assert.Equal(owner == LaptopOwner.None ? [] : ["OpenBlade"], computer.ProgramFilesEntries());
    }
}
#endif
