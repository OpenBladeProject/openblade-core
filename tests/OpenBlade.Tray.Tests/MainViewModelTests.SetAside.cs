using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.Tray.Tests;

// The Dashboard's two actions after damaged data was set aside. Every rule here is
// about what one click sends and what its answer shows. What the actions may do is
// decided in the service (ServiceControlRuntimeTests.SetAside).
public sealed partial class MainViewModelTests
{
    private const string SetAsideAnswer = "The service's own answer.";

    [Fact]
    public async Task SetAside_ShowsItsActionsOnlyWhileTheServiceReportsIt()
    {
        var (client, dispatcher, viewModel) = await StartSetAsideAsync();
        await using var _ = viewModel;
        AssertSetAsideActions(viewModel, shown: true);
        Assert.Equal(viewModel.ControlsOffMessage, viewModel.HardwareControlUnavailableMessage);
        Assert.False(viewModel.CanControlHardware);
        // The user has to see the fans, so the check stays, and so do profiles.
        Assert.True(viewModel.CanCheckCurrentState);
        Assert.True(viewModel.ShowHardwareControlStateCheck);
        Assert.True(viewModel.CanExportProfiles);

        // An older service sends no reason, and every other reason has no such actions.
        foreach (ControlsOffReason other in Enum.GetValues<ControlsOffReason>()
            .Where(reason => reason != ControlsOffReason.RecordsSetAside))
        {
            await PushAsync(client, dispatcher, SetAsideStatus() with { ControlsOffReason = other });
            AssertSetAsideActions(viewModel, shown: false);
        }

        await PushAsync(client, dispatcher, SetAsideStatus());
        AssertSetAsideActions(viewModel, shown: true);
        client.PublishReconnecting();
        await WaitUntilAsync(() => !viewModel.IsConnected);
        AssertSetAsideActions(viewModel, shown: false);
        Assert.Equal(0, client.MutationCalls);
    }

    [Theory]
    [InlineData(FanMode.Fixed, "The fans are set to a manual speed. OpenBlade doesn’t know who set it.\nFan 1: 3,200 RPM · Fan 2: 3,100 RPM", true)]
    [InlineData(FanMode.Maximum, "The fans are set to a manual speed. OpenBlade doesn’t know who set it.", true)]
    [InlineData(FanMode.Automatic, "The fans are set to Automatic.", false)]
    [InlineData(null, "OpenBlade can’t read the fans. Save your work and shut down if the laptop gets hot.", true)]
    public async Task SetAside_SaysHowTheFansReadAndOffersTheChange(FanMode? fans, string text, bool offered)
    {
        using var culture = new CultureScope("en-US");
        var (client, dispatcher, viewModel) = await StartSetAsideAsync(
            fans == FanMode.Maximum ? SetAsideStatus(fans) with { LiveReadings = null } : SetAsideStatus(fans));
        await using var _ = viewModel;

        Assert.Equal(text, viewModel.SetAsideFansText);
        Assert.Equal(offered, viewModel.ShowSetAsideFansAction);
        if (fans != FanMode.Fixed) { return; }

        // New speeds arrive without any other change, and a missing one is left out.
        var changed = new List<string?>();
        viewModel.PropertyChanged += (_, arguments) => changed.Add(arguments.PropertyName);
        await PushAsync(client, dispatcher, SetAsideStatus(fans) with { LiveReadings = new(null, 3300, null) });
        Assert.EndsWith("\nFan 1: 3,300 RPM", viewModel.SetAsideFansText, StringComparison.Ordinal);
        Assert.Contains(nameof(MainViewModel.SetAsideFansText), changed);
    }

    [Theory]
    [InlineData("en-US", "Laptop performance: Balanced\nFans: Automatic\nBattery protection: 80%\nKeyboard lighting: Off")]
    [InlineData("ru-RU", null)]
    [InlineData("zh-CN", null)]
    public async Task SetAside_ListsTheSavedSettingsThatApplyChanges(string language, string? expected)
    {
        using var culture = new CultureScope(language);
        var (client, dispatcher, viewModel) = await StartSetAsideAsync();
        await using var _ = viewModel;

        string[] lines = viewModel.SetAsideSettingsText.Split('\n');
        Assert.Equal(4, lines.Length);
        if (expected is not null) { Assert.Equal(expected, viewModel.SetAsideSettingsText); }
        else { Assert.DoesNotContain(lines, line => line.Contains("Balanced", StringComparison.Ordinal) || line.EndsWith(": Off", StringComparison.Ordinal)); }

        // Only what this laptop has, and nothing that has no single value to name.
        await PushAsync(client, dispatcher, SetAsideStatus() with
        {
            Capabilities = DeviceCapabilities.SafeTargetDefaults() with
            { ChargeLimits = new HashSet<int>(), SupportsIndependentLightingControls = true },
        });
        Assert.Equal(lines[..2], viewModel.SetAsideSettingsText.Split('\n'));
    }

