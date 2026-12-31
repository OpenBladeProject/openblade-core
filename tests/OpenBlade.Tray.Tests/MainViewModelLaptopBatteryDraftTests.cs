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
    [InlineData(true, false)]
    [InlineData(false, false)]
    [InlineData(true, true)]
    [InlineData(false, true)]
    public async Task LaptopPageDiscard_RestoresSavedBatterySettingsInOrder(
        bool savedProtection,
        bool firstWriteFails)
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
        if (firstWriteFails)
        {
            client.NextResult = new ControlOperationResult(ControlOperationStatus.Failed, "Not confirmed.");
        }
        await Assert.IsType<AsyncRelayCommand>(viewModel.DiscardLaptopProfileDraftCommand)
            .ExecuteAsync(null);

        // Protection must be on before the limit, or turned off after it.
        string[] expected = savedProtection
            ? ["battery-protection", "battery-policy"]
            : ["battery-policy", "battery-protection"];
        Assert.Equal(
            firstWriteFails ? expected[..1] : expected,
            client.MutationOperations.Where(operation => operation.StartsWith("battery-", StringComparison.Ordinal)));
        Assert.Equal(firstWriteFails, viewModel.HasGlobalBatteryPolicyDraft);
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
