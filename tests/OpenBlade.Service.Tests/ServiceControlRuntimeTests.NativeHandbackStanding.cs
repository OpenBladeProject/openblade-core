using System.Text;
using System.Text.Json;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// What the last native owner left standing (a schema 2 record): reported, or
// taken into managed's own one-shot recovery record. None of it writes to the
// laptop; the ordinary read-only reconciliation decides about the one-shots.
public sealed partial class ServiceControlRuntimeTests
{
    private static readonly NativeHandbackItem LeftHyperBoost = HandbackItem("hyperBoost", 5);
    private static readonly NativeHandbackOneShot LeftOneShot = new(LaptopIdentity, StartupAnimation: false, FunctionKeyPrimary: 1, GamingMode: true);
    private static readonly ApplyOneShotLaptopControl LeftAnimation = new(OneShotLaptopControl.StartupAnimation, Enabled: false);
    private static readonly ApplyOneShotLaptopControl LeftFunctionKeys = new(OneShotLaptopControl.FunctionKeyPrimary, FunctionKeyMode: FunctionKeyPrimaryMode.MultimediaKeys);
    private static readonly ApplyOneShotLaptopControl LeftGamingMode = new(OneShotLaptopControl.GamingMode, Enabled: true);
    private static readonly ConfirmedDeviceState SettledState = new(PerformancePreset.Balanced, FanMode.Automatic, ConfirmedBattery(80), LightingSettingsFactory.Off());

    private static WindowsNativeHandback Left(NativeHandbackOneShot? oneShot = null, NativeDriverModeState? driverMode = null, NativeHandbackItem? hyperBoost = null) =>
        new(HandbackEpoch, null, null, null, null, null) { Standing = new(oneShot, driverMode, hyperBoost) };

    private LaptopControlPendingStore ManagedOneShots() => new(Path.Combine(directory, "laptop-control-pending.json"));

    // The production start over a clean native Stop: no recovery is claimed.
    private async Task<TestContext> StartAfterCleanStopAsync(NativeHandbackStore store, ConfirmedDeviceState confirmed, Action<TestContext>? arrange = null)
    {
        Directory.CreateDirectory(directory);
        var (context, _) = await StartProductionHandbackAsync(store, confirmed, arrange: arrange);
        Assert.False(context.Runtime.NativeHandbackRecoveryPending);
        return context;
    }