    [Fact]
    public async Task SetAside_NamesWhatHyperBoostKeepsAndHowToTurnItOff()
    {
        using var culture = new CultureScope("en-US");
        var (client, dispatcher, viewModel) = await StartSetAsideAsync();
        await using var _ = viewModel;
        Assert.False(viewModel.ShowSetAsideHyperBoost);

        ServiceStatusSnapshot active = SetAsideStatus(FanMode.Automatic, hyperBoost: true);
        await PushAsync(client, dispatcher, active);
        Assert.True(viewModel.ShowSetAsideHyperBoost);
        Assert.Equal(
            "HyperBoost is on. Applying your settings won’t change the performance mode or the fans. To turn HyperBoost off afterwards, choose another performance mode on the Laptop page.",
            viewModel.SetAsideHyperBoostText);
        Assert.Equal("Battery protection: 80%\nKeyboard lighting: Off", viewModel.SetAsideSettingsText);

        // The attempt ends the hold, and with it this notice. The answer says it instead.
        client.NextResult = new(ControlOperationStatus.Failed, SetAsideAnswer);
        await Apply(viewModel).ExecuteAsync(null);
        Assert.Equal(
            $"{SetAsideAnswer} To turn HyperBoost off, choose another performance mode on the Laptop page.",
            viewModel.OperationFeedbackMessage);
        await PushAsync(client, dispatcher, active with { ControlsOffReason = ControlsOffReason.None, WritesBlocked = false });
        Assert.False(viewModel.ShowSetAsideHyperBoost);
        Assert.StartsWith(SetAsideAnswer, viewModel.OperationFeedbackMessage, StringComparison.Ordinal);
    }

    [Theory]
    [InlineData(false, ControlOperationStatus.Applied)]
    [InlineData(false, ControlOperationStatus.Blocked)]
    [InlineData(false, ControlOperationStatus.Failed)]
    [InlineData(true, ControlOperationStatus.Applied)]
    [InlineData(true, ControlOperationStatus.Blocked)]
    [InlineData(true, ControlOperationStatus.Failed)]
    public async Task SetAside_AClickSendsOneRequestAndShowsTheServicesOwnAnswer(bool apply, ControlOperationStatus status)
    {
        var (client, _, viewModel) = await StartSetAsideAsync();
        await using var __ = viewModel;
        client.NextResult = new(status, SetAsideAnswer);

        await (apply ? Apply(viewModel) : SetFans(viewModel)).ExecuteAsync(null);

        AssertSentOnce(client, apply);
        Assert.Equal(status == ControlOperationStatus.Applied ? string.Empty : SetAsideAnswer, viewModel.OperationFeedbackMessage);
        Assert.False(viewModel.IsSetAsideActionInProgress);
        // The service's status, not the answer, ends the notice.
        AssertSetAsideActions(viewModel, shown: true);
    }

    // A refusal without a result and a connection that ended look alike: the change
    // may or may not have been made. Nothing sends it again.
    [Theory]
    [InlineData(false, "OpenBlade doesn’t know whether the fans were changed. Check the fans before you try again. Details: The connection ended.")]
    [InlineData(true, "OpenBlade doesn’t know whether your settings were applied. Check your settings before you try again. Details: The connection ended.")]
    public async Task SetAside_ALostAnswerSaysThatTheResultIsUnknown(bool apply, string expected)
    {
        using var culture = new CultureScope("en-US");
        var (client, dispatcher, viewModel) = await StartSetAsideAsync(
            client: new() { MutationFailure = new IOException("The connection ended.") });
        await using var _ = viewModel;

        await (apply ? Apply(viewModel) : SetFans(viewModel)).ExecuteAsync(null);

        Assert.Equal(expected, viewModel.OperationFeedbackMessage);
        await PushAsync(client, dispatcher, SetAsideStatus() with { LiveReadings = new(null, 2000, 2000) });
        AssertSentOnce(client, apply);
        Assert.Equal(expected, viewModel.OperationFeedbackMessage);
        Assert.False(viewModel.IsSetAsideActionInProgress);
    }

