using System.ComponentModel;
using System.Diagnostics;
using OpenBlade.Contracts;
using OpenBlade.Platform;

namespace OpenBlade.Tray.Tests;

public sealed class DiscreteGpuBlockViewModelTests
{
    private const string Game = @"C:\Games\game.exe";

    [Theory]
    [InlineData(false, DiscreteGpuBlockState.Unavailable, false)]
    [InlineData(true, DiscreteGpuBlockState.Unavailable, true)]
    [InlineData(false, DiscreteGpuBlockState.Off, true)]
    public async Task Row_IsHiddenOnlyWithoutADriverAndWithoutASavedSetting(
        bool enabled, DiscreteGpuBlockState state, bool visible)
    {
        var client = new Client { Status = new(new() { Enabled = enabled }, state) };
        DiscreteGpuBlockViewModel model = Create(client);
        Assert.False(model.IsVisible);

        await model.RefreshAsync(CancellationToken.None);

        Assert.Equal(visible, model.IsVisible);
        Assert.Equal(enabled, model.IsOn);
    }

    [Fact]
    public async Task Changes_SendTheWholeSettingAndNotifyEveryProperty()
    {
        var client = new Client();
        DiscreteGpuBlockViewModel model = Create(client);
        await model.RefreshAsync(CancellationToken.None);
        var changed = new HashSet<string?>();
        model.PropertyChanged += (_, args) => changed.Add(args.PropertyName);

        await model.SetEnabledAsync(true);
        await model.AddAppAsync(@"C:\Games\.\game.exe");
        await model.AddAppAsync(Game.ToUpperInvariant());

        Assert.Equal(2, client.Writes);
        Assert.True(client.Status.Settings.Enabled);
        Assert.Equal([Game], client.Status.Settings.AllowedApps);
        Assert.Equal(new DiscreteGpuAllowedApp("game", Game), Assert.Single(model.AllowedApps));
        Assert.Superset(new HashSet<string?>
        {
            nameof(model.IsVisible), nameof(model.IsOn), nameof(model.CanEdit), nameof(model.CanAddApp),
            nameof(model.AllowedApps), nameof(model.StatusText),
        }, changed);

        await model.RemoveAppAsync(Game);
        Assert.Empty(model.AllowedApps);
        Assert.True(client.Status.Settings.Enabled);
    }

    [Fact]
    public async Task FailedChange_KeepsTheConfirmedSettingAndExplains()
    {
        var client = new Client { WriteFailure = new IOException("synthetic") };
        DiscreteGpuBlockViewModel model = Create(client);
        await model.RefreshAsync(CancellationToken.None);

        await model.SetEnabledAsync(true);

        Assert.False(model.IsOn);
        Assert.True(model.CanEdit);
        Assert.Equal("The GPU setting could not be changed. Try again.", model.StatusText);
        await model.RefreshAsync(CancellationToken.None);
        Assert.Equal("The GPU setting could not be changed. Try again.", model.StatusText);
    }

    [Fact]
    public async Task ReadStartedBeforeAChange_DoesNotPutTheOldSettingBack()
    {
        var client = new Client();
        DiscreteGpuBlockViewModel model = Create(client);
        await model.RefreshAsync(CancellationToken.None);
        client.HeldRead = new TaskCompletionSource<ControlOperationResult>();
        Task read = model.RefreshAsync(CancellationToken.None);

        await model.SetEnabledAsync(true);
        client.HeldRead.SetResult(Result(new(new(), DiscreteGpuBlockState.Off)));
        await read;

        Assert.True(model.IsOn);
    }

    [Fact]
    public async Task ReadAnsweredBeforeAnOverlappingChange_DoesNotPutTheOldSettingBack()
    {
        var client = new Client();
        DiscreteGpuBlockViewModel model = Create(client);
        await model.RefreshAsync(CancellationToken.None);
        client.HeldWrite = new TaskCompletionSource();
        Task write = model.SetEnabledAsync(true);
        client.HeldRead = new TaskCompletionSource<ControlOperationResult>();
        Task read = model.RefreshAsync(CancellationToken.None);

        client.HeldWrite.SetResult();
        await write;
        client.HeldRead.SetResult(Result(new(new(), DiscreteGpuBlockState.Off)));
        await read;

        Assert.True(model.IsOn);
    }

    [Fact]
    public async Task AllowedAppOpen_NamesTheApp()
    {
        var client = new Client
        {
            Status = new(new() { Enabled = true, AllowedApps = [Game] }, DiscreteGpuBlockState.AllowedAppOpen)
            { OpenAllowedApp = Game },
        };
        DiscreteGpuBlockViewModel model = Create(client);

        await model.RefreshAsync(CancellationToken.None);

        Assert.Equal("Paused while game is open.", model.StatusText);
    }

    [Fact]
    public async Task FileThatIsNotAProgram_IsRefusedWithoutAWrite()
    {
        var client = new Client();
        DiscreteGpuBlockViewModel model = Create(client);
        await model.RefreshAsync(CancellationToken.None);

        await model.AddAppAsync(@"C:\Games\readme.txt");

        Assert.Equal(0, client.Writes);
        Assert.Equal("This file can't be added. Choose a program file (.exe).", model.StatusText);
    }