    // The vector Setup's tests pin: the same bytes are read here, so the two
    // sides cannot drift apart.
    [Theory]
    [InlineData("afterCrash")]
    [InlineData("afterCleanStop")]
    public void NativeHandback_StoreReadsTheSchemaTwoKnownAnswer(string name)
    {
        using var vector = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "native-handback-record-v2.json")));
        JsonElement v = vector.RootElement.GetProperty(name);
        byte[] record = Encoding.UTF8.GetBytes(v.GetProperty("record").GetString()!);
        WindowsNativeHandback handback = WindowsNativeHandback.Parse(record).Handback;
        WindowsNativeEpochFiles files = HandbackFiles();
        Directory.CreateDirectory(Path.Combine(files.Root, handback.Epoch));
        files.Publish(WindowsNativeHandbackStorage.RecordPath(files, handback.Epoch), record);

        NativeHandbackAdoption adoption = StoreFor(files, new Dictionary<string, string> { [handback.Epoch] = v.GetProperty("history").GetString()! }).Load();

        Assert.Null(adoption.Failure);
        Assert.Equal(new NativeHandbackInheritance(handback.Epoch, v.GetProperty("commitment").GetString()!, handback.Standing), adoption.Inheritance);
        bool crashed = name == "afterCrash";
        Assert.Equal(crashed ? ["pending"] : [], adoption.Obligations.Select(o => o.Key));
        Assert.Equal(crashed, adoption.RequiresRecovery);
        Assert.Equal(crashed ? new NativeHandbackOneShot(LaptopIdentity, false, 1, true) : new(LaptopIdentity, null, null, true), adoption.Inheritance!.Standing.OneShot);
        Assert.Equal(crashed ? NativeDriverModeState.Owned : NativeDriverModeState.ReleaseIntent, adoption.Inheritance.Standing.DriverMode);
        Assert.Equal(crashed, adoption.Inheritance.Standing.OwnedHyperBoost is not null);
    }

    [Fact]
    public async Task NativeHandback_LeftHyperBoostIsReportedOnceAndLeftOn()
    {
        WindowsNativeHandback record = Left(hyperBoost: LeftHyperBoost);
        NativeHandbackStore store = HandbackStore(record, out WindowsNativeEpochFiles files);
        TestContext context = await StartAfterCleanStopAsync(store, SettledState with { HyperBoostActive = true });
        await ActivateAndTickAsync(context);

        // The profile's thermal part waits while HyperBoost is on; its lighting does not.
        Assert.Equal((0, 0, 0), (context.Device.PerformanceSetCalls, context.Device.HyperBoostSetCalls, context.Device.FanSetCalls));
        Assert.True(HistoryHas(context, "The previous native service may have left HyperBoost on. OpenBlade did not change it; turn it off if you don't need it."));
        Assert.Equal("reported", Outcome(files, "ownedHyperBoost"));
        Assert.Null(StoreFor(files, Bound(record)).Load().Inheritance);
    }

    [Theory]
    [InlineData("AcquireIntent")]
    [InlineData("Owned")]
    [InlineData("ReleaseIntent")]
    public async Task NativeHandback_LeftDriverModeIsReportedOnce(string state)
    {
        WindowsNativeHandback record = Left(driverMode: Enum.Parse<NativeDriverModeState>(state));
        NativeHandbackStore store = HandbackStore(record, out WindowsNativeEpochFiles files);
        TestContext context = await StartAfterCleanStopAsync(store, SettledState);

        AssertNoHardwareWrite(context);
        Assert.True(HistoryHas(context, "The previous native service may have left the keyboard in Driver mode. OpenBlade reads the keyboard mode before it changes it."));
        Assert.Equal("reported", Outcome(files, "driverMode"));
        Assert.Null(StoreFor(files, Bound(record)).Load().Inheritance);
    }

    // Each entry joins managed's record before anything is read. The reading that
    // follows removes the entry it confirms and keeps the other as an answered
    // request, which is not sent again.
    [Fact]
    public async Task NativeHandback_LeftOneShotsAreImportedReadAndNeverSent()
    {
        WindowsNativeHandback record = Left(LeftOneShot);
        NativeHandbackStore store = HandbackStore(record, out WindowsNativeEpochFiles files);
        LaptopControlPendingStore pending = ManagedOneShots();
        TestContext context = await StartAfterCleanStopAsync(store, SettledState, arrange: context =>
        {
            context.Device.StartupAnimationEnabled = true;
            context.Device.FunctionKeyPrimary = FunctionKeyPrimaryMode.MultimediaKeys;
        });

        // Gaming mode cannot be read yet, so it alone still pauses writes.
        Assert.Equal([new(LeftAnimation, false), new(LeftGamingMode, true)], pending.Load().Document!.Entries.OrderBy(entry => entry.Requested.Control));
        Assert.Equal(LaptopIdentity, pending.Load().Document!.Identity);
        Assert.Equal("imported", Outcome(files, "oneShot"));
        Assert.True(context.Runtime.GetStatus().WritesBlocked);

        context.Device.GamingModeEnabled = true;
        await context.Runtime.ObserveAsync(CancellationToken.None);
        await ActivateAndTickAsync(context);

        Assert.Equal([new LaptopControlPendingEntry(LeftAnimation, false)], pending.Load().Document!.Entries);
        Assert.Equal(0, context.Device.OneShotSetCalls);
        Assert.False(context.Runtime.GetStatus().WritesBlocked);
        Assert.Null(StoreFor(files, Bound(record)).Load().Inheritance);
    }

    // The import is saved before it is resolved. A stop between the two repeats
    // it over a record that already holds every entry, or over what a reading
    // made of them since.
    [Fact]
    public async Task NativeHandback_OneShotImportIsSafeToRepeat()
    {
        WindowsNativeHandback record = Left(LeftOneShot);
        NativeHandbackStore store = HandbackStore(record, out WindowsNativeEpochFiles files);
        LaptopControlPendingStore pending = ManagedOneShots();
        Directory.CreateDirectory(directory);
        string resolution = WindowsNativeHandbackStorage.ResolutionPath(files, HandbackEpoch);
        TestContext context = CreateContext(providerAvailable: true, initialize: false, nativeHandbackStore: store);
        context.Device.ConfirmedState = SettledState;
        context.Device.StartupAnimationEnabled = context.Device.GamingModeEnabled = true;
        context.Device.FunctionKeyPrimary = FunctionKeyPrimaryMode.MultimediaKeys;
        Assert.False(context.Runtime.NativeHandbackRecoveryPending);
        // Nothing can be published at the resolution path.
        Directory.CreateDirectory(resolution);
        context.Runtime.Initialize(await context.Store.LoadAsync(CancellationToken.None), PowerSource.PluggedIn,
            PersistentOverrideState.Empty, recoveringUnexpectedExit: false, recoveringManagedRun: false);
        await context.Runtime.ObserveAsync(CancellationToken.None);

        // Saved and still blocking: nothing is read before the import is resolved.
        LaptopControlPendingEntry[] imported = [new(LeftAnimation, true), new(LeftFunctionKeys, true), new(LeftGamingMode, true)];
        Assert.Equal(imported, pending.Load().Document!.Entries);
        Assert.True(context.Runtime.GetStatus().WritesBlocked);
        string saved = pending.Load().Sha256!;
        await context.Runtime.ObserveAsync(CancellationToken.None);
        Assert.Equal(saved, pending.Load().Sha256);

        // The next start finds the same record and the same unresolved item.
        // Until that is resolved, no request of managed is submitted or saved, the
        // user's own included, so the repeat cannot replace a newer one.
        Directory.Delete(resolution);
        var restarted = new LaptopControlExecutor(pending);
        int resolved = 0;
        bool published = false;
        restarted.AdoptNative(new(LeftOneShot, () => { resolved++; return published; }));
        await restarted.ReconcileAsync(context.Device, LaptopIdentity, CancellationToken.None);
        foreach (bool explicitRequest in new[] { true, false })
        {
            LaptopControlApplyOutcome outcome = await restarted.ExecuteAsync(context.Device, LaptopIdentity, LeftAnimation with { Enabled = true }, explicitRequest, static () => true, CancellationToken.None);
            Assert.Equal(ControlOperationStatus.Blocked, outcome.Result.Status);
        }
        Assert.Equal(saved, pending.Load().Sha256);
        published = true;
        await restarted.ReconcileAsync(context.Device, LaptopIdentity, CancellationToken.None);

        Assert.Equal(2, resolved);
        Assert.False(restarted.RequiresReconciliation);
        Assert.Equal([new LaptopControlPendingEntry(LeftAnimation, false)], pending.Load().Document!.Entries);
        Assert.Equal(0, context.Device.OneShotSetCalls);
    }

    // Managed kept its own entry for a control before native took the laptop over,
    // answered or not, for the same value or the other one. Native's request is the
    // newer one, so the entry becomes it and waits for a reading. The profile asks
    // for that same value and sends it neither before the reading nor after one that
    // finds the other value.
    [Theory]
    [InlineData(FunctionKeyPrimaryMode.FunctionKeys, true)]
    [InlineData(FunctionKeyPrimaryMode.FunctionKeys, false)]
    [InlineData(FunctionKeyPrimaryMode.MultimediaKeys, true)]
    [InlineData(FunctionKeyPrimaryMode.MultimediaKeys, false)]
    public async Task NativeHandback_NativesNewerOneShotReplacesManagedsEntryAndIsNotSentAgain(FunctionKeyPrimaryMode managedMode, bool uncertain)
    {
        Directory.CreateDirectory(directory);
        LaptopControlPendingStore pending = ManagedOneShots();
        var microphone = new LaptopControlPendingEntry(new(OneShotLaptopControl.MicrophoneMuteIndicator, Enabled: true), false);
        Assert.True(await pending.TrySaveAsync(null, new(1, "PRIOR", LaptopIdentity,
            [microphone, new(LeftFunctionKeys with { FunctionKeyMode = managedMode }, uncertain)]), CancellationToken.None));
        NativeHandbackStore store = HandbackStore(Left(new NativeHandbackOneShot(LaptopIdentity, null, FunctionKeyPrimary: 1, null)), out _);
        TestContext context = CreateContext(providerAvailable: true, initialize: false, nativeHandbackStore: store,
            profileValidator: ProfileSetValidator.CreateForDeviceCapabilities(HandbackCapabilities));
        context.Device.ConfirmedState = SettledState;
        context.Device.Capabilities = HandbackCapabilities with { OneShotLaptopControls = new HashSet<OneShotLaptopControl> { OneShotLaptopControl.FunctionKeyPrimary } };
        context.Runtime.Initialize(await context.Store.LoadAsync(CancellationToken.None), PowerSource.PluggedIn,
            PersistentOverrideState.Empty, recoveringUnexpectedExit: false, recoveringManagedRun: false);
        await context.Runtime.ObserveAsync(CancellationToken.None);
        ProfileSet profiles = context.Runtime.GetStatus().Profiles;
        var asked = new LaptopBehaviorProfileSettings(null, FunctionKeyPrimaryMode.MultimediaKeys, null);
        await context.Runtime.UpdateProfilesAsync(profiles with
        {
            UsbC = profiles.UsbC with { LaptopBehavior = asked },
            Battery = profiles.Battery with { LaptopBehavior = asked },
        }, CancellationToken.None);
        async Task ProfileAsksForItAsync(PowerSource source)
        {
            context.Telemetry.Current = CreateTelemetry(source);
            await context.Runtime.HandlePowerSourceChangedAsync(CancellationToken.None);
            Assert.Equal(source, context.Runtime.GetStatus().ActivePowerSource);
        }

        await ProfileAsksForItAsync(PowerSource.Battery);
        Assert.Equal([microphone, new(LeftFunctionKeys, true)], pending.Load().Document!.Entries);
        Assert.Equal("PRIOR", pending.Load().Document!.Machine);
        Assert.True(context.Runtime.GetStatus().WritesBlocked);
        Assert.Equal(0, context.Device.OneShotSetCalls);

        context.Device.FunctionKeyPrimary = FunctionKeyPrimaryMode.FunctionKeys;
        await context.Runtime.ObserveAsync(CancellationToken.None);
        await ProfileAsksForItAsync(PowerSource.UsbC);
        Assert.Equal([microphone, new(LeftFunctionKeys, false)], pending.Load().Document!.Entries);
        Assert.False(context.Runtime.GetStatus().WritesBlocked);
        Assert.Contains("will not be reapplied automatically", context.Runtime.GetStatus().Message, StringComparison.Ordinal);
        Assert.Equal(0, context.Device.OneShotSetCalls);
    }

    // Write-only entries of another laptop can never be answered, so the import
    // does not wait for them.
    [Fact]
    public async Task NativeHandback_WriteOnlyEntriesOfAnotherLaptopDoNotStopTheImport()
    {
        Directory.CreateDirectory(directory);
        LaptopControlPendingStore pending = ManagedOneShots();
        Assert.True(await pending.TrySaveAsync(null, new(1, "PRIOR", "RZ09-0528|1532:02C6",
            [new(new(OneShotLaptopControl.MicrophoneMuteIndicator, Enabled: true), false)]), CancellationToken.None));
        var executor = new LaptopControlExecutor(pending);
        int resolved = 0;
        executor.AdoptNative(new(new(LaptopIdentity, null, FunctionKeyPrimary: 1, null), () => { resolved++; return true; }));

        await executor.ReconcileAsync(new CountingBladeDevice(), LaptopIdentity, CancellationToken.None);

        LaptopControlPendingDocument document = pending.Load().Document!;
        Assert.Equal((LaptopIdentity, 1), (document.Identity, resolved));
        Assert.Equal([new LaptopControlPendingEntry(LeftFunctionKeys, true)], document.Entries);
    }

    // An import that cannot be saved drops nothing on either side: the item stays
    // unresolved and control writes stay paused.
    [Theory]
    [InlineData("another laptop")]
    [InlineData("damaged record")]
    [InlineData("no storage")]
    [InlineData("unwritable storage")]
    public async Task NativeHandback_OneShotImportThatCannotBeSavedStaysPending(string fault)
    {
        Directory.CreateDirectory(directory);
        string path = Path.Combine(directory, "laptop-control-pending.json");
        var pending = new LaptopControlPendingStore(path);
        if (fault == "another laptop") { Assert.True(await pending.TrySaveAsync(null, new(1, "PRIOR", "RZ09-0528|1532:02C6", [new(LeftGamingMode, true)]), CancellationToken.None)); }
        if (fault == "damaged record") { File.WriteAllText(path, "{"); }
        if (fault == "unwritable storage") { File.WriteAllText(path, ""); pending = new(Path.Combine(path, "pending.json")); }
        byte[]? before = File.Exists(path) ? File.ReadAllBytes(path) : null;
        var executor = new LaptopControlExecutor(fault == "no storage" ? null : pending);
        int resolved = 0;
        executor.AdoptNative(new(LeftOneShot, () => { resolved++; return true; }));
        var device = new CountingBladeDevice { StartupAnimationEnabled = false, GamingModeEnabled = true, FunctionKeyPrimary = FunctionKeyPrimaryMode.MultimediaKeys };

        await executor.ReconcileAsync(device, LaptopIdentity, CancellationToken.None);
        LaptopControlApplyOutcome outcome = await executor.ExecuteAsync(device, LaptopIdentity, LeftGamingMode, true, static () => true, CancellationToken.None);

        Assert.True(executor.RequiresReconciliation);
        Assert.Equal(ControlOperationStatus.Blocked, outcome.Result.Status);
        Assert.Equal((0, 0), (resolved, device.OneShotSetCalls));
        Assert.Equal(before, File.Exists(path) ? File.ReadAllBytes(path) : null);
    }

    // With evidence that cannot be read, nobody knows which one-shots are open. They
    // stay paused for the whole run by a rule of their own: a later start may read
    // the evidence, and native's request must then still be the newer one.
    [Fact]
    public async Task NativeHandback_UnreadableRecordPausesOneShotWritesToo()
    {
        WindowsNativeHandback record = Left(LeftOneShot);
        WindowsNativeEpochFiles files = HandbackFiles(record);
        string path = WindowsNativeHandbackStorage.RecordPath(files, HandbackEpoch);
        File.WriteAllText(path, File.ReadAllText(path).Replace("\"schema\":2", "\"schema\":3", StringComparison.Ordinal));
        TestContext context = await StartWithHandbackAsync(StoreFor(files, Bound(record)), SettledState);
        context.Device.Capabilities = context.Device.Capabilities with { OneShotLaptopControls = new HashSet<OneShotLaptopControl> { OneShotLaptopControl.GamingMode } };
        await context.Runtime.ObserveAsync(CancellationToken.None);

        ControlOperationResult result = await context.Runtime.ApplyOneShotLaptopControlAsync(LeftGamingMode, CancellationToken.None);

        Assert.Equal(ControlOperationStatus.Blocked, result.Status);
        Assert.True(HistoryContains(context, "has schema 3, which this version of OpenBlade cannot read"));
        Assert.Equal((0, 0), (context.Device.OneShotSetCalls, context.Device.TotalSetterCalls));
        Assert.False(File.Exists(WindowsNativeHandbackStorage.ResolutionPath(files, HandbackEpoch)));

        Assert.Contains("cannot read what the previous native service left", result.Message, StringComparison.Ordinal);

        LaptopControlPendingStore pending = ManagedOneShots();
        var executor = new LaptopControlExecutor(pending);
        executor.AdoptUnreadableNative();
        foreach (bool explicitRequest in new[] { true, false })
        {
            LaptopControlApplyOutcome outcome = await executor.ExecuteAsync(context.Device, LaptopIdentity, LeftGamingMode, explicitRequest, static () => true, CancellationToken.None);
            Assert.Equal((ControlOperationStatus.Blocked, false), (outcome.Result.Status, outcome.StopFurtherWrites));
        }
        Assert.Null(pending.Load().Document);
        Assert.Equal(0, context.Device.OneShotSetCalls);
    }

    // Only the last generation can hand anything back, standing state included.
    [Fact]
    public void NativeHandback_StandingStateBesideAnotherGenerationIsUnknown()
    {
        WindowsNativeHandback record = Left(LeftOneShot);
        WindowsNativeHandback other = PendingHandback(HandbackItem("performance", 2, performance: "Balanced"), new string('b', 32));
        NativeHandbackAdoption adoption = StoreFor(HandbackFiles(record, other), new Dictionary<string, string>
        { [record.Epoch] = record.Commitment, [other.Epoch] = other.Commitment }).Load();

        Assert.Contains("More than one native generation", adoption.Failure, StringComparison.Ordinal);
        Assert.Null(adoption.Inheritance);
    }

    // One resolution holds the items of the run and the standing state. Each key
    // takes only the outcomes it can have, and a schema 1 resolution beside a
    // schema 2 record is not this record's.
    [Fact]
    public void NativeHandback_StandingItemsResolveOnlyToTheirOwnOutcome()
    {
        WindowsNativeHandback record = Left(LeftOneShot, NativeDriverModeState.Owned) with { Pending = HandbackItem("performance", 2, performance: "Balanced") };
        NativeHandbackStore store = HandbackStore(record, out WindowsNativeEpochFiles files);
        string commitment = record.RecordCommitment([]);
        bool Resolve(string outcome, params string[] keys) => store.TryResolve(new(HandbackEpoch, commitment, keys, null, false), outcome);

        Assert.False(Resolve("reported", "oneShot"));
        Assert.False(Resolve("imported", "driverMode"));
        Assert.False(Resolve("imported", "pending"));
        Assert.False(Resolve("matched", "driverMode"));
        Assert.False(Resolve("reported", "ownedHyperBoost"));
        Assert.False(Resolve("reported"));
        Assert.False(File.Exists(WindowsNativeHandbackStorage.ResolutionPath(files, HandbackEpoch)));

        Assert.True(Resolve("imported", "oneShot"));
        Assert.Equal(new NativeHandbackStanding(null, NativeDriverModeState.Owned, null), store.Load().Inheritance!.Standing);
        Assert.True(Resolve("matched", "pending"));
        Assert.True(Resolve("reported", "driverMode"));
        Assert.Equal(("matched", "imported", "reported"), (Outcome(files, "pending"), Outcome(files, "oneShot"), Outcome(files, "driverMode")));
        NativeHandbackAdoption settled = store.Load();
        Assert.Equal((null, null, 0), (settled.Failure, settled.Inheritance, settled.Obligations.Count));

        foreach (string[] other in new string[][]
        {
            ["OpenBlade.NativeHandbackResolution.v1", HandbackEpoch, commitment, "matched", "-", "-", "-"],
            ["OpenBlade.NativeHandbackResolution.v2", HandbackEpoch, commitment, "matched", "-", "-", "-", "reported", "-", "-"],
            ["OpenBlade.NativeHandbackResolution.v2", HandbackEpoch, commitment, "matched", "-", "-", "-", "imported", "reported", "reported"],
        })
        {
            files.Publish(WindowsNativeHandbackStorage.ResolutionPath(files, HandbackEpoch), NativeCanonical.Lines(other[0], other[1..]), replace: true);
            NativeHandbackAdoption adoption = store.Load();
            Assert.NotNull(adoption.Failure);
            Assert.Null(adoption.Inheritance);
        }
    }
}