    // While one runs, a second click on either does nothing. Meanwhile the hold can
    // end, here or in another window; the answer is still shown.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task SetAside_NothingElseIsSentWhileOneRuns(bool apply)
    {
        var (client, dispatcher, viewModel) = await StartSetAsideAsync(client: new() { BlockMutations = true });
        await using var _ = viewModel;
        client.NextResult = new(ControlOperationStatus.Failed, SetAsideAnswer);

        Task running = (apply ? Apply(viewModel) : SetFans(viewModel)).ExecuteAsync(null);
        await client.MutationStarted.Task;
        Assert.True(viewModel.IsSetAsideActionInProgress);
        Assert.False(Apply(viewModel).CanExecute(null));
        Assert.False(SetFans(viewModel).CanExecute(null));
        await Apply(viewModel).ExecuteAsync(null);
        await SetFans(viewModel).ExecuteAsync(null);

        await PushAsync(client, dispatcher, SetAsideStatus() with { ControlsOffReason = ControlsOffReason.None, WritesBlocked = false });
        AssertSetAsideActions(viewModel, shown: false);
        client.CompleteMutation();
        await running;

        AssertSentOnce(client, apply);
        Assert.Equal(SetAsideAnswer, viewModel.OperationFeedbackMessage);
        Assert.False(viewModel.IsSetAsideActionInProgress);
    }

    // Clicks that arrive before the first command starts, as they can on the UI thread.
    [Fact]
    public void SetAside_ClicksAtOnceSendOneRequest() => PumpingSynchronizationContext.Run(async _ =>
    {
        var (client, _, viewModel) = await StartSetAsideAsync(client: new() { BlockMutations = true });
        await using var __ = viewModel;

        Task clicks = Task.WhenAll(
            SetFans(viewModel).ExecuteAsync(null), SetFans(viewModel).ExecuteAsync(null), Apply(viewModel).ExecuteAsync(null));
        await client.MutationStarted.Task;
        client.CompleteMutation();
        await clicks;

        AssertSentOnce(client, apply: false);
    });

    [Fact]
    public async Task SetAside_AHoldThatEndedElsewhereTakesItsActionsAway()
    {
        var (client, dispatcher, viewModel) = await StartSetAsideAsync();
        await using var _ = viewModel;
        var changed = new List<string?>();
        viewModel.PropertyChanged += (_, arguments) => changed.Add(arguments.PropertyName);

        await PushAsync(client, dispatcher, SetAsideStatus() with { ControlsOffReason = ControlsOffReason.None, WritesBlocked = false });

        AssertSetAsideActions(viewModel, shown: false);
        Assert.Superset(
            new HashSet<string?>
            {
                nameof(MainViewModel.ShowSetAsideActions), nameof(MainViewModel.ShowSetAsideFansAction),
                nameof(MainViewModel.SetAsideFansText), nameof(MainViewModel.SetAsideSettingsText),
            },
            changed.ToHashSet());
        await Apply(viewModel).ExecuteAsync(null);
        await SetFans(viewModel).ExecuteAsync(null);
        Assert.Equal(0, client.MutationCalls);
    }

    private static AsyncRelayCommand Apply(MainViewModel viewModel) => (AsyncRelayCommand)viewModel.ApplySettingsAfterSetAsideCommand;

    private static AsyncRelayCommand SetFans(MainViewModel viewModel) => (AsyncRelayCommand)viewModel.SetAsideFansToAutomaticCommand;

    private static void AssertSentOnce(FakeServiceClient client, bool apply)
    {
        Assert.Equal([apply ? "applySettingsAfterSetAside" : "fans:Automatic"], client.MutationOperations);
        Assert.Equal(1, client.MutationCalls);
        if (!apply) { Assert.Equal(new(FanMode.Automatic, OverrideLifetime.UntilPowerSourceChange), client.FanOverride); }
    }

    private static void AssertSetAsideActions(MainViewModel viewModel, bool shown)
    {
        Assert.Equal(shown, viewModel.ShowSetAsideActions);
        Assert.Equal(shown, viewModel.ShowSetAsideFansAction);
        Assert.Equal(shown, viewModel.SetAsideFansText.Length > 0);
        Assert.Equal(shown, viewModel.SetAsideSettingsText.Length > 0);
        Assert.Equal(shown, Apply(viewModel).CanExecute(null));
        Assert.Equal(shown, SetFans(viewModel).CanExecute(null));
    }

    private static async Task<(FakeServiceClient Client, RecordingDispatcher Dispatcher, MainViewModel ViewModel)> StartSetAsideAsync(
        ServiceStatusSnapshot? status = null, FakeServiceClient? client = null)
    {
        client ??= new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        await PushAsync(client, dispatcher, status ?? SetAsideStatus());
        return (client, dispatcher, viewModel);
    }

    private static ServiceStatusSnapshot SetAsideStatus(FanMode? fans = FanMode.Fixed, bool hyperBoost = false)
    {
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: true);
        return status with
        {
            ControlsOffReason = ControlsOffReason.RecordsSetAside,
            LiveReadings = new(null, 3200, 3100),
            ConfirmedState = status.ConfirmedState! with { Fans = fans, HyperBoostActive = hyperBoost },
            Capabilities = status.Capabilities! with { HyperBoostAccess = DeviceFeatureAccess.ReadWrite },
        };
    }
}