    [Theory]
    [InlineData(DiscreteGpuParkState.Unsupported, false)]
    [InlineData(DiscreteGpuParkState.TrialRequired, true)]
    public async Task Methods_AreOfferedOnlyWhereParkingIsKnownToWork(DiscreteGpuParkState park, bool offered)
    {
        var client = new Client { Status = new(new(), DiscreteGpuBlockState.Off) { Park = park } };
        DiscreteGpuBlockViewModel model = Create(client);
        await model.RefreshAsync(CancellationToken.None);

        Assert.Equal(offered, model.ShowMethods);
        // Blocking apps is the default everywhere.
        Assert.Equal(DiscreteGpuMethod.BlockApps, model.SelectedMethod.Value);
        Assert.True(model.UsesBlock);
        Assert.False(model.ShowPark);
        Assert.False(model.CanTryPark);
        Assert.Equal("Off", model.StatusText);
    }

    [Fact]
    public async Task Park_NeedsAPassedTrialAndThenRunsOnlyWhenAsked()
    {
        var client = new Client { Park = DiscreteGpuParkState.TrialRequired };
        var launcher = new Launcher();
        DiscreteGpuBlockViewModel model = Create(client, launcher);
        await model.RefreshAsync(CancellationToken.None);

        await model.SetMethodAsync(DiscreteGpuMethod.Park);
        Assert.Equal(DiscreteGpuMethod.Park, client.Status.Settings.Method);
        Assert.True(model.CanTryPark);
        Assert.False(model.CanPark);
        await model.ParkAsync();
        Assert.Empty(launcher.Actions);

        launcher.Run = () => client.Park = DiscreteGpuParkState.Ready;
        await model.TryParkAsync();
        Assert.Equal("Parking saves power on this laptop. You can park the GPU now.", model.StatusText);
        Assert.True(model.CanPark);

        launcher.Run = () => client.Park = DiscreteGpuParkState.Parked;
        await model.ParkAsync();
        Assert.StartsWith("The NVIDIA GPU is parked.", model.StatusText, StringComparison.Ordinal);
        Assert.False(model.CanChooseMethod);
        Assert.False(model.ShowTryPark);
        Assert.True(model.CanBringGpuBack);

        launcher.Run = () => client.Park = DiscreteGpuParkState.Ready;
        await model.BringGpuBackAsync();
        Assert.Equal("Not parked. The NVIDIA GPU works as usual.", model.StatusText);
        Assert.Equal([GpuParkAction.Trial, GpuParkAction.Park, GpuParkAction.Restore], launcher.Actions);
    }

    [Fact]
    public async Task Trial_KeepsRefreshingAndAllowsNoSecondAction()
    {
        var client = new Client { Park = DiscreteGpuParkState.TrialRequired };
        var launcher = new Launcher { Held = new() };
        DiscreteGpuBlockViewModel model = Create(client, launcher);
        await model.RefreshAsync(CancellationToken.None);
        await model.SetMethodAsync(DiscreteGpuMethod.Park);

        Task trial = model.TryParkAsync();
        client.Park = DiscreteGpuParkState.Changing;
        await model.RefreshAsync(CancellationToken.None);
        await model.TryParkAsync();
        await model.BringGpuBackAsync();

        Assert.True(model.IsParkWorking);
        Assert.True(model.NeedsGpuBack);
        Assert.False(model.CanChooseMethod);
        Assert.StartsWith("Trying it.", model.StatusText, StringComparison.Ordinal);

        client.Park = DiscreteGpuParkState.TrialRequired;
        launcher.Held.SetResult(GpuParkOutcome.PluggedIn);
        await trial;
        Assert.Equal([GpuParkAction.Trial], launcher.Actions);
        Assert.Equal("Unplug the charger, then try again.", model.StatusText);
        Assert.False(model.IsParkWorking);
    }

    [Theory]
    [InlineData(GpuParkOutcome.Canceled, DiscreteGpuParkState.Parked, "The NVIDIA GPU is parked.")]
    [InlineData(GpuParkOutcome.Unavailable, DiscreteGpuParkState.Parked, "OpenBlade couldn't do this.")]
    [InlineData(GpuParkOutcome.RestartRequired, DiscreteGpuParkState.RestartRequired, "Restart Windows to finish")]
    [InlineData(GpuParkOutcome.RecoveryRequired, DiscreteGpuParkState.RecoveryRequired, "The NVIDIA GPU is not back yet.")]
    [InlineData(GpuParkOutcome.RecoveryRequired, DiscreteGpuParkState.Ready, "OpenBlade couldn't do this.")]
    public async Task ParkedGpu_StaysReachableWhateverTheMethodIs(
        GpuParkOutcome outcome, DiscreteGpuParkState after, string text)
    {
        // For example after the settings file was replaced: no driver, no saved setting, but a parked GPU.
        var client = new Client
        {
            Status = new(new(), DiscreteGpuBlockState.Unavailable),
            Park = DiscreteGpuParkState.Parked,
        };
        var launcher = new Launcher { Outcome = outcome, Run = () => client.Park = after };
        DiscreteGpuBlockViewModel model = Create(client, launcher);
        await model.RefreshAsync(CancellationToken.None);
        Assert.True(model.IsVisible);
        Assert.True(model.ShowPark);

        await model.BringGpuBackAsync();

        Assert.StartsWith(text, model.StatusText, StringComparison.Ordinal);
    }

