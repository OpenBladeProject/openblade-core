using OpenBlade.Contracts;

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

    private static DiscreteGpuBlockViewModel Create(Client client) => new(client, new InlineDispatcher());

    private static ControlOperationResult Result(DiscreteGpuBlockStatus status) =>
        new(ControlOperationStatus.Applied, "Done.") { DiscreteGpuBlock = status };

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
            Status = new(settings, settings.Enabled ? DiscreteGpuBlockState.PluggedIn : DiscreteGpuBlockState.Off);
            return Result(Status);
        }
    }
}
