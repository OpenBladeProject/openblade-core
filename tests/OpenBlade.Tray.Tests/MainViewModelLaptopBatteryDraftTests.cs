using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.Tray.Tests;

public sealed partial class MainViewModelTests
{
    [Fact]
    public async Task LaptopPageProfileAction_SavesChargeLimit()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);
        var notified = new HashSet<string?>();
        viewModel.PropertyChanged += (_, args) => notified.Add(args.PropertyName);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);

        Assert.True(viewModel.HasLaptopPageProfileSaveOpportunity);
        Assert.True(viewModel.HasLaptopPageProfileActionOpportunity);
        Assert.Contains(nameof(viewModel.HasLaptopPageProfileSaveOpportunity), notified);
        Assert.Contains(nameof(viewModel.HasLaptopPageProfileActionOpportunity), notified);
        Assert.True(viewModel.SaveLaptopProfileDraftCommand.CanExecute(null));

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);

        ProfileSet saved = Assert.IsType<ProfileSet>(client.LastProfiles);
        Assert.Equal(initial.Profiles with { BatteryPolicy = BatteryPolicy.Create(75) }, saved);
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
        Assert.False(viewModel.HasLaptopPageProfileSaveOpportunity);
        Assert.False(viewModel.HasUnsavedProfileChanges);
    }

    [Fact]
    public async Task LaptopPageProfileAction_SavesBatteryAndPowerChangesTogether()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);
        await Assert.IsType<AsyncRelayCommand>(viewModel.ToggleBatteryProtectionCommand)
            .ExecuteAsync(null);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);

        ProfileSet saved = Assert.IsType<ProfileSet>(client.LastProfiles);
        Assert.Equal(BatteryPolicy.Create(75), saved.BatteryPolicy);
        Assert.Equal(PerformancePreset.Performance, saved.PluggedIn.Performance);
        Assert.False(saved.PluggedIn.BatteryProtectionEnabled);
        Assert.True(saved.Battery.BatteryProtectionEnabled);
        Assert.True(saved.UsbC.BatteryProtectionEnabled);
        Assert.False(viewModel.HasUnsavedProfileChanges);
    }

    [Fact]
    public async Task ThermalProfileAction_LeavesChargeLimitPending()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveThermalProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Equal(BatteryPolicy.Create(80), client.LastProfiles?.BatteryPolicy);
        Assert.True(viewModel.HasGlobalBatteryPolicyDraft);
        Assert.True(viewModel.HasLaptopPageProfileSaveOpportunity);
    }

    [Theory]
    [InlineData(true, ControlOperationStatus.Applied)]
    [InlineData(false, ControlOperationStatus.Applied)]
    [InlineData(true, ControlOperationStatus.Failed)]
    [InlineData(false, ControlOperationStatus.Failed)]
    [InlineData(true, ControlOperationStatus.Blocked)]
    [InlineData(false, ControlOperationStatus.Blocked)]
    public async Task LaptopPageDiscard_RestoresSavedBatterySettingsInOrder(
        bool savedProtection,
        ControlOperationStatus firstResult)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline with
        {
            Profiles = baseline.Profiles with
            {
                PluggedIn = baseline.Profiles.PluggedIn with
                {
                    BatteryProtectionEnabled = savedProtection,
                },
            },
            DesiredState = baseline.DesiredState with
            {
                Battery = new DesiredBatteryState(BatteryPolicy.Create(75), !savedProtection, false),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Battery = new ConfirmedBatteryState(!savedProtection, savedProtection ? null : 75, false),
            },
            BatteryPolicyOverride = BatteryPolicy.Create(75),
            BatteryProtectionOverride = !savedProtection,
        });
        await WaitUntilAsync(() => viewModel.HasAppliedServiceState);

        Assert.True(viewModel.HasLaptopPageProfileDifference);
        client.MutationOperations.Clear();
        bool firstWriteFails = firstResult != ControlOperationStatus.Applied;
        client.MutationResults.Enqueue(new ControlOperationResult(firstResult, "First result."));
        await Assert.IsType<AsyncRelayCommand>(viewModel.DiscardLaptopProfileDraftCommand)
            .ExecuteAsync(null);

        // Protection must be on before the limit, or turned off after it.
        string[] expected = savedProtection
            ? ["battery-protection:on", "battery-policy:80"]
            : ["battery-policy:80", "battery-protection:off"];
        Assert.Equal(
            firstWriteFails ? expected[..1] : expected,
            client.MutationOperations.Where(operation => operation.StartsWith("battery-", StringComparison.Ordinal)));
        Assert.Equal(firstWriteFails, viewModel.HasGlobalBatteryPolicyDraft);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task LaptopPageDiscard_TurnsProtectionOnFirstOnlyWhenTheModelNeedsIt(
        bool limitTurnsProtectionOn)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline with
        {
            Capabilities = baseline.Capabilities! with
            {
                ChargeLimits = limitTurnsProtectionOn
                    ? new HashSet<int> { 70, 75, 80, 100 }
                    : new HashSet<int> { 70, 75, 80 },
            },
            Profiles = baseline.Profiles with
            {
                PluggedIn = baseline.Profiles.PluggedIn with { BatteryProtectionEnabled = false },
            },
            DesiredState = baseline.DesiredState with
            {
                Battery = new DesiredBatteryState(BatteryPolicy.Create(75), false, false),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Battery = new ConfirmedBatteryState(false, null, false),
            },
            BatteryPolicyOverride = BatteryPolicy.Create(75),
        });
        await WaitUntilAsync(() => viewModel.HasAppliedServiceState);

        await Assert.IsType<AsyncRelayCommand>(viewModel.DiscardLaptopProfileDraftCommand)
            .ExecuteAsync(null);

        string[] restore = ["battery-policy:80", "battery-protection:off"];
        Assert.Equal(
            limitTurnsProtectionOn ? restore : ["battery-protection:on", .. restore],
            client.MutationOperations);
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
    }

    [Theory]
    [InlineData(70)]
    [InlineData(80)]
    public async Task ChargeLimitChangedDuringSave_StaysPending(int newerLimit)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);

        int calls = client.MutationCalls;
        client.BlockMutations = true;
        Task save = Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);
        await WaitUntilAsync(() => client.MutationCalls == calls + 1);
        client.BlockMutations = false;
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(newerLimit);
        client.CompleteMutation();
        await save;

        Assert.Equal(BatteryPolicy.Create(75), client.LastProfiles?.BatteryPolicy);
        Assert.True(viewModel.HasGlobalBatteryPolicyDraft);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);
        Assert.Equal(BatteryPolicy.Create(newerLimit), client.LastProfiles?.BatteryPolicy);
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ProtectionChangedOnNewPowerSourceDuringSave_StaysPending(bool dashboard)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);

        int calls = client.MutationCalls;
        client.BlockMutations = true;
        Task save = Assert.IsType<AsyncRelayCommand>(dashboard
                ? viewModel.SaveProfilesCommand
                : viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);
        await WaitUntilAsync(() => client.MutationCalls == calls + 1);
        client.BlockMutations = false;
        client.Publish(status with
        {
            Revision = status.Revision + 1,
            ActivePowerSource = PowerSource.Battery,
        });
        await WaitUntilAsync(() => viewModel.ProfilePowerSource == PowerSource.Battery);
        await Assert.IsType<AsyncRelayCommand>(viewModel.ToggleBatteryProtectionCommand)
            .ExecuteAsync(null);
        client.CompleteMutation();
        await save;

        Assert.True(viewModel.HasBatteryProtectionProfileDraft);
        Assert.True(viewModel.IsBatteryProfileDraft);
        // The limit itself was saved, so only the newer protection change waits.
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ChargeLimitChangedDuringDiscard_StaysPending(bool dashboard)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);

        int calls = client.MutationCalls;
        client.BlockMutations = true;
        Task discard = Assert.IsType<AsyncRelayCommand>(dashboard
                ? viewModel.DiscardProfileDraftCommand
                : viewModel.DiscardLaptopProfileDraftCommand)
            .ExecuteAsync(null);
        await WaitUntilAsync(() => client.MutationCalls == calls + 1);
        client.BlockMutations = false;
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);
        client.CompleteMutation();
        await discard;

        Assert.True(viewModel.HasGlobalBatteryPolicyDraft);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Discard_StopsBatteryRestoreWhenThePowerSourceChanges(bool dashboard)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        ServiceStatusSnapshot status = baseline with
        {
            Profiles = baseline.Profiles with
            {
                PluggedIn = baseline.Profiles.PluggedIn with { BatteryProtectionEnabled = false },
            },
            DesiredState = baseline.DesiredState with
            {
                Battery = new DesiredBatteryState(BatteryPolicy.Create(75), true, false),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Battery = new ConfirmedBatteryState(true, 75, false),
            },
            BatteryPolicyOverride = BatteryPolicy.Create(75),
            BatteryProtectionOverride = true,
        };
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.HasAppliedServiceState);

        client.BlockMutations = true;
        Task discard = Assert.IsType<AsyncRelayCommand>(dashboard
                ? viewModel.DiscardProfileDraftCommand
                : viewModel.DiscardLaptopProfileDraftCommand)
            .ExecuteAsync(null);
        await WaitUntilAsync(() => client.MutationCalls == 1);
        client.BlockMutations = false;
        client.Publish(status with
        {
            Revision = status.Revision + 1,
            ActivePowerSource = PowerSource.Battery,
        });
        await WaitUntilAsync(() => viewModel.ProfilePowerSource == PowerSource.Battery);
        client.CompleteMutation();
        await discard;

        Assert.DoesNotContain("battery-protection:off", client.MutationOperations);
        Assert.Contains(
            "power source changed",
            viewModel.OperationStatusMessage,
            StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public async Task RecoveredChargeLimit_IsDroppedWhenTheServiceNoLongerHoldsIt()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status with { BatteryPolicyOverride = BatteryPolicy.Create(75) });
        await WaitUntilAsync(() => viewModel.HasGlobalBatteryPolicyDraft);

        client.Publish(status with { Revision = status.Revision + 1 });
        await WaitUntilAsync(() => viewModel.BatteryPolicyOverride is null);

        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
        Assert.False(viewModel.HasLaptopPageProfileSaveOpportunity);

        // A limit set in this session is the user's own edit, so it stays.
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(70);
        await PublishStatusAndWaitAsync(
            client,
            dispatcher,
            viewModel,
            status with { Revision = status.Revision + 2, ServiceVersion = "0.2.0-test" });
        Assert.True(viewModel.HasGlobalBatteryPolicyDraft);
    }

    [Fact]
    public async Task LaptopPageDiscard_IsAvailableBeforeStatusRefresh()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);
        var notified = new HashSet<string?>();
        viewModel.PropertyChanged += (_, args) => notified.Add(args.PropertyName);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);

        Assert.True(viewModel.HasLaptopPageProfileRestoreOpportunity);
        Assert.Contains(nameof(viewModel.HasLaptopPageProfileRestoreOpportunity), notified);
        Assert.True(viewModel.DiscardLaptopProfileDraftCommand.CanExecute(null));
        await Assert.IsType<AsyncRelayCommand>(viewModel.DiscardLaptopProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Equal(BatteryPolicy.Create(80), client.BatteryPolicy);
        Assert.False(viewModel.HasLaptopPageProfileActionOpportunity);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task LaptopPageActions_HandleTheLimitWithoutAClassifiedPowerSource(bool save)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status with
        {
            ActivePowerSource = PowerSource.ExternalUnknown,
            DesiredState = status.DesiredState with
            {
                Battery = new DesiredBatteryState(BatteryPolicy.Create(75), true, false),
            },
            BatteryPolicyOverride = BatteryPolicy.Create(75),
        });
        await WaitUntilAsync(() => viewModel.HasAppliedServiceState);
        Assert.Equal(PowerSource.ExternalUnknown, viewModel.ProfilePowerSource);

        AsyncRelayCommand command = Assert.IsType<AsyncRelayCommand>(save
            ? viewModel.SaveLaptopProfileDraftCommand
            : viewModel.DiscardLaptopProfileDraftCommand);
        Assert.True(command.CanExecute(null));
        await command.ExecuteAsync(null);

        if (save)
        {
            Assert.Equal(BatteryPolicy.Create(75), client.LastProfiles?.BatteryPolicy);
        }
        else
        {
            Assert.Equal(["battery-policy:80"], client.MutationOperations);
        }
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task LimitDiscardWithoutAClassifiedPowerSource_IgnoresTheRetainedProtectionDraft(
        bool dashboard)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);
        await Assert.IsType<AsyncRelayCommand>(viewModel.ToggleBatteryProtectionCommand)
            .ExecuteAsync(null);
        client.Publish(status with
        {
            Revision = status.Revision + 1,
            ActivePowerSource = PowerSource.ExternalUnknown,
        });
        await WaitUntilAsync(() => viewModel.ProfilePowerSource == PowerSource.ExternalUnknown);
        Assert.True(viewModel.HasBatteryProtectionProfileDraft);
        client.MutationOperations.Clear();

        AsyncRelayCommand discard = Assert.IsType<AsyncRelayCommand>(dashboard
            ? viewModel.DiscardProfileDraftCommand
            : viewModel.DiscardLaptopProfileDraftCommand);
        await discard.ExecuteAsync(null);

        Assert.Equal(["battery-policy:80"], client.MutationOperations);
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
        Assert.True(viewModel.HasBatteryProtectionProfileDraft);

        // Without a limit to restore, the kept draft waits for its own source.
        await discard.ExecuteAsync(null);
        Assert.Equal(["battery-policy:80"], client.MutationOperations);
        Assert.True(viewModel.HasBatteryProtectionProfileDraft);
    }

    [Fact]
    public async Task OlderDiscard_DoesNotBringBackAnEditDiscardedOnTheOtherPage()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);
        var restoreStarted = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var allowRestore = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        viewModel.SavedDisplayProfileRestoreRequested += async (_, _, _) =>
        {
            restoreStarted.TrySetResult();
            await allowRestore.Task;
            return true;
        };
        viewModel.RecordDisplayProfileChange(
            PowerSource.PluggedIn,
            new DisplayProfileSettings("fixed-240", false, "native"),
            new DisplayProfileSettings("fixed-60", false, "native"));

        Task dashboardDiscard = Assert.IsType<AsyncRelayCommand>(viewModel.DiscardProfileDraftCommand)
            .ExecuteAsync(null);
        await restoreStarted.Task.WaitAsync(TimeSpan.FromSeconds(5));
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(70);
        await Assert.IsType<AsyncRelayCommand>(viewModel.ToggleBatteryProtectionCommand)
            .ExecuteAsync(null);
        await Assert.IsType<AsyncRelayCommand>(viewModel.DiscardLaptopProfileDraftCommand)
            .ExecuteAsync(null);
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
        allowRestore.TrySetResult();
        await dashboardDiscard;

        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
        Assert.False(viewModel.HasBatteryProtectionProfileDraft);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ProtectionChangedDuringSave_SurvivesAnUnclassifiedPowerSource(bool dashboard)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);

        int calls = client.MutationCalls;
        client.BlockMutations = true;
        Task save = Assert.IsType<AsyncRelayCommand>(dashboard
                ? viewModel.SaveProfilesCommand
                : viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);
        await WaitUntilAsync(() => client.MutationCalls == calls + 1);
        client.BlockMutations = false;
        await Assert.IsType<AsyncRelayCommand>(viewModel.ToggleBatteryProtectionCommand)
            .ExecuteAsync(null);
        client.Publish(status with
        {
            Revision = status.Revision + 1,
            ActivePowerSource = PowerSource.ExternalUnknown,
        });
        await WaitUntilAsync(() => viewModel.ProfilePowerSource == PowerSource.ExternalUnknown);
        client.CompleteMutation();
        await save;

        Assert.True(viewModel.HasBatteryProtectionProfileDraft);
        Assert.True(viewModel.IsPluggedInProfileDraft);
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
    }

    [Fact]
    public async Task ProtectionChangedDuringSave_IsNotCarriedPastAnotherPowerSource()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);

        int calls = client.MutationCalls;
        client.BlockMutations = true;
        Task save = Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);
        await WaitUntilAsync(() => client.MutationCalls == calls + 1);
        client.BlockMutations = false;
        await Assert.IsType<AsyncRelayCommand>(viewModel.ToggleBatteryProtectionCommand)
            .ExecuteAsync(null);
        PowerSource[] sources = [PowerSource.Battery, PowerSource.ExternalUnknown];
        for (int index = 0; index < sources.Length; index++)
        {
            PowerSource source = sources[index];
            client.Publish(status with
            {
                Revision = status.Revision + index + 1,
                ActivePowerSource = source,
            });
            await WaitUntilAsync(() => viewModel.ProfilePowerSource == source);
        }
        client.CompleteMutation();
        await save;

        Assert.False(viewModel.HasBatteryProtectionProfileDraft);
    }

    [Theory]
    [InlineData(PowerSource.Battery, true)]
    [InlineData(PowerSource.ExternalUnknown, true)]
    [InlineData(PowerSource.PluggedIn, true)]
    [InlineData(PowerSource.PluggedIn, false)]
    public async Task ProtectionResultAfterThePowerSourceChanged_IsNotStaged(
        PowerSource finalSource,
        bool duringSave)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);

        int calls = client.MutationCalls;
        Task save = Task.CompletedTask;
        if (duringSave)
        {
            client.BlockMutations = true;
            save = Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
                .ExecuteAsync(null);
            await WaitUntilAsync(() => client.MutationCalls == calls + 1);
            client.BlockMutations = false;
            calls++;
        }
        client.BatteryProtectionReply = new TaskCompletionSource(
            TaskCreationOptions.RunContinuationsAsynchronously);
        Task toggle = Assert.IsType<AsyncRelayCommand>(viewModel.ToggleBatteryProtectionCommand)
            .ExecuteAsync(null);
        await WaitUntilAsync(() => client.MutationCalls == calls + 1);
        PowerSource[] sources = finalSource == PowerSource.Battery
            ? [PowerSource.Battery]
            : [PowerSource.Battery, finalSource];
        for (int index = 0; index < sources.Length; index++)
        {
            PowerSource source = sources[index];
            client.Publish(status with
            {
                Revision = status.Revision + index + 1,
                ActivePowerSource = source,
            });
            await WaitUntilAsync(() => viewModel.ProfilePowerSource == source);
        }
        client.BatteryProtectionReply.TrySetResult();
        await toggle;
        client.CompleteMutation();
        await save;

        Assert.False(viewModel.HasBatteryProtectionProfileDraft);
        Assert.False(viewModel.IsPluggedInProfileDraft);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ProtectionResultDuringAnUnclassifiedPowerSource_UpdatesTheRetainedDraft(
        bool returnsToSavedValue)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.CanChangeBatteryProtection);
        AsyncRelayCommand toggleCommand =
            Assert.IsType<AsyncRelayCommand>(viewModel.ToggleBatteryProtectionCommand);
        if (returnsToSavedValue)
        {
            await toggleCommand.ExecuteAsync(null);
            Assert.True(viewModel.HasBatteryProtectionProfileDraft);
            status = status with
            {
                Revision = status.Revision + 1,
                DesiredState = status.DesiredState with
                {
                    Battery = new DesiredBatteryState(BatteryPolicy.Create(80), false, false),
                },
                ConfirmedState = status.ConfirmedState! with
                {
                    Battery = new ConfirmedBatteryState(false, null, false),
                },
                BatteryProtectionOverride = false,
            };
            client.Publish(status);
            await WaitUntilAsync(() => !viewModel.BatteryProtectionEnabled);
        }

        int calls = client.MutationCalls;
        client.BatteryProtectionReply = new TaskCompletionSource(
            TaskCreationOptions.RunContinuationsAsynchronously);
        Task toggle = toggleCommand.ExecuteAsync(null);
        await WaitUntilAsync(() => client.MutationCalls == calls + 1);
        client.Publish(status with
        {
            Revision = status.Revision + 1,
            ActivePowerSource = PowerSource.ExternalUnknown,
        });
        await WaitUntilAsync(() => viewModel.ProfilePowerSource == PowerSource.ExternalUnknown);
        client.BatteryProtectionReply.TrySetResult();
        await toggle;

        Assert.Equal(!returnsToSavedValue, viewModel.HasBatteryProtectionProfileDraft);
        client.Publish(status with { Revision = status.Revision + 2 });
        await WaitUntilAsync(() => viewModel.ProfilePowerSource == PowerSource.PluggedIn);
        Assert.Equal(!returnsToSavedValue, viewModel.HasBatteryProtectionProfileDraft);
        if (!returnsToSavedValue)
        {
            await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
                .ExecuteAsync(null);
            Assert.False(client.LastProfiles?.PluggedIn.EffectiveBatteryProtectionEnabled);
            Assert.False(viewModel.HasBatteryProtectionProfileDraft);
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task DiscardThatFailsElsewhere_StillSettlesTheRestoredBatterySettings(bool dashboard)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);
        viewModel.SavedDisplayProfileRestoreRequested += (_, _, _) => Task.FromResult(false);
        if (dashboard)
        {
            viewModel.RecordDisplayProfileChange(
                PowerSource.PluggedIn,
                new DisplayProfileSettings("fixed-240", false, "native"),
                new DisplayProfileSettings("fixed-60", false, "native"));
        }
        else
        {
            await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
                .ExecuteAsync(PerformancePreset.Performance);
        }
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);
        await Assert.IsType<AsyncRelayCommand>(viewModel.ToggleBatteryProtectionCommand)
            .ExecuteAsync(null);
        client.MutationOperations.Clear();
        if (!dashboard)
        {
            // The Laptop page restores performance before the battery settings.
            client.MutationResults.Enqueue(
                new ControlOperationResult(ControlOperationStatus.Failed, "Not confirmed."));
        }

        await Assert.IsType<AsyncRelayCommand>(dashboard
                ? viewModel.DiscardProfileDraftCommand
                : viewModel.DiscardLaptopProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Equal(
            ["battery-protection:on", "battery-policy:80"],
            client.MutationOperations.Where(operation => operation.StartsWith("battery-", StringComparison.Ordinal)));
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
        Assert.False(viewModel.HasBatteryProtectionProfileDraft);
        // The setting that could not be restored still waits.
        Assert.Equal(dashboard, viewModel.HasDisplayProfileDraft);
        Assert.Equal(!dashboard, viewModel.HasThermalProfileDraft);
    }

    [Fact]
    public async Task LimitSaveWithoutAClassifiedPowerSource_KeepsTheRetainedProfileDraft()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);
        client.Publish(status with
        {
            Revision = status.Revision + 1,
            ActivePowerSource = PowerSource.ExternalUnknown,
        });
        await WaitUntilAsync(() => viewModel.ProfilePowerSource == PowerSource.ExternalUnknown);
        Assert.True(viewModel.HasThermalProfileDraft);

        Assert.True(viewModel.SaveLaptopProfileDraftCommand.CanExecute(null));
        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Equal(
            status.Profiles with { BatteryPolicy = BatteryPolicy.Create(75) },
            client.LastProfiles);
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
        Assert.True(viewModel.HasThermalProfileDraft);
    }

    [Fact]
    public async Task UnsavedChargeLimit_CanStillBeSavedAfterTrayRestart()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status with { BatteryPolicyOverride = BatteryPolicy.Create(75) });
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);

        Assert.True(viewModel.HasGlobalBatteryPolicyDraft);
        Assert.Equal("75%", viewModel.BatteryPolicyPresentation.PendingText);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Equal(BatteryPolicy.Create(75), client.LastProfiles?.BatteryPolicy);
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
    }

    [Fact]
    public async Task InactiveSession_DoesNotAdoptAnotherUsersUnsavedChargeLimit()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status with
        {
            ControlAccess = SessionControlAccess.InactiveSession,
            BatteryPolicyOverride = BatteryPolicy.Create(75),
        });
        await WaitUntilAsync(() => viewModel.HasAppliedServiceState);
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);

        client.Publish(status with { Revision = status.Revision + 1 });
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);

        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
    }
}