    [Fact]
    public async Task Result_GoesAwayWhenTheGpuStateMovesOn()
    {
        var client = new Client { Park = DiscreteGpuParkState.Parked };
        DiscreteGpuBlockViewModel model = Create(client, new Launcher { Outcome = GpuParkOutcome.Unavailable });
        await model.RefreshAsync(CancellationToken.None);
        await model.BringGpuBackAsync();
        Assert.StartsWith("OpenBlade couldn't do this.", model.StatusText, StringComparison.Ordinal);

        client.Park = DiscreteGpuParkState.RestartRequired;
        await model.RefreshAsync(CancellationToken.None);

        Assert.StartsWith("Restart Windows to finish", model.StatusText, StringComparison.Ordinal);
    }

    [Fact]
    public async Task Launcher_RunsOnlyTheInstalledHelperAndReadsItsAnswer()
    {
        ProcessStartInfo start = GpuParkLauncher.CreateStartInfo(GpuParkAction.Park);
        Assert.Equal(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),
            "OpenBlade", "OpenBlade.GpuPark.exe"), start.FileName);
        Assert.Equal(("--park", "runas", true), (start.Arguments, start.Verb, start.UseShellExecute));
        Assert.Equal("--trial", GpuParkLauncher.CreateStartInfo(GpuParkAction.Trial).Arguments);
        Assert.Equal("--restore", GpuParkLauncher.CreateStartInfo(GpuParkAction.Restore).Arguments);

        async Task<GpuParkOutcome> Run(Func<int> exit) =>
            await new GpuParkLauncher(_ => Task.FromResult(exit())).RunAsync(GpuParkAction.Park);
        Assert.Equal(GpuParkOutcome.BatteryLow, await Run(() => 12));
        Assert.Equal(GpuParkOutcome.RecoveryRequired, await Run(() => unchecked((int)0xC0000005)));
        Assert.Equal(GpuParkOutcome.Canceled, await Run(() => throw new Win32Exception(1223)));
        Assert.Equal(GpuParkOutcome.Unavailable, await Run(() => throw new Win32Exception(2)));
    }

    private static DiscreteGpuBlockViewModel Create(Client client, IGpuParkLauncher? launcher = null) =>
        new(client, new InlineDispatcher(), parkLauncher: launcher ?? new Launcher());

    private static ControlOperationResult Result(DiscreteGpuBlockStatus status) =>
        new(ControlOperationStatus.Applied, "Done.") { DiscreteGpuBlock = status };

    private sealed class Launcher : IGpuParkLauncher
    {
        public GpuParkOutcome Outcome { get; init; }
        public Action? Run { get; set; }
        public TaskCompletionSource<GpuParkOutcome>? Held { get; init; }
        public List<GpuParkAction> Actions { get; } = [];

        public Task<GpuParkOutcome> RunAsync(GpuParkAction action)
        {
            Actions.Add(action);
            Run?.Invoke();
            return Held?.Task ?? Task.FromResult(Outcome);
        }
    }

    private sealed class InlineDispatcher : IUiDispatcher
    {
        public Task InvokeAsync(Action action, CancellationToken token)
        {
            action();
            return Task.CompletedTask;
        }
    }

    private sealed class Client : OpenBlade.Testing.UnavailableServiceClient, IServiceClient
    {
        public DiscreteGpuBlockStatus Status { get; set; } = new(new(), DiscreteGpuBlockState.Off);
        public DiscreteGpuParkState Park
        {
            get => Status.Park;
            set => Status = Status with { Park = value };
        }
        public Exception? WriteFailure { get; init; }
        public TaskCompletionSource<ControlOperationResult>? HeldRead { get; set; }
        public TaskCompletionSource? HeldWrite { get; set; }
        public int Writes { get; private set; }

        public Task<ControlOperationResult> ReadDiscreteGpuBlockAsync(CancellationToken token) =>
            HeldRead?.Task ?? Task.FromResult(Result(Status));

        public async Task<ControlOperationResult> SetDiscreteGpuBlockAsync(
            DiscreteGpuBlockSettings settings, CancellationToken token)
        {
            Writes++;
            if (WriteFailure is not null) { throw WriteFailure; }
            if (HeldWrite is not null) { await HeldWrite.Task; }
            Status = new(settings, settings.Enabled ? DiscreteGpuBlockState.PluggedIn : DiscreteGpuBlockState.Off)
            {
                Park = Park,
            };
            return Result(Status);
        }
    }
}
