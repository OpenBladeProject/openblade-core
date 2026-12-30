#if OPENBLADE_NATIVE_PACKAGE_TESTS
using OpenBlade.Deployment.Tests;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Setup.Tests;

// What the native Service leaves standing when it ends: unconfirmed one-shot
// laptop controls and the keyboard in Driver mode. The real Setup hands it to
// the managed version, whatever ended the Service. A later native version follows
// once managed took it over, if that version can open the records.
public sealed class NativeStandingRehearsalTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    public static TheoryData<string, string> Ends()
    {
        var data = new TheoryData<string, string>();
        foreach (string command in new[] { "managed", "uninstall", "uninstall and remove data" })
        { foreach (string end in new[] { "clean", "refused", "crash" }) { data.Add(command, end); } }
        return data;
    }

    private static async Task<RehearsedComputer> ComputerAsync()
    {
        var computer = new RehearsedComputer();
        await computer.InstallManagedAsync("managed 1");
        computer.Windows.Stop();
        Assert.Equal(0, await computer.InstallNativeAfterHandoffAsync());
        computer.RequireOwner(LaptopOwner.Native);
        return computer;
    }

    [Theory]
    [MemberData(nameof(Ends))]
    public async Task StandingStateIsHandedToTheManagedService(string command, string end)
    {
        using var computer = await ComputerAsync();
        string epoch = computer.Selected!.Epoch;
        var left = computer.Windows.LeaveStanding(end);

        if (command != "managed") { Assert.Equal(0, await computer.UninstallAsync(removeData: command != "uninstall")); }
        Assert.Equal(0, await computer.InstallManagedAsync("managed 2", SetupBuild.WithNativeSupport));

        computer.RequireOwner(LaptopOwner.Managed);
        Assert.Equal(NativeEpochPhase.Retired, computer.Selected!.Phase);
        computer.Windows.Stop();
        using var managed = computer.StartManaged();
        string commitment = Assert.Single(managed.NativeHandbacks.Commitments, pair => pair.Key == epoch).Value;
        var handback = WindowsNativeHandback.Parse(File.ReadAllBytes(Path.Combine(computer.Epochs.Root, epoch, "handback.json"))).Handback;
        Assert.Equal((commitment, left, end == "crash"), (handback.Commitment, handback.Standing, handback.HasRunItems));
    }

    // A repair installs the same build again and an upgrade another one. Setup
    // says what stands in the way before it touches the Service, the files or the
    // store, and the way back it leaves open still works.
    [Theory]
    [InlineData('b', "running")]
    [InlineData('c', "running")]
    [InlineData('b', "clean")]
    [InlineData('c', "crash")]
    public async Task ARepairOrUpgradeOverStandingStateIsRefusedBeforeAnythingChanges(char build, string end)
    {
        using var computer = await ComputerAsync();
        _ = computer.Windows.LeaveStanding(end);
        var (windows, files, store) = (computer.Windows.State, computer.InstalledFiles(), Store(computer));

        var refused = await Assert.ThrowsAsync<NativeRecoveryException>(() => InstallMailboxBuildAsync(computer, build));

        Assert.Equal(NativeRecoveryReason.FirmwareOwnerUnresolved, refused.Reason);
        Assert.Contains("which this native version cannot open. It was not installed", refused.Message, StringComparison.Ordinal);
        Assert.Equal(windows, computer.Windows.State);
        Assert.Equal(files, computer.InstalledFiles());
        Assert.Equal(store, Store(computer));
        if (end == "running") { return; }
        Assert.Equal(0, await computer.UninstallAsync());
        computer.RequireOwner(LaptopOwner.None, running: false);
    }

    // A build without a mailbox role never opens the records. It repairs over them,
    // and managed still gets what the first version left, once.
    [Theory]
    [InlineData("clean")]
    [InlineData("crash")]
    public async Task ABuildWithoutAMailboxRoleRepairsOverStandingState(string end)
    {
        using var computer = await ComputerAsync();
        string first = computer.Selected!.Epoch;
        var left = computer.Windows.LeaveStanding(end);

        Assert.Equal(0, await computer.InstallNativeAsync('c'));

        computer.RequireOwner(LaptopOwner.Native);
        Assert.NotEqual(first, computer.Selected!.Epoch);
        Assert.Equal(0, await computer.InstallManagedAsync("managed 2", SetupBuild.WithNativeSupport));
        computer.RequireOwner(LaptopOwner.Managed);
        computer.Windows.Stop();
        using var managed = computer.StartManaged();
        Assert.Equal([first], managed.NativeHandbacks.Commitments.Select(pair => pair.Key));
        Assert.Equal(left, WindowsNativeHandback.Parse(File.ReadAllBytes(Path.Combine(computer.Epochs.Root, first, "handback.json"))).Handback.Standing);
    }

    private static Task<int> InstallMailboxBuildAsync(RehearsedComputer computer, char build) =>
        build == 'b' ? computer.InstallNativeAfterHandoffAsync() : computer.InstallLaterNativeAsync(package => package);

    // Native, managed, native, managed: the later version waits until managed took
    // over what the first left open, and the managed version keeps running then.
    // What it took over does not come back.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task ALaterNativeVersionFollowsOnceManagedTookOver(bool names)
    {
        using var computer = await ComputerAsync();
        string first = computer.Selected!.Epoch;
        _ = computer.Windows.LeaveStanding("clean");
        Assert.Equal(0, await computer.InstallManagedAsync("managed 2", SetupBuild.WithNativeSupport));
        computer.Windows.Stop();
        using (computer.StartManaged()) { }
        Func<IAuthenticatedNativePackage, IAuthenticatedNativePackage> build = names ? NativeHandbackTests.ReadsBothRecords : package => package;
        var (windows, files, store) = (computer.Windows.State, computer.InstalledFiles(), Store(computer));

        var refused = await Assert.ThrowsAsync<NativeRecoveryException>(() => computer.InstallLaterNativeAsync(build));

        Assert.Contains(names ? "has not confirmed an earlier one-time laptop-control change" : "which this native version cannot open", refused.Message, StringComparison.Ordinal);
        Assert.Equal(windows, computer.Windows.State);
        Assert.Equal(files, computer.InstalledFiles());
        Assert.Equal(store, Store(computer));
        computer.RequireOwner(LaptopOwner.Managed, running: false);

        NativeHandbackTests.FinishStanding(computer.Epochs, first, NativeHandbackResolution.OneShotKey, NativeHandbackResolution.DriverModeKey);
        if (!names)
        {
            await Assert.ThrowsAsync<NativeRecoveryException>(() => computer.InstallLaterNativeAsync(build));
            computer.RequireOwner(LaptopOwner.Managed, running: false);
            return;
        }
        Assert.Equal(0, await computer.InstallLaterNativeAsync(build));
        computer.RequireOwner(LaptopOwner.Native);
        string next = computer.Selected!.Epoch;
        Assert.NotEqual(first, next);
        // It ends before it opened a run, so managed is bound to the first one's
        // handback, which it finished.
        computer.Windows.Stop(records: false);
        Assert.Equal(0, await computer.InstallManagedAsync("managed 3", SetupBuild.WithNativeSupport));
        computer.Windows.Stop();
        using var managed = computer.StartManaged();
        Assert.Equal([first], managed.NativeHandbacks.Commitments.Select(pair => pair.Key));
        Assert.False(File.Exists(Path.Combine(computer.Epochs.Root, next, "handback.json")));
    }

    // A torn record is unknown, so no version replaces or removes the native one.
    [Theory]
    [InlineData("managed")]
    [InlineData("uninstall")]
    [InlineData("upgrade")]
    public async Task ATornRecordKeepsTheNativeVersion(string command)
    {
        using var computer = await ComputerAsync();
        _ = computer.Windows.LeaveStanding("clean");
        string record = Path.Combine(computer.Epochs.Root, "owner", WindowsNativeOneShotHistory.Record.Name);
        File.WriteAllBytes(record, File.ReadAllBytes(record)[..^9]);
        var (service, files, store) = (computer.Windows.ServicePath, computer.InstalledFiles(), Store(computer));

        var refused = await Assert.ThrowsAnyAsync<Exception>(() => command switch
        {
            "managed" => computer.InstallManagedAsync("managed 2", SetupBuild.WithNativeSupport),
            "upgrade" => InstallMailboxBuildAsync(computer, 'c'),
            _ => computer.UninstallAsync(),
        });

        // A build that would open the record is refused over any, readable or not.
        Assert.Contains(command == "upgrade" ? "which this native version cannot open. It was not installed and nothing was changed. Keep using the installed version."
            : "The native service's one-time laptop-control record", refused.ToString(), StringComparison.Ordinal);
        Assert.Equal(service, computer.Windows.ServicePath);
        Assert.Equal(files, computer.InstalledFiles());
        Assert.Equal(store, Store(computer));
        Assert.Equal(NativeEpochPhase.Committed, computer.Selected!.Phase);
    }

    private static Dictionary<string, string> Store(RehearsedComputer computer) =>
        Directory.EnumerateFiles(computer.Epochs.Root, "*", SearchOption.AllDirectories)
            .ToDictionary(path => Path.GetRelativePath(computer.Epochs.Root, path), path => Convert.ToHexString(File.ReadAllBytes(path)));
}
#endif
