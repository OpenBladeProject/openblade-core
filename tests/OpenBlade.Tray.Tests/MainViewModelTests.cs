using System.Collections;
using System.Collections.Concurrent;
using System.ComponentModel;
using System.Threading.Channels;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.Tray.Tests;

public sealed partial class MainViewModelTests
{
    [Theory]
    [InlineData(false, false, true)]
    [InlineData(false, true, true)]
    [InlineData(true, true, false)]
    [InlineData(null, true, false)]
    public async Task UnclassifiedOrdinaryControlsCannotImplicitlyExitHyperBoost(
        bool? active, bool supportsHyperBoost, bool available)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        DeviceCapabilities capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            SupportsOrdinaryThermalControlOnUnclassifiedExternalPower = true,
            HyperBoostAccess = supportsHyperBoost ? DeviceFeatureAccess.ReadWrite : null,
        };
        ServiceStatusSnapshot ready = CreateStatus(true, false, capabilities: capabilities) with
        {
            ActivePowerSource = PowerSource.ExternalUnknown,
            ExternalPowerPresent = true,
            ConfirmedState = new(PerformancePreset.Balanced, FanMode.Automatic, null, null)
            { HyperBoostActive = active },
            Message = $"Unclassified HB={active};cap={supportsHyperBoost}",
        };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, ready);
        Assert.Equal(available, viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Silent));
        Assert.Equal(available, viewModel.SetFanModeCommand.CanExecute(FanMode.Fixed));
        Assert.Equal(available, viewModel.AvailableActivePerformanceOptions.Count > 0);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task DirectBatteryControlsUsePositiveAcPresenceWithoutChoosingProfileSlot(bool presence)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot ready = CreateStatus(true, false) with
        {
            ActivePowerSource = PowerSource.ExternalUnknown,
            ExternalPowerPresent = presence,
            ConfirmedState = new(PerformancePreset.Balanced, FanMode.Automatic,
                new ConfirmedBatteryState(true, 80, false), null)
            { HyperBoostActive = false },
            Message = $"Direct battery unclassified presence={presence}",
        };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, ready);
        Assert.Equal(presence, viewModel.CanAdjustChargeLimit);
        Assert.Equal(presence, viewModel.SetChargeLimitCommand.CanExecute(80));
        Assert.Equal(presence, viewModel.ToggleBatteryProtectionCommand.CanExecute(null));
        Assert.Equal(presence, viewModel.ToggleFullChargeCommand.CanExecute(true));
        Assert.False(viewModel.SaveLaptopProfileDraftCommand.CanExecute(null));
        Assert.Equal(PowerSource.ExternalUnknown, viewModel.ActivePowerSource);
    }

    [Theory]
    [InlineData(true, true, true)]
    [InlineData(true, false, false)]
    [InlineData(false, true, false)]
    public async Task UnclassifiedExternalControlsUsePositivePresenceAndReviewedOrdinaryCapability(
        bool presence, bool ordinaryCapability, bool thermalAvailable)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        DeviceCapabilities capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            SupportsOrdinaryThermalControlOnUnclassifiedExternalPower = ordinaryCapability,
            PerformancePresets = Enum.GetValues<PerformancePreset>().ToHashSet(),
            HyperBoostAccess = DeviceFeatureAccess.ReadWrite,
            HyperBoostWithoutCoolingPadAccess = DeviceFeatureAccess.ReadWrite,
        };
        ServiceStatusSnapshot ready = CreateStatus(true, false, capabilities: capabilities) with
        {
            ActivePowerSource = PowerSource.ExternalUnknown,
            ExternalPowerPresent = presence,
            ConfirmedState = new(PerformancePreset.Balanced, FanMode.Automatic, null,
                ProfileDefaults.CreateSafeDefaults().PluggedIn.Lighting)
            { HyperBoostActive = false },
            ExternalChanges = [DeviceSubsystem.Performance],
            Message = $"Unclassified presence={presence};ordinary={ordinaryCapability}",
        };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, ready);
        Assert.Equal(PowerSource.ExternalUnknown, viewModel.ActivePowerSource);
        Assert.Equal(presence ? "AC profile · Wattage unknown" : "External power (unclassified)", viewModel.ActivePowerSourceLabel);
        Assert.Equal(thermalAvailable, viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Silent));
        Assert.Equal(thermalAvailable, viewModel.SetFanModeCommand.CanExecute(FanMode.Fixed));
        Assert.Equal(presence, viewModel.SetLightingCommand.CanExecute(ready.Profiles.PluggedIn.Lighting));
        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.False(viewModel.CanToggleGpuClockTuning);
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.BatteryBalanced));
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.BatterySaver));
        Assert.DoesNotContain(viewModel.AvailableActivePerformanceOptions,
            option => option.Value is PerformancePreset.BatteryBalanced or PerformancePreset.BatterySaver);
        Assert.Equal(presence, viewModel.CanEditWindowsPowerMode);
        Assert.False(viewModel.CanReapplyChangedSettings);
        Assert.False(viewModel.SaveLaptopProfileDraftCommand.CanExecute(null));
        Assert.Equal(thermalAvailable, viewModel.AvailableActivePerformanceOptions.Count > 0);
    }

    [Theory]
    [InlineData(PowerSource.PluggedIn, true, true, false)]
    [InlineData(PowerSource.UsbC, true, true, false)]
    [InlineData(PowerSource.PluggedIn, false, true, false)]
    [InlineData(PowerSource.PluggedIn, true, false, false)]
    [InlineData(PowerSource.PluggedIn, true, true, true)]
    public async Task RetainedSourceIsPresentationOnlyForManualAdmission(
        PowerSource retained, bool presence, bool ordinaryCapability, bool blocked)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        DeviceCapabilities capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            SupportsOrdinaryThermalControlOnUnclassifiedExternalPower = ordinaryCapability,
            PerformancePresets = Enum.GetValues<PerformancePreset>().ToHashSet(),
            HyperBoostAccess = DeviceFeatureAccess.ReadWrite,
            HyperBoostWithoutCoolingPadAccess = DeviceFeatureAccess.ReadWrite,
        };
        ServiceStatusSnapshot status = CreateStatus(true, blocked, capabilities: capabilities) with
        {
            ActivePowerSource = retained,
            ObservationReason = DeviceObservationReason.RetainedPowerSource,
            ExternalPowerPresent = presence,
            ConfirmedState = new(PerformancePreset.Balanced, FanMode.Automatic, null,
                ProfileDefaults.CreateSafeDefaults().PluggedIn.Lighting)
            { HyperBoostActive = false },
            ExternalChanges = [DeviceSubsystem.Performance],
            Message = $"Retained {retained}/{presence}/{ordinaryCapability}/{blocked}",
        };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status);
        Assert.Equal(retained, viewModel.ActivePowerSource);
        Assert.Equal(PowerSource.ExternalUnknown, viewModel.ControlPowerSource);
        Assert.Equal(presence && ordinaryCapability && !blocked,
            viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Silent));
        Assert.Equal(presence && ordinaryCapability && !blocked,
            viewModel.SetFanModeCommand.CanExecute(FanMode.Fixed));
        Assert.Equal(presence && !blocked,
            viewModel.SetLightingCommand.CanExecute(status.Profiles.PluggedIn.Lighting));
        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.False(viewModel.CanToggleGpuClockTuning);
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.BatteryBalanced));
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.BatterySaver));
        Assert.DoesNotContain(viewModel.AvailableActivePerformanceOptions,
            option => option.Value is PerformancePreset.BatteryBalanced or PerformancePreset.BatterySaver);
        Assert.Equal(presence && !blocked, viewModel.CanEditWindowsPowerMode);
        Assert.False(viewModel.CanReapplyChangedSettings);
        Assert.False(viewModel.SaveLaptopProfileDraftCommand.CanExecute(null));

        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status with
        {
            Revision = status.Revision + 1,
            ObservationReason = DeviceObservationReason.None,
            WritesBlocked = false,
            Message = "Classification confirmed",
        });
        Assert.Equal(retained, viewModel.ControlPowerSource);
        Assert.True(viewModel.CanEditWindowsPowerMode);
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.BatterySaver));
        Assert.Contains(viewModel.AvailableActivePerformanceOptions,
            option => option.Value == PerformancePreset.BatteryBalanced);
    }

    [Fact]
    public async Task RetainedSourceCannotEnableAdvancedGpuControlsThroughOrdinaryPerformanceAdmission()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        var offsets = new GpuClockOffsetSettings(0, 0);
        ServiceStatusSnapshot baseline = CreateStatus(true, false);
        ServiceStatusSnapshot ready = baseline with
        {
            ExternalPowerPresent = true,
            Capabilities = baseline.Capabilities! with
            {
                SupportsOrdinaryThermalControlOnUnclassifiedExternalPower = true,
                GpuOverclock = new GpuOverclockCapabilities(
                    new DeviceNumericRange(-1000, 400, null),
                    new DeviceNumericRange(-1000, 3000, null),
                    DeviceFeatureAccess.ReadWrite),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                Fans = FanMode.Automatic,
                HyperBoostActive = false,
                GpuClockOffsets = new GpuClockOffsetCapabilities("Reviewed GPU",
                    new GpuClockOffsetRange(-1000, 1000, 0),
                    new GpuClockOffsetRange(-1000, 3000, 0)),
            },
            DesiredState = baseline.DesiredState with
            {
                GpuClockTuning = new GpuClockTuningSettings(true, offsets),
            },
            Message = "Classified with writable GPU tuning",
        };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, ready);
        Assert.True(viewModel.CanToggleGpuClockTuning);
        Assert.True(viewModel.CanEditGpuClockTuning);

        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, ready with
        {
            Revision = ready.Revision + 1,
            ObservationReason = DeviceObservationReason.RetainedPowerSource,
            Message = "Current classification unavailable",
        });
        Assert.Equal(PowerSource.PluggedIn, viewModel.ActivePowerSource);
        Assert.True(viewModel.CanEditPerformance);
        Assert.True(viewModel.IsGpuClockTuningVisible);
        Assert.True(viewModel.IsGpuClockTuningEnabled);
        Assert.False(viewModel.CanToggleGpuClockTuning);
        Assert.False(viewModel.CanEditGpuClockTuning);
        await Assert.ThrowsAsync<InvalidOperationException>(() =>
            viewModel.SetGpuClockOffsetsAsync(new GpuClockOffsetSettings(100, 200), CancellationToken.None));
        Assert.Null(client.PerformanceOverride);
    }

    [Fact]
    public async Task CompactProfileComparison_PutsTheActiveProfileFirstAndStillAllowsReviewingOthers()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        var baseline = CreateStatus(verified: true, blocked: false);
        foreach (PowerSource source in new[] { PowerSource.UsbC, PowerSource.Battery, PowerSource.PluggedIn })
        {
            client.Publish(baseline with { ActivePowerSource = source });
            await WaitUntilAsync(() => viewModel.ActivePowerSource == source);
            Assert.Equal(source, viewModel.ProfileComparisonOptions[0].Source);
            Assert.Equal(source, viewModel.SelectedProfileComparisonOption.Source);
            Assert.Equal(3, viewModel.ProfileComparisonOptions.Select(option => option.Source).Distinct().Count());
            viewModel.SelectedProfileComparisonOption = viewModel.ProfileComparisonOptions[1];
            Assert.False(viewModel.IsSelectedProfileActive);
            Assert.Equal(source, viewModel.ActivePowerSource);
            viewModel.SelectActiveProfileComparison();
            Assert.True(viewModel.IsSelectedProfileActive);
        }
    }

    [Fact]
    public async Task LocalizedInstanceDefaultsFollowTheCurrentCulture()
    {
        string englishUnavailable;
        string englishBatteryOption;
        using (new CultureScope("en-US"))
        {
            await using var english = new MainViewModel(
                new FakeServiceClient(),
                new RecordingDispatcher());
            englishUnavailable = english.CurrentBatterySettingLabel;
            englishBatteryOption = english.ProfileComparisonOptions
                .Single(option => option.Source == PowerSource.Battery)
                .Label;
        }

        using var culture = new CultureScope("qps-ploc");
        await using var pseudo = new MainViewModel(
            new FakeServiceClient(),
            new RecordingDispatcher());
        Assert.StartsWith("[!! ", pseudo.CurrentBatterySettingLabel, StringComparison.Ordinal);
        Assert.NotEqual(englishUnavailable, pseudo.CurrentBatterySettingLabel);
        string pseudoBatteryOption = pseudo.ProfileComparisonOptions
            .Single(option => option.Source == PowerSource.Battery)
            .Label;
        Assert.StartsWith("[!! ", pseudoBatteryOption, StringComparison.Ordinal);
        Assert.NotEqual(englishBatteryOption, pseudoBatteryOption);
    }

    [Fact]
    public async Task ProfileRelationshipStatus_UsesTypedExternalChangesUnderPseudoCulture()
    {
        using var culture = new CultureScope("qps-ploc");
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ExternalChanges =
            [
                DeviceSubsystem.Performance,
                DeviceSubsystem.Fans,
                DeviceSubsystem.Lighting,
            ],
        });
        await WaitUntilAsync(() => viewModel.IsConnected);

        string changedOutside = TrayText.Get("Changed outside OpenBlade");
        string matchesProfile = TrayText.Get("Matches saved profile");
        Assert.Equal(changedOutside, viewModel.ThermalProfileRelationshipStatus);
        Assert.Equal(changedOutside, viewModel.LightingProfileRelationshipStatus);
        Assert.NotEqual(matchesProfile, viewModel.ThermalProfileRelationshipStatus);
        Assert.NotEqual(matchesProfile, viewModel.LightingProfileRelationshipStatus);
    }

    [Theory]
    [InlineData(false, false)]
    [InlineData(true, true)]
    public async Task WindowsPowerMode_CannotStageWhenProfileCannotBeSaved(
        bool deviceVerified,
        bool writesBlocked)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot ready = CreateStatus(verified: true, blocked: false);
        client.Publish(ready);
        await WaitUntilAsync(() => viewModel.CanEditWindowsPowerMode);

        client.Publish(ready with
        {
            Revision = 2,
            DeviceVerified = deviceVerified,
            WritesBlocked = writesBlocked,
            Message = "Controls unavailable",
        });
        await WaitUntilAsync(() => !viewModel.CanControlHardware);

        Assert.False(viewModel.CanEditWindowsPowerMode);
        viewModel.StageWindowsPowerMode(WindowsPowerMode.BestPerformance);
        Assert.False(viewModel.HasThermalProfileDraft);
    }

    [Fact]
    public async Task WindowsPowerMode_ServiceProfileUpdateNotifiesDashboardSelection()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        await PushAsync(client, dispatcher, initial);
        var changedProperties = new ConcurrentQueue<string?>();
        viewModel.PropertyChanged += (_, args) => changedProperties.Enqueue(args.PropertyName);

        await PushAsync(client, dispatcher, initial with
        {
            Revision = 2,
            Profiles = initial.Profiles with
            {
                WindowsPowerModes = initial.Profiles.WindowsPowerModes
                    .WithPerformance(
                        PerformancePreset.Balanced,
                        WindowsPowerMode.Balanced),
            },
        });
        Assert.Equal(
            "Balanced",
            viewModel.PluggedInProfilePresentation.WindowsPowerMode.Text);

        Assert.Equal(WindowsPowerMode.Balanced, viewModel.SelectedWindowsPowerModeOption.Value);
        Assert.Contains(nameof(MainViewModel.SelectedWindowsPowerModeOption), changedProperties);
        Assert.Contains(nameof(MainViewModel.SelectedWindowsPowerModeDescription), changedProperties);
    }

    [Fact]
    public async Task WindowsPowerMode_StagesWithProfileAndSavesThroughLaptopActions()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.Equal(
            ["Leave unchanged", "Best power efficiency", "Balanced", "Best performance"],
            viewModel.AvailableWindowsPowerModeOptions.Select(option => option.Label));
        Assert.Equal(
            [
                "Keeps the current Windows setting.",
                "Favors lower energy use.",
                "Balances performance and energy use.",
                "Favors responsiveness over energy use.",
            ],
            viewModel.AvailableWindowsPowerModeOptions.Select(option => option.Description));
        Assert.Null(viewModel.SelectedWindowsPowerModeOption.Value);
        Assert.Equal(
            "Leaves the Windows setting unchanged whenever Balanced is selected.",
            viewModel.SelectedWindowsPowerModeDescription);

        viewModel.StageWindowsPowerMode(WindowsPowerMode.BestPerformance);

        Assert.True(viewModel.HasThermalProfileDraft);
        Assert.Equal(
            WindowsPowerMode.BestPerformance,
            viewModel.SelectedWindowsPowerModeOption.Value);
        Assert.Contains("Balanced", viewModel.SelectedWindowsPowerModeDescription);
        Assert.Equal("Leave unchanged", viewModel.PluggedInProfilePresentation.WindowsPowerMode.Text);
        Assert.True(viewModel.PluggedInProfilePresentation.WindowsPowerMode.IsPending);
        Assert.Equal(
            "Best performance",
            viewModel.PluggedInProfilePresentation.WindowsPowerMode.PendingText);
        Assert.True(viewModel.UsbCProfilePresentation.WindowsPowerMode.IsPending);
        Assert.Equal(
            "Best performance",
            viewModel.UsbCProfilePresentation.WindowsPowerMode.PendingText);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Equal(
            WindowsPowerMode.BestPerformance,
            client.LastProfiles?.WindowsPowerModes.Balanced);
        Assert.Null(client.LastProfiles?.PluggedIn.WindowsPowerMode);
        Assert.False(viewModel.HasThermalProfileDraft);
    }

    [Fact]
    public async Task WindowsPowerMode_DraftFollowsLaptopPresetAndKeepsOtherAssociations()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.IsConnected);

        viewModel.StageWindowsPowerMode(WindowsPowerMode.Balanced);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);
        viewModel.StageWindowsPowerMode(WindowsPowerMode.BestPerformance);

        Assert.Equal(
            WindowsPowerMode.BestPerformance,
            viewModel.SelectedWindowsPowerModeOption.Value);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Equal(
            WindowsPowerMode.Balanced,
            client.LastProfiles?.WindowsPowerModes.Balanced);
        Assert.Equal(
            WindowsPowerMode.BestPerformance,
            client.LastProfiles?.WindowsPowerModes.Performance);
    }

    [Fact]
    public async Task WindowsPowerMode_NewPresetDraftsRemainIndependentAcrossSelectionAndSave()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status with
        {
            Capabilities = status.Capabilities! with
            {
                PerformancePresets = new HashSet<PerformancePreset>
                {
                    PerformancePreset.Balanced, PerformancePreset.Performance,
                    PerformancePreset.Turbo, PerformancePreset.MaximumPower,
                    PerformancePreset.Gaming, PerformancePreset.Creator,
                },
            },
        });
        AsyncRelayCommand select = Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand);
        await select.ExecuteAsync(PerformancePreset.Performance);
        viewModel.StageWindowsPowerMode(WindowsPowerMode.BestPowerEfficiency);
        await select.ExecuteAsync(PerformancePreset.Turbo);
        viewModel.StageWindowsPowerMode(WindowsPowerMode.BestPerformance);
        await select.ExecuteAsync(PerformancePreset.MaximumPower);
        viewModel.StageWindowsPowerMode(WindowsPowerMode.Balanced);
        await select.ExecuteAsync(PerformancePreset.Gaming);
        viewModel.StageWindowsPowerMode(WindowsPowerMode.BestPerformance);
        await select.ExecuteAsync(PerformancePreset.Creator);
        viewModel.StageWindowsPowerMode(WindowsPowerMode.BestPowerEfficiency);
        await select.ExecuteAsync(PerformancePreset.Gaming);
        Assert.Equal(WindowsPowerMode.BestPerformance, viewModel.SelectedWindowsPowerModeOption.Value);
        await select.ExecuteAsync(PerformancePreset.Creator);
        Assert.Equal(WindowsPowerMode.BestPowerEfficiency, viewModel.SelectedWindowsPowerModeOption.Value);
        await select.ExecuteAsync(PerformancePreset.Turbo);
        Assert.Equal(WindowsPowerMode.BestPerformance, viewModel.SelectedWindowsPowerModeOption.Value);
        await select.ExecuteAsync(PerformancePreset.Performance);
        Assert.Equal(WindowsPowerMode.BestPowerEfficiency, viewModel.SelectedWindowsPowerModeOption.Value);
        await select.ExecuteAsync(PerformancePreset.MaximumPower);
        Assert.Equal(WindowsPowerMode.Balanced, viewModel.SelectedWindowsPowerModeOption.Value);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand).ExecuteAsync(null);
        Assert.Equal(WindowsPowerMode.BestPowerEfficiency, client.LastProfiles?.WindowsPowerModes.Performance);
        Assert.Equal(WindowsPowerMode.BestPerformance, client.LastProfiles?.WindowsPowerModes.Turbo);
        Assert.Equal(WindowsPowerMode.Balanced, client.LastProfiles?.WindowsPowerModes.MaximumPower);
        Assert.Equal(WindowsPowerMode.BestPerformance, client.LastProfiles?.WindowsPowerModes.Gaming);
        Assert.Equal(WindowsPowerMode.BestPowerEfficiency, client.LastProfiles?.WindowsPowerModes.Creator);
    }

    [Fact]
    public async Task WindowsPowerMode_DraftSurvivesPowerSourceTransition()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.IsConnected);

        viewModel.StageWindowsPowerMode(WindowsPowerMode.BestPerformance);
        var draftNotifications = new ConcurrentQueue<(PowerSource Source, bool HasDraft)>();
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName == nameof(MainViewModel.ActivePowerSource))
            {
                draftNotifications.Enqueue(
                    (viewModel.ActivePowerSource, viewModel.HasActiveProfileDraft));
            }
        };
        client.Publish(initial with
        {
            Revision = 2,
            ActivePowerSource = PowerSource.UsbC,
        });
        await WaitUntilAsync(() => viewModel.ActivePowerSource == PowerSource.UsbC);

        Assert.True(viewModel.HasThermalProfileDraft);
        Assert.True(viewModel.HasActiveProfileDraft);
        // HasActiveProfileDraft stays true, so it is no longer re-announced.
        // The power-source announcement that does fire must already observe the
        // draft re-keyed to the new source.
        Assert.NotEmpty(draftNotifications);
        Assert.All(
            draftNotifications,
            notification =>
            {
                Assert.Equal(PowerSource.UsbC, notification.Source);
                Assert.True(notification.HasDraft);
            });
        Assert.Equal(
            WindowsPowerMode.BestPerformance,
            viewModel.SelectedWindowsPowerModeOption.Value);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);
        Assert.Equal(
            WindowsPowerMode.BestPerformance,
            client.LastProfiles?.WindowsPowerModes.Balanced);
    }

    [Fact]
    public async Task WindowsPowerMode_MaximumFansEditsDesiredPresetAssociation()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        ProfileSet profiles = initial.Profiles with
        {
            WindowsPowerModes = initial.Profiles.WindowsPowerModes.WithPerformance(
                PerformancePreset.Balanced,
                WindowsPowerMode.BestPerformance),
        };
        client.Publish(initial with
        {
            Profiles = profiles,
            ConfirmedState = initial.ConfirmedState! with
            {
                Performance = null,
                Fans = FanMode.Maximum,
            },
        });
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.Equal(PerformancePreset.Balanced, viewModel.SelectedPerformance);
        Assert.Equal(
            WindowsPowerMode.BestPerformance,
            viewModel.SelectedWindowsPowerModeOption.Value);
        Assert.True(viewModel.CanEditWindowsPowerMode);

        viewModel.StageWindowsPowerMode(WindowsPowerMode.Balanced);

        Assert.True(viewModel.HasThermalProfileDraft);
        Assert.Equal(
            WindowsPowerMode.Balanced,
            viewModel.SelectedWindowsPowerModeOption.Value);
    }

    [Fact]
    public async Task WindowsPowerMode_UnknownSourceStillShowsStoredAssociation()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial with
        {
            ActivePowerSource = PowerSource.ExternalUnknown,
            Profiles = initial.Profiles with
            {
                WindowsPowerModes = initial.Profiles.WindowsPowerModes.WithPerformance(
                    PerformancePreset.Balanced,
                    WindowsPowerMode.BestPerformance),
            },
        });
        await WaitUntilAsync(() =>
            viewModel.SelectedWindowsPowerModeOption.Value == WindowsPowerMode.BestPerformance);

        Assert.Equal(
            WindowsPowerMode.BestPerformance,
            viewModel.SelectedWindowsPowerModeOption.Value);
        Assert.Contains("Balanced", viewModel.SelectedWindowsPowerModeDescription);
        Assert.False(viewModel.CanEditWindowsPowerMode);
    }

    [Fact]
    public async Task GpuAppCleanupVisibilityPublishesConfirmedChanges()
    {
        await using var viewModel = new MainViewModel(
            new FakeServiceClient(),
            new RecordingDispatcher());
        List<string?> changed = [];
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName);

        await viewModel.SetGpuAppCleanupVisibleAsync(true, CancellationToken.None);
        await viewModel.SetGpuAppCleanupVisibleAsync(true, CancellationToken.None);
        await viewModel.SetGpuAppCleanupVisibleAsync(false, CancellationToken.None);

        Assert.False(viewModel.IsGpuAppCleanupVisible);
        Assert.Equal(
            2,
            changed.Count(name => name == nameof(MainViewModel.IsGpuAppCleanupVisible)));
    }

    [Fact]
    public async Task FirmwareCards_PresentInstalledMcuVersionConsistently()
    {
        var firmware = new FirmwareVersions(
            "3.01",
            "1.04",
            "1.7.0.0",
            "95.04.5C.40.A9",
            RazerBladeModelCatalog.OpenBladeTargetModelNumber);
        var client = new FakeServiceClient();
        await using var mainViewModel = new MainViewModel(
            client,
            new RecordingDispatcher());
        await using var firmwareViewModel = new FirmwareUpdateAssistantViewModel(
            new StubFirmwareUpdateClient());

        await mainViewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            Firmware = firmware,
        });
        firmwareViewModel.UpdateInstalledFirmware(firmware);
        await WaitUntilAsync(() => mainViewModel.IsConnected);

        Assert.Equal("1.07", mainViewModel.AboutMcuVersionStatus);
        Assert.Equal(
            firmwareViewModel.InstalledMcuVersion,
            mainViewModel.AboutMcuVersionStatus);
        Assert.False(mainViewModel.HasUntestedPlatformVersion);
        Assert.Empty(mainViewModel.DashboardTestedPlatformWarningMessage);
        Assert.Equal("1.7.0.0", mainViewModel.DetectedFirmware?.McuVersion);
    }

    [Fact]
    public async Task LightingPowerPolicyEditor_StagesAndSavesRulesToActiveProfile()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.IsConnected);

        viewModel.LightingTurnOffWithDisplayEditor = true;
        viewModel.LightingIdleTimeoutEnabledEditor = true;
        viewModel.LightingIdleTimeoutMinutesEditor = 12;
        LightingPowerPolicy draft = viewModel.LightingPowerPolicyDraft;

        Assert.True(viewModel.HasUnsavedLightingPowerPolicy);
        Assert.True(viewModel.SaveLightingPowerPolicyCommand.CanExecute(draft));

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLightingPowerPolicyCommand)
            .ExecuteAsync(draft);

        Assert.Null(client.LastProfiles);
        Assert.True(viewModel.HasLightingProfileDraft);
        Assert.False(viewModel.HasUnsavedLightingPowerPolicy);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLightingProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Equal(
            new LightingPowerPolicy(true, 12),
            client.LastProfiles?.PluggedIn.EffectiveLightingPowerPolicy);
        Assert.Equal(
            LightingPowerPolicy.Disabled,
            client.LastProfiles?.UsbC.EffectiveLightingPowerPolicy);
        Assert.False(viewModel.HasLightingProfileDraft);
    }

    [Fact]
    public async Task ProfileEditors_ReportUnsavedChangesUntilSaveThenReloadCleanly()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        var unsavedTransitions = new List<bool>();
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName == nameof(MainViewModel.HasUnsavedProfileChanges))
            {
                unsavedTransitions.Add(viewModel.HasUnsavedProfileChanges);
            }
        };
        await viewModel.StartAsync();
        LightingSettings usbCLighting = new(
            LightingEffect.Static,
            new RgbColor(10, 20, 30),
            45);
        ServiceStatusSnapshot original = CreateStatus(verified: true, blocked: false);
        ServiceStatusSnapshot baseline = original with
        {
            Profiles = original.Profiles with
            {
                UsbC = original.Profiles.UsbC with { Lighting = usbCLighting },
            },
        };
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.False(viewModel.HasUnsavedProfileChanges);
        Assert.False(viewModel.SaveProfilesCommand.CanExecute(null));
        Assert.Equal("Ready", viewModel.ProfileStateLabel);

        viewModel.PluggedInPerformanceEditor = PerformancePreset.Performance;
        client.Publish(baseline with
        {
            Revision = 2,
            Message = "Periodic observation",
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "Periodic observation");

        Assert.True(viewModel.HasUnsavedProfileChanges);
        Assert.Equal(
            PerformancePreset.Performance,
            viewModel.PluggedInPerformanceEditor);
        Assert.True(viewModel.SaveProfilesCommand.CanExecute(null));

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveProfilesCommand)
            .ExecuteAsync(null);

        Assert.False(viewModel.HasUnsavedProfileChanges);
        Assert.False(viewModel.SaveProfilesCommand.CanExecute(null));
        Assert.Equal(
            PerformancePreset.Performance,
            viewModel.Profiles.PluggedIn.Performance);
        Assert.Equal(usbCLighting, viewModel.Profiles.UsbC.Lighting);
        Assert.Equal(usbCLighting, client.LastProfiles?.UsbC.Lighting);

        ProfileSet reloaded = baseline.Profiles with
        {
            PluggedIn = baseline.Profiles.PluggedIn with
            {
                Performance = PerformancePreset.Silent,
            },
        };
        client.Publish(baseline with
        {
            Revision = 3,
            Message = "Profiles reloaded",
            Profiles = reloaded,
        });
        await WaitUntilAsync(() =>
            viewModel.PluggedInPerformanceEditor == PerformancePreset.Silent);

        Assert.False(viewModel.HasUnsavedProfileChanges);
        Assert.Equal([true, false], unsavedTransitions);
    }

    // The view model is not thread-safe: the app keeps commands and updates on the UI
    // thread. A test that continued halfway through an update would race with it.
    [Fact]
    public async Task WaitUntilAsync_WaitsForTheRunningUpdateToFinish()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        var halfway = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        using var finish = new ManualResetEventSlim();
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName == nameof(MainViewModel.IsConnected) && viewModel.IsConnected)
            {
                halfway.TrySetResult();
                finish.Wait(TimeSpan.FromSeconds(5));
            }
        };
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await halfway.Task.WaitAsync(TimeSpan.FromSeconds(5));

        Task wait = WaitUntilAsync(() => viewModel.IsConnected);
        await Task.Delay(100);
        bool finishedEarly = wait.IsCompleted;
        finish.Set();
        await wait;

        Assert.False(finishedEarly);
    }

    [Fact]
    public async Task ActiveProfileChanges_StayDraftedUntilSaveThenClearTemporaryOverrides()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseStatus = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                ChargeLimits = ChargeLimits(),
            });
        ProfileSet initialProfiles = baseStatus.Profiles with
        {
            PluggedIn = baseStatus.Profiles.PluggedIn with
            {
                Performance = PerformancePreset.Silent,
            },
        };
        ServiceStatusSnapshot original = baseStatus with
        {
            Profiles = initialProfiles,
            ConfirmedState = baseStatus.ConfirmedState! with
            {
                Performance = PerformancePreset.Silent,
                Fans = FanMode.Automatic,
            },
            DesiredState = baseStatus.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Silent,
                    SettingValueSource.PowerProfile),
            },
        };
        client.Publish(original);
        await WaitUntilAsync(() => viewModel.IsConnected);

        LightingSettings lighting = LightingSettingsFactory.Static(
            new RgbColor(90, 80, 70),
            brightness: 68);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Balanced);
        client.Publish(original with
        {
            Revision = 2,
            Message = "Performance applied",
            ConfirmedState = original.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
            },
            DesiredState = original.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Balanced,
                    SettingValueSource.TemporaryOverride),
            },
            PerformanceOverride = client.PerformanceOverride,
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "Performance applied");
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetFanModeCommand)
            .ExecuteAsync(FanMode.Maximum);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetLightingCommand)
            .ExecuteAsync(lighting);
        var display = new DisplayProfileSettings("drr-48-240", false, "srgb");
        viewModel.RecordDisplayProfileChange(PowerSource.PluggedIn, display);

        Assert.True(viewModel.HasActiveProfileDraft);
        Assert.True(viewModel.HasUnsavedProfileChanges);
        Assert.True(viewModel.IsPluggedInProfileDraft);
        Assert.False(viewModel.IsBatteryProfileDraft);
        Assert.False(viewModel.IsUsbCProfileDraft);
        Assert.Equal("AC", viewModel.ActiveProfileDraftName);
        Assert.False(viewModel.HasAttention);
        Assert.Contains("Maximum", viewModel.PendingActiveProfileSummary);
        Assert.Contains("Static", viewModel.PendingActiveProfileSummary);
        Assert.Contains("drr-48-240", viewModel.PendingActiveProfileSummary);
        Assert.Contains("Maximum", viewModel.PluggedInProfileThermalSummary);
        Assert.Contains("Static", viewModel.PluggedInProfileLightingSummary);
        Assert.Contains("drr-48-240", viewModel.PluggedInProfileDisplaySummary);
        Assert.Equal("Silent", viewModel.PluggedInProfilePresentation.PowerMode.Text);
        Assert.Equal("Not set", viewModel.PluggedInProfilePresentation.GpuTuning.Text);
        Assert.Equal("Automatic", viewModel.PluggedInProfilePresentation.Fans.Text);
        Assert.Equal("Off", viewModel.PluggedInProfilePresentation.LightingEffect.Text);
        Assert.Equal("Not set", viewModel.PluggedInProfilePresentation.DisplayRefreshRate.Text);
        Assert.Equal("Not set", viewModel.PluggedInProfilePresentation.DisplayColorProfile.Text);
        Assert.True(viewModel.PluggedInProfilePresentation.PowerMode.IsPending);
        Assert.Equal(
            "Pending: Balanced",
            viewModel.PluggedInProfilePresentation.PowerMode.PendingDescription);
        Assert.True(viewModel.PluggedInProfilePresentation.Fans.IsPending);
        Assert.Equal(
            "Pending: Maximum",
            viewModel.PluggedInProfilePresentation.Fans.PendingDescription);
        Assert.True(viewModel.PluggedInProfilePresentation.LightingEffect.IsPending);
        Assert.True(viewModel.PluggedInProfilePresentation.LightingBrightness.IsPending);
        Assert.True(viewModel.PluggedInProfilePresentation.LightingColor.IsPending);
        Assert.True(viewModel.PluggedInProfilePresentation.DisplayRefreshRate.IsPending);
        Assert.True(viewModel.PluggedInProfilePresentation.DisplayHdr.IsPending);
        Assert.True(viewModel.PluggedInProfilePresentation.DisplayColorProfile.IsPending);
        Assert.False(viewModel.PluggedInProfilePresentation.GpuTuning.IsPending);
        Assert.Null(viewModel.PluggedInProfilePresentation.GpuTuning.PendingDescription);
        Assert.Equal(
            "AC GPU tuning: Not set",
            viewModel.PluggedInProfilePresentation.GpuTuning.AccessibilityDescription);
        Assert.False(viewModel.PluggedInProfilePresentation.LogoLighting.IsPending);
        Assert.False(viewModel.PluggedInProfilePresentation.LightingDisplayOff.IsPending);
        Assert.False(viewModel.PluggedInProfilePresentation.LightingIdle.IsPending);
        Assert.False(viewModel.PluggedInProfilePresentation.FunctionKeyBehavior.IsPending);
        Assert.False(viewModel.UsbCProfilePresentation.PowerMode.IsPending);
        Assert.False(viewModel.BatteryProfilePresentation.PowerMode.IsPending);
        Assert.Equal(PowerSource.PluggedIn, viewModel.SelectedProfileComparisonOption.Source);
        Assert.True(viewModel.IsSelectedProfileActive);
        Assert.True(viewModel.IsSelectedProfileDraft);
        Assert.Equal(
            viewModel.PluggedInProfilePresentation,
            viewModel.SelectedProfilePresentation);
        Assert.Equal(original.Profiles, viewModel.Profiles);
        Assert.Equal(
            OverrideLifetime.UntilPowerSourceChange,
            client.PerformanceOverride!.Lifetime);
        Assert.Equal(
            OverrideLifetime.UntilPowerSourceChange,
            client.FanOverride!.Lifetime);
        Assert.Equal(
            OverrideLifetime.UntilPowerSourceChange,
            client.LightingOverride!.Lifetime);
        Assert.True(viewModel.SaveProfilesCommand.CanExecute(null));

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveProfilesCommand)
            .ExecuteAsync(null);

        Assert.NotNull(client.LastProfiles);
        Assert.Equal(PerformancePreset.Balanced, client.LastProfiles.PluggedIn.Performance);
        Assert.Equal(FanMode.Maximum, client.LastProfiles.PluggedIn.Fans);
        Assert.Equal(lighting, client.LastProfiles.PluggedIn.Lighting);
        Assert.Equal(display, client.LastProfiles.PluggedIn.Display);
        Assert.Equal(original.Profiles.Battery, client.LastProfiles.Battery);
        Assert.Equal(original.Profiles.UsbC, client.LastProfiles.UsbC);
        Assert.Equal(original.Profiles.BatteryPolicy, client.LastProfiles.BatteryPolicy);
        Assert.Null(client.PerformanceOverride);
        Assert.Null(client.FanOverride);
        Assert.Null(client.LightingOverride);
        Assert.False(viewModel.HasActiveProfileDraft);
        Assert.False(viewModel.HasUnsavedProfileChanges);
        Assert.False(viewModel.IsPluggedInProfileDraft);
        Assert.Contains("Maximum", viewModel.PluggedInProfileThermalSummary);
        Assert.Equal("Balanced", viewModel.PluggedInProfilePresentation.PowerMode.Text);
        Assert.False(viewModel.PluggedInProfilePresentation.PowerMode.IsPending);
        Assert.Null(viewModel.PluggedInProfilePresentation.PowerMode.PendingDescription);
        Assert.Equal("Maximum", viewModel.PluggedInProfilePresentation.Fans.Text);
        Assert.False(viewModel.PluggedInProfilePresentation.Fans.IsPending);
    }

    [Fact]
    public async Task UseLightingProfileSettings_RestoresConfirmedExternalDifferenceWithoutDraft()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
            });
        LightingSettings external = LightingSettingsFactory.Static(
            new RgbColor(12, 34, 56),
            brightness: 67);
        client.Publish(baseline with
        {
            ConfirmedState = baseline.ConfirmedState! with { Lighting = external },
            ExternalChanges = [DeviceSubsystem.Lighting],
        });
        await WaitUntilAsync(() => viewModel.HasLightingProfileDifference);

        Assert.False(viewModel.HasLightingProfileDraft);
        Assert.True(viewModel.HasLightingProfileDifference);
        Assert.True(viewModel.DiscardLightingProfileDraftCommand.CanExecute(null));

        await Assert.IsType<AsyncRelayCommand>(viewModel.DiscardLightingProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Contains("lighting:<clear>", client.MutationOperations);
        Assert.False(viewModel.HasLightingProfileDifference);
    }

    [Fact]
    public async Task UseLightingProfileSettings_RestoresUnreadableExternalDifferenceWithoutDraft()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
            });
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.IsKeyboardEffectUnconfirmed);

        Assert.False(viewModel.HasLightingProfileDifference);

        client.Publish(baseline with
        {
            Revision = baseline.Revision + 1,
            ExternalChanges = [DeviceSubsystem.Lighting],
        });
        await WaitUntilAsync(() =>
            viewModel.LightingSourceLabel == "Changed outside OpenBlade");

        Assert.False(viewModel.HasLightingProfileDraft);
        Assert.True(viewModel.IsKeyboardEffectUnconfirmed);
        Assert.True(viewModel.HasLightingProfileDifference);
        Assert.True(viewModel.DiscardLightingProfileDraftCommand.CanExecute(null));

        await Assert.IsType<AsyncRelayCommand>(viewModel.DiscardLightingProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Contains("lighting:<clear>", client.MutationOperations);

        client.Publish(baseline with { Revision = baseline.Revision + 2 });
        await WaitUntilAsync(() =>
            viewModel.LightingSourceLabel != "Changed outside OpenBlade");

        Assert.False(viewModel.HasLightingProfileDifference);
    }

    [Fact]
    public async Task PowerSourceRefresh_DoesNotPublishTransientProfileDifference()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot ac = CreateStatus(verified: true, blocked: false);
        client.Publish(ac);
        await WaitUntilAsync(() =>
            viewModel.IsConnected
            && viewModel.ActivePowerSource == PowerSource.PluggedIn);

        var publishedDifferences = new List<bool>();
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName == nameof(viewModel.HasLaptopPageProfileDifference))
            {
                publishedDifferences.Add(viewModel.HasLaptopPageProfileDifference);
            }
        };

        PowerProfile battery = ac.Profiles.Battery;
        client.Publish(ac with
        {
            Revision = ac.Revision + 1,
            ActivePowerSource = PowerSource.Battery,
            ConfirmedState = ac.ConfirmedState! with
            {
                Performance = battery.Performance,
                Fans = battery.Fans,
            },
            DesiredState = ac.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    battery.Performance,
                    SettingValueSource.PowerProfile),
                Fans = new ResolvedSetting<FanMode>(
                    battery.Fans,
                    SettingValueSource.PowerProfile),
                FanControl = battery.FanControl,
            },
        });
        await WaitUntilAsync(() =>
            viewModel.ActivePowerSource == PowerSource.Battery
            && viewModel.SelectedPerformance == battery.Performance);

        Assert.False(viewModel.HasLaptopPageProfileDifference);
        Assert.DoesNotContain(true, publishedDifferences);
    }

    [Fact]
    public async Task SaveLightingProfileDraft_PersistsVisibleSelectionBeforeClearingOverride()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                ChargeLimits = ChargeLimits(),
            });
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.IsConnected);
        LightingSettings visibleSelection = LightingSettingsFactory.Static(
            new RgbColor(12, 34, 56),
            brightness: 67);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetLightingCommand)
            .ExecuteAsync(visibleSelection);

        Assert.Equal(visibleSelection, client.LightingOverride?.Value);
        Assert.True(viewModel.HasLightingProfileDraft);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLightingProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Equal(visibleSelection, client.LastProfiles?.PluggedIn.Lighting);
        Assert.Equal(visibleSelection, viewModel.Profiles.PluggedIn.Lighting);
        Assert.Null(client.LightingOverride);
        Assert.False(viewModel.HasLightingProfileDraft);
    }

    [Fact]
    public async Task SavedProfileRemainsSavedWhenEquivalentOverrideCleanupFails()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.IsConnected);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);
        client.MutationResults.Enqueue(
            new ControlOperationResult(ControlOperationStatus.Applied, "Profile saved."));
        client.MutationResults.Enqueue(
            new ControlOperationResult(ControlOperationStatus.Failed, "Could not clear override."));

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveProfilesCommand)
            .ExecuteAsync(null);

        Assert.NotNull(client.LastProfiles);
        Assert.Equal(PerformancePreset.Performance, viewModel.Profiles.PluggedIn.Performance);
        Assert.False(viewModel.HasActiveProfileDraft);
        Assert.False(viewModel.HasUnsavedProfileChanges);
        Assert.Equal("Could not clear override.", viewModel.OperationStatusMessage);
    }

    [Fact]
    public async Task ActiveProfileDraft_DiscardRestoresSavedControlsAndDisplay()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        ServiceStatusSnapshot original = baseline with
        {
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                Fans = FanMode.Automatic,
            },
        };
        client.Publish(original);
        await WaitUntilAsync(() => viewModel.IsConnected);
        DisplayProfileSettings? restoredDisplay = null;
        PowerSource? restoredSource = null;
        viewModel.SavedDisplayProfileRestoreRequested += (source, settings, _) =>
        {
            restoredSource = source;
            restoredDisplay = settings;
            return Task.FromResult(true);
        };

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetFanModeCommand)
            .ExecuteAsync(FanMode.Maximum);
        var originalDisplay = new DisplayProfileSettings("60", false, "native");
        viewModel.RecordDisplayProfileChange(
            PowerSource.PluggedIn,
            new DisplayProfileSettings("240", true, null),
            originalDisplay);
        Assert.True(viewModel.HasActiveProfileDraft);
        Assert.True(viewModel.PluggedInProfilePresentation.Fans.IsPending);
        Assert.Equal(
            "Pending: Maximum",
            viewModel.PluggedInProfilePresentation.Fans.PendingDescription);
        Assert.True(viewModel.PluggedInProfilePresentation.DisplayRefreshRate.IsPending);

        await Assert.IsType<AsyncRelayCommand>(viewModel.DiscardProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Null(client.FanOverride);
        Assert.Equal(PowerSource.PluggedIn, restoredSource);
        Assert.Equal(originalDisplay, restoredDisplay);
        Assert.Equal(original.Profiles, viewModel.Profiles);
        Assert.False(viewModel.HasActiveProfileDraft);
        Assert.False(viewModel.PluggedInProfilePresentation.Fans.IsPending);
        Assert.False(viewModel.PluggedInProfilePresentation.DisplayRefreshRate.IsPending);
    }

    [Fact]
    public async Task PendingProfileValue_MarksChangedManualFanCurveWithSameLabel()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        var savedFanControl = new FanControlSettings(
            FanMode.ManualCurve,
            3700,
            ManualFanCurve.Default);
        ProfileSet profiles = baseline.Profiles with
        {
            PluggedIn = baseline.Profiles.PluggedIn with
            {
                Fans = FanMode.ManualCurve,
                FanControl = savedFanControl,
            },
        };
        client.Publish(baseline with
        {
            Profiles = profiles,
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                Fans = FanMode.ManualCurve,
            },
            DesiredState = baseline.DesiredState with
            {
                Fans = new ResolvedSetting<FanMode>(
                    FanMode.ManualCurve,
                    SettingValueSource.PowerProfile),
                FanControl = savedFanControl,
            },
        });
        await WaitUntilAsync(() =>
            viewModel.IsConnected
            && viewModel.SelectedFanMode == FanMode.ManualCurve);
        FanCurvePoint[] changedCpu = ManualFanCurve.Default.Cpu
            .Select((point, index) => index == 1
                ? new FanCurvePoint(point.TemperatureCelsius, point.SpeedRpm + 100)
                : point)
            .ToArray();
        var changedFanControl = new FanControlSettings(
            FanMode.ManualCurve,
            3700,
            new ManualFanCurve(
                changedCpu,
                ManualFanCurve.Default.Gpu,
                ManualFanCurve.Default.UseHigherTemperatureForBoth));

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetFanControlCommand)
            .ExecuteAsync(changedFanControl);

        Assert.Equal("Manual fan curve", viewModel.PluggedInProfilePresentation.Fans.Text);
        Assert.True(viewModel.PluggedInProfilePresentation.Fans.IsPending);
        Assert.Equal(
            "Pending: Manual fan curve",
            viewModel.PluggedInProfilePresentation.Fans.PendingDescription);
        Assert.Equal(
            "AC Fans: Manual fan curve. Pending: Manual fan curve",
            viewModel.PluggedInProfilePresentation.Fans.AccessibilityDescription);
        Assert.Equal(changedFanControl, client.LastFanControlSettings);
    }

    [Fact]
    public async Task PendingProfileValue_IgnoresHiddenOffsetsWhileGpuTuningIsOff()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        var savedOffsets = new GpuClockOffsetSettings(100, 200);
        var currentOffsets = new GpuClockOffsetSettings(0, 0);
        var gpuCapabilities = new GpuClockOffsetCapabilities(
            "NVIDIA GeForce RTX 5090 Laptop GPU",
            new GpuClockOffsetRange(-1000, 1000, currentOffsets.CoreMegahertz),
            new GpuClockOffsetRange(-1000, 3000, currentOffsets.MemoryMegahertz));
        ProfileSet profiles = baseline.Profiles with
        {
            PluggedIn = baseline.Profiles.PluggedIn with
            {
                GpuClockTuning = new GpuClockTuningSettings(
                    Enabled: false,
                    savedOffsets),
            },
        };
        client.Publish(baseline with
        {
            Profiles = profiles,
            Capabilities = baseline.Capabilities! with
            {
                GpuOverclock = new GpuOverclockCapabilities(
                    new DeviceNumericRange(-1000, 400, null),
                    new DeviceNumericRange(-1000, 3000, null),
                    DeviceFeatureAccess.ReadWrite),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                GpuClockOffsets = gpuCapabilities,
            },
            DesiredState = baseline.DesiredState with
            {
                GpuClockTuning = new GpuClockTuningSettings(
                    Enabled: false,
                    currentOffsets),
            },
        });
        await WaitUntilAsync(() => viewModel.CanToggleGpuClockTuning);

        await viewModel.SetGpuClockTuningEnabledAsync(
            enabled: false,
            CancellationToken.None);

        Assert.True(viewModel.HasActiveProfileDraft);
        Assert.Equal("Off", viewModel.PluggedInProfilePresentation.GpuTuning.Text);
        Assert.False(viewModel.PluggedInProfilePresentation.GpuTuning.IsPending);
        Assert.Null(viewModel.PluggedInProfilePresentation.GpuTuning.PendingDescription);
    }

    [Fact]
    public async Task PendingProfileValue_MarksBrightnessWhenEffectMakesItVisible()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                ChargeLimits = ChargeLimits(),
            });
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.IsConnected);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetLightingCommand)
            .ExecuteAsync(LightingSettingsFactory.Static(new RgbColor(12, 34, 56), 50));

        Assert.True(viewModel.PluggedInProfilePresentation.LightingEffect.IsPending);
        Assert.Equal("Not applicable", viewModel.PluggedInProfilePresentation.LightingBrightness.Text);
        Assert.True(viewModel.PluggedInProfilePresentation.LightingBrightness.IsPending);
        Assert.Equal(
            "Pending: 50%",
            viewModel.PluggedInProfilePresentation.LightingBrightness.PendingDescription);
    }

    [Fact]
    public async Task PendingProfileValue_MarksOnlyTheBatteryDraftColumn()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline with { ActivePowerSource = PowerSource.Battery });
        await WaitUntilAsync(() =>
            viewModel.IsConnected
            && viewModel.ActivePowerSource == PowerSource.Battery);

        viewModel.RecordDisplayProfileChange(
            PowerSource.Battery,
            new DisplayProfileSettings("dynamic-48-240", false, null));

        Assert.False(viewModel.PluggedInProfilePresentation.DisplayRefreshRate.IsPending);
        Assert.False(viewModel.UsbCProfilePresentation.DisplayRefreshRate.IsPending);
        Assert.True(viewModel.BatteryProfilePresentation.DisplayRefreshRate.IsPending);
        Assert.Equal(
            "On battery Refresh rate: Not set. Pending: Dynamic 48–240 Hz",
            viewModel.BatteryProfilePresentation.DisplayRefreshRate.AccessibilityDescription);
    }

    [Fact]
    public async Task DisplayDiscard_MergesPartialSavedProfileOverPreEditState()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        ProfileSet profiles = baseline.Profiles with
        {
            PluggedIn = baseline.Profiles.PluggedIn with
            {
                Display = new DisplayProfileSettings("fixed-60", null, null),
            },
        };
        client.Publish(baseline with { Profiles = profiles });
        await WaitUntilAsync(() => viewModel.Profiles == profiles);
        DisplayProfileSettings? restoredDisplay = null;
        viewModel.SavedDisplayProfileRestoreRequested += (_, settings, _) =>
        {
            restoredDisplay = settings;
            return Task.FromResult(true);
        };
        var original = new DisplayProfileSettings("fixed-240", false, "native");
        viewModel.RecordDisplayProfileChange(
            PowerSource.PluggedIn,
            new DisplayProfileSettings("fixed-240", true, null),
            original);

        await Assert.IsType<AsyncRelayCommand>(viewModel.DiscardProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Equal(
            new DisplayProfileSettings("fixed-60", false, "native"),
            restoredDisplay);
        Assert.False(viewModel.HasActiveProfileDraft);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task DisplayOnlyDraftDoesNotClearUnrelatedHardwareOverrides(bool save)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline with
        {
            PerformanceOverride = new ManualOverride<PerformancePreset>(
                PerformancePreset.Performance,
                OverrideLifetime.Persistent),
            FanOverride = new ManualOverride<FanMode>(
                FanMode.Maximum,
                OverrideLifetime.Persistent),
            LightingOverride = new ManualOverride<LightingSettings>(
                LightingSettingsFactory.Static(new RgbColor(1, 2, 3), 50),
                OverrideLifetime.Persistent),
        });
        await WaitUntilAsync(() => viewModel.IsConnected);
        viewModel.SavedDisplayProfileRestoreRequested += (_, _, _) =>
            Task.FromResult(true);
        viewModel.RecordDisplayProfileChange(
            PowerSource.PluggedIn,
            new DisplayProfileSettings("fixed-240", false, "native"),
            new DisplayProfileSettings("fixed-60", false, "native"));

        await Assert.IsType<AsyncRelayCommand>(save
                ? viewModel.SaveProfilesCommand
                : viewModel.DiscardProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Empty(client.MutationOperations);
        Assert.False(viewModel.HasActiveProfileDraft);
    }

    [Theory]
    [InlineData(PowerSource.ExternalUnknown, DeviceObservationReason.None)]
    [InlineData(PowerSource.UsbC, DeviceObservationReason.RetainedPowerSource)]
    public async Task ExternalPresenceAloneEnablesAcDisplaySaveWithoutChangingHardwareSource(
        PowerSource presented, DeviceObservationReason reason)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        var status = CreateStatus(true, false) with
        {
            ActivePowerSource = presented,
            ObservationReason = reason,
            ExternalPowerPresent = false,
        };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status);
        Assert.Equal(PowerSource.ExternalUnknown, viewModel.ProfilePowerSource);
        client.Publish(status with { Revision = status.Revision + 1, ExternalPowerPresent = true });
        await WaitUntilAsync(() => viewModel.CanControlHardware && viewModel.IsPluggedInProfileActive);
        Assert.Equal("Save to AC profile", viewModel.SaveToActiveProfileLabel);
        Assert.Equal("AC profile · Wattage unknown", viewModel.TrayDashboardPowerSourceLabel);
        Assert.Equal("Ready", viewModel.ProfileStateLabel);
        Assert.Equal(PowerSource.ExternalUnknown, viewModel.ControlPowerSource);
        Assert.False(viewModel.CanToggleHyperBoost);
        var display = new DisplayProfileSettings("fixed-60", false, "srgb");
        viewModel.RecordDisplayProfileChange(viewModel.ProfilePowerSource, display);
        var save = Assert.IsType<AsyncRelayCommand>(viewModel.SaveDisplayProfileDraftCommand);
        Assert.True(save.CanExecute(null));
        await save.ExecuteAsync(null);
        Assert.Equal(display, client.LastProfiles?.PluggedIn.Display);
        Assert.Equal(status.Profiles.UsbC.Display, client.LastProfiles?.UsbC.Display);
        Assert.Equal(status.Profiles.Battery.Display, client.LastProfiles?.Battery.Display);
        Assert.Empty(client.MutationOperations);
    }

    [Fact]
    public async Task CapturedCurrentDisplaySettings_CanBeSavedToActiveProfile()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.IsConnected);
        var current = new DisplayProfileSettings(
            "dynamic-48-240",
            false,
            "srgb");

        viewModel.RecordDisplayProfileChange(PowerSource.PluggedIn, current);

        Assert.True(viewModel.HasActiveProfileDraft);
        Assert.Equal("Not set", viewModel.PluggedInProfilePresentation.DisplayRefreshRate.Text);
        Assert.Equal("Not set", viewModel.PluggedInProfilePresentation.DisplayHdr.Text);
        Assert.Equal("Not set", viewModel.PluggedInProfilePresentation.DisplayColorProfile.Text);
        Assert.True(viewModel.PluggedInProfilePresentation.DisplayRefreshRate.IsPending);
        Assert.Equal(
            "Pending: Dynamic 48–240 Hz",
            viewModel.PluggedInProfilePresentation.DisplayRefreshRate.PendingDescription);
        Assert.True(viewModel.PluggedInProfilePresentation.DisplayHdr.IsPending);
        Assert.True(viewModel.PluggedInProfilePresentation.DisplayColorProfile.IsPending);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveProfilesCommand)
            .ExecuteAsync(null);

        Assert.Equal(current, client.LastProfiles?.PluggedIn.Display);
        Assert.False(viewModel.HasActiveProfileDraft);
        Assert.Equal("Dynamic 48–240 Hz", viewModel.PluggedInProfilePresentation.DisplayRefreshRate.Text);
        Assert.Equal("Off", viewModel.PluggedInProfilePresentation.DisplayHdr.Text);
        Assert.Equal("sRGB", viewModel.PluggedInProfilePresentation.DisplayColorProfile.Text);
        Assert.False(viewModel.PluggedInProfilePresentation.DisplayRefreshRate.IsPending);
        Assert.False(viewModel.PluggedInProfilePresentation.DisplayHdr.IsPending);
        Assert.False(viewModel.PluggedInProfilePresentation.DisplayColorProfile.IsPending);
    }

    [Fact]
    public async Task UnsetLogoMode_OffersAndSavesConfirmedCurrentValue()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                LogoLightingModes = new HashSet<LogoLightingMode>(
                    Enum.GetValues<LogoLightingMode>()),
                ChargeLimits = ChargeLimits(),
            });
        client.Publish(status with
        {
            ConfirmedState = status.ConfirmedState! with
            {
                LogoLighting = LogoLightingMode.Breathing,
            },
        });
        await WaitUntilAsync(() =>
            viewModel.LogoLightingModeEditor == LogoLightingMode.Breathing
            && viewModel.CanControlLighting
            && viewModel.HasLightingProfileSaveOpportunity);

        Assert.Equal("Not set", viewModel.PluggedInProfilePresentation.LogoLighting.Text);
        Assert.False(viewModel.HasLightingProfileDraft);
        Assert.True(viewModel.HasLightingProfileSaveOpportunity);
        Assert.True(viewModel.CanControlHardware);
        Assert.True(viewModel.CanControlLighting);
        Assert.True(viewModel.SaveLightingProfileDraftCommand.CanExecute(null));

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLightingProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Equal(
            LogoLightingMode.Breathing,
            client.LastProfiles?.PluggedIn.Lighting.LogoMode);
        Assert.False(viewModel.HasLightingProfileDraft);
        Assert.False(viewModel.HasLightingProfileSaveOpportunity);
    }

    [Fact]
    public async Task UnsetLaptopBehavior_OffersAndSavesKnownCurrentValues()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        var changedProperties = new ConcurrentQueue<string?>();
        viewModel.PropertyChanged += (_, args) => changedProperties.Enqueue(args.PropertyName);
        Assert.Equal(
            "Not set",
            viewModel.PluggedInProfilePresentation.FunctionKeyBehavior.Text);
        Assert.Equal("Not set", viewModel.PluggedInProfilePresentation.GamingMode.Text);
        Assert.Equal(
            "Not set",
            viewModel.PluggedInProfilePresentation.StartupAnimation.Text);
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                OneShotLaptopControls = new HashSet<OneShotLaptopControl>(
                    Enum.GetValues<OneShotLaptopControl>()),
                ChargeLimits = ChargeLimits(),
            });
        client.Publish(status with
        {
            StartupAnimationEnabled = true,
            FunctionKeyPrimary = FunctionKeyPrimaryMode.FunctionKeys,
            GamingModeEnabled = false,
        });
        await WaitUntilAsync(() =>
            viewModel.StartupAnimationEnabled is true
            && viewModel.FunctionKeyPrimary == FunctionKeyPrimaryMode.FunctionKeys
            && viewModel.GamingModeEnabled is false);

        Assert.Equal("On", viewModel.PluggedInProfilePresentation.StartupAnimation.Text);
        Assert.Equal(
            "Function keys",
            viewModel.PluggedInProfilePresentation.FunctionKeyBehavior.Text);
        Assert.Equal("Off", viewModel.PluggedInProfilePresentation.GamingMode.Text);
        Assert.Equal("On", viewModel.UsbCProfilePresentation.StartupAnimation.Text);
        Assert.Equal(
            "Function keys",
            viewModel.UsbCProfilePresentation.FunctionKeyBehavior.Text);
        Assert.Equal("Off", viewModel.UsbCProfilePresentation.GamingMode.Text);
        Assert.Equal("On", viewModel.BatteryProfilePresentation.StartupAnimation.Text);
        Assert.Equal(
            "Function keys",
            viewModel.BatteryProfilePresentation.FunctionKeyBehavior.Text);
        Assert.Equal("Off", viewModel.BatteryProfilePresentation.GamingMode.Text);
        Assert.Contains(nameof(MainViewModel.PluggedInProfilePresentation), changedProperties);
        Assert.Contains(nameof(MainViewModel.UsbCProfilePresentation), changedProperties);
        Assert.Contains(nameof(MainViewModel.BatteryProfilePresentation), changedProperties);
        Assert.Contains(nameof(MainViewModel.SelectedProfilePresentation), changedProperties);
        Assert.False(viewModel.HasLaptopPageProfileDraft);
        Assert.True(viewModel.HasLaptopPageProfileSaveOpportunity);
        Assert.True(viewModel.SaveLaptopProfileDraftCommand.CanExecute(null));

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Equal(
            new LaptopBehaviorProfileSettings(
                StartupAnimationEnabled: true,
                FunctionKeyPrimary: FunctionKeyPrimaryMode.FunctionKeys,
                GamingModeEnabled: false),
            client.LastProfiles?.PluggedIn.LaptopBehavior);
        Assert.False(viewModel.HasLaptopPageProfileDraft);
        Assert.False(viewModel.HasLaptopPageProfileSaveOpportunity);
    }

    [Fact]
    public async Task UnsetLaptopBehavior_PreservesOriginalFallbackForPendingChange()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                OneShotLaptopControls = new HashSet<OneShotLaptopControl>
                {
                    OneShotLaptopControl.FunctionKeyPrimary,
                },
                ChargeLimits = ChargeLimits(),
            });
        client.Publish(status with
        {
            FunctionKeyPrimary = FunctionKeyPrimaryMode.FunctionKeys,
        });
        await WaitUntilAsync(() =>
            viewModel.FunctionKeyPrimary == FunctionKeyPrimaryMode.FunctionKeys);

        await Assert.IsType<AsyncRelayCommand>(viewModel.ApplyOneShotLaptopControlCommand)
            .ExecuteAsync(viewModel.MultimediaKeysPrimaryAction);

        ProfileValuePresentation presentation =
            viewModel.PluggedInProfilePresentation.FunctionKeyBehavior;
        Assert.Equal("Function keys", presentation.Text);
        Assert.True(presentation.IsPending);
        Assert.Equal("Pending: Media keys", presentation.PendingDescription);
    }

    [Fact]
    public async Task OneShotLaptopControl_ExternalUnknownPublishesProfilePresentations()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                OneShotLaptopControls = new HashSet<OneShotLaptopControl>
                {
                    OneShotLaptopControl.FunctionKeyPrimary,
                },
                ChargeLimits = ChargeLimits(),
            }) with
        {
            ActivePowerSource = PowerSource.ExternalUnknown,
            FunctionKeyPrimary = FunctionKeyPrimaryMode.FunctionKeys,
        };
        client.Publish(status);
        await WaitUntilAsync(() =>
            viewModel.ActivePowerSource == PowerSource.ExternalUnknown
            && viewModel.FunctionKeyPrimary == FunctionKeyPrimaryMode.FunctionKeys);
        var changedProperties = new ConcurrentQueue<string?>();
        viewModel.PropertyChanged += (_, args) => changedProperties.Enqueue(args.PropertyName);

        await Assert.IsType<AsyncRelayCommand>(viewModel.ApplyOneShotLaptopControlCommand)
            .ExecuteAsync(viewModel.MultimediaKeysPrimaryAction);

        Assert.Equal(
            "Media keys",
            viewModel.PluggedInProfilePresentation.FunctionKeyBehavior.Text);
        Assert.Contains(nameof(MainViewModel.PluggedInProfilePresentation), changedProperties);
        Assert.Contains(nameof(MainViewModel.UsbCProfilePresentation), changedProperties);
        Assert.Contains(nameof(MainViewModel.BatteryProfilePresentation), changedProperties);
        Assert.Contains(nameof(MainViewModel.SelectedProfilePresentation), changedProperties);
        Assert.False(viewModel.HasLaptopProfileDraft);
    }

    [Theory]
    [InlineData(false, false, false, "Off", "Off")]
    [InlineData(true, true, false, "On", "Off")]
    public async Task ProfilePresentation_UsesEffectiveGamingModeKeyPolicy(
        bool hasPolicy,
        bool blockWindowsKey,
        bool blockAltTab,
        string expectedWindowsKey,
        string expectedAltTab)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        ProfileSet profiles = status.Profiles with
        {
            PluggedIn = status.Profiles.PluggedIn with
            {
                LaptopBehavior = new LaptopBehaviorProfileSettings(
                    StartupAnimationEnabled: null,
                    FunctionKeyPrimary: null,
                    GamingModeEnabled: false)
                {
                    GamingModeKeyPolicy = hasPolicy
                        ? new GamingModeKeyPolicy(blockWindowsKey, blockAltTab)
                        : null,
                },
            },
        };

        client.Publish(status with
        {
            Profiles = profiles,
            GamingModeEnabled = false,
        });
        await WaitUntilAsync(() =>
            viewModel.PluggedInProfilePresentation.GamingMode.Text == "Off");

        Assert.Equal(
            expectedWindowsKey,
            viewModel.PluggedInProfilePresentation.GamingModeWindowsKey.Text);
        Assert.Equal(
            expectedAltTab,
            viewModel.PluggedInProfilePresentation.GamingModeAltTab.Text);
        Assert.Equal(
            expectedWindowsKey,
            viewModel.SelectedProfilePresentation.GamingModeWindowsKey.Text);
        Assert.Equal(
            expectedAltTab,
            viewModel.SelectedProfilePresentation.GamingModeAltTab.Text);
    }

    [Fact]
    public async Task GamingModeKeyPolicy_PersistsImmediatelyToTheActiveProfile()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                OneShotLaptopControls = new HashSet<OneShotLaptopControl>
                {
                    OneShotLaptopControl.GamingMode,
                },
                ChargeLimits = ChargeLimits(),
            }) with
        {
            GamingModeEnabled = true,
        };
        client.Publish(status);
        await WaitUntilAsync(() =>
            viewModel.GamingModeEnabled is true
            && viewModel.CanEditGamingModeKeyPolicy);

        bool accepted = await viewModel.SetGamingModeKeyPolicyAsync(
            blockWindowsKey: true,
            blockAltTab: true,
            CancellationToken.None);

        Assert.True(accepted);
        Assert.Equal(
            new GamingModeKeyPolicy(true, true),
            client.LastProfiles?.PluggedIn
                .EffectiveLaptopBehavior
                .EffectiveGamingModeKeyPolicy);
        Assert.True(viewModel.BlockWindowsKeyInGamingMode);
        Assert.True(viewModel.BlockAltTabInGamingMode);
        Assert.False(viewModel.HasLaptopProfileDraft);
    }

    [Fact]
    public async Task GamingModeKeyPolicy_RestoresTheSavedStateWhenPersistenceFails()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Failed,
                "Profile storage failed."),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                OneShotLaptopControls = new HashSet<OneShotLaptopControl>
                {
                    OneShotLaptopControl.GamingMode,
                },
                ChargeLimits = ChargeLimits(),
            }) with
        {
            GamingModeEnabled = true,
        };
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.CanEditGamingModeKeyPolicy);

        bool accepted = await viewModel.SetGamingModeKeyPolicyAsync(
            blockWindowsKey: true,
            blockAltTab: true,
            CancellationToken.None);

        Assert.False(accepted);
        Assert.False(viewModel.BlockWindowsKeyInGamingMode);
        Assert.False(viewModel.BlockAltTabInGamingMode);
        Assert.False(viewModel.HasLaptopProfileDraft);
    }

    [Fact]
    public async Task DisplayDiscard_KeepsDraftWhenReadbackIsNotConfirmed()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.IsConnected);
        viewModel.SavedDisplayProfileRestoreRequested += (_, _, _) =>
            Task.FromResult(false);
        viewModel.RecordDisplayProfileChange(
            PowerSource.PluggedIn,
            new DisplayProfileSettings("fixed-240", false, "native"),
            new DisplayProfileSettings("fixed-60", false, "native"));

        await Assert.IsType<AsyncRelayCommand>(viewModel.DiscardProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.True(viewModel.HasActiveProfileDraft);
        Assert.Contains(
            "did not confirm",
            viewModel.OperationStatusMessage,
            StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public async Task DisplayDiscard_CarriesOriginalSourceAndDoesNotReportSuccessAfterTransition()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot pluggedIn = CreateStatus(verified: true, blocked: false);
        client.Publish(pluggedIn);
        await WaitUntilAsync(() => viewModel.IsConnected);
        var restoreStarted = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var allowRestore = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        PowerSource? expectedSource = null;
        viewModel.SavedDisplayProfileRestoreRequested += async (source, _, _) =>
        {
            expectedSource = source;
            restoreStarted.TrySetResult();
            await allowRestore.Task;
            return true;
        };
        viewModel.RecordDisplayProfileChange(
            PowerSource.PluggedIn,
            new DisplayProfileSettings("fixed-240", false, "native"),
            new DisplayProfileSettings("fixed-60", false, "native"));

        Task discard = Assert.IsType<AsyncRelayCommand>(viewModel.DiscardProfileDraftCommand)
            .ExecuteAsync(null);
        await restoreStarted.Task;
        client.Publish(pluggedIn with
        {
            Revision = pluggedIn.Revision + 1,
            ActivePowerSource = PowerSource.Battery,
        });
        await WaitUntilAsync(() => viewModel.ActivePowerSource == PowerSource.Battery);
        allowRestore.TrySetResult();
        await discard;

        Assert.Equal(PowerSource.PluggedIn, expectedSource);
        Assert.Contains(
            "power source changed",
            viewModel.OperationStatusMessage,
            StringComparison.OrdinalIgnoreCase);
        Assert.False(viewModel.HasActiveProfileDraft);
    }

    [Fact]
    public async Task StaleDisplayCompletion_IsNotStagedToDestinationProfile()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot original = CreateStatus(verified: true, blocked: false);
        client.Publish(original);
        await WaitUntilAsync(() => viewModel.IsConnected);
        client.Publish(original with
        {
            Revision = original.Revision + 1,
            ActivePowerSource = PowerSource.Battery,
        });
        await WaitUntilAsync(() => viewModel.ActivePowerSource == PowerSource.Battery);

        viewModel.RecordDisplayProfileChange(
            PowerSource.PluggedIn,
            new DisplayProfileSettings("fixed-240", false, "native"),
            new DisplayProfileSettings("fixed-60", false, "native"));

        Assert.False(viewModel.HasActiveProfileDraft);
    }

    [Fact]
    public async Task ActiveProfileDraft_IsDiscardedWhenConfirmedPowerSourceChanges()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot original = CreateStatus(verified: true, blocked: false);
        client.Publish(original);
        await WaitUntilAsync(() => viewModel.IsConnected);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);
        Assert.True(viewModel.HasActiveProfileDraft);

        client.Publish(original with
        {
            Revision = 2,
            ActivePowerSource = PowerSource.Battery,
        });
        await WaitUntilAsync(() => viewModel.ActivePowerSource == PowerSource.Battery);

        Assert.False(viewModel.HasActiveProfileDraft);
        Assert.False(viewModel.HasUnsavedProfileChanges);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task StartAtSignInReflectsCurrentShortcutState(bool enabled)
    {
        var registration = new FakeStartupRegistration(enabled);
        await using var viewModel = new MainViewModel(
            new FakeServiceClient(),
            new RecordingDispatcher(),
            new FakeDiagnosticArchiveSaver(),
            registration);

        await viewModel.StartAsync();
        await WaitUntilAsync(() => viewModel.StartupStateKnown);

        Assert.True(viewModel.StartupStateKnown);
        Assert.Equal(enabled, viewModel.StartAtSignIn);
        Assert.Equal(
            "Launch OpenBlade automatically when you sign in.",
            viewModel.StartupDescription);
        Assert.True(viewModel.SetStartAtSignInCommand.CanExecute(!enabled));
        Assert.False(viewModel.SetStartAtSignInCommand.CanExecute(enabled));
    }

    [Fact]
    public async Task StartAtSignInCanChangeWhileServiceIsDisconnected()
    {
        var registration = new FakeStartupRegistration(false);
        await using var viewModel = new MainViewModel(
            new FakeServiceClient(),
            new RecordingDispatcher(),
            new FakeDiagnosticArchiveSaver(),
            registration);
        await viewModel.StartAsync();
        await WaitUntilAsync(() => viewModel.StartupStateKnown);

        await ((AsyncRelayCommand)viewModel.SetStartAtSignInCommand).ExecuteAsync(true);

        Assert.True(viewModel.StartAtSignIn);
        Assert.Equal([true], registration.Requests);
        Assert.Equal("OpenBlade will start when you sign in.", viewModel.StartupStatusMessage);
        Assert.False(viewModel.IsConnected);
    }

    [Fact]
    public async Task StartAtSignInFailureKeepsConfirmedStateAndReportsError()
    {
        var registration = new FakeStartupRegistration(true)
        {
            Failure = new IOException("startup folder unavailable"),
        };
        await using var viewModel = new MainViewModel(
            new FakeServiceClient(),
            new RecordingDispatcher(),
            new FakeDiagnosticArchiveSaver(),
            registration);
        await viewModel.StartAsync();
        await WaitUntilAsync(() => viewModel.StartupStateKnown);

        await ((AsyncRelayCommand)viewModel.SetStartAtSignInCommand).ExecuteAsync(false);

        Assert.True(viewModel.StartAtSignIn);
        Assert.Equal([false], registration.Requests);
        Assert.Contains(
            "startup folder unavailable",
            viewModel.StartupStatusMessage,
            StringComparison.Ordinal);
    }

    [Fact]
    public async Task AdvisoriesAreVisibleWithoutDisablingAdmittedFanControl()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(
            verified: true,
            blocked: false,
            conflicts: ["RazerAppEngine", "Razer Synapse Service"]) with
        {
            ControllerDetectionWarning = "Controller detection was incomplete.",
        });
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.True(viewModel.CanControlHardware);
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Automatic));
        Assert.True(viewModel.HasControllerAdvisory);
        Assert.Equal(
            "Synapse can also change performance, fans and lighting, and it may undo changes you make in OpenBlade. Some automatic features pause while it runs. To stop this, quit Synapse from its tray icon.",
            viewModel.ControllerAdvisoryText);
        Assert.Equal("Synapse may change lighting", viewModel.LightingSourceLabel);
        Assert.True(viewModel.HasControllerDetectionWarning);
        Assert.Equal("Controller detection was incomplete.", viewModel.ControllerDetectionWarningText);
        Assert.True(viewModel.HasAttention);
        Assert.Equal("Controller detection needs attention", viewModel.AttentionSummary);
        Assert.Equal("Check status", viewModel.AttentionBadgeLabel);
        Assert.Equal(
            "RazerAppEngine, Razer Synapse Service; check incomplete: Controller detection was incomplete",
            viewModel.TroubleshootingOtherRazerSoftwareStatus);
    }

    [Fact]
    public async Task NonCompetingRazerHelperDoesNotClaimLightingOwnership()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            conflicts: ["Razer Central Service"]);
        client.Publish(status with
        {
            ConfirmedState = status.ConfirmedState! with { Lighting = null },
            LightingRendererOwnership = LightingRendererOwnershipState.None,
        });
        await WaitUntilAsync(() => viewModel.HasControllerAdvisory);

        Assert.True(viewModel.HasControllerAdvisory);
        Assert.Equal("Controls unavailable", viewModel.LightingSourceLabel);
        Assert.Equal(
            "Razer software found: Razer Central Service. It may also change laptop settings, and some automatic features pause while it runs. To stop this, close it.",
            viewModel.ControllerAdvisoryText);
        Assert.Equal("Other Razer software is running", viewModel.AttentionSummary);
        Assert.Equal("Razer app active", viewModel.AttentionBadgeLabel);
        Assert.Equal(viewModel.ControllerAdvisoryText, viewModel.AttentionDetails);
    }

    [Fact]
    public async Task ControllerAdvisoryNamesSynapseAndSaysWhatToDo()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(
            verified: true,
            blocked: false,
            conflicts: ["RazerAppEngine", "Razer Chroma SDK Service"]));
        await WaitUntilAsync(() => viewModel.HasControllerAdvisory);

        const string advisory =
            "Synapse can also change performance, fans and lighting, and it may undo changes you make in OpenBlade. Some automatic features pause while it runs. To stop this, quit Synapse from its tray icon.";
        Assert.Equal(advisory, viewModel.ControllerAdvisoryText);
        Assert.Equal("Razer Synapse is running", viewModel.AttentionSummary);
        Assert.Equal("Synapse running", viewModel.AttentionBadgeLabel);
        Assert.Equal(
            advisory
                + "\nIf this notice stays after you quit Synapse, open About > Troubleshooting to see which Razer software is still running.",
            viewModel.AttentionDetails);

        // When the controller clears but another Razer app remains, the notice
        // switches to that app instead of still pointing at Synapse.
        client.Publish(CreateStatus(
            verified: true,
            blocked: true,
            conflicts: ["RGS", "Razer Chroma SDK Service"]) with
        {
            Revision = 2,
        });
        // The summary is computed from state set just before the advisory text, and this test
        // reads from another thread, so wait for the final values rather than the summary alone.
        await WaitUntilAsync(() => viewModel.AttentionSummary == "Other Razer software is running"
            && viewModel.ControllerAdvisoryText.StartsWith("Razer software found", StringComparison.Ordinal)
            && viewModel.TroubleshootingOtherRazerSoftwareStatus == "RGS, Razer Chroma SDK Service");

        Assert.Equal(
            "Razer software found: Razer Gaming Services, Razer Chroma SDK Service. It may be blocking OpenBlade’s access to the laptop. Close it to use OpenBlade’s controls.",
            viewModel.ControllerAdvisoryText);
        Assert.Equal("Razer app active", viewModel.AttentionBadgeLabel);
        Assert.Equal("RGS, Razer Chroma SDK Service", viewModel.TroubleshootingOtherRazerSoftwareStatus);
    }

    [Fact]
    public async Task DetectionWarningDoesNotClaimLightingOwnership()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status with
        {
            ConfirmedState = status.ConfirmedState! with { Lighting = null },
            LightingRendererOwnership = LightingRendererOwnershipState.None,
            ControllerDetectionWarning = "Controller detection was incomplete.",
        });
        await WaitUntilAsync(() => viewModel.HasControllerDetectionWarning);

        Assert.False(viewModel.HasControllerAdvisory);
        Assert.True(viewModel.HasControllerDetectionWarning);
        Assert.Equal("Controls unavailable", viewModel.LightingSourceLabel);
        Assert.Empty(viewModel.ControllerAdvisoryText);
    }

    [Fact]
    public async Task AttentionTextClearsWhenTheLastWarningClears()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();

        client.Publish(CreateStatus(
            verified: true,
            blocked: false,
            conflicts: ["RazerAppEngine"]));
        await WaitUntilAsync(() => viewModel.HasAttention);
        Assert.Equal("Razer Synapse is running", viewModel.AttentionSummary);
        Assert.Equal("Synapse running", viewModel.AttentionBadgeLabel);

        client.Publish(CreateStatus(verified: true, blocked: false) with { Revision = 2 });
        await WaitUntilAsync(() => !viewModel.HasAttention);

        Assert.Empty(viewModel.AttentionSummary);
        Assert.Empty(viewModel.AttentionBadgeLabel);
        Assert.Empty(viewModel.AttentionDetails);
    }

    [Fact]
    public async Task AttentionPresentationPreservesRemainingWarningAndClearsOnDisconnect()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();

        client.Publish(CreateStatus(
            verified: true,
            blocked: false,
            conflicts: ["RazerAppEngine"]) with
        {
            ExternalChanges = [DeviceSubsystem.Fans],
        });
        await WaitUntilAsync(() => viewModel.HasExternalChanges);
        Assert.Equal(
            "Laptop controls changed outside OpenBlade",
            viewModel.AttentionSummary);

        client.Publish(CreateStatus(
            verified: true,
            blocked: false,
            conflicts: ["RazerAppEngine"]) with
        {
            Revision = 2,
        });
        await WaitUntilAsync(() => !viewModel.HasExternalChanges);

        Assert.True(viewModel.HasAttention);
        Assert.Equal("Razer Synapse is running", viewModel.AttentionSummary);
        Assert.Equal("Synapse running", viewModel.AttentionBadgeLabel);
        Assert.NotEmpty(viewModel.AttentionDetails);

        client.CompleteWatch();
        await WaitUntilAsync(() => !viewModel.IsConnected);

        Assert.False(viewModel.HasAttention);
        Assert.Empty(viewModel.AttentionSummary);
        Assert.Empty(viewModel.AttentionBadgeLabel);
        Assert.Empty(viewModel.AttentionDetails);
    }

    [Fact]
    public async Task TroubleshootingOtherRazerSoftware_IncludesDetectionFailureAndRecovers()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();

        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ControllerDetectionWarning = "Controller detection was incomplete.",
        });
        await WaitUntilAsync(() => viewModel.IsConnected);
        Assert.Equal(
            "Could not check: Controller detection was incomplete",
            viewModel.TroubleshootingOtherRazerSoftwareStatus);

        client.Publish(CreateStatus(verified: true, blocked: false) with { Revision = 2 });
        await WaitUntilAsync(() => !viewModel.HasControllerDetectionWarning);
        Assert.Equal("None", viewModel.TroubleshootingOtherRazerSoftwareStatus);
    }

    [Fact]
    public async Task ConfirmedValuesOverrideDesiredWithoutResettingSettingsDrafts()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        viewModel.ProfileChargeLimitEditor = 75;
        await viewModel.StartAsync();
        LightingSettings confirmedLighting = new(
            LightingEffect.Static,
            new RgbColor(10, 20, 30),
            40);
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ConfirmedState = new ConfirmedDeviceState(
                PerformancePreset.Performance,
                FanMode.Maximum,
                new ConfirmedBatteryState(true, 65, false),
                confirmedLighting),
            ExternalChanges = [DeviceSubsystem.Lighting, DeviceSubsystem.Fans],
        });
        await WaitUntilAsync(() => viewModel.SelectedFanMode == FanMode.Maximum);

        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);
        Assert.Equal(FanMode.Maximum, viewModel.SelectedFanMode);
        Assert.Equal(confirmedLighting, viewModel.SelectedLighting);
        Assert.Equal(65, viewModel.ChargeLimitPercent);
        Assert.Equal(75, viewModel.ProfileChargeLimitEditor);
        Assert.Equal("Current setting", viewModel.PerformanceSourceLabel);
        Assert.Equal("Changed outside OpenBlade", viewModel.FanSourceLabel);
        Assert.Equal("Changed outside OpenBlade", viewModel.LightingSourceLabel);
        Assert.Equal(
            "Current setting · Charge limit 65%",
            viewModel.BatterySourceLabel);
        Assert.True(viewModel.HasExternalChanges);
        Assert.Equal("Changed outside OpenBlade", viewModel.AttentionBadgeLabel);
        Assert.Equal(
            "Laptop controls changed outside OpenBlade",
            viewModel.AttentionSummary);
        Assert.Equal(
            "Changed outside OpenBlade: Fans, Keyboard lighting. Your saved profiles are unchanged. Automatic profile updates for these controls are paused until you change them in OpenBlade.",
            viewModel.ExternalChangesText);
    }

    [Fact]
    public async Task ReapplyChangedSettings_IsAvailableOnlyForControllableWarnings()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Applied,
                "OpenBlade reapplied Fans from the current settings."),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false) with
        {
            ExternalChanges = [DeviceSubsystem.Fans],
        };
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.CanReapplyChangedSettings);

        bool accepted = await viewModel.ReapplyChangedSettingsAsync(
            CancellationToken.None);

        Assert.True(accepted);
        Assert.Equal(1, client.ReapplyChangedSettingsCalls);
        Assert.False(viewModel.IsReapplyChangedSettingsOperationInProgress);
        Assert.Equal(
            "OpenBlade reapplied Fans from the current settings.",
            viewModel.OperationStatusMessage);

        client.Publish(status with { Revision = 2, WritesBlocked = true });
        await WaitUntilAsync(() => !viewModel.CanReapplyChangedSettings);

        client.Publish(status with
        {
            Revision = 3,
            Message = "Lighting changed",
            ExternalChanges = [DeviceSubsystem.Lighting],
            KeyboardLightingControlMode =
                KeyboardLightingControlMode.WindowsDynamicLighting,
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "Lighting changed");
        Assert.True(viewModel.HasExternalChanges);
        Assert.False(viewModel.CanReapplyChangedSettings);

        client.Publish(status with
        {
            Revision = 4,
            ExternalChanges = [DeviceSubsystem.Lighting, DeviceSubsystem.Fans],
            KeyboardLightingControlMode =
                KeyboardLightingControlMode.WindowsDynamicLighting,
        });
        await WaitUntilAsync(() => viewModel.CanReapplyChangedSettings);
    }

    [Theory]
    [InlineData(PowerSource.PluggedIn)]
    [InlineData(PowerSource.UsbC)]
    public async Task PendingHyperBoostRestore_OffersOnlyTheExplicitRecoveryAction(PowerSource source)
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Applied,
                "The saved Performance performance and fan intent was restored after one user-authorized retry."),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot pending = CreateStatus(verified: true, blocked: true) with
        {
            ActivePowerSource = source,
            HyperBoostRestorePending = true,
            ExternalChanges = [DeviceSubsystem.Performance],
        };
        client.Publish(pending);
        await WaitUntilAsync(() => viewModel.HasPendingHyperBoostRestore);

        Assert.True(viewModel.HasAttention);
        Assert.Equal(
            "HyperBoost restore needs confirmation",
            viewModel.AttentionSummary);
        Assert.Equal("Recovery needed", viewModel.AttentionBadgeLabel);
        Assert.Contains("exact saved setting once", viewModel.AttentionDetails);
        Assert.True(viewModel.CanRecoverHyperBoostRestore);
        Assert.False(viewModel.CanReapplyChangedSettings);
        Assert.False(viewModel.CanCheckCurrentState);

        bool accepted = await viewModel.RecoverHyperBoostRestoreAsync(
            CancellationToken.None);

        Assert.True(accepted);
        Assert.Equal(1, client.RecoverHyperBoostRestoreCalls);
        Assert.False(viewModel.IsHyperBoostRestoreRecoveryInProgress);

        client.Publish(pending with
        {
            Revision = 2,
            ActivePowerSource = PowerSource.Battery,
        });
        await WaitUntilAsync(() => !viewModel.CanRecoverHyperBoostRestore);
    }

    [Fact]
    public async Task UnconfirmedWrite_OffersReadOnlyCheckAndHidesReapply()
    {
        var observation = new TaskCompletionSource<ServiceStatusSnapshot>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        var client = new FakeServiceClient { PendingObservation = observation };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot pending = CreateStatus(verified: true, blocked: true) with
        {
            ExternalChanges = [DeviceSubsystem.Fans],
            UnconfirmedWrites = [DeviceSubsystem.Performance],
        };
        client.Publish(pending);
        await WaitUntilAsync(() => viewModel.HasUnconfirmedWrites);

        Assert.Equal("State not confirmed", viewModel.AttentionSummary);
        Assert.Equal("State not confirmed", viewModel.AttentionBadgeLabel);
        Assert.True(viewModel.CanCheckCurrentState);
        Assert.False(viewModel.CanReapplyChangedSettings);
        Assert.False(viewModel.ShowReapplyChangedSettings);
        Assert.Contains("will not retry", viewModel.UnconfirmedWritesText);

        Task<bool> check = viewModel.CheckCurrentStateAsync(CancellationToken.None);
        await client.ObservationStarted.Task;
        Assert.Equal([LiveReadingSensors.None], client.RequestedLiveReadings);
        Assert.Equal(0, client.ReapplyChangedSettingsCalls);
        observation.SetResult(pending with
        {
            Revision = 2,
            WritesBlocked = false,
            ExternalChanges = [],
            UnconfirmedWrites = [],
            ConfirmedState = pending.ConfirmedState! with
            {
                Performance = PerformancePreset.Performance,
            },
        });

        Assert.True(await check);
        Assert.False(viewModel.HasUnconfirmedWrites);
        Assert.False(viewModel.IsCheckCurrentStateOperationInProgress);
        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);
    }

    [Fact]
    public async Task UsbC_ObservedPerformanceRemainsTruthfulWhileUnadmittedFansUseProfile()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        PowerProfile usbC = baseline.Profiles.UsbC;
        client.Publish(baseline with
        {
            ActivePowerSource = PowerSource.UsbC,
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    usbC.Performance,
                    SettingValueSource.PowerProfile),
                Fans = new ResolvedSetting<FanMode>(
                    usbC.Fans,
                    SettingValueSource.PowerProfile),
            },
            ConfirmedState = new ConfirmedDeviceState(
                PerformancePreset.Performance,
                FanMode.Maximum,
                new ConfirmedBatteryState(true, 80, false),
                usbC.Lighting),
            ExternalChanges = [DeviceSubsystem.Performance, DeviceSubsystem.Fans],
        });
        await WaitUntilAsync(() =>
            viewModel.IsConnected && viewModel.ActivePowerSource == PowerSource.UsbC);

        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);
        Assert.Equal("Performance", viewModel.ActivePerformanceLabel);
        Assert.Equal(
            PerformancePreset.Performance,
            Assert.IsType<PerformancePresetOption>(viewModel.SelectedPerformanceOption).Value);
        Assert.Equal(FanMode.Automatic, viewModel.SelectedFanMode);
        Assert.True(viewModel.HasExternalChanges);
        Assert.Contains("Power mode", viewModel.ExternalChangesText, StringComparison.Ordinal);
        Assert.Contains("Fans", viewModel.ExternalChangesText, StringComparison.Ordinal);
    }

    [Fact]
    public async Task ActiveChanges_FormatsReactiveLightingForPeople()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        LightingSettings reactive = LightingSettingsFactory.Reactive(
            new RgbColor(0, 255, 0),
            77,
            ReactiveLightingDuration.Medium);
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            LightingOverride = new ManualOverride<LightingSettings>(
                reactive,
                OverrideLifetime.UntilPowerSourceChange),
        });
        await WaitUntilAsync(() => viewModel.HasActiveChanges);

        const string expected =
            "Keyboard lighting: Reactive | 77% | medium, #00FF00 until the power source changes";
        Assert.Equal(expected, viewModel.ActiveChangesText);
        Assert.Contains(
            "Lighting: Reactive | 77% | medium, #00FF00 until the power source changes",
            viewModel.ManualOverrideStatus,
            StringComparison.Ordinal);
        Assert.DoesNotContain("LightingSettings {", viewModel.ActiveChangesText, StringComparison.Ordinal);
    }

    [Fact]
    public async Task ActiveChanges_IncludesUnsavedBatteryOverrides()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            BatteryProtectionOverride = false,
            BatteryPolicyOverride = BatteryPolicy.Create(75),
        });
        await WaitUntilAsync(() => viewModel.HasActiveChanges);

        Assert.Contains(
            "Battery protection: Off (not saved to profile)",
            viewModel.ActiveChangesText,
            StringComparison.Ordinal);
        Assert.Contains(
            "Charge limit: 75% not saved to profile",
            viewModel.ActiveChangesText,
            StringComparison.Ordinal);
        Assert.Contains(
            "Battery protection: Off (not saved to profile)",
            viewModel.ManualOverrideStatus,
            StringComparison.Ordinal);
    }

    [Fact]
    public async Task ClearManualOverrides_RestoresSavedBatterySettings()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            BatteryProtectionOverride = false,
            BatteryPolicyOverride = BatteryPolicy.Create(75),
        });
        await WaitUntilAsync(() => viewModel.HasActiveChanges);

        await Assert.IsType<AsyncRelayCommand>(viewModel.ClearManualOverridesCommand)
            .ExecuteAsync(null);

        Assert.True(client.BatteryProtectionEnabled);
        Assert.Equal(BatteryPolicy.Create(80), client.BatteryPolicy);
        Assert.Equal("Manual overrides cleared.", viewModel.OperationStatusMessage);
    }

    [Fact]
    public async Task ConfirmedProtectionOffKeepsDesiredFallbackAndReportsProtectionOff()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ConfirmedState = new ConfirmedDeviceState(
                null,
                null,
                new ConfirmedBatteryState(false, null, false),
                null),
        });
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.Equal(80, viewModel.ChargeLimitPercent);
        Assert.Contains("protection off", viewModel.BatterySourceLabel, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("full charge", viewModel.BatterySourceLabel, StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public async Task ExperimentalWholePercentCapabilitiesExposeOnePercentSliderRange()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status with
        {
            Capabilities = status.Capabilities! with
            {
                ChargeLimits = Enumerable.Range(50, 51).ToHashSet(),
                SupportsBatteryProtectionOff = true,
            },
        });
        await WaitUntilAsync(() => viewModel.ChargeLimitMaximumPercent == 100);

        Assert.Equal(50, viewModel.ChargeLimitMinimumPercent);
        Assert.Equal(100, viewModel.ChargeLimitMaximumPercent);
        Assert.Equal(1, viewModel.ChargeLimitStepPercent);
        Assert.Equal(51, viewModel.ChargeLimitOptions.Count);
    }

    [Fact]
    public async Task ExperimentalProfileEditorAcceptsNinetyNineButRejectsOffMarker()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status with
        {
            Capabilities = status.Capabilities! with
            {
                ChargeLimits = Enumerable.Range(50, 51).ToHashSet(),
                SupportsBatteryProtectionOff = true,
            },
        });
        await WaitUntilAsync(() => viewModel.ChargeLimitMaximumPercent == 100);

        viewModel.ProfileChargeLimitEditor = 99;
        Assert.True(viewModel.SaveProfilesCommand.CanExecute(null));
        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveProfilesCommand)
            .ExecuteAsync(null);
        Assert.Equal(BatteryPolicy.Create(99), client.LastProfiles?.BatteryPolicy);

        viewModel.ProfileChargeLimitEditor = 100;
        Assert.False(viewModel.SaveProfilesCommand.CanExecute(null));
    }

    [Fact]
    public async Task ExperimentalProtectionOffDisplaysOneHundredAndCanRestoreLimit()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status with
        {
            Capabilities = status.Capabilities! with
            {
                ChargeLimits = Enumerable.Range(50, 51).ToHashSet(),
                SupportsBatteryProtectionOff = true,
            },
            Profiles = status.Profiles with
            {
                PluggedIn = status.Profiles.PluggedIn with { BatteryProtectionEnabled = false },
            },
            ConfirmedState = status.ConfirmedState! with
            {
                Battery = new ConfirmedBatteryState(false, null, false),
            },
        });
        await WaitUntilAsync(() => viewModel.ChargeLimitPercent == 100);

        Assert.True(viewModel.CanAdjustChargeLimit);
        Assert.True(viewModel.SetChargeLimitCommand.CanExecute(99));
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(99);

        Assert.Equal(BatteryPolicy.Create(99), client.BatteryPolicy);
        Assert.Null(client.BatteryProtectionEnabled);
        Assert.True(viewModel.HasBatteryProtectionProfileDraft);
    }

    [Fact]
    public async Task ExperimentalOneHundredTurnsProtectionOffWithoutCreatingPolicy()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status with
        {
            Capabilities = status.Capabilities! with
            {
                ChargeLimits = Enumerable.Range(50, 51).ToHashSet(),
                SupportsBatteryProtectionOff = true,
            },
            ConfirmedState = status.ConfirmedState! with
            {
                Battery = new ConfirmedBatteryState(true, 73, false),
            },
        });
        await WaitUntilAsync(() => viewModel.ChargeLimitMaximumPercent == 100);
        viewModel.ChargeLimitPercent = 100;

        Assert.True(viewModel.SetChargeLimitCommand.CanExecute(100));
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(100);

        Assert.False(client.BatteryProtectionEnabled);
        Assert.Null(client.BatteryPolicy);
        Assert.True(viewModel.HasBatteryProtectionProfileDraft);
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
    }

    [Theory]
    [InlineData(true, 80)]
    [InlineData(false, null)]
    public async Task BatteryLimiter_UnsupportedTemporaryFullChargePreservesUnknownAndAllowsOrdinaryControls(
        bool protectionEnabled, int? currentLimit)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        status = status with
        {
            Capabilities = status.Capabilities! with
            {
                ChargeLimits = Enumerable.Range(50, 51).ToHashSet(),
                SupportsTemporaryFullCharge = false,
            },
            ConfirmedState = status.ConfirmedState! with
            {
                Battery = new ConfirmedBatteryState(protectionEnabled, currentLimit, null),
            },
        };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status);

        Assert.True(viewModel.CanAdjustChargeLimit);
        Assert.True(viewModel.CanChangeBatteryProtection);
        Assert.True(viewModel.SetChargeLimitCommand.CanExecute(75));
        Assert.False(viewModel.ToggleFullChargeCommand.CanExecute(true));
        Assert.False(viewModel.ToggleFullChargeCommand.CanExecute(false));
        Assert.Equal("Unavailable", viewModel.FullChargeActionLabel);
        Assert.DoesNotContain("Temporary full charge", viewModel.BatterySourceLabel, StringComparison.Ordinal);
        Assert.Equal(protectionEnabled ? "Charge limit 80%" : "Battery protection off", viewModel.CurrentBatterySettingLabel);
        viewModel.ProfileChargeLimitEditor = 75;
        Assert.True(viewModel.SaveProfilesCommand.CanExecute(null));
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand).ExecuteAsync(75);
        Assert.Equal(BatteryPolicy.Create(75), client.BatteryPolicy);
        await Assert.IsType<AsyncRelayCommand>(viewModel.ToggleBatteryProtectionCommand).ExecuteAsync(null);
        Assert.Equal(!protectionEnabled, client.BatteryProtectionEnabled);
        Assert.Null(client.FullChargeEnabled);
        Assert.Null(client.CurrentStatus!.ConfirmedState!.Battery!.TemporaryFullCharge);
    }

    [Fact]
    public async Task BatteryLimiter_UnknownTemporaryFullChargeKeepsLimiterAndBlocksOverride()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status with
        {
            Capabilities = status.Capabilities! with { SupportsTemporaryFullCharge = true },
            ConfirmedState = status.ConfirmedState! with
            {
                Battery = new ConfirmedBatteryState(true, 80, null),
            },
        });

        Assert.True(viewModel.CanAdjustChargeLimit);
        Assert.True(viewModel.SetChargeLimitCommand.CanExecute(75));
        Assert.False(viewModel.ToggleFullChargeCommand.CanExecute(true));
        Assert.False(viewModel.ToggleFullChargeCommand.CanExecute(false));
        Assert.Equal(0, client.MutationCalls);
    }

    [Theory]
    [InlineData(true, true)]
    [InlineData(false, true)]
    public async Task BatteryLimiter_ManagedKnownActiveTemporaryFullChargeBlocksOrdinaryControls(
        bool supportsTemporaryFullCharge, bool? temporaryFullCharge)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status with
        {
            Capabilities = status.Capabilities! with
            {
                SupportsTemporaryFullCharge = supportsTemporaryFullCharge,
            },
            ConfirmedState = status.ConfirmedState! with
            {
                Battery = new ConfirmedBatteryState(true, 80, temporaryFullCharge),
            },
        });

        Assert.False(viewModel.CanAdjustChargeLimit);
        Assert.False(viewModel.CanChangeBatteryProtection);
        Assert.False(viewModel.SetChargeLimitCommand.CanExecute(75));
        Assert.False(viewModel.SetChargeLimitCommand.CanExecute(100));
        Assert.False(viewModel.ToggleFullChargeCommand.CanExecute(true));
        Assert.Equal(supportsTemporaryFullCharge && temporaryFullCharge is true,
            viewModel.ToggleFullChargeCommand.CanExecute(false));
        Assert.Equal(0, client.MutationCalls);
        Assert.Null(client.FullChargeEnabled);
    }

    [Fact]
    public async Task StableChargeCapabilitiesKeepFivePercentRange()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.Equal(50, viewModel.ChargeLimitMinimumPercent);
        Assert.Equal(80, viewModel.ChargeLimitMaximumPercent);
        Assert.Equal(5, viewModel.ChargeLimitStepPercent);
        Assert.False(viewModel.SetChargeLimitCommand.CanExecute(100));
    }

    [Fact]
    public async Task ExternallyChangedProtectionOffStillReportsProtectionOff()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ConfirmedState = new ConfirmedDeviceState(
                null,
                null,
                new ConfirmedBatteryState(false, null, false),
                null),
            ExternalChanges = [DeviceSubsystem.Battery],
            DesiredState = CreateStatus(true, false).DesiredState with
            {
                Battery = new DesiredBatteryState(
                    BatteryPolicy.Create(65),
                    protectionEnabled: true,
                    temporaryFullCharge: false),
            },
        });
        await WaitUntilAsync(() => viewModel.BatterySourceLabel.Contains(
            "protection off",
            StringComparison.OrdinalIgnoreCase));

        Assert.Equal(65, viewModel.ChargeLimitPercent);
        Assert.Contains("Changed outside OpenBlade", viewModel.BatterySourceLabel, StringComparison.Ordinal);
        Assert.Contains("protection off", viewModel.BatterySourceLabel, StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain("full charge", viewModel.BatterySourceLabel, StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public async Task OlderDirectObservationCannotRegressNewerSubscriptionRevision()
    {
        var client = new FakeServiceClient();
        var observation = new TaskCompletionSource<ServiceStatusSnapshot>(TaskCreationOptions.RunContinuationsAsynchronously);
        client.PendingObservation = observation;
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(true, false) with
        {
            Revision = 9,
            Message = "newer subscription",
            ConfirmedState = new ConfirmedDeviceState(PerformancePreset.Performance, null, null, null),
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "newer subscription");

        Task direct = viewModel.ObserveStateAsync(CancellationToken.None);
        await client.ObservationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        observation.TrySetResult(CreateStatus(true, false) with
        {
            Revision = 8,
            Message = "older direct",
            ConfirmedState = new ConfirmedDeviceState(PerformancePreset.Silent, null, null, null),
        });
        await direct;

        Assert.Equal("newer subscription", viewModel.ConnectionStatus);
        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);
    }

    [Fact]
    public async Task DirectObservationSkipsServiceCallWhenLiveReadingsAreDisabled()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();

        client.PendingObservation = new TaskCompletionSource<ServiceStatusSnapshot>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        Task enabledRequest = viewModel.ObserveStateAsync(CancellationToken.None);
        client.PendingObservation.SetResult(CreateStatus(true, false));
        await enabledRequest;

        viewModel.LiveReadingsEnabled = false;
        await viewModel.ObserveStateAsync(CancellationToken.None);
        await viewModel.ObserveTrayDashboardStateAsync(
            includeMainDashboardReadings: false,
            LiveReadingSensors.All,
            CancellationToken.None);

        Assert.Equal([true], client.IncludeLiveReadingsRequests);
        Assert.Null(viewModel.LiveReadings);
    }

    [Fact]
    public async Task ObservationRequestsOnlySensorsNeededByTheVisibleUiOrTray()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        viewModel.ApplyTelemetryPreferences(
            [LiveReadingItemKind.CpuTemperature, LiveReadingItemKind.GpuTemperature],
            [
                new(TrayHoverLabelItemKind.AppName, true),
                new(TrayHoverLabelItemKind.BatteryPower, true),
            ]);

        client.PendingObservation = new TaskCompletionSource<ServiceStatusSnapshot>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        Task visible = viewModel.ObserveStateAsync(CancellationToken.None);
        client.PendingObservation.SetResult(CreateStatus(true, false));
        await visible;

        client.PendingObservation = new TaskCompletionSource<ServiceStatusSnapshot>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        Task hidden = viewModel.ObserveTrayStateAsync(CancellationToken.None);
        client.PendingObservation.SetResult(CreateStatus(true, false));
        await hidden;

        client.PendingObservation = new TaskCompletionSource<ServiceStatusSnapshot>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        Task dashboard = viewModel.ObserveTrayDashboardStateAsync(
            includeMainDashboardReadings: false,
            LiveReadingSensors.FanSpeeds,
            CancellationToken.None);
        client.PendingObservation.SetResult(CreateStatus(true, false));
        await dashboard;

        client.PendingObservation = new TaskCompletionSource<ServiceStatusSnapshot>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        Task combined = viewModel.ObserveTrayDashboardStateAsync(
            includeMainDashboardReadings: true,
            LiveReadingSensors.FanSpeeds,
            CancellationToken.None);
        client.PendingObservation.SetResult(CreateStatus(true, false));
        await combined;

        Assert.Equal(
            [
                LiveReadingSensors.BatteryPower
                    | LiveReadingSensors.CpuTemperature
                    | LiveReadingSensors.GpuTemperature,
                LiveReadingSensors.BatteryPower,
                LiveReadingSensors.BatteryPower | LiveReadingSensors.FanSpeeds,
                LiveReadingSensors.All,
            ],
            client.RequestedLiveReadings);
        Assert.True(viewModel.HasEnabledTrayHoverLiveReadings);

        viewModel.ApplyTelemetryPreferences(
            [LiveReadingItemKind.CpuTemperature],
            [new(TrayHoverLabelItemKind.AppName, true)]);
        Assert.False(viewModel.HasEnabledTrayHoverLiveReadings);
    }

    [Fact]
    public async Task LiveReadingsRefreshOptionsMapCadenceAndOffToTelemetryGate()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();

        Assert.Equal(
            ["Off", "Every second", "Every 2 seconds", "Every 5 seconds", "Every 10 seconds"],
            viewModel.LiveReadingsRefreshOptions.Select(option => option.Label));
        Assert.Equal(
            LiveReadingsCadence.EveryTwoSeconds,
            viewModel.SelectedLiveReadingsRefreshOption.Cadence);
        Assert.Equal(TimeSpan.FromSeconds(2), viewModel.LiveReadingsObservationInterval);

        viewModel.SelectedLiveReadingsRefreshOption =
            viewModel.LiveReadingsRefreshOptions.Single(
                option => option.Cadence == LiveReadingsCadence.EverySecond);
        Assert.True(viewModel.LiveReadingsEnabled);
        Assert.Equal(TimeSpan.FromSeconds(1), viewModel.LiveReadingsObservationInterval);

        viewModel.SelectedLiveReadingsRefreshOption =
            viewModel.LiveReadingsRefreshOptions.Single(
                option => option.Cadence == LiveReadingsCadence.Off);
        Assert.False(viewModel.LiveReadingsEnabled);
        Assert.Equal(Timeout.InfiniteTimeSpan, viewModel.LiveReadingsObservationInterval);

        int observationsBeforeDisabledCheck = client.RequestedLiveReadings.Count;
        await viewModel.ObserveStateAsync(CancellationToken.None);
        await viewModel.ObserveTrayStateAsync(CancellationToken.None);
        Assert.Equal(observationsBeforeDisabledCheck, client.RequestedLiveReadings.Count);
    }

    [Fact]
    public async Task SuccessfulRepeatedLiveChecksAdvanceTooltipEvenWhenValuesMatch()
    {
        var client = new FakeServiceClient();
        var time = new MutableTimeProvider(
            new DateTimeOffset(2026, 7, 17, 20, 15, 10, TimeSpan.Zero));
        await using var viewModel = new MainViewModel(
            client,
            new RecordingDispatcher(),
            time);
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(true, false) with
        {
            Revision = 4,
            LiveReadings = new LiveReadings(37_046, 2200, 2100),
        };
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.Equal(
            "Waiting for the first live-reading check.",
            viewModel.LiveReadingsRefreshToolTip);

        client.PendingObservation = new TaskCompletionSource<ServiceStatusSnapshot>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        Task first = viewModel.ObserveStateAsync(CancellationToken.None);
        client.PendingObservation.SetResult(status);
        await first;
        string firstTooltip = viewModel.LiveReadingsRefreshToolTip;

        var changed = new List<string>();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName!);
        time.Advance(TimeSpan.FromSeconds(5));
        client.PendingObservation = new TaskCompletionSource<ServiceStatusSnapshot>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        Task second = viewModel.ObserveStateAsync(CancellationToken.None);
        client.PendingObservation.SetResult(status);
        await second;

        Assert.NotEqual(firstTooltip, viewModel.LiveReadingsRefreshToolTip);
        Assert.Contains(
            $"{Environment.NewLine}Values change only when Windows or firmware reports new data.",
            viewModel.LiveReadingsRefreshToolTip,
            StringComparison.Ordinal);
        Assert.Contains(nameof(viewModel.LiveReadingsRefreshToolTip), changed);

        viewModel.LiveReadingsEnabled = false;
        Assert.Equal(
            "Waiting for the first live-reading check.",
            viewModel.LiveReadingsRefreshToolTip);
    }

    [Fact]
    public async Task HiddenTrayObservationUpdatesTooltipWithoutNotifyingXamlPresentation()
    {
        var client = new FakeServiceClient();
        var time = new MutableTimeProvider(
            new DateTimeOffset(2026, 8, 3, 9, 30, 0, TimeSpan.Zero));
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(
            client,
            dispatcher,
            time);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(true, false) with
        {
            Revision = 4,
            LiveReadings = new LiveReadings(-18_000, 2200, 2100, 46, 51),
        };
        await PushAsync(client, dispatcher, baseline);
        Assert.Equal(baseline.LiveReadings, viewModel.LiveReadings);

        viewModel.SetDashboardTelemetryPresentationActive(false);
        var changed = new ConcurrentPropertySet();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName!);
        ServiceStatusSnapshot update = baseline with
        {
            Revision = 5,
            LiveReadings = new LiveReadings(-18_500, 2250, 2150, 47, 52),
        };
        client.PendingObservation = new TaskCompletionSource<ServiceStatusSnapshot>(
            TaskCreationOptions.RunContinuationsAsynchronously);

        Task observation = viewModel.ObserveTrayStateAsync(CancellationToken.None);
        client.PendingObservation.SetResult(update);
        await observation;

        Assert.Equal(update.LiveReadings, viewModel.LiveReadings);
        Assert.Contains(nameof(viewModel.TrayHoverLabelText), changed);
        Assert.DoesNotContain(nameof(viewModel.LiveReadings), changed);
        Assert.DoesNotContain(nameof(viewModel.LiveReadingsRefreshToolTip), changed);
        Assert.DoesNotContain(nameof(viewModel.BatteryPowerFlowLabel), changed);
        Assert.DoesNotContain(nameof(viewModel.Fan1RpmValue), changed);
        Assert.DoesNotContain(nameof(viewModel.Fan2RpmValue), changed);
        Assert.DoesNotContain(nameof(viewModel.CpuTemperatureValue), changed);
        Assert.DoesNotContain(nameof(viewModel.GpuTemperatureValue), changed);
        Assert.DoesNotContain(nameof(viewModel.VisibleDashboardTelemetryGroups), changed);
        Assert.NotEqual(
            "Waiting for the first live-reading check.",
            viewModel.LiveReadingsRefreshToolTip);

        changed.Clear();
        viewModel.SetDashboardTelemetryPresentationActive(true);

        Assert.Contains(nameof(viewModel.LiveReadingsRefreshToolTip), changed);
    }

    [Fact]
    public async Task HiddenTrayObservationWithMetadataChangePublishesFullPresentation()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(true, false) with
        {
            Revision = 4,
            LiveReadings = new LiveReadings(-18_000, 2200, 2100, 46, 51),
        };
        await PushAsync(client, dispatcher, baseline);

        viewModel.SetDashboardTelemetryPresentationActive(false);
        var changed = new ConcurrentPropertySet();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName!);
        ServiceStatusSnapshot update = baseline with
        {
            Revision = 5,
            DeviceVerified = false,
            LiveReadings = null,
        };
        client.PendingObservation = new TaskCompletionSource<ServiceStatusSnapshot>(
            TaskCreationOptions.RunContinuationsAsynchronously);

        Task observation = viewModel.ObserveTrayStateAsync(CancellationToken.None);
        client.PendingObservation.SetResult(update);
        await observation;

        Assert.Null(viewModel.LiveReadings);
        Assert.True(viewModel.IsReadOnly);
        Assert.Contains(nameof(viewModel.LiveReadings), changed);
        Assert.Contains(nameof(viewModel.IsReadOnly), changed);
        Assert.Contains(nameof(viewModel.CanControlHardware), changed);
        Assert.Contains(nameof(viewModel.ControlAccessStatus), changed);
    }

    [Fact]
    public async Task DirectRequestBegunDisconnectedCannotEstablishEpochOrBlockRevisionZero()
    {
        var client = new FakeServiceClient();
        var observation = new TaskCompletionSource<ServiceStatusSnapshot>(TaskCreationOptions.RunContinuationsAsynchronously);
        client.PendingObservation = observation;
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();

        Task direct = viewModel.ObserveStateAsync(CancellationToken.None);
        await client.ObservationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        observation.TrySetResult(CreateStatus(true, false) with
        {
            Revision = 8,
            Message = "disconnected direct",
        });
        await direct;

        Assert.False(viewModel.IsConnected);
        client.Publish(CreateStatus(true, false) with
        {
            Revision = 0,
            Message = "subscription revision zero",
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "subscription revision zero");

        Assert.True(viewModel.IsConnected);
    }

    [Fact]
    public async Task DirectResponseFromPreviousGenerationCannotOverrideRestartedRevisionZero()
    {
        var client = new FakeServiceClient();
        var observation = new TaskCompletionSource<ServiceStatusSnapshot>(TaskCreationOptions.RunContinuationsAsynchronously);
        client.PendingObservation = observation;
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(true, false) with
        {
            Revision = 7,
            Message = "original service",
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "original service");

        Task direct = viewModel.ObserveStateAsync(CancellationToken.None);
        await client.ObservationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));

        client.PublishReconnecting();
        await WaitUntilAsync(() => !viewModel.IsConnected);
        client.Publish(CreateStatus(true, false) with
        {
            Revision = 0,
            Message = "restarted service",
            ConfirmedState = new ConfirmedDeviceState(PerformancePreset.Silent, null, null, null),
        });
        await WaitUntilAsync(() =>
            viewModel.ConnectionStatus == "restarted service"
            && viewModel.SelectedPerformance == PerformancePreset.Silent);

        observation.TrySetResult(CreateStatus(true, false) with
        {
            Revision = 8,
            Message = "stale direct",
            ConfirmedState = new ConfirmedDeviceState(PerformancePreset.Performance, null, null, null),
        });
        await direct;

        Assert.Equal("restarted service", viewModel.ConnectionStatus);
        Assert.Equal(PerformancePreset.Silent, viewModel.SelectedPerformance);
    }

    [Fact]
    public async Task DirectErrorFromPreviousGenerationCannotDisconnectRestartedSubscription()
    {
        var client = new FakeServiceClient();
        var observation = new TaskCompletionSource<ServiceStatusSnapshot>(TaskCreationOptions.RunContinuationsAsynchronously);
        client.PendingObservation = observation;
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(true, false) with
        {
            Revision = 7,
            Message = "original service",
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "original service");

        Task direct = viewModel.ObserveStateAsync(CancellationToken.None);
        await client.ObservationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        client.PublishReconnecting();
        await WaitUntilAsync(() => !viewModel.IsConnected);
        client.Publish(CreateStatus(true, false) with
        {
            Revision = 0,
            Message = "restarted service",
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "restarted service");

        observation.TrySetException(new IOException("stale direct failure"));
        IOException error = await Assert.ThrowsAsync<IOException>(() => direct);

        Assert.Equal("stale direct failure", error.Message);
        Assert.True(viewModel.IsConnected);
        Assert.Equal("restarted service", viewModel.ConnectionStatus);
    }

    [Fact]
    public async Task DirectFailureCannotDisconnectOrRegressHealthyNewerSubscriptionState()
    {
        var client = new FakeServiceClient();
        var observation = new TaskCompletionSource<ServiceStatusSnapshot>(TaskCreationOptions.RunContinuationsAsynchronously);
        client.PendingObservation = observation;
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(true, false) with
        {
            Revision = 7,
            Message = "subscription revision seven",
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "subscription revision seven");

        Task direct = viewModel.ObserveStateAsync(CancellationToken.None);
        await client.ObservationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        client.Publish(CreateStatus(true, false) with
        {
            Revision = 8,
            Message = "subscription revision eight",
            ConfirmedState = new ConfirmedDeviceState(PerformancePreset.Performance, null, null, null),
        });
        await WaitUntilAsync(() =>
            viewModel.ConnectionStatus == "subscription revision eight"
            && viewModel.SelectedPerformance == PerformancePreset.Performance);

        observation.TrySetException(new IOException("direct observation failed"));
        IOException error = await Assert.ThrowsAsync<IOException>(() => direct);

        Assert.Equal("direct observation failed", error.Message);
        Assert.True(viewModel.IsConnected);
        Assert.Equal("subscription revision eight", viewModel.ConnectionStatus);
        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);
    }

    [Fact]
    public async Task DirectSuccessAfterFailureAppliesNewerConfirmedStateAndWarning()
    {
        var client = new FakeServiceClient();
        var failure = new TaskCompletionSource<ServiceStatusSnapshot>(TaskCreationOptions.RunContinuationsAsynchronously);
        client.PendingObservation = failure;
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(true, false) with
        {
            Revision = 7,
            Message = "healthy subscription",
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "healthy subscription");

        Task failedDirect = viewModel.ObserveStateAsync(CancellationToken.None);
        await client.ObservationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        failure.TrySetException(new IOException("temporary observation failure"));
        IOException error = await Assert.ThrowsAsync<IOException>(() => failedDirect);
        Assert.Equal("temporary observation failure", error.Message);

        var recovery = new TaskCompletionSource<ServiceStatusSnapshot>(TaskCreationOptions.RunContinuationsAsynchronously);
        client.PendingObservation = recovery;
        Task recoveredDirect = viewModel.ObserveStateAsync(CancellationToken.None);
        await WaitUntilAsync(() => client.ObservationCalls == 2);
        recovery.TrySetResult(CreateStatus(true, false) with
        {
            Revision = 9,
            Message = "recovered observation",
            ConfirmedState = new ConfirmedDeviceState(PerformancePreset.Performance, null, null, null),
            ControllerDetectionWarning = "Observation recovered with advisory.",
        });
        await recoveredDirect;

        Assert.True(viewModel.IsConnected);
        Assert.Equal("recovered observation", viewModel.ConnectionStatus);
        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);
        Assert.True(viewModel.HasControllerDetectionWarning);
        Assert.Equal(
            "Observation recovered with advisory.",
            viewModel.ControllerDetectionWarningText);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task StartAsync_DoesNotWaitForStartupRegistrationAndServiceStateRemainsIndependent(
        bool statusBeforeStartupRegistration)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        var startupRead = new TaskCompletionSource<bool>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        var registration = new FakeStartupRegistration(false)
        {
            PendingRead = startupRead,
        };
        await using var viewModel = new MainViewModel(
            client,
            dispatcher,
            new FakeDiagnosticArchiveSaver(),
            registration);
        var appliedStatuses = Channel.CreateUnbounded<string>();
        dispatcher.AfterInvoke = () => appliedStatuses.Writer.TryWrite(viewModel.ConnectionStatus);

        async Task WaitForStatusAppliedAsync(string message)
        {
            string appliedMessage;
            do
            {
                appliedMessage = await appliedStatuses.Reader.ReadAsync().AsTask()
                    .WaitAsync(TimeSpan.FromSeconds(5));
            }
            while (appliedMessage != message);
        }

        var ready = new TaskCompletionSource<(
            bool Connected,
            bool HasAdvisory,
            string Advisory,
            PowerSource PowerSource,
            string BatterySource)>(TaskCreationOptions.RunContinuationsAsynchronously);
        var advisoryChanges = new ConcurrentQueue<(bool Ready, bool HasAdvisory, string Advisory)>();
        int readyNotifications = 0;
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName == nameof(MainViewModel.ControllerAdvisoryText))
            {
                advisoryChanges.Enqueue((
                    viewModel.HasAppliedServiceState,
                    viewModel.HasControllerAdvisory,
                    viewModel.ControllerAdvisoryText));
            }
            if (args.PropertyName == nameof(MainViewModel.HasAppliedServiceState))
            {
                Interlocked.Increment(ref readyNotifications);
                ready.TrySetResult((
                    viewModel.IsConnected,
                    viewModel.HasControllerAdvisory,
                    viewModel.ControllerAdvisoryText,
                    viewModel.ActivePowerSource,
                    viewModel.BatterySourceLabel));
            }
        };
        ServiceStatusSnapshot initial = CreateStatus(
            verified: true,
            blocked: false,
            conflicts: ["Razer Synapse Service"],
            message: "Initial notification snapshot") with
        {
            ActivePowerSource = PowerSource.Battery,
        };
        Assert.False(viewModel.HasAppliedServiceState);
        if (statusBeforeStartupRegistration)
        {
            client.Publish(initial);
        }

        Task startup = viewModel.StartAsync();
        await startup.WaitAsync(TimeSpan.FromSeconds(2));
        await registration.ReadStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        Assert.Equal(1, client.WatchCalls);
        Assert.False(viewModel.StartupStateKnown);
        if (!statusBeforeStartupRegistration)
        {
            Assert.False(viewModel.HasAppliedServiceState);
            client.Publish(initial);
        }

        var applied = await ready.Task.WaitAsync(TimeSpan.FromSeconds(5));
        await WaitForStatusAppliedAsync(initial.Message);
        Assert.True(applied.Connected);
        Assert.True(applied.HasAdvisory);
        Assert.Contains("quit Synapse", applied.Advisory, StringComparison.Ordinal);
        Assert.Equal(PowerSource.Battery, applied.PowerSource);
        Assert.Equal(viewModel.BatterySourceLabel, applied.BatterySource);
        Assert.False(Assert.Single(advisoryChanges).Ready);
        startupRead.SetResult(false);
        await registration.ReadCompleted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        await WaitUntilAsync(() => viewModel.StartupStateKnown);

        client.Publish(initial with
        {
            Revision = 2,
            PotentialControllers = ["Razer Central Service"],
            Message = "Controller changed after startup",
        });
        await WaitForStatusAppliedAsync("Controller changed after startup");
        client.PublishReconnecting();
        await WaitForStatusAppliedAsync("Reconnecting to service");
        client.Publish(initial with
        {
            Revision = 3,
            Message = "Controller observed after reconnect",
        });
        await WaitForStatusAppliedAsync("Controller observed after reconnect");

        Assert.True(viewModel.HasAppliedServiceState);
        Assert.Equal(1, Volatile.Read(ref readyNotifications));
        Assert.Equal(3, advisoryChanges.Count);
        Assert.All(advisoryChanges.Skip(1), change => Assert.True(change.Ready));
        Assert.All(advisoryChanges, change => Assert.Equal(
            !string.IsNullOrWhiteSpace(change.Advisory),
            change.HasAdvisory));

        client.CompleteWatch();
        await WaitForStatusAppliedAsync("Service disconnected");
        Assert.False(viewModel.IsConnected);
        Assert.True(viewModel.HasAppliedServiceState);
        Assert.Equal(1, Volatile.Read(ref readyNotifications));
    }

    [Fact]
    public async Task DisposeAsync_DoesNotWaitForPendingStartupRegistrationOrPublishLateResult()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        var startupRead = new TaskCompletionSource<bool>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        var registration = new FakeStartupRegistration(false)
        {
            PendingRead = startupRead,
            IgnoreReadCancellation = true,
        };
        var viewModel = new MainViewModel(
            client,
            dispatcher,
            new FakeDiagnosticArchiveSaver(),
            registration);

        await viewModel.StartAsync().WaitAsync(TimeSpan.FromSeconds(2));
        await registration.ReadStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        int dispatcherCallsBeforeDisposal = dispatcher.CompletedCalls;

        Task disposal = viewModel.DisposeAsync().AsTask();
        try
        {
            await disposal.WaitAsync(TimeSpan.FromSeconds(2));
        }
        finally
        {
            startupRead.SetResult(true);
        }
        await registration.ReadCompleted.Task.WaitAsync(TimeSpan.FromSeconds(2));

        Assert.False(viewModel.StartupStateKnown);
        Assert.False(viewModel.StartAtSignIn);
        Assert.Equal(dispatcherCallsBeforeDisposal, dispatcher.CompletedCalls);
    }

    [Fact]
    public async Task DisposeAsync_DoesNotWaitForPendingStartupDispatcherOrPublishLateResult()
    {
        var dispatcher = new PendingDispatcher();
        var viewModel = new MainViewModel(
            new FakeServiceClient(),
            dispatcher,
            new FakeDiagnosticArchiveSaver(),
            new FakeStartupRegistration(true));

        await viewModel.StartAsync().WaitAsync(TimeSpan.FromSeconds(2));
        await dispatcher.InvocationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));

        await viewModel.DisposeAsync().AsTask().WaitAsync(TimeSpan.FromSeconds(2));
        dispatcher.RunQueuedAction();

        Assert.False(viewModel.StartupStateKnown);
        Assert.False(viewModel.StartAtSignIn);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task WatchWithoutSnapshot_DoesNotSignalFirstServiceState(bool fails)
    {
        var client = new FakeServiceClient
        {
            WatchFailure = fails ? new IOException("Service unavailable") : null,
        };
        if (!fails)
        {
            client.PublishReconnecting();
            client.CompleteWatch();
        }
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        int readyNotifications = 0;
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName == nameof(MainViewModel.HasAppliedServiceState))
            {
                Interlocked.Increment(ref readyNotifications);
            }
        };

        await viewModel.StartAsync();
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "Service disconnected");

        Assert.False(viewModel.HasAppliedServiceState);
        Assert.Equal(0, Volatile.Read(ref readyNotifications));
    }

    [Fact]
    public async Task StartAsync_ConsumesWatchOnceAndMarshalsExactConflictStatus()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);

        await viewModel.StartAsync();
        await viewModel.StartAsync();
        client.Publish(CreateStatus(
            verified: false,
            blocked: true,
            conflicts: ["Razer Central Service", "Razer Synapse Service"],
            message: "Razer controller conflicts detected: Razer Central Service, Razer Synapse Service."));
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.Equal(1, client.WatchCalls);
        Assert.True(dispatcher.Calls > 0);
        Assert.True(viewModel.IsConnected);
        Assert.True(viewModel.IsReadOnly);
        Assert.Equal(
            "Synapse may be blocking OpenBlade’s access to the laptop. Quit Synapse from its tray icon to use OpenBlade’s controls.",
            viewModel.ControllerAdvisoryText);
        Assert.Equal(
            "Razer Central Service, Razer Synapse Service",
            viewModel.TroubleshootingOtherRazerSoftwareStatus);
        Assert.Equal(
            "Razer controller conflicts detected: Razer Central Service, Razer Synapse Service.",
            viewModel.ConnectionStatus);
    }

    [Fact]
    public async Task Capabilities_DriveVisibilityAndCommandCanExecute()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: new DeviceCapabilities(
                new HashSet<PerformancePreset> { PerformancePreset.Balanced },
                new HashSet<FanMode> { FanMode.Automatic },
                new HashSet<LightingEffect> { LightingEffect.Off },
                ChargeLimits(),
                SupportsBatteryProtectionOff: true,
                SupportsTemporaryFullCharge: true)
            {
                OneShotLaptopControls = new HashSet<OneShotLaptopControl>
                {
                    OneShotLaptopControl.StartupAnimation,
                    OneShotLaptopControl.FunctionKeyPrimary,
                    OneShotLaptopControl.GamingMode,
                },
            });
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.SupportsFunctionKeyPrimary);

        Assert.Equal("Unavailable", viewModel.FunctionKeyPrimaryStateLabel);
        Assert.Null(viewModel.SelectedFunctionKeyPrimaryOption);
        Assert.Equal(
            ["Function keys", "Media keys"],
            viewModel.AvailableFunctionKeyPrimaryOptions.Select(option => option.Label));
        Assert.DoesNotContain("â", viewModel.FunctionKeyPrimaryStateLabel, StringComparison.Ordinal);
        Assert.False(viewModel.IsFunctionKeyFieldLoading);
        Assert.False(viewModel.CanEditFunctionKeyPrimary);
        Assert.False(viewModel.ApplyOneShotLaptopControlCommand.CanExecute(
            viewModel.FunctionKeysPrimaryAction));

        client.Publish(status with
        {
            Revision = status.Revision + 1,
            StartupAnimationEnabled = true,
            FunctionKeyPrimary = FunctionKeyPrimaryMode.FunctionKeys,
            GamingModeEnabled = false,
        });
        await WaitUntilAsync(() =>
            viewModel.StartupAnimationEnabled is true
            && viewModel.FunctionKeyPrimary == FunctionKeyPrimaryMode.FunctionKeys
            && viewModel.GamingModeEnabled is false
            && viewModel.IsPerformanceVisible);

        Assert.True(viewModel.IsPerformanceVisible);
        Assert.True(viewModel.IsFanControlVisible);
        Assert.True(viewModel.IsLightingVisible);
        Assert.Equal([PerformancePreset.Balanced], viewModel.AvailablePerformancePresets);
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Balanced));
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Performance));
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Automatic));
        Assert.False(viewModel.SetFanModeCommand.CanExecute(FanMode.Maximum));
        Assert.True(viewModel.SetChargeLimitCommand.CanExecute(75));
        Assert.False(viewModel.SetChargeLimitCommand.CanExecute(77));
        Assert.True(viewModel.SetLightingCommand.CanExecute(
            ProfileDefaults.CreateSafeDefaults().PluggedIn.Lighting));
        Assert.True(viewModel.HasOneShotLaptopControls);
        Assert.True(viewModel.HasKeyboardLaptopControls);
        Assert.True(viewModel.SupportsStartupAnimation);
        Assert.True(viewModel.SupportsFunctionKeyPrimary);
        Assert.True(viewModel.SupportsGamingMode);
        Assert.True(viewModel.StartupAnimationEnabled);
        Assert.True(viewModel.StartupAnimationToggleIsOn);
        Assert.Equal("Function keys", viewModel.FunctionKeyPrimaryStateLabel);
        Assert.Equal(
            FunctionKeyPrimaryMode.FunctionKeys,
            viewModel.SelectedFunctionKeyPrimaryOption?.Value);
        Assert.False(viewModel.IsFunctionKeyFieldLoading);
        Assert.True(viewModel.CanEditFunctionKeyPrimary);
        Assert.False(viewModel.GamingModeToggleIsOn);
        var oneShot = new ApplyOneShotLaptopControl(
            OneShotLaptopControl.StartupAnimation,
            Enabled: false);
        Assert.True(viewModel.ApplyOneShotLaptopControlCommand.CanExecute(oneShot));
        Assert.True(viewModel.ApplyOneShotLaptopControlCommand.CanExecute(
            viewModel.MultimediaKeysPrimaryAction));

        await Assert.IsType<AsyncRelayCommand>(viewModel.ApplyOneShotLaptopControlCommand)
            .ExecuteAsync(oneShot);

        Assert.Equal(oneShot, client.OneShotLaptopControl);
        Assert.True(viewModel.HasLaptopProfileDraft);
        Assert.True(viewModel.SaveLaptopProfileDraftCommand.CanExecute(null));

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.False(viewModel.HasLaptopProfileDraft);
        Assert.Equal(
            new LaptopBehaviorProfileSettings(
                StartupAnimationEnabled: false,
                FunctionKeyPrimary: FunctionKeyPrimaryMode.FunctionKeys,
                GamingModeEnabled: false),
            client.LastProfiles?.PluggedIn.LaptopBehavior);

        client.Publish(status with
        {
            Revision = status.Revision + 2,
            StartupAnimationEnabled = null,
            FunctionKeyPrimary = null,
            GamingModeEnabled = null,
        });
        await WaitUntilAsync(() => viewModel.FunctionKeyPrimaryStateLabel == "Unavailable");

        Assert.False(viewModel.IsStartupAnimationFieldLoading);
        Assert.False(viewModel.IsGamingModeFieldLoading);
        Assert.False(viewModel.StartupAnimationToggleIsOn);
        Assert.Equal("Unavailable", viewModel.FunctionKeyPrimaryStateLabel);
        Assert.Null(viewModel.SelectedFunctionKeyPrimaryOption);
        Assert.False(viewModel.GamingModeToggleIsOn);
        Assert.False(viewModel.CanEditStartupAnimation);
        Assert.False(viewModel.CanEditFunctionKeyPrimary);
        Assert.False(viewModel.CanEditGamingMode);
        Assert.False(viewModel.ApplyOneShotLaptopControlCommand.CanExecute(
            viewModel.MultimediaKeysPrimaryAction));
    }

    [Fact]
    public async Task OneShotFirmwareActionShowsRequestedValueWhileReadbackIsLoading()
    {
        var client = new FakeServiceClient { BlockMutations = true };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: new DeviceCapabilities(
                new HashSet<PerformancePreset> { PerformancePreset.Balanced },
                new HashSet<FanMode> { FanMode.Automatic },
                new HashSet<LightingEffect> { LightingEffect.Off },
                ChargeLimits(),
                SupportsBatteryProtectionOff: true,
                SupportsTemporaryFullCharge: true)
            {
                OneShotLaptopControls = new HashSet<OneShotLaptopControl>
                {
                    OneShotLaptopControl.FunctionKeyPrimary,
                },
            }) with
        {
            FunctionKeyPrimary = FunctionKeyPrimaryMode.FunctionKeys,
        };
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.FunctionKeyPrimary == FunctionKeyPrimaryMode.FunctionKeys);

        Task apply = Assert.IsType<AsyncRelayCommand>(viewModel.ApplyOneShotLaptopControlCommand)
            .ExecuteAsync(viewModel.MultimediaKeysPrimaryAction);
        await client.MutationStarted.Task;

        Assert.True(viewModel.IsFunctionKeyFieldLoading);
        Assert.False(viewModel.CanEditFunctionKeyPrimary);
        Assert.Equal("Media keys", viewModel.FunctionKeyPrimaryStateLabel);
        Assert.Equal(
            FunctionKeyPrimaryMode.MultimediaKeys,
            viewModel.SelectedFunctionKeyPrimaryOption?.Value);
        Assert.False(viewModel.ApplyOneShotLaptopControlCommand.CanExecute(
            viewModel.FunctionKeysPrimaryAction));

        client.Publish(status with
        {
            Revision = status.Revision + 1,
            Message = "Readback pending",
            FunctionKeyPrimary = null,
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "Readback pending");

        Assert.True(viewModel.IsFunctionKeyFieldLoading);
        Assert.Equal("Media keys", viewModel.FunctionKeyPrimaryStateLabel);

        client.CompleteMutation();
        await apply;
    }

    [Fact]
    public async Task TransientFirmwareRefreshKeepsCurrentOneShotSelectionsWhileLoading()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        int completedCalls;
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: new DeviceCapabilities(
                new HashSet<PerformancePreset> { PerformancePreset.Balanced },
                new HashSet<FanMode> { FanMode.Automatic },
                new HashSet<LightingEffect> { LightingEffect.Off },
                ChargeLimits(),
                SupportsBatteryProtectionOff: true,
                SupportsTemporaryFullCharge: true)
            {
                OneShotLaptopControls = new HashSet<OneShotLaptopControl>
                {
                    OneShotLaptopControl.StartupAnimation,
                    OneShotLaptopControl.FunctionKeyPrimary,
                    OneShotLaptopControl.GamingMode,
                },
            }) with
        {
            StartupAnimationEnabled = true,
            FunctionKeyPrimary = FunctionKeyPrimaryMode.MultimediaKeys,
            GamingModeEnabled = true,
        };
        completedCalls = dispatcher.CompletedCalls;
        client.Publish(status);
        await WaitUntilAsync(() => dispatcher.CompletedCalls > completedCalls
            && viewModel.FunctionKeyPrimary == FunctionKeyPrimaryMode.MultimediaKeys);

        completedCalls = dispatcher.CompletedCalls;
        client.Publish(status with
        {
            Revision = status.Revision + 1,
            ObservationReason = DeviceObservationReason.RefreshingControls,
            Message = "Refreshing laptop controls after a temporary device-access failure.",
            WritesBlocked = true,
            Capabilities = DeviceCapabilities.Unavailable(),
            StartupAnimationEnabled = null,
            FunctionKeyPrimary = null,
            GamingModeEnabled = null,
        });
        await WaitUntilAsync(() => dispatcher.CompletedCalls > completedCalls
            && viewModel.IsFunctionKeyFieldLoading);

        Assert.True(viewModel.SupportsStartupAnimation);
        Assert.True(viewModel.SupportsFunctionKeyPrimary);
        Assert.True(viewModel.SupportsGamingMode);
        Assert.True(viewModel.StartupAnimationToggleIsOn);
        Assert.Equal("Media keys", viewModel.FunctionKeyPrimaryStateLabel);
        Assert.True(viewModel.GamingModeToggleIsOn);
        Assert.True(viewModel.IsStartupAnimationFieldLoading);
        Assert.True(viewModel.IsFunctionKeyFieldLoading);
        Assert.True(viewModel.IsGamingModeFieldLoading);
        Assert.False(viewModel.CanEditStartupAnimation);
        Assert.False(viewModel.CanEditFunctionKeyPrimary);
        Assert.False(viewModel.CanEditGamingMode);

        completedCalls = dispatcher.CompletedCalls;
        client.Publish(status with
        {
            Revision = status.Revision + 2,
            StartupAnimationEnabled = false,
            FunctionKeyPrimary = FunctionKeyPrimaryMode.FunctionKeys,
            GamingModeEnabled = false,
        });
        // Pending flags intentionally change before the bound readback values.
        // Wait for the full dispatcher action before asserting recovered selections.
        await WaitUntilAsync(() => dispatcher.CompletedCalls > completedCalls
            && viewModel.CanEditGamingMode);

        Assert.False(viewModel.StartupAnimationToggleIsOn);
        Assert.Equal(FunctionKeyPrimaryMode.FunctionKeys, viewModel.FunctionKeyPrimary);
        Assert.False(viewModel.GamingModeToggleIsOn);
        Assert.False(viewModel.IsStartupAnimationFieldLoading);
        Assert.False(viewModel.IsFunctionKeyFieldLoading);
        Assert.False(viewModel.IsGamingModeFieldLoading);
        Assert.True(viewModel.CanEditStartupAnimation);
        Assert.True(viewModel.CanEditFunctionKeyPrimary);

        completedCalls = dispatcher.CompletedCalls;
        client.Publish(status with
        {
            Revision = status.Revision + 3,
            DeviceVerified = false,
            WritesBlocked = true,
            Message = "No supported laptop connected.",
            Capabilities = DeviceCapabilities.Unavailable(),
            ConfirmedState = null,
            StartupAnimationEnabled = null,
            FunctionKeyPrimary = null,
            GamingModeEnabled = null,
        });
        await WaitUntilAsync(() => dispatcher.CompletedCalls > completedCalls
            && !viewModel.SupportsFunctionKeyPrimary
            && viewModel.FunctionKeyPrimary is null);

        Assert.False(viewModel.SupportsStartupAnimation);
        Assert.False(viewModel.SupportsGamingMode);
        Assert.Null(viewModel.StartupAnimationEnabled);
        Assert.Null(viewModel.GamingModeEnabled);
        Assert.False(viewModel.IsStartupAnimationFieldLoading);
        Assert.False(viewModel.IsFunctionKeyFieldLoading);
        Assert.False(viewModel.IsGamingModeFieldLoading);
    }

    [Fact]
    public async Task OneShotFirmwareActionRestoresPreviousValueWhenRejected()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Failed,
                "Firmware rejected the request."),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: new DeviceCapabilities(
                new HashSet<PerformancePreset> { PerformancePreset.Balanced },
                new HashSet<FanMode> { FanMode.Automatic },
                new HashSet<LightingEffect> { LightingEffect.Off },
                ChargeLimits(),
                SupportsBatteryProtectionOff: true,
                SupportsTemporaryFullCharge: true)
            {
                OneShotLaptopControls = new HashSet<OneShotLaptopControl>
                {
                    OneShotLaptopControl.FunctionKeyPrimary,
                },
            }) with
        {
            FunctionKeyPrimary = FunctionKeyPrimaryMode.FunctionKeys,
        };
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.FunctionKeyPrimary == FunctionKeyPrimaryMode.FunctionKeys);

        await Assert.IsType<AsyncRelayCommand>(viewModel.ApplyOneShotLaptopControlCommand)
            .ExecuteAsync(viewModel.MultimediaKeysPrimaryAction);

        Assert.Equal("Function keys", viewModel.FunctionKeyPrimaryStateLabel);
        Assert.Equal(
            FunctionKeyPrimaryMode.FunctionKeys,
            viewModel.SelectedFunctionKeyPrimaryOption?.Value);
        Assert.False(viewModel.IsFunctionKeyFieldLoading);
        Assert.True(viewModel.CanEditFunctionKeyPrimary);
    }

    [Fact]
    public async Task FanModeSelector_IsDisabledWhenAutomaticIsTheOnlyOption()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        DeviceCapabilities automaticOnly = DeviceCapabilities.SafeTargetDefaults() with
        {
            FanModes = new HashSet<FanMode> { FanMode.Automatic },
        };
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: automaticOnly);
        client.Publish(status);
        await WaitUntilAsync(() =>
            viewModel.CanEditFanControl
            && viewModel.AvailableActiveFanModeOptions.Count == 1);

        Assert.Equal(
            FanMode.Automatic,
            Assert.Single(viewModel.AvailableActiveFanModeOptions).Value);
        Assert.False(viewModel.CanChangeFanMode);

        int changeNotifications = 0;
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName == nameof(MainViewModel.CanChangeFanMode))
            {
                Interlocked.Increment(ref changeNotifications);
            }
        };
        client.Publish(status with
        {
            Revision = status.Revision + 1,
            Capabilities = automaticOnly with
            {
                FanModes = new HashSet<FanMode>
                {
                    FanMode.Automatic,
                    FanMode.Fixed,
                },
            },
        });
        await WaitUntilAsync(() => viewModel.CanChangeFanMode);

        Assert.True(Volatile.Read(ref changeNotifications) > 0);
    }

    [Fact]
    public async Task FanModeSelector_RemainsEnabledForAnUnadmittedSelection()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                FanModes = new HashSet<FanMode> { FanMode.Automatic },
            });
        client.Publish(baseline with
        {
            ConfirmedState = baseline.ConfirmedState! with
            {
                Fans = FanMode.Fixed,
            },
            DesiredState = baseline.DesiredState with
            {
                Fans = new ResolvedSetting<FanMode>(
                    FanMode.Fixed,
                    SettingValueSource.PowerProfile),
            },
        });
        await WaitUntilAsync(() =>
            viewModel.CanEditFanControl
            && viewModel.SelectedFanMode == FanMode.Fixed
            && viewModel.AvailableActiveFanModeOptions.Count == 1);

        Assert.Null(viewModel.SelectedFanModeOption);
        Assert.True(viewModel.CanChangeFanMode);

        bool? publishedCanChangeFanMode = viewModel.CanChangeFanMode;
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName == nameof(MainViewModel.CanChangeFanMode))
            {
                publishedCanChangeFanMode = viewModel.CanChangeFanMode;
            }
        };
        client.NextResult = new ControlOperationResult(
            ControlOperationStatus.Failed,
            "Fan mode was not applied.");

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetFanControlCommand)
            .ExecuteAsync(FanControlSettings.Default);

        Assert.Equal(FanMode.Fixed, viewModel.SelectedFanMode);
        Assert.Null(viewModel.SelectedFanModeOption);
        Assert.True(viewModel.CanChangeFanMode);
        Assert.True(publishedCanChangeFanMode);
    }

    [Theory]
    [InlineData(PowerSource.Battery)]
    [InlineData(PowerSource.UsbC)]
    public async Task FanModeSelector_ShowsPortablePowerChoices(PowerSource powerSource)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, baseline with
        {
            ActivePowerSource = powerSource,
        });

        Assert.True(viewModel.CanChangeFanMode);
        Assert.Equal(powerSource == PowerSource.Battery
                ? new[] { FanMode.Automatic, FanMode.Fixed }
                : new[] { FanMode.Automatic, FanMode.Fixed, FanMode.ManualCurve },
            viewModel.AvailableActiveFanModeOptions.Select(option => option.Value));
    }

    [Fact]
    public async Task PerformanceOptionsAndCommands_FollowActivePowerSource()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot pluggedIn = CreateStatus(verified: true, blocked: false) with { Message = "AC source applied" };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, pluggedIn);

        Assert.Equal(
            [
                PerformancePreset.Balanced,
                PerformancePreset.Silent,
                PerformancePreset.Performance,
                PerformancePreset.Turbo,
                PerformancePreset.MaximumPower,
                PerformancePreset.Gaming,
                PerformancePreset.Creator,
                PerformancePreset.Custom,
                PerformancePreset.BatteryBalanced,
                PerformancePreset.BatterySaver,
            ],
            viewModel.AvailableActivePerformanceOptions.Select(option => option.Value));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Silent));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Turbo));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.MaximumPower));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Gaming));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Creator));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.BatterySaver));
        Assert.Equal("AC profile", viewModel.ActivePowerSourceLabel);
        Assert.Equal("Save to AC profile", viewModel.SaveToActiveProfileLabel);

        // Wait for the complete dispatcher turn, not the first property changed
        // inside it; labels and command state are applied later in that turn.
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, pluggedIn with
        {
            Revision = pluggedIn.Revision + 1,
            ActivePowerSource = PowerSource.Battery,
            Message = "Battery source applied",
        });

        Assert.Equal(
            [PerformancePreset.BatteryBalanced, PerformancePreset.BatterySaver],
            viewModel.AvailableActivePerformanceOptions.Select(option => option.Value));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.BatterySaver));
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Silent));
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Performance));
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Turbo));
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.MaximumPower));
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Gaming));
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Creator));
        Assert.Equal(
            [FanMode.Automatic, FanMode.Fixed],
            viewModel.AvailableActiveFanModeOptions.Select(option => option.Value));
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Maximum));
        Assert.Equal("Save to battery profile", viewModel.SaveToActiveProfileLabel);

        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, pluggedIn with
        {
            Revision = pluggedIn.Revision + 2,
            ActivePowerSource = PowerSource.UsbC,
            Message = "USB-C source applied",
        });

        Assert.Equal(
            viewModel.AvailablePluggedInPerformanceOptions,
            viewModel.AvailableActivePerformanceOptions);
        Assert.Equal(viewModel.AvailableUsbCFanModes, viewModel.AvailableActiveFanModes);
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Balanced));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Silent));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Turbo));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.MaximumPower));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Gaming));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Creator));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Custom));
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Automatic));
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Maximum));
        Assert.Equal("Low-power profile", viewModel.ActivePowerSourceLabel);
        Assert.Equal("Save to low-power profile", viewModel.SaveToActiveProfileLabel);

        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, pluggedIn with
        {
            Revision = pluggedIn.Revision + 3,
            ActivePowerSource = PowerSource.ExternalUnknown,
            Message = "Unclassified external source applied",
        });

        Assert.Empty(viewModel.AvailableActivePerformanceOptions);
        Assert.Empty(viewModel.AvailableActiveFanModes);
        Assert.False(viewModel.CanControlHardware);
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Balanced));
        Assert.False(viewModel.SetFanModeCommand.CanExecute(FanMode.Automatic));
        Assert.False(viewModel.SetLightingCommand.CanExecute(
            ProfileDefaults.CreateSafeDefaults().UsbC.Lighting));
        Assert.False(viewModel.ClearManualOverridesCommand.CanExecute(null));
        Assert.Equal("External power (unclassified)", viewModel.ActivePowerSourceLabel);
        Assert.Equal("Save to profile", viewModel.SaveToActiveProfileLabel);

        viewModel.BatteryPerformanceOption = viewModel.AvailableBatteryPerformanceOptions
            .Single(option => option.Value == PerformancePreset.BatteryBalanced);
        Assert.Equal(PerformancePreset.BatteryBalanced, viewModel.BatteryPerformanceEditor);
        Assert.True(viewModel.SaveProfilesCommand.CanExecute(null));

        viewModel.BatteryPerformanceEditor = PerformancePreset.Silent;
        Assert.False(viewModel.SaveProfilesCommand.CanExecute(null));
    }

    [Fact]
    public async Task CustomPerformance_StartupPublishesDependentVisibility()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        int visibleCustomPerformanceNotifications = 0;
        int visibleGpuClockTuningNotifications = 0;
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName == nameof(MainViewModel.IsCustomPerformanceVisible)
                && viewModel.IsCustomPerformanceVisible)
            {
                Interlocked.Increment(ref visibleCustomPerformanceNotifications);
            }
            else if (args.PropertyName == nameof(MainViewModel.IsGpuClockTuningAvailable)
                     && viewModel.IsGpuClockTuningAvailable)
            {
                Interlocked.Increment(ref visibleGpuClockTuningNotifications);
            }
        };
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline with
        {
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = CustomPerformanceSettings.Default,
                GpuClockOffsets = new GpuClockOffsetCapabilities(
                    "NVIDIA GPU",
                    new GpuClockOffsetRange(-1000, 400, 0),
                    new GpuClockOffsetRange(-1000, 3000, 0)),
            },
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Custom,
                    SettingValueSource.PowerProfile),
                CustomPerformance = CustomPerformanceSettings.Default,
            },
        });
        await WaitUntilAsync(() => viewModel.IsGpuClockTuningAvailable);

        Assert.True(Volatile.Read(ref visibleCustomPerformanceNotifications) > 0);
        Assert.True(Volatile.Read(ref visibleGpuClockTuningNotifications) > 0);
    }

    [Theory]
    [InlineData(true, false)]
    [InlineData(false, false)]
    [InlineData(true, true)]
    [InlineData(false, true)]
    [InlineData(null, false)]
    [InlineData(null, true)]
    public async Task UsbCCustomPerformance_SelectSaveAndDiscardPreserveOwnProfile(
        bool? readbackMatchesSaved, bool watchBeforeAcknowledgement)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher,
            new MutableTimeProvider(DateTimeOffset.UnixEpoch));
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        var savedCustom = new CustomPerformanceSettings(CustomPerformanceLevel.Low, CustomPerformanceLevel.High);
        var tuning = new GpuClockTuningSettings(false, new GpuClockOffsetSettings(100, 200));
        ServiceStatusSnapshot status = baseline with
        {
            ActivePowerSource = PowerSource.UsbC,
            Profiles = baseline.Profiles with
            {
                UsbC = baseline.Profiles.UsbC with { CustomPerformance = savedCustom, GpuClockTuning = tuning },
            },
            Message = "USB-C Custom profile ready",
        };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Custom);
        Assert.Equal(savedCustom, client.PerformanceOverride?.CustomPerformance);
        Assert.Equal(tuning, client.PerformanceOverride?.GpuClockTuning);
        Assert.True(viewModel.IsCustomPerformanceVisible);
        Assert.Equal("Low-power adapter", PowerSourcePresentation.Label(viewModel.ActivePowerSource));
        Assert.True(viewModel.SaveThermalProfileDraftCommand.CanExecute(null));
        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveThermalProfileDraftCommand).ExecuteAsync(null);
        ProfileSet saved = Assert.IsType<ProfileSet>(client.LastProfiles);
        Assert.Equal(PerformancePreset.Custom, saved.UsbC.Performance);
        Assert.Equal(savedCustom, saved.UsbC.CustomPerformance);
        Assert.Equal(tuning, saved.UsbC.GpuClockTuning);
        Assert.Equal(baseline.Profiles.PluggedIn, saved.PluggedIn);
        var edited = new CustomPerformanceSettings(CustomPerformanceLevel.Medium, savedCustom.Gpu);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetCustomPerformanceCommand).ExecuteAsync(edited);
        Assert.True(viewModel.HasThermalProfileDraft);
        // Null: the laptop reports Custom at levels OpenBlade does not offer.
        CustomPerformanceSettings? restoredReadback = readbackMatchesSaved switch
        {
            true => savedCustom,
            false => edited,
            null => null,
        };
        // The mock stores profile edits but does not run service reconciliation.
        // Publish its independent post-restore observation through the watch
        // stream; discard does not synchronously query or guess the readback.
        ServiceStatusSnapshot restoredStatus = client.CurrentStatus! with
        {
            Revision = client.CurrentStatus!.Revision + 1,
            Message = "USB-C Custom restore observed",
            PerformanceOverride = null,
            ConfirmedState = status.ConfirmedState! with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = restoredReadback,
            },
            DesiredState = status.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Custom, SettingValueSource.PowerProfile),
                CustomPerformance = savedCustom,
                GpuClockTuning = tuning,
            },
        };
        client.BlockMutations = watchBeforeAcknowledgement;
        Task discard = Assert.IsType<AsyncRelayCommand>(viewModel.DiscardThermalProfileDraftCommand).ExecuteAsync(null);
        if (watchBeforeAcknowledgement)
        {
            await WaitUntilAsync(() => client.PerformanceOverride is null);
            await PublishStatusAndWaitAsync(client, dispatcher, viewModel, restoredStatus);
            Assert.Equal(edited.Cpu, viewModel.SelectedCustomCpuLevel);
            client.BlockMutations = false;
            client.CompleteMutation();
        }
        await discard;
        Assert.False(viewModel.HasThermalProfileDraft);
        Assert.Null(client.PerformanceOverride);
        if (!watchBeforeAcknowledgement)
        {
            Assert.Equal(edited.Cpu, viewModel.SelectedCustomCpuLevel);
            await PublishStatusAndWaitAsync(client, dispatcher, viewModel, restoredStatus);
        }
        Assert.Equal(restoredReadback?.Cpu, viewModel.ShownCustomCpuLevel);
        Assert.Equal(restoredReadback?.Gpu, viewModel.ShownCustomGpuLevel);
        Assert.Equal(savedCustom, viewModel.Profiles.UsbC.CustomPerformance);
    }

    // Another app can leave Custom at levels OpenBlade does not offer. The pickers
    // show none, and choosing the saved level again must reach the service.
    [Fact]
    public async Task UnofferedCustomLevelsAreShownAsUnknownUntilTheUserChoosesOne()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        CustomPerformanceSettings saved = CustomPerformanceSettings.Default;
        ServiceStatusSnapshot known = baseline with
        {
            Revision = 2,
            Message = "Custom at saved levels",
            Capabilities = baseline.Capabilities! with
            {
                PerformancePresets = new HashSet<PerformancePreset>
                    { PerformancePreset.Balanced, PerformancePreset.Custom },
                CustomPerformance = new CustomPerformanceCapabilities(new HashSet<CustomPerformanceCombination>
                    { new(saved.Cpu, saved.Gpu) }),
            },
            ActivePowerSource = PowerSource.PluggedIn,
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = saved,
            },
            DesiredState = baseline.DesiredState with
            {
                Performance = new(PerformancePreset.Custom, SettingValueSource.PowerProfile),
                CustomPerformance = saved,
            },
        };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, known);
        Assert.False(viewModel.AreCustomLevelsUnknown);
        Assert.Equal<CustomPerformanceLevel?>(saved.Cpu, viewModel.ShownCustomCpuLevel);

        var notified = new HashSet<string?>();
        viewModel.PropertyChanged += (_, args) => notified.Add(args.PropertyName);
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, known with
        {
            Revision = 3,
            Message = "Custom at other levels",
            ConfirmedState = known.ConfirmedState! with { CustomPerformance = null },
        });
        Assert.True(viewModel.AreCustomLevelsUnknown);
        Assert.Null(viewModel.ShownCustomCpuLevel);
        Assert.Null(viewModel.ShownCustomGpuLevel);
        Assert.Contains(nameof(MainViewModel.ShownCustomCpuLevel), notified);
        Assert.Contains(nameof(MainViewModel.ShownCustomGpuLevel), notified);
        Assert.Equal(saved, viewModel.CurrentCustomPerformanceSettings);

        // A refused change must not present the saved levels as active.
        client.NextResult = new ControlOperationResult(ControlOperationStatus.Blocked, "Not now.");
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetCustomPerformanceCommand).ExecuteAsync(saved);
        Assert.True(viewModel.AreCustomLevelsUnknown);
        Assert.Null(viewModel.ShownCustomCpuLevel);

        client.NextResult = new ControlOperationResult(ControlOperationStatus.Applied, "Applied");
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetCustomPerformanceCommand).ExecuteAsync(saved);
        Assert.Equal(saved, client.PerformanceOverride?.CustomPerformance);
        Assert.Equal<CustomPerformanceLevel?>(saved.Cpu, viewModel.ShownCustomCpuLevel);
        Assert.Equal<CustomPerformanceLevel?>(saved.Gpu, viewModel.ShownCustomGpuLevel);
    }

    [Fact]
    public async Task RejectedCustomDiscardPreservesPendingEditAcrossUnmatchedObservation()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher,
            new MutableTimeProvider(DateTimeOffset.UnixEpoch));
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false) with
        {
            ActivePowerSource = PowerSource.UsbC,
            Message = "USB-C Custom discard fixture ready",
        };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Custom);
        var edited = new CustomPerformanceSettings(CustomPerformanceLevel.Low, CustomPerformanceLevel.High);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetCustomPerformanceCommand).ExecuteAsync(edited);
        client.NextResult = new ControlOperationResult(ControlOperationStatus.Failed, "Override clear was rejected.");
        await Assert.IsType<AsyncRelayCommand>(viewModel.DiscardThermalProfileDraftCommand).ExecuteAsync(null);
        Assert.True(viewModel.HasThermalProfileDraft);
        Assert.Contains("performance:<clear>", client.MutationOperations);
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status with
        {
            Revision = status.Revision + 1,
            Message = "Unchanged Custom readback after rejected clear",
            ConfirmedState = status.ConfirmedState! with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = CustomPerformanceSettings.Default,
            },
        });
        Assert.Equal(edited.Cpu, viewModel.SelectedCustomCpuLevel);
        Assert.Equal(edited.Gpu, viewModel.SelectedCustomGpuLevel);
        Assert.True(viewModel.HasThermalProfileDraft);
    }

    [Theory]
    [InlineData(PowerSource.PluggedIn)]
    [InlineData(PowerSource.UsbC)]
    public async Task CustomPerformance_ExposesValidPairsAndSendsTypedOverride(PowerSource source)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false) with
        {
            ActivePowerSource = source,
            ConfirmedState = CreateStatus(true, false).ConfirmedState! with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = new CustomPerformanceSettings(
                    CustomPerformanceLevel.Medium,
                    CustomPerformanceLevel.High),
            },
            DesiredState = CreateStatus(true, false).DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Custom,
                    SettingValueSource.PowerProfile),
                CustomPerformance = new CustomPerformanceSettings(
                    CustomPerformanceLevel.Medium,
                    CustomPerformanceLevel.High),
            },
        };
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.IsCustomPerformanceVisible);

        Assert.DoesNotContain(
            CustomPerformanceLevel.High,
            viewModel.AvailableCustomCpuLevels);
        var requested = new CustomPerformanceSettings(
            CustomPerformanceLevel.Low,
            CustomPerformanceLevel.High);
        Assert.True(viewModel.SetCustomPerformanceCommand.CanExecute(requested));

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetCustomPerformanceCommand)
            .ExecuteAsync(requested);

        Assert.Equal(PerformancePreset.Custom, client.PerformanceOverride!.Value);
        Assert.Equal(requested, client.PerformanceOverride.CustomPerformance);
        Assert.Equal(OverrideLifetime.UntilPowerSourceChange, client.PerformanceOverride.Lifetime);
        Assert.Equal(requested.Cpu, viewModel.SelectedCustomCpuLevel);
        Assert.Equal(requested.Gpu, viewModel.SelectedCustomGpuLevel);
        Assert.True(viewModel.HasThermalProfileDraft);
    }

    [Theory]
    [InlineData(PowerSource.PluggedIn)]
    [InlineData(PowerSource.Battery)]
    public async Task GpuClockTuning_DormantLegacyOffsetsDoNotCreateIdleProfileDifference(
        PowerSource source)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        (ServiceStatusSnapshot baseline, GpuClockOffsetSettings legacyOffsets) =
            CreateLegacyGpuTuningStatus("Dormant legacy GPU tuning is idle");
        PowerProfile activeProfile = source == PowerSource.PluggedIn
            ? baseline.Profiles.PluggedIn
            : baseline.Profiles.Battery;
        ServiceStatusSnapshot status = baseline with
        {
            ActivePowerSource = source,
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    activeProfile.Performance,
                    SettingValueSource.PowerProfile),
            },
        };

        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status);

        Assert.False(viewModel.IsGpuClockTuningEnabled);
        Assert.Equal(legacyOffsets, viewModel.CurrentGpuClockOffsets);
        Assert.False(viewModel.HasThermalProfileDifference);
        Assert.False(viewModel.DiscardThermalProfileDraftCommand.CanExecute(null));
        Assert.False(viewModel.HasDashboardProfileRestoreOpportunity);
        Assert.Equal("Not set", viewModel.PluggedInProfilePresentation.GpuTuning.Text);
        Assert.Equal(
            source == PowerSource.PluggedIn ? "Off" : "Unavailable",
            viewModel.TrayDashboardGpuTuningLabel);
        Assert.Equal(0, client.MutationCalls);
    }

    [Fact]
    public async Task GpuClockTuning_ShortcutPreviewDoesNotActivateDormantLegacyOffsets()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        (ServiceStatusSnapshot baseline, GpuClockOffsetSettings legacyOffsets) =
            CreateLegacyGpuTuningStatus("Custom shortcut preview");

        ServiceStatusSnapshot status = baseline with
        {
            PerformanceShortcutPreview = new PerformanceShortcutPreview(
                Guid.NewGuid(),
                1,
                PerformancePreset.Custom),
        };

        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status);

        Assert.Equal(PerformancePreset.Custom, viewModel.SelectedPerformance);
        Assert.False(viewModel.IsGpuClockTuningEnabled);
        Assert.Equal("Off", viewModel.TrayDashboardGpuTuningLabel);
        Assert.Equal(legacyOffsets, viewModel.CurrentGpuClockOffsets);
        Assert.Equal(0, client.MutationCalls);
    }

    [Fact]
    public async Task GpuClockTuning_UsesDesiredCustomIntentForLegacyOffsets()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        (ServiceStatusSnapshot baseline, GpuClockOffsetSettings legacyOffsets) =
            CreateLegacyGpuTuningStatus("Legacy Custom GPU tuning is active");
        PowerProfile customProfile = baseline.Profiles.PluggedIn with
        {
            Performance = PerformancePreset.Custom,
        };

        ServiceStatusSnapshot status = baseline with
        {
            Profiles = baseline.Profiles with { PluggedIn = customProfile },
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Custom,
                    SettingValueSource.PowerProfile),
                CustomPerformance = customProfile.CustomPerformance,
            },
        };

        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status);

        Assert.True(viewModel.IsGpuClockTuningEnabled);
        Assert.Equal("On", viewModel.TrayDashboardGpuTuningLabel);
        Assert.Equal(legacyOffsets, viewModel.CurrentGpuClockOffsets);
        Assert.False(viewModel.HasThermalProfileDifference);
        Assert.Equal(0, client.MutationCalls);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task GpuClockTuning_ExplicitOverrideWinsOverDormantLegacyOffsets(bool enabled)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        (ServiceStatusSnapshot baseline, _) =
            CreateLegacyGpuTuningStatus("Explicit Balanced GPU tuning");
        var explicitOffsets = new GpuClockOffsetSettings(50, 75);
        var explicitTuning = new GpuClockTuningSettings(enabled, explicitOffsets);

        ServiceStatusSnapshot status = baseline with
        {
            PerformanceOverride = new PerformanceOverride(
                PerformancePreset.Balanced,
                OverrideLifetime.UntilPowerSourceChange)
            {
                GpuClockTuning = explicitTuning,
            },
            DesiredState = baseline.DesiredState with
            {
                GpuClockTuning = explicitTuning,
            },
        };

        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status);

        Assert.Equal(enabled, viewModel.IsGpuClockTuningEnabled);
        Assert.Equal(enabled ? "On" : "Off", viewModel.TrayDashboardGpuTuningLabel);
        Assert.Equal(explicitOffsets, viewModel.CurrentGpuClockOffsets);
        Assert.Equal(0, client.MutationCalls);
    }

    [Fact]
    public async Task PerformanceSelection_NormalizesLegacyGpuTuningAfterDraft()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        (ServiceStatusSnapshot status, GpuClockOffsetSettings legacyOffsets) =
            CreateLegacyGpuTuningStatus("Legacy GPU tuning profile ready");
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status);
        Assert.Equal(legacyOffsets, viewModel.CurrentGpuClockOffsets);

        await viewModel.SetGpuClockTuningEnabledAsync(
            enabled: false,
            CancellationToken.None);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Custom);

        PerformanceOverride requested = Assert.IsType<PerformanceOverride>(
            client.PerformanceOverride);
        Assert.True(requested.IsWellFormed());
        Assert.Null(requested.CustomPerformance?.GpuClockOffsets);
        Assert.Equal(
            new GpuClockTuningSettings(
                Enabled: false,
                legacyOffsets),
            requested.GpuClockTuning);
        // WriteRequestAsync validates the request before serializing it.
        using var encoded = new MemoryStream();
        await IpcMessageCodec.WriteRequestAsync(
            encoded,
            new SetPerformanceOverrideRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                requested),
            CancellationToken.None);
        Assert.NotEqual(0, encoded.Length);
    }

    [Fact]
    public async Task PerformanceSelection_PromotesDormantLegacyGpuTuningForCustom()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        (ServiceStatusSnapshot status, GpuClockOffsetSettings legacyOffsets) =
            CreateLegacyGpuTuningStatus("Dormant legacy GPU tuning profile ready");
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Custom);

        PerformanceOverride requested = Assert.IsType<PerformanceOverride>(
            client.PerformanceOverride);
        Assert.Null(requested.CustomPerformance?.GpuClockOffsets);
        Assert.Equal(
            new GpuClockTuningSettings(
                Enabled: true,
                legacyOffsets),
            requested.GpuClockTuning);
    }

    [Fact]
    public async Task ThermalProfileSave_NormalizesLegacyGpuTuningAfterDraft()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        (ServiceStatusSnapshot status, GpuClockOffsetSettings legacyOffsets) =
            CreateLegacyGpuTuningStatus("Legacy GPU tuning save profile ready");
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, status);

        await viewModel.SetGpuClockTuningEnabledAsync(
            enabled: false,
            CancellationToken.None);
        Assert.True(viewModel.SaveThermalProfileDraftCommand.CanExecute(null));
        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveThermalProfileDraftCommand)
            .ExecuteAsync(null);

        PowerProfile saved = Assert.IsType<ProfileSet>(client.LastProfiles).PluggedIn;
        Assert.Null(saved.CustomPerformance?.GpuClockOffsets);
        Assert.Equal(
            new GpuClockTuningSettings(
                Enabled: false,
                legacyOffsets),
            saved.GpuClockTuning);
        Assert.False(viewModel.HasThermalProfileDraft);
    }

    [Fact]
    public async Task PerformanceSelection_StaysRequestedAcrossInFlightStaleStatus()
    {
        var client = new FakeServiceClient { BlockMutations = true };
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        int dispatchesBeforeBaseline = dispatcher.CompletedCalls;
        client.Publish(baseline);
        await WaitUntilAsync(() => dispatcher.CompletedCalls > dispatchesBeforeBaseline);
        Assert.True(viewModel.CanControlHardware);

        Task apply = Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);
        await client.MutationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));

        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);

        int dispatchesBeforeIntermediateStatus = dispatcher.CompletedCalls;
        client.Publish(baseline with
        {
            Revision = baseline.Revision + 1,
            Message = "Intermediate status",
        });
        await WaitUntilAsync(() => dispatcher.CompletedCalls > dispatchesBeforeIntermediateStatus);

        Assert.Equal("Intermediate status", viewModel.ConnectionStatus);
        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);

        client.CompleteMutation();
        await apply;

        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);
        Assert.Equal(
            PerformancePreset.Performance,
            viewModel.SelectedPerformanceOption?.Value);
    }

    [Fact]
    public async Task PerformanceSelection_StaysRequestedAcrossPostCompletionStaleStatus()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        int dispatchesBeforeBaseline = dispatcher.CompletedCalls;
        client.Publish(baseline);
        await WaitUntilAsync(() => dispatcher.CompletedCalls > dispatchesBeforeBaseline);
        Assert.True(viewModel.CanControlHardware);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);

        Assert.False(viewModel.IsPerformanceOperationInProgress);
        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);

        int dispatchesBeforeLaggingStatus = dispatcher.CompletedCalls;
        client.Publish(baseline with
        {
            Revision = baseline.Revision + 1,
            Message = "Lagging status",
        });
        await WaitUntilAsync(() => dispatcher.CompletedCalls > dispatchesBeforeLaggingStatus);

        Assert.Equal("Lagging status", viewModel.ConnectionStatus);
        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);

        PerformanceOverride requested = Assert.IsType<PerformanceOverride>(
            client.PerformanceOverride);
        ServiceStatusSnapshot confirmed = baseline with
        {
            Revision = baseline.Revision + 2,
            Message = "Confirmed status",
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Performance,
            },
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Performance,
                    SettingValueSource.TemporaryOverride),
            },
            PerformanceOverride = requested,
        };
        int dispatchesBeforeConfirmedStatus = dispatcher.CompletedCalls;
        client.Publish(confirmed);
        await WaitUntilAsync(() => dispatcher.CompletedCalls > dispatchesBeforeConfirmedStatus);
        Assert.Equal("Confirmed status", viewModel.ConnectionStatus);

        int dispatchesBeforeExternalStatus = dispatcher.CompletedCalls;
        client.Publish(confirmed with
        {
            Revision = baseline.Revision + 3,
            Message = "Later external status",
            ConfirmedState = confirmed.ConfirmedState! with
            {
                Performance = PerformancePreset.Silent,
            },
            DesiredState = confirmed.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Silent,
                    SettingValueSource.PowerProfile),
            },
            PerformanceOverride = null,
        });
        await WaitUntilAsync(() => dispatcher.CompletedCalls > dispatchesBeforeExternalStatus);

        Assert.Equal("Later external status", viewModel.ConnectionStatus);
        Assert.Equal(PerformancePreset.Silent, viewModel.SelectedPerformance);
    }

    [Fact]
    public async Task CustomPerformanceSelection_ReleasesForEchoedOverrideWithRicherReadback()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        ServiceStatusSnapshot baseline = initial with
        {
            ConfirmedState = initial.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
            },
        };
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.CanControlHardware);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Custom);

        PerformanceOverride requested = Assert.IsType<PerformanceOverride>(
            client.PerformanceOverride);
        Assert.Null(requested.CustomPerformance!.GpuClockOffsets);

        client.Publish(baseline with
        {
            Revision = baseline.Revision + 1,
            Message = "Lagging custom status",
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "Lagging custom status");

        Assert.Equal(requested.CustomPerformance.Cpu, viewModel.SelectedCustomCpuLevel);
        Assert.Equal(requested.CustomPerformance.Gpu, viewModel.SelectedCustomGpuLevel);

        CustomPerformanceSettings richerReadback = requested.CustomPerformance with
        {
            GpuClockOffsets = GpuClockOffsetSettings.Default,
        };
        ServiceStatusSnapshot confirmed = baseline with
        {
            Revision = baseline.Revision + 2,
            Message = "Confirmed custom status",
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = richerReadback,
            },
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Custom,
                    SettingValueSource.TemporaryOverride),
                CustomPerformance = requested.CustomPerformance,
            },
            PerformanceOverride = requested,
        };
        client.Publish(confirmed);
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "Confirmed custom status");

        var later = new CustomPerformanceSettings(
            CustomPerformanceLevel.Medium,
            CustomPerformanceLevel.Low);
        client.Publish(confirmed with
        {
            Revision = baseline.Revision + 3,
            Message = "Later custom status",
            ConfirmedState = confirmed.ConfirmedState! with
            {
                CustomPerformance = later,
            },
            DesiredState = confirmed.DesiredState with
            {
                CustomPerformance = later,
            },
            PerformanceOverride = null,
        });
        await WaitUntilAsync(() =>
            viewModel.ConnectionStatus == "Later custom status"
            && viewModel.SelectedCustomCpuLevel == later.Cpu
            && viewModel.SelectedCustomGpuLevel == later.Gpu);

        Assert.Equal(later.Cpu, viewModel.SelectedCustomCpuLevel);
        Assert.Equal(later.Gpu, viewModel.SelectedCustomGpuLevel);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task PerformanceSelection_ReleasesAfterConfirmationGracePeriod(
        bool includeMismatchedConfirmation)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        var time = new MutableTimeProvider(
            new DateTimeOffset(2026, 8, 6, 12, 0, 0, TimeSpan.Zero));
        await using var viewModel = new MainViewModel(client, dispatcher, time);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        int dispatchesBeforeBaseline = dispatcher.CompletedCalls;
        client.Publish(baseline);
        await WaitUntilAsync(() => dispatcher.CompletedCalls > dispatchesBeforeBaseline);
        Assert.True(viewModel.CanControlHardware);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);

        ServiceStatusSnapshot lagging = baseline with
        {
            Revision = baseline.Revision + 1,
            Message = "Lagging status",
            ConfirmedState = includeMismatchedConfirmation
                ? baseline.ConfirmedState! with
                {
                    Performance = PerformancePreset.Silent,
                }
                : null,
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Silent,
                    SettingValueSource.PowerProfile),
            },
        };
        int dispatchesBeforeLaggingStatus = dispatcher.CompletedCalls;
        client.Publish(lagging);
        await WaitUntilAsync(() => dispatcher.CompletedCalls > dispatchesBeforeLaggingStatus);
        Assert.Equal("Lagging status", viewModel.ConnectionStatus);
        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);

        time.Advance(TimeSpan.FromSeconds(3));
        int dispatchesBeforeExpiredStatus = dispatcher.CompletedCalls;
        client.Publish(lagging with { Revision = baseline.Revision + 2 });
        await WaitUntilAsync(() => dispatcher.CompletedCalls > dispatchesBeforeExpiredStatus);

        Assert.Equal(PerformancePreset.Silent, viewModel.SelectedPerformance);
    }

    [Fact]
    public async Task PerformanceSelection_ReleasesWhenPowerSourceChanges()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.CanControlHardware);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);

        client.Publish(baseline with
        {
            Revision = baseline.Revision + 1,
            ActivePowerSource = PowerSource.Battery,
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.BatteryBalanced,
                    SettingValueSource.PowerProfile),
            },
        });
        await WaitUntilAsync(() => viewModel.ActivePowerSource == PowerSource.Battery);

        Assert.Equal(PerformancePreset.BatteryBalanced, viewModel.SelectedPerformance);
    }

    [Fact]
    public async Task FailedPerformanceSelection_RestoresPreviousPresentation()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Failed,
                "Performance was not applied."),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanControlHardware);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);

        Assert.Equal(PerformancePreset.Balanced, viewModel.SelectedPerformance);
    }

    [Fact]
    public async Task StoredPerformanceIntent_RemainsPresentedDuringManualFans()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Stored,
                "Performance intent will apply with Automatic fans."),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status with
        {
            ConfirmedState = status.ConfirmedState! with
            {
                Performance = null,
                Fans = FanMode.Maximum,
            },
            DesiredState = status.DesiredState with
            {
                Fans = new ResolvedSetting<FanMode>(
                    FanMode.Fixed,
                    SettingValueSource.TemporaryOverride),
            },
        });
        await WaitUntilAsync(() => viewModel.SelectedFanMode == FanMode.Fixed);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Silent);

        Assert.Equal(PerformancePreset.Silent, viewModel.SelectedPerformance);
        Assert.Equal(PerformancePreset.Silent, client.PerformanceOverride!.Value);
        Assert.True(viewModel.HasThermalProfileDraft);
    }

    [Fact]
    public async Task ManualFanSelector_RemainsAvailableAcrossAcPerformanceModes()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline with
        {
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Custom,
                Fans = FanMode.Automatic,
            },
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Custom,
                    SettingValueSource.TemporaryOverride),
            },
        });
        await WaitUntilAsync(() => viewModel.SelectedPerformance == PerformancePreset.Custom);

        Assert.True(viewModel.CanEditFanControl);
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Fixed));
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.ManualCurve));
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Maximum));

        client.Publish(baseline with
        {
            Revision = baseline.Revision + 1,
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                Fans = FanMode.Automatic,
            },
        });
        await WaitUntilAsync(() => viewModel.SelectedPerformance == PerformancePreset.Balanced);

        Assert.True(viewModel.CanEditFanControl);
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Fixed));
    }

    [Fact]
    public async Task CustomGpuBoost_IsShownAndSelectableWhenTheLaptopReportsIt()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        CustomPerformanceLevel[] all = Enum.GetValues<CustomPerformanceLevel>();
        var boost = new CustomPerformanceSettings(CustomPerformanceLevel.Boost, CustomPerformanceLevel.Boost);
        client.Publish(baseline with
        {
            Capabilities = baseline.Capabilities! with
            {
                CustomPerformance = new CustomPerformanceCapabilities(
                    (from cpu in all from gpu in all select new CustomPerformanceCombination(cpu, gpu)).ToHashSet()),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = boost,
            },
        });
        await WaitUntilAsync(() => viewModel.CurrentCustomPerformanceSettings == boost);

        Assert.Equal(all, viewModel.AvailableCustomGpuLevels);
        Assert.Equal(all, viewModel.AvailableCustomCpuLevels);
        Assert.True(viewModel.SetCustomPerformanceCommand.CanExecute(
            new CustomPerformanceSettings(CustomPerformanceLevel.Low, CustomPerformanceLevel.Boost)));
    }

    [Fact]
    public async Task ExperimentalCustomMaximumFans_UsesCapabilityAndPreservesLevels()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        var levels = new CustomPerformanceSettings(CustomPerformanceLevel.Boost, CustomPerformanceLevel.High)
        {
            MaximumFans = true,
        };
        client.Publish(baseline with
        {
            Capabilities = baseline.Capabilities! with
            {
                CustomPerformance = new CustomPerformanceCapabilities(new HashSet<CustomPerformanceCombination>
                {
                    new(CustomPerformanceLevel.Boost, CustomPerformanceLevel.High),
                    new(CustomPerformanceLevel.High, CustomPerformanceLevel.High),
                })
                {
                    SupportsMaximumFans = true,
                },
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = levels,
            },
        });
        await WaitUntilAsync(() => viewModel.SelectedCustomMaximumFans);
        Assert.True(viewModel.IsCustomMaximumFansVisible);
        Assert.Equal(levels, viewModel.CurrentCustomPerformanceSettings);
        Assert.False(viewModel.SetFanModeCommand.CanExecute(FanMode.Fixed));
        Assert.False(viewModel.SetFanControlCommand.CanExecute(new FanControlSettings(FanMode.Fixed, 3000, ManualFanCurve.Default)));
        Assert.Contains(CustomPerformanceLevel.Boost, viewModel.AvailableCustomCpuLevels);
        Assert.DoesNotContain(CustomPerformanceLevel.Boost, viewModel.AvailableCustomGpuLevels);
        Assert.Equal("Maximum fans is controlling the fans. Turn off Maximum fans to choose a fan mode.",
            viewModel.FanControlUnavailableMessage);
        var notifications = new ConcurrentPropertySet();
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName is { } name) { notifications.Add(name); }
        };
        Task disableMaximumFans = viewModel.SetCustomMaximumFansAsync(false, CancellationToken.None);
        Assert.Contains(nameof(viewModel.FanControlUnavailableMessage), notifications);
        Assert.Contains(nameof(viewModel.HasFanControlUnavailableMessage), notifications);
        await disableMaximumFans;
        Assert.Equal(levels with { MaximumFans = false }, client.PerformanceOverride!.CustomPerformance);
        Assert.True(viewModel.HasThermalProfileDraft);
        Assert.False(viewModel.SelectedCustomMaximumFans);
        Assert.Empty(viewModel.FanControlUnavailableMessage);
        Assert.False(viewModel.HasFanControlUnavailableMessage);
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Fixed));
        Assert.Contains(nameof(viewModel.FanControlUnavailableMessage), notifications);
        Assert.Contains(nameof(viewModel.HasFanControlUnavailableMessage), notifications);
        notifications.Clear();
        Task enableMaximumFans = viewModel.SetCustomMaximumFansAsync(true, CancellationToken.None);
        Assert.Contains(nameof(viewModel.FanControlUnavailableMessage), notifications);
        Assert.Contains(nameof(viewModel.HasFanControlUnavailableMessage), notifications);
        await enableMaximumFans;
        Assert.True(viewModel.HasFanControlUnavailableMessage);
        Assert.Contains("Turn off Maximum fans", viewModel.FanControlUnavailableMessage);
        Assert.False(viewModel.SetFanModeCommand.CanExecute(FanMode.Fixed));
        Assert.Contains(nameof(viewModel.FanControlUnavailableMessage), notifications);
        Assert.Contains(nameof(viewModel.HasFanControlUnavailableMessage), notifications);
    }

    [Fact]
    public async Task ExperimentalMaximumFans_RequiresAutomaticBeforeEnabling()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        CustomPerformanceSettings levels = CustomPerformanceSettings.Default;
        ServiceStatusSnapshot fixedStatus = baseline with
        {
            Capabilities = baseline.Capabilities! with
            {
                CustomPerformance = new CustomPerformanceCapabilities(new HashSet<CustomPerformanceCombination>
                {
                    new(levels.Cpu, levels.Gpu),
                })
                {
                    SupportsMaximumFans = true,
                },
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = levels,
                Fans = FanMode.Fixed,
            },
        };
        client.Publish(fixedStatus);
        await WaitUntilAsync(() => viewModel.SelectedFanMode == FanMode.Fixed && viewModel.IsCustomMaximumFansVisible);
        Assert.False(viewModel.CanEditCustomMaximumFans);
        await viewModel.SetCustomMaximumFansAsync(true, CancellationToken.None);
        Assert.Null(client.PerformanceOverride);
        client.Publish(fixedStatus with
        {
            Revision = fixedStatus.Revision + 1,
            ConfirmedState = fixedStatus.ConfirmedState! with { Fans = FanMode.Automatic },
        });
        await WaitUntilAsync(() => viewModel.SelectedFanMode == FanMode.Automatic);
        Assert.True(viewModel.CanEditCustomMaximumFans);
    }

    [Fact]
    public async Task ExactModelCapabilities_ExposeDiscoveriesAndEnforceHighCpuGpuLowOnly()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        var exactCombinations = new CustomPerformanceCapabilities(
            new HashSet<CustomPerformanceCombination>
            {
                new(CustomPerformanceLevel.Low, CustomPerformanceLevel.Low),
                new(CustomPerformanceLevel.Medium, CustomPerformanceLevel.High),
                new(CustomPerformanceLevel.High, CustomPerformanceLevel.Low),
            });
        var observedGpuPolicy = new GpuOverclockCapabilities(
            new DeviceNumericRange(-1000, 400, null),
            new DeviceNumericRange(-1000, 3000, null),
            DeviceFeatureAccess.ObservedOnly)
        {
            SupportsEnableDisable = true,
        };
        client.Publish(baseline with
        {
            Capabilities = baseline.Capabilities! with
            {
                CustomPerformance = exactCombinations,
                CpuPowerLimit = new(
                    new DeviceNumericRange(45, 95, 1),
                    DeviceFeatureAccess.ObservedOnly),
                CpuVoltageOptimizer = new(
                    new DeviceNumericRange(-30, -1, 1),
                    DeviceFeatureAccess.ObservedOnly)
                {
                    SupportsEnableDisable = true,
                },
                GpuOverclock = observedGpuPolicy,
                SpecialKeyBindingsAccess = DeviceFeatureAccess.ObservedOnly,
                LampArrayLightingAccess = DeviceFeatureAccess.ObservedOnly,
                ObservedLightingEffects = new HashSet<LightingEffect>
                {
                    LightingEffect.Spectrum,
                    LightingEffect.Static,
                    LightingEffect.Starlight,
                    LightingEffect.Ripple,
                    LightingEffect.Tidal,
                    LightingEffect.Wave,
                    LightingEffect.Wheel,
                },
                ObservedPowerSourceBehaviors =
                [
                    new PowerSourceBehaviorObservation(
                        PowerSource.Battery,
                        PerformancePreset.BatterySaver,
                        FanMode.Automatic,
                        FixedFanControlAvailable: false,
                        PerformanceModeAvailable: false,
                        CustomModeAvailable: false,
                        InadequatePowerWarningVisible: false),
                    new PowerSourceBehaviorObservation(
                        PowerSource.UsbC,
                        PerformancePreset.Balanced,
                        FanMode.Automatic,
                        FixedFanControlAvailable: false,
                        PerformanceModeAvailable: false,
                        CustomModeAvailable: false,
                        InadequatePowerWarningVisible: true),
                ],
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = new CustomPerformanceSettings(
                    CustomPerformanceLevel.High,
                    CustomPerformanceLevel.Low),
                GpuClockOffsets = new GpuClockOffsetCapabilities(
                    "NVIDIA GPU",
                    new GpuClockOffsetRange(-1000, 400, 0),
                    new GpuClockOffsetRange(-1000, 3000, 0)),
            },
        });
        await WaitUntilAsync(() =>
            viewModel.SelectedCustomCpuLevel == CustomPerformanceLevel.High);

        Assert.Equal([CustomPerformanceLevel.Low], viewModel.AvailableCustomGpuLevels);
        Assert.False(viewModel.SetCustomPerformanceCommand.CanExecute(
            new CustomPerformanceSettings(
                CustomPerformanceLevel.High,
                CustomPerformanceLevel.Medium)));
        Assert.Equal(
            DeviceFeatureAccess.ObservedOnly,
            viewModel.Capabilities.CpuPowerLimit?.Access);
        Assert.Equal(45, viewModel.Capabilities.CpuPowerLimit?.Watts.Minimum);
        Assert.Equal(95, viewModel.Capabilities.CpuPowerLimit?.Watts.Maximum);
        Assert.Equal(
            DeviceFeatureAccess.ObservedOnly,
            viewModel.Capabilities.CpuVoltageOptimizer?.Access);
        Assert.Equal(-30, viewModel.Capabilities.CpuVoltageOptimizer?.Value.Minimum);
        Assert.Equal(-1, viewModel.Capabilities.CpuVoltageOptimizer?.Value.Maximum);
        Assert.Equal(
            DeviceFeatureAccess.ObservedOnly,
            viewModel.Capabilities.GpuOverclock?.Access);
        Assert.Equal(-1000, viewModel.Capabilities.GpuOverclock?.CoreOffsetMegahertz.Minimum);
        Assert.Equal(400, viewModel.Capabilities.GpuOverclock?.CoreOffsetMegahertz.Maximum);
        Assert.False(viewModel.CanEditGpuClockTuning);
        Assert.False(viewModel.IsSpecialKeyBindingsEditable);
        client.Publish(baseline with
        {
            Revision = baseline.Revision + 1,
            ActivePowerSource = PowerSource.UsbC,
            Capabilities = baseline.Capabilities! with
            {
                ObservedPowerSourceBehaviors =
                [
                    new PowerSourceBehaviorObservation(
                        PowerSource.UsbC,
                        PerformancePreset.Balanced,
                        FanMode.Automatic,
                        FixedFanControlAvailable: false,
                        PerformanceModeAvailable: false,
                        CustomModeAvailable: false,
                        InadequatePowerWarningVisible: true),
                ],
            },
        });
        await WaitUntilAsync(() => viewModel.ActivePowerSource == PowerSource.UsbC);

        PowerSourceBehaviorObservation observation = Assert.Single(
            viewModel.Capabilities.ObservedPowerSourceBehaviors);
        Assert.Equal(PowerSource.UsbC, observation.Source);
        Assert.Equal(PerformancePreset.Balanced, observation.SelectedPerformance);
        Assert.True(observation.InadequatePowerWarningVisible);
    }

    [Fact]
    public async Task PartialSpecialKeyAdmission_EnablesOnlyM3ThroughM5()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline with
        {
            Capabilities = baseline.Capabilities! with
            {
                SpecialKeyBindingsAccess = DeviceFeatureAccess.ReadWrite,
                WritableSpecialKeySlots =
                    SpecialKeySlotSet.M3
                    | SpecialKeySlotSet.M4
                    | SpecialKeySlotSet.M5,
            },
        });
        await WaitUntilAsync(() => viewModel.IsSpecialKeyBindingsEditable);

        Assert.False(viewModel.IsSpecialKeyBindingSlotEditable(SpecialKeySlot.M1));
        Assert.False(viewModel.IsSpecialKeyBindingSlotEditable(SpecialKeySlot.M2));
        Assert.True(viewModel.IsSpecialKeyBindingSlotEditable(SpecialKeySlot.M3));
        Assert.True(viewModel.IsSpecialKeyBindingSlotEditable(SpecialKeySlot.M4));
        Assert.True(viewModel.IsSpecialKeyBindingSlotEditable(SpecialKeySlot.M5));

        client.Publish(baseline with
        {
            Revision = baseline.Revision + 1,
            Capabilities = baseline.Capabilities! with
            {
                SpecialKeyBindingsAccess = DeviceFeatureAccess.ReadWrite,
                WritableSpecialKeySlots = SpecialKeySlotSet.M4,
            },
        });
        await WaitUntilAsync(() =>
            !viewModel.IsSpecialKeyBindingSlotEditable(SpecialKeySlot.M3)
            && viewModel.IsSpecialKeyBindingSlotEditable(SpecialKeySlot.M4));

        Assert.False(viewModel.IsSpecialKeyBindingSlotEditable(SpecialKeySlot.M3));
        Assert.True(viewModel.IsSpecialKeyBindingSlotEditable(SpecialKeySlot.M4));
    }

    [Fact]
    public async Task GpuClockTuning_UsesDriverRangesInBalancedMode()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        var current = new GpuClockOffsetSettings(0, 0);
        var gpuCapabilities = new GpuClockOffsetCapabilities(
            "NVIDIA GeForce RTX 5090 Laptop GPU",
            new GpuClockOffsetRange(-1000, 1000, current.CoreMegahertz),
            new GpuClockOffsetRange(-1000, 3000, current.MemoryMegahertz));
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline with
        {
            Capabilities = baseline.Capabilities! with
            {
                GpuOverclock = new GpuOverclockCapabilities(
                    new DeviceNumericRange(-1000, 400, null),
                    new DeviceNumericRange(-1000, 3000, null),
                    DeviceFeatureAccess.ReadWrite),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                CustomPerformance = null,
                GpuClockOffsets = gpuCapabilities,
            },
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Balanced,
                    SettingValueSource.PowerProfile),
                CustomPerformance = null,
                GpuClockTuning = new GpuClockTuningSettings(
                    Enabled: true,
                    current),
            },
        });
        await WaitUntilAsync(() => viewModel.IsGpuClockTuningAvailable);

        Assert.Equal(-1000, viewModel.GpuCoreClockOffsetMinimum);
        Assert.Equal(1000, viewModel.GpuCoreClockOffsetMaximum);
        Assert.Equal(-1000, viewModel.GpuMemoryClockOffsetMinimum);
        Assert.Equal(3000, viewModel.GpuMemoryClockOffsetMaximum);
        Assert.True(viewModel.IsGpuClockTuningVisible);
        Assert.True(viewModel.IsGpuClockTuningEnabled);
        Assert.True(viewModel.CanEditGpuClockTuning);
        var requested = new GpuClockOffsetSettings(125, 500);

        await viewModel.SetGpuClockOffsetsAsync(requested, CancellationToken.None);

        Assert.Equal(PerformancePreset.Balanced, client.PerformanceOverride?.Value);
        Assert.Null(client.PerformanceOverride?.CustomPerformance);
        Assert.Equal(
            new GpuClockTuningSettings(Enabled: true, requested),
            client.PerformanceOverride?.GpuClockTuning);
    }

    [Fact]
    public async Task GpuClockTuning_CanBeEnabledFromUnmanagedBalancedProfile()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline with
        {
            Capabilities = baseline.Capabilities! with
            {
                GpuOverclock = new GpuOverclockCapabilities(
                    new DeviceNumericRange(-1000, 400, null),
                    new DeviceNumericRange(-1000, 3000, null),
                    DeviceFeatureAccess.ReadWrite),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                CustomPerformance = null,
                GpuClockOffsets = null,
            },
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Balanced,
                    SettingValueSource.PowerProfile),
                CustomPerformance = null,
                GpuClockTuning = null,
            },
        });
        await WaitUntilAsync(() => viewModel.CanToggleGpuClockTuning);

        Assert.True(viewModel.IsGpuClockTuningVisible);
        Assert.False(viewModel.IsGpuClockTuningEnabled);
        Assert.False(viewModel.CanEditGpuClockTuning);

        await viewModel.SetGpuClockTuningEnabledAsync(
            enabled: true,
            CancellationToken.None);

        Assert.Equal(PerformancePreset.Balanced, client.PerformanceOverride?.Value);
        Assert.Null(client.PerformanceOverride?.CustomPerformance);
        Assert.Equal(
            new GpuClockTuningSettings(
                Enabled: true,
                GpuClockOffsetSettings.Default),
            client.PerformanceOverride?.GpuClockTuning);
    }

    [Theory]
    [InlineData(PowerSource.PluggedIn)]
    [InlineData(PowerSource.UsbC)]
    public async Task GpuClockTuning_WhileHyperBoostActive_UsesIndependentOperation(PowerSource source)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        var current = GpuClockOffsetSettings.Default;
        var gpuCapabilities = new GpuClockOffsetCapabilities(
            "NVIDIA GeForce RTX 5090 Laptop GPU",
            new GpuClockOffsetRange(-1000, 1000, current.CoreMegahertz),
            new GpuClockOffsetRange(-1000, 3000, current.MemoryMegahertz));
        ServiceStatusSnapshot active = CreatePadlessHyperBoostStatus(baseline) with
        {
            ActivePowerSource = source,
            Capabilities = baseline.Capabilities! with
            {
                GpuOverclock = new GpuOverclockCapabilities(
                    new DeviceNumericRange(-1000, 400, null),
                    new DeviceNumericRange(-1000, 3000, null),
                    DeviceFeatureAccess.ReadWrite),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                HyperBoostActive = true,
                Performance = null,
                GpuClockOffsets = gpuCapabilities,
            },
            DesiredState = baseline.DesiredState with
            {
                GpuClockTuning = GpuClockTuningSettings.Disabled,
            },
        };
        client.Publish(active);
        await WaitUntilAsync(() => viewModel.HasAppliedServiceState
            && viewModel.HyperBoostActive
            && viewModel.IsGpuClockTuningAvailable);

        Assert.False(viewModel.CanEditPerformance);
        Assert.True(viewModel.CanToggleGpuClockTuning);
        await viewModel.SetGpuClockTuningEnabledAsync(true, CancellationToken.None);

        Assert.True(viewModel.HyperBoostActive);
        Assert.Equal(
            new GpuClockTuningSettings(true, current),
            client.GpuClockTuningRequest);
        Assert.True(viewModel.IsGpuClockTuningEnabled,
            viewModel.OperationStatusMessage);
        Assert.Null(client.PerformanceOverride);
        Assert.Equal(OverrideLifetime.UntilPowerSourceChange,
            client.GpuClockTuningLifetime);
        Assert.True(viewModel.CanEditGpuClockTuning);

        var offsets = new GpuClockOffsetSettings(125, 500);
        await viewModel.SetGpuClockOffsetsAsync(offsets, CancellationToken.None);
        Assert.True(viewModel.HyperBoostActive);
        Assert.Null(client.PerformanceOverride);
        Assert.Equal(new GpuClockTuningSettings(true, offsets),
            client.GpuClockTuningRequest);
        Assert.Equal(["gpuTuning:True", "gpuTuning:True"],
            client.MutationOperations);

        client.Publish(active with
        {
            Revision = active.Revision + 1,
            ControllerDetectionWarning = "Controller detection was incomplete.",
        });
        await WaitUntilAsync(() => viewModel.HasControllerDetectionWarning);
        Assert.False(viewModel.CanToggleGpuClockTuning);

        client.Publish(active with
        {
            Revision = active.Revision + 2,
            WritesBlocked = true,
            ObservationReason = DeviceObservationReason.RetainedPowerSource,
        });
        await WaitUntilAsync(() => viewModel.IsReadOnly
            && !viewModel.HasControllerDetectionWarning);
        Assert.False(viewModel.CanToggleGpuClockTuning);

        client.Publish(active with
        {
            Revision = active.Revision + 3,
            PotentialControllers = ["RazerAppEngine"],
        });
        await WaitUntilAsync(() => viewModel.HasControllerAdvisory);
        Assert.False(viewModel.CanToggleGpuClockTuning);
    }

    [Fact]
    public async Task GpuClockTuning_IsVisibleForWritablePolicyWithoutCustomPreset()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline with
        {
            Capabilities = baseline.Capabilities! with
            {
                PerformancePresets = new HashSet<PerformancePreset>
                {
                    PerformancePreset.Balanced,
                },
                GpuOverclock = new GpuOverclockCapabilities(
                    new DeviceNumericRange(-100, 400, 5),
                    new DeviceNumericRange(-200, 1000, 5),
                    DeviceFeatureAccess.ReadWrite),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                CustomPerformance = null,
            },
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Balanced,
                    SettingValueSource.PowerProfile),
                CustomPerformance = null,
            },
        });
        await WaitUntilAsync(() => viewModel.IsGpuClockTuningVisible);

        Assert.DoesNotContain(
            PerformancePreset.Custom,
            viewModel.AvailablePerformancePresets);
        Assert.True(viewModel.CanToggleGpuClockTuning);
    }

    [Fact]
    public async Task PerformanceOption_SameValueDoesNotNotifyTwoWayBindingAgain()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.AvailableActiveFanModes.Count > 0);
        var changed = new List<string?>();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName);

        viewModel.PluggedInPerformanceOption = viewModel.PluggedInPerformanceOption;
        viewModel.BatteryPerformanceOption = viewModel.BatteryPerformanceOption;
        viewModel.UsbCPerformanceOption = viewModel.UsbCPerformanceOption;

        Assert.DoesNotContain(nameof(viewModel.PluggedInPerformanceOption), changed);
        Assert.DoesNotContain(nameof(viewModel.BatteryPerformanceOption), changed);
        Assert.DoesNotContain(nameof(viewModel.UsbCPerformanceOption), changed);
    }

    [Fact]
    public async Task UnchangedChargeLimitCapabilities_PreserveItemsSourceAcrossStatusEvents()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                ChargeLimits = ChargeLimits(),
            });
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.IsConnected);
        IReadOnlyList<int> originalOptions = viewModel.ChargeLimitOptions;

        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            Message = "Charge limit is already confirmed.",
        });
        await WaitUntilAsync(() =>
            viewModel.ConnectionStatus == "Charge limit is already confirmed.");

        Assert.Same(originalOptions, viewModel.ChargeLimitOptions);
    }

    [Fact]
    public async Task UnchangedFanCapabilities_PreserveItemsSourceAcrossStatusEvents()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.AvailableActiveFanModeOptions.Count > 0);
        IReadOnlyList<FanMode> originalOptions = viewModel.AvailableFanModes;
        IReadOnlyList<FanModeOption> originalPresentedOptions =
            viewModel.AvailableActiveFanModeOptions;
        FanModeOption originalSelection = Assert.IsType<FanModeOption>(
            viewModel.SelectedFanModeOption);

        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            Message = "Fan mode is already confirmed.",
        });
        await WaitUntilAsync(() =>
            viewModel.ConnectionStatus == "Fan mode is already confirmed.");

        Assert.Same(originalOptions, viewModel.AvailableFanModes);
        Assert.Same(originalPresentedOptions, viewModel.AvailableActiveFanModeOptions);
        Assert.Same(originalSelection, viewModel.SelectedFanModeOption);
        Assert.Same(
            viewModel.SelectedFanModeOption,
            viewModel.AvailableActiveFanModeOptions.Single(option =>
                option.Value == viewModel.SelectedFanMode));
    }

    [Fact]
    public async Task UnchangedPerformanceCapabilities_PreserveItemsSourceAcrossStatusEvents()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.IsConnected);
        IReadOnlyList<PerformancePreset> originalOptions =
            viewModel.AvailablePerformancePresets;
        IReadOnlyList<PerformancePresetOption> originalPresentedOptions =
            viewModel.AvailableActivePerformanceOptions;
        IReadOnlyList<LaptopPerformanceOption> originalLaptopOptions =
            viewModel.AvailableLaptopPerformanceOptions;
        PerformancePresetOption originalSelection = Assert.IsType<PerformancePresetOption>(
            viewModel.SelectedPerformanceOption);

        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            Message = "Performance mode is already confirmed.",
        });
        await WaitUntilAsync(() =>
            viewModel.ConnectionStatus == "Performance mode is already confirmed.");

        Assert.Same(originalOptions, viewModel.AvailablePerformancePresets);
        Assert.Same(
            originalPresentedOptions,
            viewModel.AvailableActivePerformanceOptions);
        Assert.Same(originalLaptopOptions, viewModel.AvailableLaptopPerformanceOptions);
        Assert.Same(originalSelection, viewModel.SelectedPerformanceOption);
        Assert.Same(
            viewModel.SelectedPerformanceOption,
            viewModel.AvailableActivePerformanceOptions.Single(option =>
                option.Value == viewModel.SelectedPerformance));
    }

    [Fact]
    public async Task ConditionalPickerOptionGetters_ReturnStableCollections()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());

        IReadOnlyList<CustomPerformanceLevel> cpuOptions =
            viewModel.AvailableCustomCpuLevels;
        IReadOnlyList<CustomPerformanceLevel> gpuOptions =
            viewModel.AvailableCustomGpuLevels;
        IReadOnlyList<LightingDirectionOption> standardDirections =
            viewModel.LightingDirectionOptions;

        Assert.Same(cpuOptions, viewModel.AvailableCustomCpuLevels);
        Assert.Same(gpuOptions, viewModel.AvailableCustomGpuLevels);
        Assert.Same(standardDirections, viewModel.LightingDirectionOptions);

        viewModel.LightingEffectEditor = LightingEffect.Tidal;
        IReadOnlyList<LightingDirectionOption> tidalDirections =
            viewModel.LightingDirectionOptions;

        Assert.NotSame(standardDirections, tidalDirections);
        Assert.Same(tidalDirections, viewModel.LightingDirectionOptions);

        viewModel.LightingEffectEditor = LightingEffect.Wave;
        Assert.Same(standardDirections, viewModel.LightingDirectionOptions);
    }

    [Fact]
    public async Task InitialFanCapabilityPopulation_ReappliesConfirmedSelectionAfterItemsSource()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        var changed = new List<string>();
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName is not null)
            {
                changed.Add(args.PropertyName);
            }
        };
        await viewModel.StartAsync();

        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.AvailableActiveFanModes.Count > 0);

        int directItemsSourceChange = changed.IndexOf(nameof(MainViewModel.AvailableFanModes));
        int activeItemsSourceChange = changed.IndexOf(nameof(MainViewModel.AvailableActiveFanModes));
        int selectionReapply = changed.LastIndexOf(nameof(MainViewModel.SelectedFanMode));
        int pluggedInReapply = changed.LastIndexOf(nameof(MainViewModel.PluggedInFanModeEditor));
        int batteryReapply = changed.LastIndexOf(nameof(MainViewModel.BatteryFanModeEditor));
        int usbCReapply = changed.LastIndexOf(nameof(MainViewModel.UsbCFanModeEditor));
        Assert.True(directItemsSourceChange >= 0);
        Assert.True(activeItemsSourceChange > directItemsSourceChange);
        Assert.True(selectionReapply > activeItemsSourceChange);
        Assert.True(pluggedInReapply > directItemsSourceChange);
        Assert.True(batteryReapply > directItemsSourceChange);
        Assert.True(usbCReapply > directItemsSourceChange);
        Assert.Equal(FanMode.Automatic, viewModel.SelectedFanMode);
    }

    [Fact]
    public async Task PowerSourceChangeReappliesFanSelectionAfterActiveItemsSource()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        var changed = new List<string>();
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName is not null)
            {
                changed.Add(args.PropertyName);
            }
        };
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.AvailableActiveFanModes.Count > 0);
        changed.Clear();

        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            ActivePowerSource = PowerSource.UsbC,
        });
        await WaitUntilAsync(() => viewModel.ActivePowerSource == PowerSource.UsbC);
        await WaitUntilAsync(() => changed.Contains(nameof(MainViewModel.SelectedFanMode)));

        int itemsSourceChange = changed.IndexOf(nameof(MainViewModel.AvailableActiveFanModes));
        int selectionReapply = changed.IndexOf(nameof(MainViewModel.SelectedFanMode));
        Assert.True(itemsSourceChange >= 0);
        Assert.True(selectionReapply > itemsSourceChange);
        Assert.Equal(FanMode.Automatic, viewModel.SelectedFanMode);
    }

    [Fact]
    public async Task InitialPerformanceCapabilityPopulation_ReappliesProfileSelections()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        var changed = new List<string>();
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName is not null)
            {
                changed.Add(args.PropertyName);
            }
        };
        await viewModel.StartAsync();

        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.IsConnected);

        int itemsSourceChange = changed.IndexOf(nameof(MainViewModel.AvailablePerformancePresets));
        int pluggedInReapply = changed.LastIndexOf(
            nameof(MainViewModel.PluggedInPerformanceEditor));
        int batteryReapply = changed.LastIndexOf(
            nameof(MainViewModel.BatteryPerformanceEditor));
        int usbCReapply = changed.LastIndexOf(
            nameof(MainViewModel.UsbCPerformanceEditor));
        Assert.True(itemsSourceChange >= 0);
        Assert.True(pluggedInReapply > itemsSourceChange);
        Assert.True(batteryReapply > itemsSourceChange);
        Assert.True(usbCReapply > itemsSourceChange);
        Assert.Equal(PerformancePreset.Balanced, viewModel.PluggedInPerformanceEditor);
        Assert.Equal(PerformancePreset.BatterySaver, viewModel.BatteryPerformanceEditor);
        Assert.Equal(PerformancePreset.Balanced, viewModel.UsbCPerformanceEditor);
    }

    [Fact]
    public async Task EditedChargeLimitSurvivesPeriodicConfirmedStatusUntilApply()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.IsConnected);

        viewModel.ChargeLimitPercent = 75;
        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            Message = "Periodic observation",
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "Periodic observation");

        Assert.Equal(75, viewModel.ChargeLimitPercent);
    }

    [Fact]
    public async Task AppliedChargeLimitReleasesEditGuardToConfirmedReadback()
    {
        var client = new FakeServiceClient { BlockMutations = true };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.IsConnected);

        viewModel.ChargeLimitPercent = 75;
        Task apply = Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(viewModel.ChargeLimitPercent);
        await client.MutationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            Message = "Applied with readback",
            ConfirmedState = initial.ConfirmedState! with
            {
                Battery = new ConfirmedBatteryState(true, 70, false),
            },
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "Applied with readback");
        Assert.Equal(75, viewModel.ChargeLimitPercent);

        client.CompleteMutation();
        await apply;

        Assert.Equal(70, viewModel.ChargeLimitPercent);

        client.Publish(initial with
        {
            Revision = initial.Revision + 2,
            Message = "Later confirmed change",
            ConfirmedState = initial.ConfirmedState! with
            {
                Battery = new ConfirmedBatteryState(true, 65, false),
            },
        });
        await WaitUntilAsync(() =>
            viewModel.ConnectionStatus == "Later confirmed change"
            && viewModel.ChargeLimitPercent == 65);

        Assert.Equal(65, viewModel.ChargeLimitPercent);
    }

    [Theory]
    [InlineData(ControlOperationStatus.Failed)]
    [InlineData(ControlOperationStatus.Stored)]
    [InlineData(ControlOperationStatus.Blocked)]
    public async Task UnappliedChargeLimitResultRestoresAuthoritativeEditor(
        ControlOperationStatus resultStatus)
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(resultStatus, "Not applied"),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);

        ConfirmedDeviceState initialConfirmed = initial.ConfirmedState!;
        ConfirmedBatteryState initialBattery = initialConfirmed.Battery!;
        int authoritativeLimit = initialBattery.ChargeLimitPercent!.Value;
        viewModel.ChargeLimitPercent = 75;
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);

        Assert.Equal(authoritativeLimit, viewModel.ChargeLimitPercent);
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);

        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            ConfirmedState = initialConfirmed with
            {
                Battery = new ConfirmedBatteryState(
                    initialBattery.ProtectionEnabled,
                    70,
                    initialBattery.TemporaryFullCharge),
            },
        });
        await WaitUntilAsync(() => viewModel.ChargeLimitPercent == 70);
    }

    [Fact]
    public async Task ChargeLimitTransportFailureRestoresAuthoritativeEditor()
    {
        var client = new FakeServiceClient
        {
            MutationFailure = new IOException("pipe closed"),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);

        int authoritativeLimit = initial.ConfirmedState!.Battery!.ChargeLimitPercent!.Value;
        viewModel.ChargeLimitPercent = 75;
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);

        Assert.Equal(authoritativeLimit, viewModel.ChargeLimitPercent);
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
        Assert.Contains("pipe closed", viewModel.OperationStatusMessage, StringComparison.Ordinal);
    }

    [Fact]
    public async Task RevertUnappliedChargeLimitEditRestoresAndReleasesStatusGuard()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);
        ConfirmedDeviceState initialConfirmed = initial.ConfirmedState!;
        ConfirmedBatteryState initialBattery = initialConfirmed.Battery!;
        int authoritativeLimit = initialBattery.ChargeLimitPercent!.Value;

        viewModel.ChargeLimitPercent = 75;
        long editorRevision = viewModel.ChargeLimitEditorRevision;
        viewModel.RevertUnappliedChargeLimitEdit(75, editorRevision);

        Assert.Equal(authoritativeLimit, viewModel.ChargeLimitPercent);

        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            ConfirmedState = initialConfirmed with
            {
                Battery = new ConfirmedBatteryState(
                    initialBattery.ProtectionEnabled,
                    70,
                    initialBattery.TemporaryFullCharge),
            },
        });
        await WaitUntilAsync(() => viewModel.ChargeLimitPercent == 70);
    }

    [Fact]
    public async Task RejectedChargeLimitCommitDoesNotOverwriteNewerEdit()
    {
        var client = new FakeServiceClient { BlockMutations = true };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);

        viewModel.ChargeLimitPercent = 75;
        Task commit = Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);
        await client.MutationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        viewModel.ChargeLimitPercent = 70;
        client.NextResult = new ControlOperationResult(
            ControlOperationStatus.Failed,
            "Not applied");
        client.CompleteMutation();
        await commit;

        Assert.Equal(70, viewModel.ChargeLimitPercent);
    }

    [Fact]
    public async Task RejectedChargeLimitCommitDoesNotOverwriteAbaEdit()
    {
        var client = new FakeServiceClient { BlockMutations = true };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);

        viewModel.ChargeLimitPercent = 75;
        Task commit = Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);
        await client.MutationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        viewModel.ChargeLimitPercent = 70;
        viewModel.ChargeLimitPercent = 75;
        client.NextResult = new ControlOperationResult(
            ControlOperationStatus.Failed,
            "Not applied");
        client.CompleteMutation();
        await commit;

        Assert.Equal(75, viewModel.ChargeLimitPercent);
    }

    [Fact]
    public async Task ScheduledChargeLimitRevisionSurvivesPreExecutionAbaEdit()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Failed,
                "Not applied"),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);

        viewModel.ChargeLimitPercent = 75;
        long scheduledRevision = viewModel.ChargeLimitEditorRevision;
        viewModel.ChargeLimitPercent = 70;
        viewModel.ChargeLimitPercent = 75;

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(new ChargeLimitCommitRequest(75, scheduledRevision));

        Assert.Equal(75, viewModel.ChargeLimitPercent);
    }

    [Fact]
    public async Task AppliedOlderChargeLimitRemainsDraftWhileNewerEditRemainsInEditor()
    {
        var client = new FakeServiceClient { BlockMutations = true };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);

        viewModel.ChargeLimitPercent = 75;
        long appliedRevision = viewModel.ChargeLimitEditorRevision;
        Task commit = Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(new ChargeLimitCommitRequest(75, appliedRevision));
        await client.MutationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        viewModel.ChargeLimitPercent = 70;
        client.CompleteMutation();
        await commit;

        Assert.Equal(70, viewModel.ChargeLimitPercent);
        Assert.Equal(BatteryPolicy.Create(75), client.BatteryPolicy);
        Assert.True(viewModel.HasGlobalBatteryPolicyDraft);
        Assert.True(viewModel.BatteryPolicyPresentation.IsPending);
        Assert.Equal("75%", viewModel.BatteryPolicyPresentation.PendingText);
    }

    [Fact]
    public async Task AppliedBatteryProtectionToggle_MarksAndSavesOnlyActiveProfile()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.CanChangeBatteryProtection);

        await Assert.IsType<AsyncRelayCommand>(viewModel.ToggleBatteryProtectionCommand)
            .ExecuteAsync(null);

        Assert.False(client.BatteryProtectionEnabled);
        Assert.True(viewModel.HasBatteryProtectionProfileDraft);
        Assert.True(viewModel.HasDashboardProfileDraft);
        Assert.True(viewModel.HasUnsavedProfileChanges);
        Assert.True(viewModel.PluggedInProfilePresentation.BatteryProtection.IsPending);
        Assert.False(viewModel.UsbCProfilePresentation.BatteryProtection.IsPending);
        Assert.False(viewModel.BatteryProfilePresentation.BatteryProtection.IsPending);
        Assert.Equal(
            "AC Battery protection: On. Pending: Off",
            viewModel.PluggedInProfilePresentation.BatteryProtection.AccessibilityDescription);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveProfilesCommand)
            .ExecuteAsync(null);

        ProfileSet saved = Assert.IsType<ProfileSet>(client.LastProfiles);
        Assert.False(saved.PluggedIn.BatteryProtectionEnabled);
        Assert.True(saved.UsbC.BatteryProtectionEnabled);
        Assert.True(saved.Battery.BatteryProtectionEnabled);
        Assert.False(viewModel.HasBatteryProtectionProfileDraft);
        Assert.False(viewModel.HasUnsavedProfileChanges);
    }

    [Fact]
    public async Task AppliedChargeLimit_CreatesGlobalDraftThatSurvivesSourceChange()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);

        Assert.Equal(BatteryPolicy.Create(75), client.BatteryPolicy);
        Assert.True(viewModel.HasGlobalBatteryPolicyDraft);
        Assert.True(viewModel.BatteryPolicyPresentation.IsPending);
        Assert.Equal("75%", viewModel.BatteryPolicyPresentation.PendingText);

        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            ActivePowerSource = PowerSource.Battery,
            DesiredState = initial.DesiredState with
            {
                Battery = new DesiredBatteryState(
                    BatteryPolicy.Create(75),
                    initial.DesiredState.Battery.ProtectionEnabled,
                    initial.DesiredState.Battery.TemporaryFullCharge),
            },
            BatteryPolicyOverride = BatteryPolicy.Create(75),
        });
        await WaitUntilAsync(() => viewModel.ActivePowerSource == PowerSource.Battery);

        Assert.True(viewModel.HasGlobalBatteryPolicyDraft);
        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveProfilesCommand)
            .ExecuteAsync(null);
        ProfileSet saved = Assert.IsType<ProfileSet>(client.LastProfiles);
        Assert.Equal(BatteryPolicy.Create(75), saved.BatteryPolicy);
        Assert.Equal(initial.Profiles.PluggedIn, saved.PluggedIn);
        Assert.Equal(initial.Profiles.Battery, saved.Battery);
        Assert.Equal(initial.Profiles.UsbC, saved.UsbC);
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
    }

    [Fact]
    public async Task AppliedChargeLimit_CanBeDiscardedBeforeStatusRefresh()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);

        Assert.True(viewModel.HasGlobalBatteryPolicyDraft);
        Assert.True(viewModel.HasDashboardProfileRestoreOpportunity);
        Assert.True(viewModel.DiscardProfileDraftCommand.CanExecute(null));

        await Assert.IsType<AsyncRelayCommand>(viewModel.DiscardProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Equal(initial.Profiles.BatteryPolicy, client.BatteryPolicy);
        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
        Assert.False(viewModel.HasUnsavedProfileChanges);
        Assert.False(viewModel.BatteryPolicyPresentation.IsPending);
    }

    [Fact]
    public async Task StoredBatteryResults_DoNotCreateSaveableDrafts()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Stored,
                "Intent was stored without confirmed application."),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanAdjustChargeLimit);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetChargeLimitCommand)
            .ExecuteAsync(75);
        await Assert.IsType<AsyncRelayCommand>(viewModel.ToggleBatteryProtectionCommand)
            .ExecuteAsync(null);

        Assert.False(viewModel.HasGlobalBatteryPolicyDraft);
        Assert.False(viewModel.HasBatteryProtectionProfileDraft);
        Assert.False(viewModel.HasUnsavedProfileChanges);
    }

    [Fact]
    public async Task AppliedLightingReleasesEditGuardToConfirmedReadback()
    {
        var client = new FakeServiceClient { BlockMutations = true };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                ChargeLimits = ChargeLimits(),
            });
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.IsConnected);

        viewModel.LightingEffectEditor = LightingEffect.Static;
        viewModel.LightingBrightnessEditor = 65;
        viewModel.LightingRedEditor = 12;
        LightingSettings draft = viewModel.LightingDraft;
        Task apply = Assert.IsType<AsyncRelayCommand>(viewModel.SetLightingCommand)
            .ExecuteAsync(draft);
        await client.MutationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        LightingSettings confirmed = LightingSettingsFactory.SpectrumCycling(40);
        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            Message = "Lighting applied with readback",
            ConfirmedState = initial.ConfirmedState! with { Lighting = confirmed },
            DesiredState = initial.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(
                    draft, SettingValueSource.TemporaryOverride),
            },
            LightingOverride = new ManualOverride<LightingSettings>(
                draft, OverrideLifetime.UntilPowerSourceChange),
        });
        await WaitUntilAsync(() =>
            viewModel.ConnectionStatus == "Lighting applied with readback");
        Assert.Equal(draft, viewModel.LightingDraft);

        client.CompleteMutation();
        await apply;

        Assert.Equal(confirmed, viewModel.LightingDraft);
    }

    [Fact]
    public async Task UnknownEffectStatusDuringLightingWriteDoesNotReplaceRequestedEffect()
    {
        var client = new FakeServiceClient { BlockMutations = true };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                ChargeLimits = ChargeLimits(),
            }) with
        {
            ConfirmedState = CreateStatus(
                verified: true,
                blocked: false).ConfirmedState! with
            { Lighting = null },
            LightingRendererOwnership = LightingRendererOwnershipState.None,
        };
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.IsKeyboardEffectUnconfirmed);

        viewModel.LightingEffectEditor = LightingEffect.Static;
        viewModel.LightingBrightnessEditor = 63;
        viewModel.LightingPrimaryColorEditor = new RgbColor(0x47, 0xE1, 0x0C);
        LightingSettings requested = viewModel.LightingDraft;
        Task apply = Assert.IsType<AsyncRelayCommand>(viewModel.SetLightingCommand)
            .ExecuteAsync(requested);
        await client.MutationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));

        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            Message = "Periodic lighting observation",
            LightingOverride = null,
        });
        await WaitUntilAsync(() =>
            viewModel.ConnectionStatus == "Periodic lighting observation");

        Assert.True(viewModel.IsLightingOperationInProgress);
        Assert.False(viewModel.IsKeyboardEffectUnconfirmed);
        Assert.Equal(LightingEffect.Static, viewModel.SelectedLightingEffectOption?.Effect);
        Assert.Equal(requested, viewModel.LightingDraft);

        client.CompleteMutation();
        await apply;

        Assert.False(viewModel.IsKeyboardEffectUnconfirmed);
        Assert.Equal(LightingEffect.Static, viewModel.SelectedLightingEffectOption?.Effect);
        Assert.Equal(requested, viewModel.LightingDraft);
    }

    [Fact]
    public async Task ExplicitLightingOverrideKeepsNativeEffectConfirmedInUi()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        LightingSettings requested = LightingSettingsFactory.Static(
            new RgbColor(0x47, 0xE1, 0x0C),
            63);
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                ChargeLimits = ChargeLimits(),
            });
        client.Publish(status with
        {
            ConfirmedState = status.ConfirmedState! with { Lighting = null },
            DesiredState = status.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(
                    requested,
                    SettingValueSource.TemporaryOverride),
            },
            LightingOverride = new ManualOverride<LightingSettings>(
                requested,
                OverrideLifetime.UntilPowerSourceChange),
            LightingRendererOwnership = LightingRendererOwnershipState.None,
        });
        await WaitUntilAsync(() =>
            viewModel.SelectedLightingEffectOption?.Effect == LightingEffect.Static);

        Assert.False(viewModel.IsKeyboardEffectUnconfirmed);
        Assert.Equal(LightingEffect.Static, viewModel.SelectedLightingEffectOption?.Effect);
        Assert.Equal(requested, viewModel.LightingDraft);
    }

    [Fact]
    public async Task ExternalKeyboardEffectIsNotMisreportedAndLogoUsesFirmwareReadback()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                LogoLightingModes = new HashSet<LogoLightingMode>(
                    Enum.GetValues<LogoLightingMode>()),
                ChargeLimits = ChargeLimits(),
            });
        LightingSettings savedOff = LightingSettingsFactory.Off();
        client.Publish(initial with
        {
            ConfirmedState = initial.ConfirmedState! with
            {
                Lighting = null,
                LogoLighting = LogoLightingMode.Breathing,
            },
            DesiredState = initial.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(
                    savedOff,
                    SettingValueSource.PowerProfile),
            },
            LightingRendererOwnership = LightingRendererOwnershipState.None,
        });
        await WaitUntilAsync(() =>
            viewModel.IsKeyboardEffectUnconfirmed
            && viewModel.LogoLightingModeEditor == LogoLightingMode.Breathing);

        Assert.True(viewModel.IsKeyboardEffectUnconfirmed);
        Assert.Null(viewModel.SelectedLightingEffectOption);
        Assert.Contains("outside OpenBlade", viewModel.KeyboardEffectDescription);
        Assert.Equal(LogoLightingMode.Breathing, viewModel.LogoLightingModeEditor);
        Assert.DoesNotContain(
            viewModel.AvailableLogoLightingModeOptions,
            option => option.Mode is null);

        LightingSettings spectrum = LightingSettingsFactory.SpectrumCycling(40);
        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            ConfirmedState = initial.ConfirmedState! with
            {
                Lighting = null,
                LogoLighting = LogoLightingMode.Static,
            },
            DesiredState = initial.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(
                    spectrum,
                    SettingValueSource.TemporaryOverride),
            },
            LightingRendererOwnership = LightingRendererOwnershipState.Spectrum,
        });
        await WaitUntilAsync(() =>
            viewModel.SelectedLightingEffectOption?.Effect == LightingEffect.Spectrum
            && viewModel.LogoLightingModeEditor == LogoLightingMode.Static);

        Assert.False(viewModel.IsKeyboardEffectUnconfirmed);
        Assert.Equal(LogoLightingMode.Static, viewModel.LogoLightingModeEditor);
    }

    [Fact]
    public async Task LightingColorPickerAndAdvancedRgbFieldsStaySynchronized()
    {
        await using var viewModel = new MainViewModel(
            new FakeServiceClient(),
            new RecordingDispatcher());
        viewModel.LightingEffectEditor = LightingEffect.Static;

        viewModel.LightingPrimaryColorEditor = new RgbColor(12, 34, 56);

        Assert.Equal(12, viewModel.LightingRedEditor);
        Assert.Equal(34, viewModel.LightingGreenEditor);
        Assert.Equal(56, viewModel.LightingBlueEditor);
        Assert.Equal(new RgbColor(12, 34, 56), viewModel.LightingDraft.Color);

        viewModel.LightingGreenEditor = 200;

        Assert.Equal(new RgbColor(12, 200, 56), viewModel.LightingPrimaryColorEditor);

        viewModel.LightingEffectEditor = LightingEffect.Breathing;
        viewModel.LightingBreathingColorModeEditor = BreathingColorMode.Dual;
        viewModel.LightingSecondaryColorEditor = new RgbColor(78, 90, 123);

        Assert.Equal(78, viewModel.LightingSecondaryRedEditor);
        Assert.Equal(90, viewModel.LightingSecondaryGreenEditor);
        Assert.Equal(123, viewModel.LightingSecondaryBlueEditor);
        Assert.Equal(
            new RgbColor(78, 90, 123),
            Assert.IsType<BreathingLightingParameters>(viewModel.LightingDraft.Parameters)
                .SecondaryColor);
    }

    [Fact]
    public async Task AmbientAwarenessDraftStoresTheSelectedScreenRegion()
    {
        await using var viewModel = new MainViewModel(
            new FakeServiceClient(),
            new RecordingDispatcher());

        viewModel.LightingEffectEditor = LightingEffect.AmbientAwareness;
        viewModel.LightingAmbientAwarenessRegionEditor = AmbientAwarenessRegion.Bottom;

        Assert.True(viewModel.LightingShowsAmbientAwarenessRegion);
        Assert.Equal(
            AmbientAwarenessRegion.Bottom,
            Assert.IsType<AmbientAwarenessLightingParameters>(
                viewModel.LightingDraft.Parameters).Region);
        Assert.Equal("Bottom", viewModel.SelectedAmbientAwarenessRegionOption?.Label);
        Assert.True(LightingSettingsValidation.IsWellFormed(viewModel.LightingDraft));
    }

    [Fact]
    public async Task SelectingBreathingFromOffCreatesAVisibleDraft()
    {
        await using var viewModel = new MainViewModel(
            new FakeServiceClient(),
            new RecordingDispatcher());
        var changed = new List<string?>();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName);

        Assert.Equal(LightingEffect.Off, viewModel.LightingEffectEditor);
        Assert.Equal(0, viewModel.LightingBrightnessEditor);

        viewModel.LightingEffectEditor = LightingEffect.Breathing;

        Assert.Equal(50, viewModel.LightingBrightnessEditor);
        Assert.Contains(nameof(MainViewModel.LightingBrightnessEditor), changed);
        Assert.Equal(
            LightingSettingsFactory.DefaultVisibleColor,
            viewModel.LightingPrimaryColorEditor);
        Assert.True(LightingSettingsValidation.IsWellFormed(viewModel.LightingDraft));
    }

    [Fact]
    public async Task SelectingTidalFromOffSeedsRazerGreenAsPrimaryColor()
    {
        await using var viewModel = new MainViewModel(
            new FakeServiceClient(),
            new RecordingDispatcher());

        viewModel.LightingEffectEditor = LightingEffect.Tidal;

        Assert.Equal(
            LightingSettingsFactory.DefaultVisibleColor,
            viewModel.LightingPrimaryColorEditor);
        Assert.Equal(new RgbColor(0, 0, 255), viewModel.LightingSecondaryColorEditor);
        Assert.True(LightingSettingsValidation.IsWellFormed(viewModel.LightingDraft));
    }

    [Theory]
    [InlineData("en-US")]
    [InlineData("zh-CN")]
    [InlineData("ru-RU")]
    public async Task LightingEffects_KeepEnglishPresentationOrderAcrossCultures(
        string cultureName)
    {
        using var culture = new CultureScope(cultureName);
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        string timeline = KeyboardLightingSequenceCodec.Encode(
        [
            new KeyboardLightingSequenceFrame(
                50,
                new RgbColor[AmbientLightingFrame.SlotCount]),
        ]);
        LightingSettings sequence = LightingSettingsFactory.Sequence(
            KeyboardLightingLayoutIds.Rz09_0581,
            timeline,
            loop: true,
            brightness: 73);
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                KeyboardLightingLayoutId = KeyboardLightingLayoutIds.Rz09_0581,
                ChargeLimits = ChargeLimits(),
            });
        client.Publish(status with
        {
            Profiles = status.Profiles with
            {
                PluggedIn = status.Profiles.PluggedIn with { Lighting = sequence },
            },
            DesiredState = status.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(
                    sequence,
                    SettingValueSource.PowerProfile),
            },
        });
        await WaitUntilAsync(() =>
            viewModel.IsConnected
            && viewModel.LightingEffectEditor == LightingEffect.Sequence);

        Assert.Equal(
            [
                LightingEffect.Off,
                LightingEffect.AmbientAwareness,
                LightingEffect.AudioMeter,
                LightingEffect.Breathing,
                LightingEffect.Fire,
                LightingEffect.Sequence,
                LightingEffect.Reactive,
                LightingEffect.Ripple,
                LightingEffect.Spectrum,
                LightingEffect.Starlight,
                LightingEffect.Static,
                LightingEffect.Tidal,
                LightingEffect.Wave,
                LightingEffect.Wheel,
            ],
            viewModel.AvailableLightingEffectOptions.Select(option => option.Effect));
    }

    [Fact]
    public async Task ImportKeyboardLighting_InsertsSequenceAtItsEnglishLabelOrder()
    {
        using var culture = new CultureScope("en-US");
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                KeyboardLightingLayoutId = KeyboardLightingLayoutIds.Rz09_0581,
                ChargeLimits = ChargeLimits(),
            }));
        await WaitUntilAsync(() => viewModel.CanControlLighting);
        Assert.DoesNotContain(
            viewModel.AvailableLightingEffectOptions,
            option => option.Effect == LightingEffect.Sequence);
        string timeline = KeyboardLightingSequenceCodec.Encode(
        [
            new KeyboardLightingSequenceFrame(
                50,
                new RgbColor[AmbientLightingFrame.SlotCount]),
        ]);
        var preset = new KeyboardLightingPreset(
            "Imported animation",
            "User",
            null,
            1,
            LightingSettingsFactory.Sequence(
                KeyboardLightingLayoutIds.Rz09_0581,
                timeline,
                loop: true,
                brightness: 73));

        bool imported = viewModel.TryImportKeyboardLighting(preset);

        Assert.True(imported);
        Assert.Equal(LightingEffect.Off, viewModel.AvailableLightingEffectOptions[0].Effect);
        string[] remainingLabels = viewModel.AvailableLightingEffectOptions
            .Skip(1)
            .Select(option => option.Label)
            .ToArray();
        Assert.Equal(
            remainingLabels.OrderBy(label => label, StringComparer.OrdinalIgnoreCase),
            remainingLabels);
    }

    [Fact]
    public async Task ImportedSequenceUsesFriendlyProfilePresentation()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        string timeline = KeyboardLightingSequenceCodec.Encode(
        [
            new KeyboardLightingSequenceFrame(
                50,
                new RgbColor[AmbientLightingFrame.SlotCount]),
        ]);
        LightingSettings sequence = LightingSettingsFactory.Sequence(
            KeyboardLightingLayoutIds.Rz09_0581,
            timeline,
            loop: true,
            brightness: 73);
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>
                {
                    LightingEffect.Off,
                    LightingEffect.Sequence,
                },
                KeyboardLightingLayoutId = KeyboardLightingLayoutIds.Rz09_0581,
            });
        client.Publish(status with
        {
            Profiles = status.Profiles with
            {
                PluggedIn = status.Profiles.PluggedIn with { Lighting = sequence },
            },
            DesiredState = status.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(
                    sequence,
                    SettingValueSource.PowerProfile),
            },
        });
        await WaitUntilAsync(() => viewModel.Profiles.PluggedIn.Lighting == sequence);

        Assert.Equal(
            "Imported animation",
            viewModel.PluggedInProfilePresentation.LightingEffect.Text);
        Assert.Equal(
            "Automatic",
            viewModel.PluggedInProfilePresentation.LightingColor.Text);
        Assert.Equal(
            "Imported animation | 73%",
            viewModel.PluggedInProfileLightingSummary);
        Assert.Equal(
            "Imported animation",
            viewModel.SelectedProfilePresentation.LightingEffect.Text);
    }

    [Fact]
    public async Task ImportKeyboardLighting_LoadsAnAdmittedPresetAsAnActiveDraft()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        DeviceCapabilities capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            LightingEffects = new HashSet<LightingEffect>
            {
                LightingEffect.Off,
                LightingEffect.Static,
            },
        };
        client.Publish(CreateStatus(
            verified: true,
            blocked: false,
            capabilities: capabilities));
        await WaitUntilAsync(() => viewModel.CanControlLighting);
        var expected = LightingSettingsFactory.Static(new RgbColor(12, 34, 56), 73);
        var preset = new KeyboardLightingPreset(
            "Imported green",
            "User",
            null,
            1,
            expected);
        var changedProperties = new HashSet<string?>();
        viewModel.PropertyChanged += (_, args) =>
            changedProperties.Add(args.PropertyName);

        bool imported = viewModel.TryImportKeyboardLighting(preset);

        Assert.True(imported);
        Assert.True(viewModel.IsLightingApplyPending);
        Assert.Equal(expected, viewModel.LightingDraft with { LogoMode = null });
        Assert.True(viewModel.HasLightingProfileDifference);
        Assert.Equal(0, client.MutationCalls);
        Assert.Contains(nameof(MainViewModel.LightingDraft), changedProperties);
        Assert.Contains(nameof(MainViewModel.IsLightingApplyPending), changedProperties);
    }

    [Fact]
    public async Task ImportKeyboardLighting_RejectsNewPresetsWhileHardwareControlIsBlocked()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        DeviceCapabilities capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            LightingEffects = new HashSet<LightingEffect>
            {
                LightingEffect.Off,
                LightingEffect.Static,
            },
        };
        client.Publish(CreateStatus(
            verified: true,
            blocked: true,
            capabilities: capabilities));
        await WaitUntilAsync(() => viewModel.IsConnected);
        var preset = new KeyboardLightingPreset(
            "Imported green",
            "User",
            null,
            1,
            LightingSettingsFactory.Static(new RgbColor(12, 34, 56), 73));

        Assert.False(viewModel.CanControlLighting);
        Assert.False(viewModel.CanImportKeyboardLighting(preset));
        Assert.False(viewModel.TryImportKeyboardLighting(preset));
        Assert.False(viewModel.IsLightingApplyPending);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task ImportKeyboardLighting_FullEffectSubmitsAndRetainsIndependentDesiredFields(bool perKeySequence)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        DeviceCapabilities capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            SupportsIndependentLightingControls = true,
            SupportsKeyboardBrightness = true,
            SupportsVaporChamberLighting = true,
            SupportsTouchpadStatusIndicator = true,
            KeyboardLightingLayoutId = KeyboardLightingLayoutIds.Rz09_0529,
            LightingEffects = new HashSet<LightingEffect>
            {
                LightingEffect.Off, LightingEffect.Static, LightingEffect.Sequence,
            },
        };
        var fields = new IndependentLightingSettings(Brightness: 66,
            VaporChamberLightingEnabled: true, TouchpadStatusIndicatorEnabled: false);
        LightingSettings baseline = LightingSettingsFactory.Static(new(10, 20, 30), 66) with
        {
            IndependentControls = fields,
            ControlsKeyboardEffect = true,
        };
        ServiceStatusSnapshot status = CreateStatus(true, false, capabilities: capabilities);
        status = status with
        {
            Profiles = status.Profiles with
            {
                PluggedIn = status.Profiles.PluggedIn with { Lighting = baseline },
            },
            DesiredState = status.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(baseline, SettingValueSource.PowerProfile),
            },
            ConfirmedState = status.ConfirmedState! with { IndependentLighting = fields },
        };
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.CanControlLighting && viewModel.UsesIndependentLightingControls);
        viewModel.VaporChamberLightingEnabledEditor = false;
        var queuedFieldEdit = new LightingCommitRequest(viewModel.LightingDraft, null)
        {
            EditorGeneration = viewModel.LightingCommitGeneration,
        };
        Assert.True(viewModel.SetLightingCommand.CanExecute(viewModel.LightingDraft));
        LightingSettings imported;
        if (perKeySequence)
        {
            var editor = new KeyboardKeyColorEditor(viewModel.LightingDraft);
            editor.SetKeyColor(40, new(40, 50, 60));
            imported = editor.BuildLightingSettings();
        }
        else
        {
            // Ordinary file imports carry only keyboard intent. They must retain
            // the same pending fields as a preset built by the key editor.
            imported = LightingSettingsFactory.Static(new(40, 50, 60), 66);
        }
        Assert.True(viewModel.TryImportKeyboardLighting(new("Imported colors", "User", null, 1, imported)));

        Assert.False(viewModel.UsesIndependentLightingControls);
        Assert.False(viewModel.IsLightingCommitCurrent(queuedFieldEdit));
        Assert.True(viewModel.IsLightingApplyPending);
        LightingSettings draft = viewModel.LightingDraft;
        Assert.True(draft.ControlsKeyboardEffect);
        Assert.Equal(imported.Parameters, draft.Parameters);
        Assert.Equal(fields with { VaporChamberLightingEnabled = false }, draft.IndependentControls);
        Assert.True(viewModel.IsLightingCommitCurrent(new LightingCommitRequest(draft, null)));
        Assert.True(viewModel.SetLightingCommand.CanExecute(draft));

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetLightingCommand).ExecuteAsync(draft);

        Assert.Equal(draft, client.LightingOverride?.Value);
        Assert.Equal(0, client.IndependentLightingMutationCalls);
        Assert.False(viewModel.IsLightingApplyPending);
        if (perKeySequence)
        {
            var parameters = Assert.IsType<SequenceLightingParameters>(client.LightingOverride!.Value.Parameters);
            Assert.Equal(new RgbColor(40, 50, 60), Assert.Single(KeyboardLightingSequenceCodec.Decode(
                parameters.TimelineBase64, parameters.LayoutId).Frames).Slots[40]);
        }

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLightingProfileDraftCommand).ExecuteAsync(null);
        Assert.Equal(draft, client.LastProfiles?.PluggedIn.Lighting);
    }

    [Fact]
    public async Task ImportKeyColors_FromConfirmedBuiltInEffectPreservesSavedZoneIntent()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        DeviceCapabilities capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            SupportsIndependentLightingControls = true,
            SupportsTouchpadStatusIndicator = true,
            KeyboardLightingLayoutId = KeyboardLightingLayoutIds.Rz09_0529,
            LightingEffects = new HashSet<LightingEffect> { LightingEffect.Static, LightingEffect.Sequence },
        };
        var fields = new IndependentLightingSettings(TouchpadStatusIndicatorEnabled: false);
        var confirmed = LightingSettingsFactory.Static(new(10, 20, 30), 42);
        var saved = LightingSettingsFactory.Static(new(40, 50, 60), 65) with
        {
            IndependentControls = fields,
            ControlsKeyboardEffect = true,
        };
        ServiceStatusSnapshot status = CreateStatus(true, false, capabilities: capabilities);
        client.Publish(status with
        {
            Profiles = status.Profiles with
            {
                PluggedIn = status.Profiles.PluggedIn with { Lighting = saved },
            },
            DesiredState = status.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(saved, SettingValueSource.PowerProfile),
            },
            ConfirmedState = status.ConfirmedState! with
            {
                Lighting = confirmed,
                IndependentLighting = new(TouchpadStatusIndicatorEnabled: true),
            },
        });
        await WaitUntilAsync(() => viewModel.CanApplyRz090529KeyColors
            && viewModel.LightingDraft.Color == confirmed.Color);

        Assert.False(viewModel.UsesIndependentLightingControls);
        var editor = KeyboardKeyColorEditor.FromDraft(viewModel.LightingDraft);
        editor.SetKeyColor(40, new(7, 8, 9));
        Assert.True(viewModel.TryImportKeyboardLighting(
            new("Key colors", "User", null, 1, editor.BuildLightingSettings())));

        LightingSettings draft = viewModel.LightingDraft;
        Assert.Equal(fields, draft.IndependentControls);
        Assert.Equal(confirmed.Brightness, draft.Brightness);
        var sequence = Assert.IsType<SequenceLightingParameters>(draft.Parameters);
        Assert.Equal(confirmed.Color, Assert.Single(KeyboardLightingSequenceCodec.Decode(
            sequence.TimelineBase64, sequence.LayoutId).Frames).Slots[41]);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetLightingCommand).ExecuteAsync(draft);
        Assert.Equal(draft, client.LightingOverride?.Value);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLightingProfileDraftCommand).ExecuteAsync(null);
        Assert.Equal(draft, client.LastProfiles?.PluggedIn.Lighting);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task KeyColorEditor_RequiresTheSequenceCapability(bool offersSequence)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        var effects = new HashSet<LightingEffect> { LightingEffect.Static };
        if (offersSequence)
        {
            effects.Add(LightingEffect.Sequence);
        }
        DeviceCapabilities capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            KeyboardLightingLayoutId = KeyboardLightingLayoutIds.Rz09_0529,
            LightingEffects = effects,
        };
        client.Publish(CreateStatus(true, false, capabilities: capabilities));
        await WaitUntilAsync(() => viewModel.CanControlLighting
            && viewModel.Capabilities.KeyboardLightingLayoutId == KeyboardLightingLayoutIds.Rz09_0529);

        Assert.Equal(offersSequence, viewModel.SupportsRz090529KeyColorEditor);
        Assert.Equal(offersSequence, viewModel.CanApplyRz090529KeyColors);
    }

    [Fact]
    public async Task SelectFullLightingEffect_PreservesSavedAndPendingZoneFields()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        DeviceCapabilities capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            SupportsIndependentLightingControls = true,
            SupportsKeyboardBrightness = true,
            SupportsVaporChamberLighting = true,
            SupportsTouchpadStatusIndicator = true,
            LightingEffects = new HashSet<LightingEffect> { LightingEffect.Static },
        };
        var fields = new IndependentLightingSettings(Brightness: 66,
            VaporChamberLightingEnabled: true, TouchpadStatusIndicatorEnabled: false);
        var baseline = LightingSettingsFactory.Static(new(10, 20, 30), 42) with
        {
            IndependentControls = fields,
        };
        ServiceStatusSnapshot status = CreateStatus(true, false, capabilities: capabilities);
        client.Publish(status with
        {
            DesiredState = status.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(baseline, SettingValueSource.PowerProfile),
            },
            ConfirmedState = status.ConfirmedState! with { IndependentLighting = fields },
        });
        await WaitUntilAsync(() => viewModel.CanEditVaporChamberLighting && viewModel.UsesIndependentLightingControls);
        viewModel.VaporChamberLightingEnabledEditor = false;

        viewModel.LightingEffectEditor = LightingEffect.Static;

        LightingSettings draft = viewModel.LightingDraft;
        Assert.True(draft.ControlsKeyboardEffect);
        Assert.Equal(66, draft.Brightness);
        Assert.Equal(new IndependentLightingSettings(
            VaporChamberLightingEnabled: false, TouchpadStatusIndicatorEnabled: false),
            draft.IndependentControls);
        Assert.True(viewModel.SetLightingCommand.CanExecute(draft));
    }

    [Fact]
    public async Task FullEffectWithIndependentFields_DoesNotBypassEffectLayoutOrZoneAdmission()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(true, false, capabilities: DeviceCapabilities.SafeTargetDefaults() with
        {
            SupportsIndependentLightingControls = true,
            SupportsKeyboardBrightness = true,
            SupportsVaporChamberLighting = false,
            LightingEffects = new HashSet<LightingEffect> { LightingEffect.Static, LightingEffect.Sequence },
            KeyboardLightingLayoutId = KeyboardLightingLayoutIds.Rz09_0529,
        }));
        await WaitUntilAsync(() => viewModel.CanControlLighting);
        LightingSettings unsupportedEffect = LightingSettingsFactory.Fire(60) with
        {
            ControlsKeyboardEffect = true,
            IndependentControls = new(Brightness: 60),
        };
        Assert.False(viewModel.SetLightingCommand.CanExecute(unsupportedEffect));
        Assert.False(viewModel.CanImportKeyboardLighting(new("Unsupported effect", null, null, 1, unsupportedEffect)));
        LightingSettings unsupportedZone = LightingSettingsFactory.Static(new(1, 2, 3), 60) with
        {
            ControlsKeyboardEffect = true,
            IndependentControls = new(VaporChamberLightingEnabled: true),
        };
        Assert.False(viewModel.SetLightingCommand.CanExecute(unsupportedZone));
        Assert.False(viewModel.CanImportKeyboardLighting(new("Unsupported zone", null, null, 1, unsupportedZone)));
        string timeline = KeyboardLightingSequenceCodec.Encode([new(100, new RgbColor[AmbientLightingFrame.SlotCount])]);
        LightingSettings wrongLayout = LightingSettingsFactory.Sequence(
            KeyboardLightingLayoutIds.Rz09_0581, timeline, true, 60) with
        {
            ControlsKeyboardEffect = true,
            IndependentControls = new(Brightness: 60),
        };
        Assert.False(viewModel.SetLightingCommand.CanExecute(wrongLayout));
        Assert.False(viewModel.CanImportKeyboardLighting(new("Wrong layout", null, null, 1, wrongLayout)));
        Assert.Equal(0, client.MutationCalls);
    }

    [Fact]
    public async Task IndependentZoneEdit_WithSavedFullEffectAuthorityStillSubmitsOnlyTheFieldDelta()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(true, false, capabilities: DeviceCapabilities.SafeTargetDefaults() with
        {
            SupportsIndependentLightingControls = true,
            SupportsKeyboardBrightness = true,
            SupportsVaporChamberLighting = true,
            LightingEffects = new HashSet<LightingEffect> { LightingEffect.Static },
        });
        LightingSettings baseline = LightingSettingsFactory.Static(new(1, 2, 3), 66) with
        {
            ControlsKeyboardEffect = true,
        };
        client.Publish(status with
        {
            DesiredState = status.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(baseline, SettingValueSource.PowerProfile),
            },
            ConfirmedState = status.ConfirmedState! with
            {
                IndependentLighting = new(Brightness: 66, VaporChamberLightingEnabled: true),
            },
        });
        await WaitUntilAsync(() => viewModel.CanControlLighting && viewModel.CanEditVaporChamberLighting);
        viewModel.VaporChamberLightingEnabledEditor = false;
        LightingSettings draft = viewModel.LightingDraft;
        Assert.True(draft.ControlsKeyboardEffect);
        Assert.True(viewModel.UsesIndependentLightingControls);
        Assert.True(viewModel.SetLightingCommand.CanExecute(draft));
        Assert.False(viewModel.SetLightingCommand.CanExecute(draft with
        {
            IndependentControls = null,
            ControlsKeyboardEffect = false,
        }));
        Assert.False(viewModel.SetLightingCommand.CanExecute(draft with
        {
            Color = new(9, 8, 7),
            Parameters = new StaticLightingParameters(new(9, 8, 7)),
            ControlsKeyboardEffect = false,
        }));

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetLightingCommand).ExecuteAsync(draft);

        Assert.Equal(1, client.IndependentLightingMutationCalls);
        Assert.Equal(new IndependentLightingSettings(VaporChamberLightingEnabled: false),
            client.IndependentLightingOverride?.Value);
        Assert.Null(client.LightingOverride);
        Assert.False(viewModel.LightingDraft.ControlsKeyboardEffect);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLightingProfileDraftCommand).ExecuteAsync(null);

        Assert.Equal(draft with { ControlsKeyboardEffect = false },
            client.LastProfiles?.PluggedIn.Lighting);
    }

    [Fact]
    public async Task ImportKeyboardLighting_RejectsAnEffectUnavailableOnTheLaptop()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        DeviceCapabilities capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            LightingEffects = new HashSet<LightingEffect>
            {
                LightingEffect.Off,
                LightingEffect.Static,
            },
        };
        client.Publish(CreateStatus(
            verified: true,
            blocked: false,
            capabilities: capabilities));
        await WaitUntilAsync(() => viewModel.CanControlLighting);
        var preset = new KeyboardLightingPreset(
            "Unavailable fire",
            null,
            null,
            1,
            LightingSettingsFactory.Fire(80));

        bool imported = viewModel.TryImportKeyboardLighting(preset);

        Assert.False(imported);
        Assert.False(viewModel.IsLightingApplyPending);
        Assert.NotEqual(LightingEffect.Fire, viewModel.LightingDraft.Effect);
    }

    [Fact]
    public async Task ImportProfiles_StoresAndLoadsEveryImportedEditor()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.IsConnected);
        ProfileSet imported = ProfileDefaults.CreateSafeDefaults() with
        {
            BatteryPolicy = BatteryPolicy.Create(75),
        };

        bool accepted = await viewModel.ImportProfilesAsync(
            imported,
            CancellationToken.None);

        Assert.True(accepted);
        Assert.Equal(imported, client.LastProfiles);
        Assert.Equal(imported, viewModel.Profiles);
        Assert.False(viewModel.HasActiveProfileDraft);
    }

    [Fact]
    public async Task LaptopPageProfileAction_SavesPowerAndCoolingChanges()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                ChargeLimits = ChargeLimits(),
                OneShotLaptopControls = new HashSet<OneShotLaptopControl>(
                    Enum.GetValues<OneShotLaptopControl>()),
            });
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.IsConnected);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);

        Assert.True(viewModel.HasThermalProfileDraft);
        Assert.True(viewModel.HasLaptopPageProfileDraft);
        Assert.True(viewModel.SaveLaptopProfileDraftCommand.CanExecute(null));

        await Assert.IsType<AsyncRelayCommand>(viewModel.SaveLaptopProfileDraftCommand)
            .ExecuteAsync(null);

        Assert.Equal(PerformancePreset.Performance, viewModel.Profiles.PluggedIn.Performance);
        Assert.Equal(PerformancePreset.Performance, client.LastProfiles?.PluggedIn.Performance);
        Assert.Null(client.PerformanceOverride);
        Assert.False(viewModel.HasThermalProfileDraft);
        Assert.False(viewModel.HasLaptopPageProfileDraft);
    }

    [Fact]
    public async Task ExternalLightingPolicy_ReflectsStatusAndSendsMutation()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            AlwaysOverrideExternalLightingChanges = true,
        });
        await WaitUntilAsync(() => viewModel.AlwaysOverrideExternalLightingChanges);

        bool accepted = await viewModel.SetExternalLightingOverridePolicyAsync(
            false,
            CancellationToken.None);

        Assert.True(accepted);
        Assert.False(viewModel.AlwaysOverrideExternalLightingChanges);
        Assert.False(client.ExternalLightingOverridePolicy);
    }

    [Fact]
    public async Task ThermalPolicy_DefaultsToMaintainAndRemainsServiceAuthoritative()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ThermalConvergence = new ThermalConvergenceStatus(
                ThermalControlPolicy.MaintainDesiredState,
                ThermalPolicyUpgradeDisclosureState.NotRequired,
                ThermalConvergenceState.Matched,
                [],
                ThermalConvergenceReason.None,
                ExplicitReapplyRequired: false),
        });
        await WaitUntilAsync(() => viewModel.IsThermalControlPolicyAvailable);

        Assert.Equal(
            ThermalControlPolicy.MaintainDesiredState,
            viewModel.SelectedThermalControlPolicyOption.Policy);
        Assert.True(viewModel.CanChangeThermalControlPolicy);
        Assert.Equal(
            "If settings change outside OpenBlade",
            viewModel.ThermalControlPolicyHeading);
        Assert.Equal(
            "Fan speed and curve changes cannot be detected.",
            viewModel.ThermalControlPolicyCommonNote);
        Assert.False(viewModel.HasThermalConvergenceAttention);

        Assert.True(await viewModel.SetThermalControlPolicyAsync(
            ThermalControlPolicy.Strict,
            CancellationToken.None));
        Assert.Equal(ThermalControlPolicy.Strict, client.ThermalControlPolicyRequest);
        Assert.Equal(
            ThermalControlPolicy.MaintainDesiredState,
            viewModel.SelectedThermalControlPolicyOption.Policy);

        client.Publish(client.CurrentStatus! with
        {
            Revision = 2,
            ThermalConvergence = new ThermalConvergenceStatus(
                ThermalControlPolicy.Strict,
                ThermalPolicyUpgradeDisclosureState.NotRequired,
                ThermalConvergenceState.External,
                [ThermalComponent.Performance],
                ThermalConvergenceReason.StrictPolicy,
                ExplicitReapplyRequired: true),
        });
        await WaitUntilAsync(() =>
            viewModel.SelectedThermalControlPolicyOption.Policy
                == ThermalControlPolicy.Strict);

        Assert.Contains("not restored", viewModel.ThermalConvergenceDetail);
        Assert.True(viewModel.ThermalConvergenceExplicitReapplyRequired);
        Assert.True(viewModel.CanReapplyChangedSettings);
    }

    [Fact]
    public async Task ThermalUpgradeDisclosure_RemainsUntilExplicitAcknowledgementIsObserved()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ThermalConvergence = new ThermalConvergenceStatus(
                ThermalControlPolicy.MaintainDesiredState,
                ThermalPolicyUpgradeDisclosureState.UpgradeDisclosurePending,
                ThermalConvergenceState.Paused,
                [],
                ThermalConvergenceReason.UpgradeDisclosurePending,
                ExplicitReapplyRequired: false),
        });
        await WaitUntilAsync(() => viewModel.HasThermalPolicyUpgradeDisclosure);

        Assert.True(viewModel.ShouldForceWindowVisibleForThermalDisclosure);
        Assert.True(viewModel.CanAcknowledgeThermalPolicyUpgradeDisclosure);
        Assert.Contains(
            "paused",
            viewModel.ThermalPolicyUpgradeDisclosureMessage,
            StringComparison.OrdinalIgnoreCase);
        Assert.Contains(
            "Got it",
            viewModel.ThermalPolicyUpgradeDisclosureMessage,
            StringComparison.Ordinal);
        Assert.Contains(
            "HyperBoost is never turned on automatically",
            viewModel.ThermalPolicyUpgradeDisclosureMessage,
            StringComparison.Ordinal);
        Assert.Contains("paused", viewModel.AttentionDetails, StringComparison.OrdinalIgnoreCase);

        Assert.True(await viewModel.AcknowledgeThermalPolicyUpgradeDisclosureAsync(
            CancellationToken.None));
        Assert.Equal(1, client.ThermalDisclosureAcknowledgementCalls);
        Assert.True(viewModel.HasThermalPolicyUpgradeDisclosure);

        client.Publish(client.CurrentStatus! with
        {
            Revision = 2,
            ThermalConvergence = client.CurrentStatus!.ThermalConvergence! with
            {
                Disclosure = ThermalPolicyUpgradeDisclosureState.Acknowledged,
                State = ThermalConvergenceState.AwaitingObservation,
                Reason = ThermalConvergenceReason.AwaitingFreshObservation,
            },
        });
        await WaitUntilAsync(() => !viewModel.HasThermalPolicyUpgradeDisclosure);

        Assert.False(viewModel.ShouldForceWindowVisibleForThermalDisclosure);
    }

    [Theory]
    [InlineData(ThermalConvergenceState.Matched, "Up to date")]
    [InlineData(ThermalConvergenceState.AwaitingObservation, "Checking")]
    [InlineData(ThermalConvergenceState.Converging, "Restoring")]
    [InlineData(ThermalConvergenceState.Paused, "Paused")]
    [InlineData(ThermalConvergenceState.Suppressed, "Needs")]
    [InlineData(ThermalConvergenceState.External, "Changed")]
    [InlineData(ThermalConvergenceState.RestorePending, "Restore pending")]
    [InlineData(ThermalConvergenceState.ReconciliationUnavailable, "confirm")]
    public async Task ThermalConvergence_MapsEveryPublicState(
        ThermalConvergenceState state,
        string expectedLabel)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ThermalConvergence = new ThermalConvergenceStatus(
                ThermalControlPolicy.MaintainDesiredState,
                ThermalPolicyUpgradeDisclosureState.NotRequired,
                state,
                [ThermalComponent.Performance, ThermalComponent.Fans],
                ThermalConvergenceReason.PendingReconciliation,
                ExplicitReapplyRequired: false),
        });
        await WaitUntilAsync(() => viewModel.IsThermalControlPolicyAvailable);

        Assert.Contains(
            expectedLabel,
            viewModel.ThermalConvergenceStateLabel,
            StringComparison.OrdinalIgnoreCase);
        Assert.Equal("Performance and fans", viewModel.ThermalConvergenceAffectedComponents);
    }

    [Theory]
    [InlineData(ThermalConvergenceState.Matched, false)]
    [InlineData(ThermalConvergenceState.AwaitingObservation, true)]
    [InlineData(ThermalConvergenceState.Converging, true)]
    [InlineData(ThermalConvergenceState.Paused, true)]
    [InlineData(ThermalConvergenceState.Suppressed, true)]
    [InlineData(ThermalConvergenceState.External, true)]
    [InlineData(ThermalConvergenceState.RestorePending, true)]
    [InlineData(ThermalConvergenceState.ReconciliationUnavailable, true)]
    public async Task ThermalConvergence_ShowsStateRowOnlyWhenItHasSomethingToReport(
        ThermalConvergenceState state,
        bool expectedAttention)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ThermalConvergence = new ThermalConvergenceStatus(
                ThermalControlPolicy.MaintainDesiredState,
                ThermalPolicyUpgradeDisclosureState.NotRequired,
                state,
                [ThermalComponent.Performance],
                ThermalConvergenceReason.None,
                ExplicitReapplyRequired: false),
        });
        await WaitUntilAsync(() => viewModel.IsThermalControlPolicyAvailable);

        Assert.Equal(expectedAttention, viewModel.HasThermalConvergenceAttention);
    }

    [Fact]
    public async Task ThermalConvergence_AttentionIsClosedWithoutServiceState()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();

        Assert.False(viewModel.IsThermalControlPolicyAvailable);
        Assert.False(viewModel.HasThermalConvergenceAttention);
    }

    [Fact]
    public async Task ThermalConvergence_ConvergingWithoutPauseReasonDescribesActiveApply()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ThermalConvergence = new ThermalConvergenceStatus(
                ThermalControlPolicy.MaintainDesiredState,
                ThermalPolicyUpgradeDisclosureState.NotRequired,
                ThermalConvergenceState.Converging,
                [ThermalComponent.Performance],
                ThermalConvergenceReason.None,
                ExplicitReapplyRequired: false),
        });
        await WaitUntilAsync(() => viewModel.IsThermalControlPolicyAvailable);

        Assert.Contains(
            "restoring",
            viewModel.ThermalConvergenceDetail,
            StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain(
            "match the laptop",
            viewModel.ThermalConvergenceDetail,
            StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public async Task LightingRefreshRate_DistinguishesReadinessSupportAndOwnership()
    {
        using var culture = new CultureScope("en-US");
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        Assert.Equal("60 Hz lighting support couldn’t be checked.", viewModel.LightingRefreshRateAvailabilityText);

        await viewModel.StartAsync();
        client.Publish(CreateStatus(
            verified: false,
            blocked: true,
            capabilities: DeviceCapabilities.Unavailable()) with
        {
            ObservationReason = DeviceObservationReason.CheckingConnection,
        });
        await WaitUntilAsync(() => viewModel.LightingRefreshRateAvailabilityText == "Checking keyboard support…");
        Assert.False(viewModel.CanSetLightingRefreshRate);

        client.Publish(CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults()));
        await WaitUntilAsync(() => viewModel.CanControlLighting);
        Assert.Equal("60 Hz lighting is not available for this keyboard.", viewModel.LightingRefreshRateAvailabilityText);
        Assert.False(viewModel.CanSetLightingRefreshRate);

        DeviceCapabilities capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            LampArrayLightingAccess = DeviceFeatureAccess.ReadWrite,
            SupportedLightingRefreshRates = new HashSet<LightingRefreshRate>
            {
                LightingRefreshRate.ThirtyHz,
                LightingRefreshRate.SixtyHz,
            },
        };
        ServiceStatusSnapshot status = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: capabilities);
        // Ownership is assigned before capabilities within one UI dispatch.
        // Wait for that complete snapshot before asserting both fields together.
        await PushAsync(client, dispatcher, status with
        {
            KeyboardLightingControlMode = KeyboardLightingControlMode.WindowsDynamicLighting,
        });
        Assert.True(viewModel.UseWindowsDynamicLighting);
        Assert.True(viewModel.SupportsSixtyHzLighting);
        Assert.Equal("Windows Dynamic Lighting manages keyboard lighting.", viewModel.LightingRefreshRateAvailabilityText);
        Assert.False(viewModel.CanSetLightingRefreshRate);
        Assert.False(await viewModel.SetLightingRefreshRateAsync(
            LightingRefreshRate.SixtyHz, CancellationToken.None));

        client.Publish(status);
        await WaitUntilAsync(() => viewModel.CanSetLightingRefreshRate);
        Assert.Equal(
            "Render supported animated effects at 60 Hz. Uses more CPU and power.",
            viewModel.LightingRefreshRateAvailabilityText);
    }

    [Fact]
    public async Task LightingRefreshRate_RequiresAdvertisedCapability()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                SupportedLightingRefreshRates = new HashSet<LightingRefreshRate> { LightingRefreshRate.ThirtyHz },
            }));
        await WaitUntilAsync(() => viewModel.CanControlLighting);
        Assert.False(viewModel.CanSetLightingRefreshRate);
        Assert.False(await viewModel.SetLightingRefreshRateAsync(
            LightingRefreshRate.SixtyHz,
            CancellationToken.None));

        DeviceCapabilities capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            SupportedLightingRefreshRates = new HashSet<LightingRefreshRate>
            {
                LightingRefreshRate.ThirtyHz,
                LightingRefreshRate.SixtyHz,
            },
        };
        client.Publish(CreateStatus(
            verified: true,
            blocked: false,
            capabilities: capabilities));
        await WaitUntilAsync(() => viewModel.SupportsSixtyHzLighting);

        Assert.True(await viewModel.SetLightingRefreshRateAsync(
            LightingRefreshRate.SixtyHz,
            CancellationToken.None));
        Assert.True(viewModel.IsSixtyHzLightingEnabled);
        Assert.Equal(LightingRefreshRate.SixtyHz, client.LightingRefreshRate);

        client.Publish(CreateStatus(
            verified: true,
            blocked: false,
            capabilities: capabilities) with
        {
            LightingRefreshRate = LightingRefreshRate.SixtyHz,
        });
        await WaitUntilAsync(() => viewModel.IsSixtyHzLightingEnabled);
        client.MutationResults.Enqueue(new ControlOperationResult(
            ControlOperationStatus.Failed,
            "Renderer restart failed."));

        Assert.False(await viewModel.SetLightingRefreshRateAsync(
            LightingRefreshRate.ThirtyHz,
            CancellationToken.None));
        Assert.True(viewModel.IsSixtyHzLightingEnabled);
    }

    [Fact]
    public async Task ExperimentalLightingParameters_OfferOnlyAdmittedModesAndUpdateOnCapabilityChanges()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false) with
        {
            Capabilities = DeviceCapabilities.SafeTargetDefaults() with
            {
                SupportsBreathingColorSelection = false,
                SupportsWaveDirectionSelection = false,
            },
        };
        int beforeInitial = dispatcher.CompletedCalls;
        client.Publish(initial);
        await WaitUntilAsync(() =>
            dispatcher.CompletedCalls > beforeInitial
            && !viewModel.Capabilities.SupportsWaveDirectionSelection);
        viewModel.LightingEffectEditor = LightingEffect.Breathing;
        Assert.Equal(new[] { BreathingColorMode.Random }, viewModel.LightingBreathingColorModes);
        Assert.Equal(BreathingColorMode.Random, viewModel.LightingBreathingColorModeEditor);
        Assert.False(viewModel.LightingShowsBreathingColorMode);
        Assert.False(viewModel.LightingShowsPrimaryColor);
        viewModel.LightingEffectEditor = LightingEffect.Wave;
        Assert.Equal(LightingDirection.Rightward, Assert.Single(viewModel.LightingDirectionOptions).Value);
        Assert.Equal(LightingDirection.Rightward, viewModel.LightingDirectionEditor);
        Assert.False(viewModel.LightingShowsDirection);
        int beforeCapabilityChange = dispatcher.CompletedCalls;
        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            Capabilities = initial.Capabilities! with
            {
                SupportsBreathingColorSelection = true,
                SupportsWaveDirectionSelection = true,
            },
        });
        // The capability flag is assigned before the derived lighting option lists.
        await WaitUntilAsync(() =>
            dispatcher.CompletedCalls > beforeCapabilityChange
            && viewModel.Capabilities.SupportsWaveDirectionSelection);
        Assert.Equal(2, viewModel.LightingDirectionOptions.Count);
        Assert.Equal(3, viewModel.LightingBreathingColorModes.Count);
    }

    [Fact]
    public async Task BreathingModeCapabilityOnlyStatus_RefreshesAvailableModes()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        var lightingEffects = new HashSet<LightingEffect>
        {
            LightingEffect.Off,
            LightingEffect.Breathing,
        };
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false) with
        {
            Revision = 10,
            Capabilities = DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = lightingEffects,
                SupportsBreathingColorSelection = false,
                SupportedBreathingColorModes = new HashSet<BreathingColorMode>
                {
                    BreathingColorMode.Random,
                },
            },
        };
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.LightingBreathingColorModes.Count == 1);

        Assert.Equal(
            new[] { BreathingColorMode.Random },
            viewModel.LightingBreathingColorModes);

        client.Publish(baseline with
        {
            Revision = 11,
            Capabilities = baseline.Capabilities! with
            {
                SupportedBreathingColorModes = new HashSet<BreathingColorMode>
                {
                    BreathingColorMode.Random,
                    BreathingColorMode.Single,
                },
            },
        });
        await WaitUntilAsync(() => viewModel.LightingBreathingColorModes.Count == 2);

        Assert.Equal(
            new[] { BreathingColorMode.Single, BreathingColorMode.Random },
            viewModel.LightingBreathingColorModes);
        Assert.False(viewModel.Capabilities.SupportsBreathingColorSelection);
        Assert.Equal(lightingEffects, viewModel.Capabilities.LightingEffects);
    }

    [Fact]
    public async Task ExperimentalSupport_IsAutomatic()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        await PublishStatusAndWaitAsync(
            client,
            dispatcher,
            viewModel,
            CreateStatus(verified: true, blocked: false) with
            {
                IsExperimentalDevice = true,
                Message = "Experimental support ready",
            });

        Assert.True(viewModel.IsExperimentalDevice);
        Assert.False(viewModel.ExperimentalWritesPaused);
        Assert.False(viewModel.CanResumeExperimentalWrites);
        Assert.Equal("This laptop is supported using reviewed sources. Physical validation is tracked separately.", viewModel.ExperimentalSupportNotice);
    }

    [Theory]
    [InlineData("ru-RU", false, "Этот ноутбук поддерживается на основе проверенных источников. Проверка на реальном устройстве учитывается отдельно.")]
    [InlineData("zh-CN", false, "此笔记本电脑的支持基于已审核的来源。实机验证情况单独记录。")]
    [InlineData("ru-RU", true, "Управление ноутбуком приостановлено, поскольку OpenBlade не смог подтвердить изменение. Проверьте текущее состояние, затем возобновите управление ноутбуком. OpenBlade не станет повторять предыдущее изменение.")]
    [InlineData("zh-CN", true, "由于 OpenBlade 无法确认某项更改，笔记本控制已暂停。请先检查当前状态，再恢复笔记本控制。OpenBlade 不会重试之前的更改。")]
    public async Task ExperimentalSupport_LocalizesSupportBasisAndPausedRecovery(
        string language,
        bool paused,
        string expectedNotice)
    {
        using var culture = new CultureScope(language);
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        await PublishStatusAndWaitAsync(
            client,
            dispatcher,
            viewModel,
            CreateStatus(verified: true, blocked: paused) with
            {
                IsExperimentalDevice = true,
                ExperimentalWritesPaused = paused,
            });

        Assert.Equal(expectedNotice, viewModel.ExperimentalSupportNotice);
        Assert.Equal(paused, viewModel.CanResumeExperimentalWrites);
        Assert.Equal(0, client.ResumeExperimentalWritesCalls);
    }

    [Fact]
    public async Task ExperimentalWritesPaused_ActiveSessionCanResumeExplicitly()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        await PublishStatusAndWaitAsync(
            client,
            dispatcher,
            viewModel,
            CreateStatus(verified: true, blocked: true) with
            {
                IsExperimentalDevice = true,
                ExperimentalWritesPaused = true,
                ExperimentalSupportSource = "UpstreamDerived",
                Message = "Experimental writes paused",
            });

        Assert.True(viewModel.ExperimentalWritesPaused);
        Assert.True(viewModel.CanResumeExperimentalWrites);
        Assert.Equal("Laptop controls are paused after OpenBlade could not confirm a change. Check the current state, then resume laptop controls. OpenBlade will not retry the previous change.", viewModel.ExperimentalSupportNotice);
        Assert.True(await viewModel.ResumeExperimentalWritesAsync(CancellationToken.None));
        Assert.Equal(1, client.ResumeExperimentalWritesCalls);
        Assert.False(viewModel.IsResumeExperimentalWritesOperationInProgress);
    }

    [Fact]
    public async Task ResumeExperimentalWrites_CancellationRestoresCommandAvailability()
    {
        var client = new FakeServiceClient { BlockMutations = true };
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        await PublishStatusAndWaitAsync(
            client,
            dispatcher,
            viewModel,
            CreateStatus(verified: true, blocked: true) with
            {
                IsExperimentalDevice = true,
                ExperimentalWritesPaused = true,
                Message = "Experimental writes paused",
            });
        using var cancellation = new CancellationTokenSource();

        Task<bool> resume = viewModel.ResumeExperimentalWritesAsync(cancellation.Token);
        await client.MutationStarted.Task.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.True(viewModel.IsResumeExperimentalWritesOperationInProgress);
        Assert.False(viewModel.CanResumeExperimentalWrites);
        cancellation.Cancel();

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => resume);
        Assert.True(client.MutationCanceled);
        Assert.False(viewModel.IsResumeExperimentalWritesOperationInProgress);
        Assert.True(viewModel.CanResumeExperimentalWrites);
    }

    [Fact]
    public async Task ResumeExperimentalWrites_ReadFailureLeavesPauseVisible()
    {
        var client = new FakeServiceClient
        {
            MutationFailure = new IOException("readback unavailable"),
        };
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        await PublishStatusAndWaitAsync(
            client,
            dispatcher,
            viewModel,
            CreateStatus(verified: true, blocked: true) with
            {
                IsExperimentalDevice = true,
                ExperimentalWritesPaused = true,
                Message = "Experimental writes paused",
            });

        Assert.False(await viewModel.ResumeExperimentalWritesAsync(CancellationToken.None));
        Assert.True(viewModel.ExperimentalWritesPaused);
        Assert.True(viewModel.CanResumeExperimentalWrites);
        Assert.Contains("readback unavailable", viewModel.OperationStatusMessage);
    }

    [Fact]
    public async Task FirmwareCompatibilityOverride_ReflectsStatusAndSendsMutation()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: false, blocked: true) with
        {
            AllowUntestedFirmware = true,
        });
        await WaitUntilAsync(() => viewModel.AllowUntestedFirmware);

        bool accepted = await viewModel.SetFirmwareCompatibilityOverrideAsync(
            false,
            CancellationToken.None);

        Assert.True(accepted);
        Assert.False(viewModel.AllowUntestedFirmware);
        Assert.False(client.FirmwareCompatibilityOverride);
    }

    [Fact]
    public async Task SelectingEffectFromUnconfirmedZeroBrightnessUsesMatchingVisibleDefault()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                ChargeLimits = ChargeLimits(),
            });
        client.Publish(initial with
        {
            ConfirmedState = initial.ConfirmedState! with { Lighting = null },
            DesiredState = initial.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(
                    LightingSettingsFactory.SpectrumCycling(0),
                    SettingValueSource.PowerProfile),
            },
            LightingRendererOwnership = LightingRendererOwnershipState.None,
        });
        await WaitUntilAsync(() => viewModel.IsKeyboardEffectUnconfirmed);
        Assert.Equal(50, viewModel.LightingBrightnessEditor);

        viewModel.SelectedLightingEffectOption = viewModel.AvailableLightingEffectOptions
            .Single(option => option.Effect == LightingEffect.Starlight);

        Assert.Equal(50, viewModel.LightingBrightnessEditor);
        Assert.Equal(50, viewModel.LightingDraft.Brightness);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetLightingCommand)
            .ExecuteAsync(viewModel.LightingDraft);

        ManualOverride<LightingSettings> lightingOverride = Assert.IsType<ManualOverride<LightingSettings>>(
            client.LightingOverride);
        Assert.Equal((byte)50, lightingOverride.Value.Brightness);
    }

    [Fact]
    public async Task VisibleLightingEditor_NormalizesZeroBrightnessToVisibleDefault()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                ChargeLimits = ChargeLimits(),
            });

        client.Publish(initial with
        {
            ConfirmedState = initial.ConfirmedState! with
            {
                Lighting = LightingSettingsFactory.SpectrumCycling(0),
            },
            DesiredState = initial.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(
                    LightingSettingsFactory.SpectrumCycling(0),
                    SettingValueSource.PowerProfile),
            },
            LightingRendererOwnership = LightingRendererOwnershipState.Spectrum,
        });
        await WaitUntilAsync(() => viewModel.SelectedLighting.Effect == LightingEffect.Spectrum);

        Assert.Equal(50, viewModel.LightingBrightnessEditor);
        Assert.Equal(50, viewModel.LightingDraft.Brightness);
    }

    [Fact]
    public async Task SelectingHiddenDesiredEffectFromUnconfirmedStateAppliesVisibleDefault()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                ChargeLimits = ChargeLimits(),
            });
        client.Publish(initial with
        {
            ConfirmedState = initial.ConfirmedState! with { Lighting = null },
            DesiredState = initial.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(
                    LightingSettingsFactory.SpectrumCycling(0),
                    SettingValueSource.PowerProfile),
            },
            LightingRendererOwnership = LightingRendererOwnershipState.None,
        });
        await WaitUntilAsync(() => viewModel.IsKeyboardEffectUnconfirmed);

        viewModel.SelectedLightingEffectOption = viewModel.AvailableLightingEffectOptions
            .Single(option => option.Effect == LightingEffect.Spectrum);

        Assert.False(viewModel.IsKeyboardEffectUnconfirmed);
        Assert.Equal(50, viewModel.LightingBrightnessEditor);
        Assert.Equal(50, viewModel.LightingDraft.Brightness);
        Assert.True(viewModel.IsLightingApplyPending);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetLightingCommand)
            .ExecuteAsync(viewModel.LightingDraft);

        ManualOverride<LightingSettings> lightingOverride =
            Assert.IsType<ManualOverride<LightingSettings>>(client.LightingOverride);
        Assert.Equal(LightingEffect.Spectrum, lightingOverride.Value.Effect);
        Assert.Equal((byte)50, lightingOverride.Value.Brightness);
    }

    [Fact]
    public async Task StoredLightingApplyStopsAutoRetryWithoutReloadingUnconfirmedFirmware()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Stored,
                "Lighting override saved without hardware."),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                ChargeLimits = ChargeLimits(),
            });
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.IsConnected);

        viewModel.LightingEffectEditor = LightingEffect.Spectrum;
        viewModel.LightingBrightnessEditor = 64;
        LightingSettings requested = viewModel.LightingDraft;
        Assert.True(viewModel.IsLightingApplyPending);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetLightingCommand)
            .ExecuteAsync(requested);

        Assert.False(viewModel.IsLightingApplyPending);
        Assert.Equal(requested, viewModel.LightingDraft);
        Assert.True(viewModel.HasActiveProfileDraft);
        ManualOverride<LightingSettings> lightingOverride =
            Assert.IsType<ManualOverride<LightingSettings>>(client.LightingOverride);
        Assert.Equal(requested, lightingOverride.Value);
    }

    [Theory]
    [InlineData(PowerSource.Battery, false)]
    [InlineData(PowerSource.Battery, true)]
    [InlineData(PowerSource.UsbC, false)]
    [InlineData(PowerSource.UsbC, true)]
    [InlineData(PowerSource.ExternalUnknown, false)]
    public async Task UnappliedLightingEditor_IsReloadedForConfirmedPowerSourceTransition(
        PowerSource destination,
        bool passesThroughUnknown)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                ChargeLimits = ChargeLimits(),
            });
        if (destination == PowerSource.ExternalUnknown)
        {
            initial = initial with { ActivePowerSource = PowerSource.Battery };
        }
        LightingSettings destinationLighting = destination == PowerSource.Battery
            ? LightingSettingsFactory.SpectrumCycling(35)
            : LightingSettingsFactory.BreathingSingle(new RgbColor(12, 34, 56), 45);
        ServiceStatusSnapshot destinationStatus = initial with
        {
            Revision = passesThroughUnknown ? initial.Revision + 2 : initial.Revision + 1,
            ActivePowerSource = destination,
            ExternalPowerPresent = destination == PowerSource.ExternalUnknown,
            ConfirmedState = initial.ConfirmedState! with { Lighting = destinationLighting },
            DesiredState = initial.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(
                    destinationLighting,
                    SettingValueSource.PowerProfile),
            },
        };
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.IsConnected);

        viewModel.LightingEffectEditor = LightingEffect.Static;
        viewModel.LightingBrightnessEditor = 77;
        viewModel.LightingRedEditor = 231;
        LightingSettings unapplied = viewModel.LightingDraft;

        if (passesThroughUnknown)
        {
            client.Publish(initial with
            {
                Revision = initial.Revision + 1,
                ActivePowerSource = PowerSource.ExternalUnknown,
            });
            await WaitUntilAsync(() =>
                viewModel.ActivePowerSource == PowerSource.ExternalUnknown);
            Assert.Equal(unapplied, viewModel.LightingDraft);
        }

        client.Publish(destinationStatus);
        await WaitUntilAsync(() => viewModel.ActivePowerSource == destination);

        Assert.NotEqual(unapplied, viewModel.LightingDraft);
        Assert.Equal(destinationLighting, viewModel.LightingDraft);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetLightingCommand)
            .ExecuteAsync(viewModel.LightingDraft);
        Assert.Equal(destinationLighting, client.LightingOverride?.Value);
    }

    [Fact]
    public async Task UnappliedLightingEditor_IsPreservedAcrossTransientUnknownRecheck()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(
            verified: true,
            blocked: false,
            capabilities: DeviceCapabilities.SafeTargetDefaults() with
            {
                LightingEffects = new HashSet<LightingEffect>(
                    Enum.GetValues<LightingEffect>()),
                ChargeLimits = ChargeLimits(),
            });
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.IsConnected);

        viewModel.LightingEffectEditor = LightingEffect.Static;
        viewModel.LightingBrightnessEditor = 67;
        viewModel.LightingGreenEditor = 123;
        LightingSettings unapplied = viewModel.LightingDraft;

        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            ActivePowerSource = PowerSource.ExternalUnknown,
        });
        await WaitUntilAsync(() =>
            viewModel.ActivePowerSource == PowerSource.ExternalUnknown);
        Assert.Equal(unapplied, viewModel.LightingDraft);

        client.Publish(initial with { Revision = initial.Revision + 2 });
        await WaitUntilAsync(() => viewModel.ActivePowerSource == PowerSource.PluggedIn);

        Assert.Equal(unapplied, viewModel.LightingDraft);
    }

    [Fact]
    public async Task Status_RendersLiveReadingsAndActiveQuickChanges()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false) with
        {
            DesiredState = new DesiredDeviceState(
                new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Performance,
                    SettingValueSource.PersistentOverride),
                new ResolvedSetting<FanMode>(
                    FanMode.Maximum,
                    SettingValueSource.TemporaryOverride),
                new ResolvedSetting<LightingSettings>(
                    ProfileDefaults.CreateSafeDefaults().Battery.Lighting,
                    SettingValueSource.PowerProfile),
                new DesiredBatteryState(BatteryPolicy.Create(80), true, false)),
            ActivePowerSource = PowerSource.Battery,
            LiveReadings = new LiveReadings(-24_300, null, null),
            PerformanceOverride = new ManualOverride<PerformancePreset>(
                PerformancePreset.Performance,
                OverrideLifetime.Persistent),
            FanOverride = new ManualOverride<FanMode>(
                FanMode.Maximum,
                OverrideLifetime.UntilPowerSourceChange),
            LightingOverride = new ManualOverride<LightingSettings>(
                ProfileDefaults.CreateSafeDefaults().Battery.Lighting,
                OverrideLifetime.Persistent),
            ConfirmedState = new ConfirmedDeviceState(
                null,
                null,
                new ConfirmedBatteryState(true, 80, true),
                null),
            FullChargeOverride = true,
        };
        client.Publish(status);
        await WaitUntilAsync(() =>
            viewModel.SelectedPerformance == PerformancePreset.Performance
            && viewModel.ActivePowerSource == PowerSource.Battery);

        Assert.Equal("Using 24.3 W", viewModel.BatteryPowerFlowLabel);
        Assert.Equal("Fan 1: unavailable", viewModel.Fan1RpmLabel);
        Assert.Equal("Fan 2: unavailable", viewModel.Fan2RpmLabel);
        Assert.Equal("Battery profile", viewModel.ActivePowerSourceLabel);
        Assert.Equal("Controls unavailable", viewModel.PerformanceSourceLabel);
        Assert.Equal("Controls unavailable", viewModel.FanSourceLabel);
        Assert.Equal("Controls unavailable", viewModel.LightingSourceLabel);
        Assert.Equal(status.Capabilities, viewModel.Capabilities);
        Assert.Equal(status.LiveReadings, viewModel.LiveReadings);
        Assert.Equal(status.PerformanceOverride, viewModel.PerformanceOverride);
        Assert.Equal(status.FanOverride, viewModel.FanOverride);
        Assert.Equal(status.LightingOverride, viewModel.LightingOverride);
        Assert.Contains(
            "Power mode: Performance until reset",
            viewModel.ManualOverrideStatus,
            StringComparison.Ordinal);
        Assert.Contains(
            "Fans: Maximum until the power source changes",
            viewModel.ManualOverrideStatus,
            StringComparison.Ordinal);
        Assert.True(viewModel.FullChargeOverride);
    }

    [Fact]
    public async Task UnsupportedLightingOnlyOverrideDoesNotCreateBlankActiveChangesCard()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline with
        {
            Capabilities = baseline.Capabilities! with
            {
                LightingEffects = new HashSet<LightingEffect>(),
            },
            LightingOverride = new ManualOverride<LightingSettings>(
                ProfileDefaults.CreateSafeDefaults().PluggedIn.Lighting,
                OverrideLifetime.Persistent),
        });
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.True(viewModel.IsLightingVisible);
        Assert.False(viewModel.HasLightingCapability);
        Assert.False(viewModel.CanControlLighting);
        Assert.False(viewModel.HasActiveChanges);
        Assert.Equal(string.Empty, viewModel.ActiveChangesText);
    }

    [Fact]
    public async Task Status_FormatsNetBatteryFlowAndIndependentFans()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());

        Assert.Equal("Unavailable", viewModel.BatteryPowerFlowLabel);
        Assert.Equal("Unavailable", viewModel.Fan1RpmLabel);
        Assert.Equal("Unavailable", viewModel.Fan2RpmLabel);
        Assert.Equal("Unavailable", viewModel.Fan1RpmValue);
        Assert.Equal("Unavailable", viewModel.Fan2RpmValue);
        Assert.Equal(
            "Unavailable",
            viewModel.VisibleDashboardTelemetryGroups.Single(
                item => item.Label == "Fans").Value);
        Assert.Equal(
            "Live readings are unavailable while the OpenBlade service is not running.",
            viewModel.LiveReadingsRefreshToolTip);

        var changed = new ConcurrentPropertySet();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName!);
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ActivePowerSource = PowerSource.Battery,
            LiveReadings = new LiveReadings(-24_340, 3210, 2875, 47, 52),
        });
        await WaitUntilAsync(() => viewModel.Fan1RpmLabel.Contains("3", StringComparison.Ordinal));

        Assert.Equal("Using 24.3 W", viewModel.BatteryPowerFlowLabel);
        Assert.Contains("3,210 RPM", viewModel.Fan1RpmLabel, StringComparison.Ordinal);
        Assert.Contains("2,875 RPM", viewModel.Fan2RpmLabel, StringComparison.Ordinal);
        Assert.Equal("3,210 RPM", viewModel.Fan1RpmValue);
        Assert.Equal("2,875 RPM", viewModel.Fan2RpmValue);
        Assert.Equal("47 °C", viewModel.CpuTemperatureValue);
        Assert.Equal("52 °C", viewModel.GpuTemperatureValue);
        Assert.Equal(3, viewModel.VisibleDashboardTelemetryGroups.Count);
        Assert.Equal(
            ["Battery", "Temperatures", "Fans"],
            viewModel.VisibleDashboardTelemetryGroups.Select(item => item.Label));
        Assert.Equal(
            "3,210 RPM / 2,875 RPM",
            viewModel.VisibleDashboardTelemetryGroups.Single(
                item => item.Label == "Fans").Value);
        Assert.Contains(nameof(viewModel.BatteryPowerFlowLabel), changed);
        Assert.Contains(nameof(viewModel.Fan1RpmLabel), changed);
        Assert.Contains(nameof(viewModel.Fan2RpmLabel), changed);
        Assert.Contains(nameof(viewModel.Fan1RpmValue), changed);
        Assert.Contains(nameof(viewModel.Fan2RpmValue), changed);
        Assert.Contains(nameof(viewModel.CpuTemperatureValue), changed);
        Assert.Contains(nameof(viewModel.GpuTemperatureValue), changed);

        changed.Clear();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            Revision = 2,
            ActivePowerSource = PowerSource.PluggedIn,
            LiveReadings = new LiveReadings(31_840, null, 0),
        });
        await WaitUntilAsync(() => viewModel.BatteryPowerFlowLabel == "Charging at 31.8 W");

        Assert.Equal("Charging at 31.8 W", viewModel.BatteryPowerFlowLabel);
        Assert.Equal("Fan 1: unavailable", viewModel.Fan1RpmLabel);
        Assert.Contains("0 RPM", viewModel.Fan2RpmLabel, StringComparison.Ordinal);
        Assert.Equal("Unavailable", viewModel.Fan1RpmValue);
        Assert.Equal("0 RPM", viewModel.Fan2RpmValue);
        Assert.Equal(
            "Unavailable / 0 RPM",
            viewModel.VisibleDashboardTelemetryGroups.Single(
                item => item.Label == "Fans").Value);
        Assert.Contains(nameof(viewModel.BatteryPowerFlowLabel), changed);
        Assert.Contains(nameof(viewModel.Fan1RpmLabel), changed);
        Assert.Contains(nameof(viewModel.Fan2RpmLabel), changed);
        Assert.Contains(nameof(viewModel.Fan1RpmValue), changed);
        Assert.Contains(nameof(viewModel.Fan2RpmValue), changed);
    }

    [Fact]
    public async Task DashboardTelemetry_CollapsesUnavailableTemperatures()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();

        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            LiveReadings = new LiveReadings(null, 2200, 2100, null, null),
        });
        await WaitUntilAsync(() => viewModel.IsConnected);

        LiveReadingGroupDisplayItem temperatures = Assert.Single(
            viewModel.VisibleDashboardTelemetryGroups,
            item => item.Label == "Temperatures");
        Assert.Equal("CPU Unavailable", temperatures.Value);
    }

    [Fact]
    public async Task LiveReadingsOnlyStatus_DoesNotInvalidateUnchangedPagePresentation()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false) with
        {
            Revision = 10,
            LiveReadings = new LiveReadings(-18_000, 2400, 2300),
        };
        int dispatchesBeforeBaseline = dispatcher.CompletedCalls;
        client.Publish(baseline);
        await WaitUntilAsync(() => dispatcher.CompletedCalls > dispatchesBeforeBaseline);
        Assert.Equal(baseline.LiveReadings, viewModel.LiveReadings);

        var changed = new ConcurrentPropertySet();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName!);
        ServiceStatusSnapshot update = baseline with
        {
            Revision = 11,
            LiveReadings = new LiveReadings(-18_500, 2450, 2350),
        };

        client.Publish(update);
        await WaitUntilAsync(() => viewModel.LiveReadings == update.LiveReadings);
        await WaitUntilAsync(() => changed.Contains(nameof(viewModel.TrayHoverLabelText)));

        Assert.Contains(nameof(viewModel.LiveReadings), changed);
        Assert.Contains(nameof(viewModel.BatteryPowerFlowLabel), changed);
        Assert.Contains(nameof(viewModel.Fan1RpmValue), changed);
        Assert.Contains(nameof(viewModel.Fan2RpmValue), changed);
        Assert.Contains(nameof(viewModel.TrayHoverLabelText), changed);
        Assert.DoesNotContain(nameof(viewModel.ProfileStateLabel), changed);
        Assert.DoesNotContain(nameof(viewModel.TroubleshootingServiceStatus), changed);
        Assert.DoesNotContain(nameof(viewModel.AboutDetectedLaptopStatus), changed);
        Assert.DoesNotContain(nameof(viewModel.CanAdjustChargeLimit), changed);
    }

    [Fact]
    public async Task StatusWithoutLiveReadingsPreservesTheLastOnDemandSample()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false) with
        {
            Revision = 10,
            LiveReadings = new LiveReadings(-18_000, 2400, 2300),
        };
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.LiveReadings == baseline.LiveReadings);

        int dispatchesBeforeUpdate = dispatcher.CompletedCalls;
        client.Publish(baseline with
        {
            Revision = 11,
            LiveReadings = null,
        });
        await WaitUntilAsync(() => dispatcher.CompletedCalls > dispatchesBeforeUpdate);

        Assert.Equal(baseline.LiveReadings, viewModel.LiveReadings);
    }

    [Fact]
    public async Task UnverifiedDeviceClearsTheLastOnDemandSample()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false) with
        {
            Revision = 10,
            LiveReadings = new LiveReadings(-18_000, 2400, 2300),
        };
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.LiveReadings == baseline.LiveReadings);

        client.Publish(baseline with
        {
            Revision = 11,
            DeviceVerified = false,
            LiveReadings = null,
        });
        await WaitUntilAsync(() => viewModel.LiveReadings is null);

        Assert.True(viewModel.IsConnected);
        Assert.False(viewModel.CanControlHardware);
    }

    [Fact]
    public async Task PlaybackMuteIndicatorCapabilityOnlyStatus_RefreshesCapabilities()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(
            client,
            new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(
            verified: true,
            blocked: false) with
        {
            Revision = 10,
            Capabilities = DeviceCapabilities.SafeTargetDefaults() with
            {
                SupportsPlaybackMuteIndicator = false,
            },
        };
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.IsConnected);
        Assert.False(viewModel.Capabilities.SupportsPlaybackMuteIndicator);

        client.Publish(baseline with
        {
            Revision = 11,
            Capabilities = baseline.Capabilities! with
            {
                SupportsPlaybackMuteIndicator = true,
            },
        });
        await WaitUntilAsync(
            () => viewModel.Capabilities.SupportsPlaybackMuteIndicator);

        Assert.True(viewModel.Capabilities.SupportsPlaybackMuteIndicator);
    }

    [Fact]
    public async Task HiddenDashboards_DoNotRebuildTelemetryPresentation()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false) with
        {
            Revision = 10,
            LiveReadings = new LiveReadings(-18_000, 2400, 2300, 46, 51),
        };
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.LiveReadings == baseline.LiveReadings);

        viewModel.SetDashboardTelemetryPresentationActive(false);
        var changed = new ConcurrentPropertySet();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName!);
        ServiceStatusSnapshot update = baseline with
        {
            Revision = 11,
            LiveReadings = new LiveReadings(-18_500, 2450, 2350, 47, 52),
        };

        client.Publish(update);
        await WaitUntilAsync(() => viewModel.LiveReadings == update.LiveReadings);
        await WaitUntilAsync(() => changed.Contains(nameof(viewModel.TrayHoverLabelText)));

        Assert.Contains(nameof(viewModel.LiveReadings), changed);
        Assert.Contains(nameof(viewModel.TrayHoverLabelText), changed);
        Assert.DoesNotContain(nameof(viewModel.BatteryPowerFlowLabel), changed);
        Assert.DoesNotContain(nameof(viewModel.Fan1RpmValue), changed);
        Assert.DoesNotContain(nameof(viewModel.Fan2RpmValue), changed);
        Assert.DoesNotContain(nameof(viewModel.CpuTemperatureValue), changed);
        Assert.DoesNotContain(nameof(viewModel.GpuTemperatureValue), changed);
        Assert.DoesNotContain(nameof(viewModel.VisibleDashboardTelemetryGroups), changed);
        Assert.DoesNotContain(
            nameof(viewModel.TrayDashboardBatteryPowerFlowLabel),
            changed);
        Assert.DoesNotContain(nameof(viewModel.TrayDashboardTemperatureLabel), changed);
        Assert.DoesNotContain(nameof(viewModel.TrayDashboardFanSpeedLabel), changed);
        Assert.DoesNotContain(nameof(viewModel.TrayDashboardFanSpeedToolTip), changed);

        changed.Clear();
        viewModel.SetDashboardTelemetryPresentationActive(true);

        Assert.Contains(nameof(viewModel.BatteryPowerFlowLabel), changed);
        Assert.Contains(nameof(viewModel.Fan1RpmValue), changed);
        Assert.Contains(nameof(viewModel.Fan2RpmValue), changed);
        Assert.Contains(nameof(viewModel.CpuTemperatureValue), changed);
        Assert.Contains(nameof(viewModel.GpuTemperatureValue), changed);
        Assert.Contains(nameof(viewModel.VisibleDashboardTelemetryGroups), changed);
        Assert.DoesNotContain(
            nameof(viewModel.TrayDashboardBatteryPowerFlowLabel),
            changed);

        changed.Clear();
        viewModel.SetTrayDashboardTelemetryPresentationActive(true);

        Assert.Contains(
            nameof(viewModel.TrayDashboardBatteryPowerFlowLabel),
            changed);
        Assert.Contains(nameof(viewModel.TrayDashboardTemperatureLabel), changed);
        Assert.Contains(nameof(viewModel.TrayDashboardFanSpeedLabel), changed);
        Assert.Contains(nameof(viewModel.TrayDashboardFanSpeedToolTip), changed);
        Assert.DoesNotContain(nameof(viewModel.BatteryPowerFlowLabel), changed);
        Assert.DoesNotContain(nameof(viewModel.VisibleDashboardTelemetryGroups), changed);
    }

    [Fact]
    public async Task LightingRendererOwnershipOnlyStatus_RefreshesLightingPresentation()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false) with
        {
            Revision = 10,
            ConfirmedState = CreateStatus(true, false).ConfirmedState! with
            {
                Lighting = null,
            },
            LightingRendererOwnership = LightingRendererOwnershipState.None,
        };
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.IsKeyboardEffectUnconfirmed);

        client.Publish(baseline with
        {
            Revision = 11,
            LightingRendererOwnership = LightingRendererOwnershipState.Spectrum,
        });
        await WaitUntilAsync(() => !viewModel.IsKeyboardEffectUnconfirmed);

        Assert.False(viewModel.IsKeyboardEffectUnconfirmed);
    }

    [Fact]
    public async Task FanControlOverrideOnlyStatus_RefreshesFanControlPresentation()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        var initialFanControl = new FanControlSettings(
            FanMode.Fixed,
            3100,
            ManualFanCurve.Default);
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false) with
        {
            Revision = 10,
            FanControlOverride = initialFanControl,
        };
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.FixedFanSpeedRpm == 3100);

        var updatedFanControl = new FanControlSettings(
            FanMode.Fixed,
            4200,
            ManualFanCurve.Default);
        client.Publish(baseline with
        {
            Revision = 11,
            FanControlOverride = updatedFanControl,
        });
        await WaitUntilAsync(() => viewModel.FixedFanSpeedRpm == 4200);

        Assert.Equal(4200, viewModel.FixedFanSpeedRpm);
    }

    [Fact]
    public async Task TrayHoverLabel_TracksPreferenceProfileAndBatteryPower()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        var changed = new ConcurrentPropertySet();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName!);

        Assert.Equal(
            "OpenBlade · Service unavailable",
            viewModel.TrayHoverLabelText);
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ActivePowerSource = PowerSource.Battery,
            LiveReadings = new LiveReadings(-18_400, 2600, 2500),
        });
        await WaitUntilAsync(() => viewModel.TrayHoverLabelText.Contains(
            "Using 18.4 W",
            StringComparison.Ordinal));

        Assert.Equal(
            "OpenBlade · Battery · Balanced · Using 18.4 W",
            viewModel.TrayHoverLabelText);
        Assert.Contains(nameof(viewModel.TrayHoverLabelText), changed);

        viewModel.TrayHoverLabelMode = TrayHoverLabelMode.BatteryPowerFlow;
        Assert.Equal("OpenBlade · Using 18.4 W", viewModel.TrayHoverLabelText);
        Assert.Equal(
            "Battery power flow",
            viewModel.SelectedTrayHoverLabelOption.Label);
    }

    [Fact]
    public async Task TelemetryPreferences_FilterDashboardAndOrderTrayHoverContent()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ActivePowerSource = PowerSource.Battery,
            LiveReadings = new LiveReadings(-18_400, 2600, 2500, 46, 51),
        });
        await WaitUntilAsync(() => viewModel.IsConnected);

        viewModel.ApplyTelemetryPreferences(
            [LiveReadingItemKind.CpuTemperature, LiveReadingItemKind.Fan1Speed],
            [
                new(TrayHoverLabelItemKind.GpuTemperature, true),
                new(TrayHoverLabelItemKind.PowerSource, true),
                new(TrayHoverLabelItemKind.PowerMode, true),
                new(TrayHoverLabelItemKind.CpuTemperature, true),
            ]);

        Assert.Equal(
            ["Temperatures", "Fan 1"],
            viewModel.VisibleDashboardTelemetryGroups.Select(item => item.Label));
        Assert.Equal(
            "OpenBlade · GPU 51 °C · Battery · Balanced · CPU 46 °C",
            viewModel.TrayHoverLabelText);
        Assert.Equal(
            [
                TrayHoverLabelItemKind.AppName,
                TrayHoverLabelItemKind.GpuTemperature,
                TrayHoverLabelItemKind.PowerSource,
                TrayHoverLabelItemKind.PowerMode,
                TrayHoverLabelItemKind.CpuTemperature,
            ],
            viewModel.TrayHoverLabelPreferences
                .Where(item => item.IsEnabled)
                .Select(item => item.Kind));
    }

    [Fact]
    public async Task TrayHoverLabel_ExplainsWhenSelectedItemsDoNotFit()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ActivePowerSource = PowerSource.Battery,
            LiveReadings = new LiveReadings(-18_400, 2300, 2500, 46, 51),
        });
        await WaitUntilAsync(() => viewModel.IsConnected);

        viewModel.ApplyTelemetryPreferences(
            TelemetryPreferenceDefaults.DashboardItems,
            [
                new(TrayHoverLabelItemKind.AppName, true),
                new(TrayHoverLabelItemKind.PowerMode, true),
                new(TrayHoverLabelItemKind.BatteryPower, true),
                new(TrayHoverLabelItemKind.CpuTemperature, true),
                new(TrayHoverLabelItemKind.GpuTemperature, true),
                new(TrayHoverLabelItemKind.Fan1Speed, true),
                new(TrayHoverLabelItemKind.Fan2Speed, true),
            ]);

        Assert.True(viewModel.HasTrayHoverLabelOverflow);
        Assert.Equal(
            "OpenBlade · Balanced · Using 18.4 W · CPU 46 °C · GPU 51 °C",
            viewModel.TrayHoverLabelText);
        Assert.Equal(
            "Not shown: Fan 1 speed, Fan 2 speed. Windows limits tray hover text to 63 characters.",
            viewModel.TrayHoverLabelOverflowMessage);
    }

    [Fact]
    public async Task TrayIcon_UsesEffectiveProfileWhenFirmwareReadbackIsUnavailable()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        PowerProfile usbC = status.Profiles.UsbC;
        client.Publish(status with
        {
            ActivePowerSource = PowerSource.UsbC,
            ConfirmedState = status.ConfirmedState! with { Performance = null },
            DesiredState = status.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    usbC.Performance,
                    SettingValueSource.PowerProfile),
            },
        });
        await WaitUntilAsync(() => viewModel.ActivePowerSource == PowerSource.UsbC
            && viewModel.TrayIconState == TrayIconState.UsbCBalanced);

        Assert.Equal(PerformancePreset.Balanced, viewModel.SelectedPerformance);
        Assert.Equal(TrayIconState.UsbCBalanced, viewModel.TrayIconState);
    }

    [Fact]
    public async Task TrayIcon_UsesQueuedPerformanceThenReturnsToConfirmedMode()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        Guid sessionId = Guid.NewGuid();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);

        client.Publish(status with
        {
            PerformanceShortcutPreview = new PerformanceShortcutPreview(
                sessionId,
                1,
                PerformancePreset.Performance),
        });
        await WaitUntilAsync(
            () => viewModel.SelectedPerformance == PerformancePreset.Performance
                && viewModel.TrayIconState == TrayIconState.AcPerformance);

        Assert.Equal(TrayIconState.AcPerformance, viewModel.TrayIconState);

        client.Publish(status with
        {
            Revision = status.Revision + 1,
            PerformanceShortcutPreview = null,
        });
        await WaitUntilAsync(
            () => viewModel.SelectedPerformance == PerformancePreset.Balanced
                && viewModel.TrayIconState == TrayIconState.AcBalanced);

        Assert.Equal(TrayIconState.AcBalanced, viewModel.TrayIconState);
    }

    [Fact]
    public async Task Status_FormatsZeroBatteryFlowForCurrentPowerSource()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();

        await PushAsync(client, dispatcher, CreateStatus(verified: true, blocked: false) with
        {
            ActivePowerSource = PowerSource.PluggedIn,
            LiveReadings = new LiveReadings(0, null, null),
        });
        Assert.Equal("Not charging", viewModel.BatteryPowerFlowLabel);

        await PushAsync(client, dispatcher, CreateStatus(verified: true, blocked: false) with
        {
            Revision = 2,
            ActivePowerSource = PowerSource.Battery,
            LiveReadings = new LiveReadings(0, null, null),
        });
        Assert.Equal("Battery power unavailable", viewModel.BatteryPowerFlowLabel);
    }

    [Fact]
    public async Task Status_UsesConfirmedBatterySettingInProminentSummary()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());

        Assert.Equal("Unavailable", viewModel.CurrentBatterySettingLabel);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);

        client.Publish(baseline with
        {
            ConfirmedState = baseline.ConfirmedState! with
            {
                Battery = new ConfirmedBatteryState(false, null, false),
            },
        });
        await WaitUntilAsync(() => viewModel.IsConnected);
        Assert.Equal("Battery protection off", viewModel.CurrentBatterySettingLabel);

        client.Publish(baseline with
        {
            Revision = 2,
            ConfirmedState = baseline.ConfirmedState! with
            {
                Battery = new ConfirmedBatteryState(true, 80, true),
            },
            FullChargeOverride = true,
        });
        await WaitUntilAsync(() => viewModel.FullChargeOverride);
        Assert.Equal("Charging to 100%", viewModel.CurrentBatterySettingLabel);
        Assert.Equal("Ready", viewModel.ProfileStateLabel);

        client.Publish(baseline with
        {
            Revision = 3,
            ConfirmedState = baseline.ConfirmedState! with { Battery = null },
            FullChargeOverride = false,
        });
        await WaitUntilAsync(() => !viewModel.FullChargeOverride);
        Assert.Equal("Battery setting unavailable", viewModel.CurrentBatterySettingLabel);
    }

    [Fact]
    public async Task AboutDisplayBrightnessDriverStatus_DistinguishesUnknownInspection()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            DisplayBrightnessHidAvailability =
                DisplayBrightnessHidAvailability.Unknown,
        });

        await WaitUntilAsync(() =>
            viewModel.AboutDisplayBrightnessDriverStatus == "Unknown");

        Assert.Equal("Unknown", viewModel.AboutDisplayBrightnessDriverStatus);
    }

    [Fact]
    public async Task ControlAccessStatus_DistinguishesEveryFailClosedState()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();

        Assert.Equal("OpenBlade service isn’t running", viewModel.ControlAccessStatus);
        Assert.True(viewModel.IsReadinessError);
        Assert.Equal("Unavailable", viewModel.TroubleshootingServiceStatus);
        Assert.Equal(
            "Unavailable",
            viewModel.TroubleshootingKeyboardDriverModeStatus);
        Assert.Equal(
            OpenBladeProductVersion.Read(typeof(MainViewModel).Assembly),
            viewModel.AboutUiVersionStatus);
        Assert.Equal("Unavailable", viewModel.AboutServiceVersionStatus);
        Assert.Equal("Unavailable", viewModel.AboutDetectedLaptopStatus);
        Assert.Equal("Unavailable", viewModel.AboutDisplayBrightnessDriverStatus);
        Assert.Equal("Unavailable", viewModel.TroubleshootingUsbDeviceStatus);
        Assert.False(viewModel.HasTroubleshootingRecentError);
        Assert.Empty(viewModel.TroubleshootingRecentErrorStatus);

        client.Publish(CreateStatus(verified: false, blocked: true) with
        {
            DisplayBrightnessHidAvailability =
                DisplayBrightnessHidAvailability.Unavailable,
        });
        await WaitUntilAsync(() =>
            viewModel.ControlAccessStatus == "Laptop not found"
            && viewModel.PerformanceSourceLabel == "Laptop not found");
        Assert.Equal("Laptop not found", viewModel.ProfileStateLabel);
        Assert.True(viewModel.IsReadinessError);
        Assert.False(viewModel.IsReadinessWarning);
        Assert.Equal("Running", viewModel.TroubleshootingServiceStatus);
        Assert.Equal("0.1.0-test", viewModel.AboutServiceVersionStatus);
        Assert.Equal("Not detected", viewModel.AboutDetectedLaptopStatus);
        Assert.Equal(
            "Not available · OpenBlade OSD",
            viewModel.AboutDisplayBrightnessDriverStatus);
        Assert.Equal("Laptop not found", viewModel.TroubleshootingControlsStatus);
        Assert.False(viewModel.HasAttention);
        Assert.Equal("Laptop not found", viewModel.PerformanceSourceLabel);

        client.Publish(CreateStatus(
            verified: true,
            blocked: true,
            conflicts: ["RazerAppEngine"]));
        await WaitUntilAsync(() =>
            viewModel.ControlAccessStatus == "Controls unavailable"
            && viewModel.PerformanceSourceLabel == "Controls unavailable");
        Assert.Equal("Controls unavailable", viewModel.ProfileStateLabel);
        Assert.True(viewModel.IsReadinessWarning);
        Assert.False(viewModel.IsReadinessError);
        Assert.Equal(
            "RazerAppEngine",
            viewModel.TroubleshootingOtherRazerSoftwareStatus);
        Assert.Equal("Razer Synapse is running", viewModel.AttentionSummary);
        Assert.Equal("Synapse running", viewModel.AttentionBadgeLabel);
        Assert.Equal("Controls unavailable", viewModel.PerformanceSourceLabel);

        client.Publish(CreateStatus(verified: true, blocked: true));
        await WaitUntilAsync(() =>
            viewModel.ControlAccessStatus == "Controls unavailable");

        client.Publish(CreateStatus(verified: true, blocked: true) with
        {
            Revision = 2,
            ActivePowerSource = PowerSource.UsbC,
            ObservationReason = DeviceObservationReason.RetainedPowerSource,
            Message = "Power adapter classification is temporarily unavailable; the last confirmed power source is retained and control writes are blocked.",
        });
        await WaitUntilAsync(() => viewModel.ActivePowerSource == PowerSource.UsbC);
        Assert.Equal("Controls unavailable", viewModel.ControlAccessStatus);
        Assert.Equal("Controls unavailable", viewModel.ProfileStateLabel);
        Assert.False(viewModel.IsReadinessReady);
        Assert.True(viewModel.IsReadinessWarning);
        Assert.False(viewModel.CanControlHardware);
        Assert.True(viewModel.HasHardwareControlUnavailableMessage);
        Assert.Equal("Low-power adapter", viewModel.TroubleshootingPowerSourceStatus);

        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            Revision = 3,
            Firmware = new FirmwareVersions(
                "3.01",
                "1.04",
                "Unavailable",
                "98.3.5c.40.3d",
                RazerBladeModelCatalog.OpenBladeTargetModelNumber),
            KeyboardDriverModeActive = true,
            DisplayBrightnessHidAvailability =
                DisplayBrightnessHidAvailability.Available,
        });
        await WaitUntilAsync(() =>
            viewModel.ControlAccessStatus == "Ready"
            && viewModel.ActivePowerSource == PowerSource.PluggedIn);
        Assert.Equal("Ready", viewModel.ProfileStateLabel);
        Assert.True(viewModel.IsReadinessReady);
        Assert.False(viewModel.IsReadinessWarning);
        Assert.Equal("AC", viewModel.TroubleshootingPowerSourceStatus);
        Assert.Equal("None", viewModel.TroubleshootingOtherRazerSoftwareStatus);
        Assert.Equal("Loaded", viewModel.TroubleshootingKeyboardDriverModeStatus);
        Assert.Equal("Razer Blade 16 (2026), RZ09-0581", viewModel.AboutDetectedLaptopStatus);
        Assert.Equal("VID 1532 · PID 02E0", viewModel.TroubleshootingUsbDeviceStatus);
        Assert.Equal("3.01", viewModel.AboutBiosVersionStatus);
        Assert.Equal("1.04", viewModel.AboutEcVersionStatus);
        Assert.Equal("Unavailable", viewModel.AboutMcuVersionStatus);
        Assert.Equal("98.3.5c.40.3d", viewModel.AboutVbiosVersionStatus);
        Assert.Equal(
            "Available · Windows OSD",
            viewModel.AboutDisplayBrightnessDriverStatus);
        Assert.Contains(
            "OpenBlade uses its own flyout",
            viewModel.AboutDisplayBrightnessDriverToolTip,
            StringComparison.Ordinal);

        var driverStatusChanges = new List<string?>();
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName
                == nameof(MainViewModel.TroubleshootingKeyboardDriverModeStatus))
            {
                driverStatusChanges.Add(args.PropertyName);
            }
        };
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            Revision = 4,
            KeyboardDriverModeActive = null,
        });
        await WaitUntilAsync(() =>
            viewModel.TroubleshootingKeyboardDriverModeStatus == "Unknown"
            && driverStatusChanges.Contains(
                nameof(MainViewModel.TroubleshootingKeyboardDriverModeStatus)));
        Assert.Contains(
            nameof(MainViewModel.TroubleshootingKeyboardDriverModeStatus),
            driverStatusChanges);

        viewModel.TrayHoverLabelMode = TrayHoverLabelMode.ActiveProfile;
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            Revision = 5,
            ActivePowerSource = PowerSource.ExternalUnknown,
        });
        await WaitUntilAsync(() =>
            viewModel.ControlAccessStatus == "External power (unclassified)"
            && viewModel.ActivePowerSource == PowerSource.ExternalUnknown);
        Assert.Equal("External power (unclassified)", viewModel.ProfileStateLabel);
        Assert.Equal("External power (unclassified)", viewModel.ActivePowerSourceLabel);
        Assert.Equal(
            "OpenBlade · External power (unclassified) · Balanced",
            viewModel.TrayHoverLabelText);
        Assert.False(viewModel.IsReadinessChecking);
        Assert.False(viewModel.IsReadinessReady);
        Assert.True(viewModel.IsReadinessWarning);
        Assert.Equal(
            "External power (unclassified)",
            viewModel.TroubleshootingPowerSourceStatus);
        Assert.False(viewModel.CanControlHardware);

        client.PublishReconnecting();
        await WaitUntilAsync(() =>
            viewModel.ControlAccessStatus == "OpenBlade service isn’t running");
        Assert.Equal("Service unavailable", viewModel.ProfileStateLabel);
        Assert.Equal("Unavailable", viewModel.ActivePowerSourceLabel);
        Assert.Equal("Unavailable", viewModel.ActivePerformanceLabel);
        Assert.Equal("Unavailable", viewModel.ActiveFanModeLabel);
        Assert.Equal("Unavailable", viewModel.CurrentBatterySettingLabel);
        Assert.Equal("Unavailable", viewModel.BatteryPowerFlowLabel);
        Assert.Equal("Unavailable", viewModel.Fan1RpmValue);
        Assert.Equal("Unavailable", viewModel.Fan2RpmValue);
        Assert.Equal("Unavailable", viewModel.PerformanceSourceLabel);
        Assert.Equal("Unavailable", viewModel.FanSourceLabel);
        Assert.Equal("Unavailable", viewModel.LightingSourceLabel);
        Assert.Equal("Unavailable", viewModel.BatterySourceLabel);
        Assert.Null(viewModel.LiveReadings);
        Assert.True(viewModel.IsReadinessError);
        Assert.Equal("Unavailable", viewModel.TroubleshootingServiceStatus);
        Assert.Equal(
            "Unavailable",
            viewModel.TroubleshootingKeyboardDriverModeStatus);
    }

    [Fact]
    public async Task TemporaryDeviceProbeFailure_IsPresentedAsCheckingWithoutLosingValues()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        int completedCalls;
        LightingSettings lighting = LightingSettingsFactory.Reactive(
            new RgbColor(0, 170, 255),
            64,
            ReactiveLightingDuration.Medium);
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        baseline = baseline with
        {
            ConfirmedState = baseline.ConfirmedState! with { Lighting = lighting },
            DesiredState = baseline.DesiredState with
            {
                Lighting = new ResolvedSetting<LightingSettings>(
                    lighting,
                    SettingValueSource.TemporaryOverride),
            },
            LightingRendererOwnership = LightingRendererOwnershipState.Reactive,
        };
        completedCalls = dispatcher.CompletedCalls;
        client.Publish(baseline);
        await WaitUntilAsync(() => dispatcher.CompletedCalls > completedCalls
            && viewModel.IsConnected && viewModel.IsReadinessReady);
        string performance = viewModel.ActivePerformanceLabel;
        string fans = viewModel.ActiveFanModeLabel;
        Assert.Equal(LightingEffect.Reactive, viewModel.LightingEffectEditor);
        Assert.Equal(64, viewModel.LightingBrightnessEditor);
        Assert.False(viewModel.IsKeyboardEffectUnconfirmed);

        completedCalls = dispatcher.CompletedCalls;
        client.Publish(baseline with
        {
            Revision = 2,
            DeviceVerified = false,
            WritesBlocked = true,
            Capabilities = DeviceCapabilities.Unavailable(),
            ConfirmedState = baseline.ConfirmedState! with { Lighting = null },
            LightingRendererOwnership = LightingRendererOwnershipState.None,
            ObservationReason = DeviceObservationReason.CheckingConnection,
            Message = "Device observation is pending.",
        });
        await WaitUntilAsync(() => dispatcher.CompletedCalls > completedCalls
            && viewModel.ProfileStateLabel == "Checking laptop"
            && viewModel.PerformanceSourceLabel == "Checking laptop"
            && viewModel.FanSourceLabel == "Checking laptop"
            && viewModel.LightingSourceLabel == "Checking laptop"
            && viewModel.BatterySourceLabel == "Checking laptop");

        Assert.Equal("Checking laptop", viewModel.ControlAccessStatus);
        Assert.True(viewModel.IsReadinessChecking);
        Assert.False(viewModel.IsReadinessReady);
        Assert.False(viewModel.IsReadinessWarning);
        Assert.False(viewModel.IsReadinessError);
        Assert.False(viewModel.CanControlHardware);
        Assert.False(viewModel.CanControlLighting);
        Assert.False(viewModel.IsLightingControlUnavailable);
        Assert.False(viewModel.SetLightingCommand.CanExecute(viewModel.LightingDraft));
        Assert.Equal(performance, viewModel.ActivePerformanceLabel);
        Assert.Equal(fans, viewModel.ActiveFanModeLabel);
        Assert.Equal(LightingEffect.Reactive, viewModel.LightingEffectEditor);
        Assert.Equal(64, viewModel.LightingBrightnessEditor);
        Assert.False(viewModel.IsKeyboardEffectUnconfirmed);

        completedCalls = dispatcher.CompletedCalls;
        client.Publish(CreateStatus(verified: true, blocked: true) with
        {
            Revision = 3,
            ObservationReason = DeviceObservationReason.RefreshingControls,
            Message = "Device observation is pending.",
        });
        await WaitUntilAsync(() => dispatcher.CompletedCalls > completedCalls
            && viewModel.ControlAccessStatus == "Checking laptop");

        Assert.Equal("Checking laptop", viewModel.ProfileStateLabel);
        Assert.True(viewModel.IsReadinessChecking);
        Assert.False(viewModel.IsReadinessReady);
        Assert.False(viewModel.IsReadinessWarning);
        Assert.False(viewModel.IsReadinessError);
        Assert.False(viewModel.CanControlHardware);
        Assert.False(viewModel.CanControlLighting);
        Assert.False(viewModel.SetLightingCommand.CanExecute(viewModel.LightingDraft));
        Assert.Equal(performance, viewModel.ActivePerformanceLabel);
        Assert.Equal(fans, viewModel.ActiveFanModeLabel);

        completedCalls = dispatcher.CompletedCalls;
        client.Publish(CreateStatus(verified: false, blocked: true) with
        {
            Revision = 4,
            ObservationReason = DeviceObservationReason.CheckingConnection,
            Message = "Device observation is pending.",
        });
        await WaitUntilAsync(() => dispatcher.CompletedCalls > completedCalls
            && viewModel.ControlAccessStatus == "Checking laptop");

        Assert.Equal("Checking laptop", viewModel.ProfileStateLabel);
        Assert.True(viewModel.IsReadinessChecking);
        Assert.False(viewModel.IsReadinessReady);
        Assert.False(viewModel.IsReadinessWarning);
        Assert.False(viewModel.IsReadinessError);
        Assert.False(viewModel.CanControlHardware);
        Assert.False(viewModel.CanControlLighting);
        Assert.False(viewModel.SetLightingCommand.CanExecute(viewModel.LightingDraft));
        Assert.Equal("Checking laptop", viewModel.PerformanceSourceLabel);
        Assert.Equal("Checking laptop", viewModel.FanSourceLabel);
        Assert.Equal("Checking laptop", viewModel.LightingSourceLabel);
        Assert.Equal("Checking laptop", viewModel.BatterySourceLabel);
        Assert.Equal(performance, viewModel.ActivePerformanceLabel);
        Assert.Equal(fans, viewModel.ActiveFanModeLabel);
        completedCalls = dispatcher.CompletedCalls;
        client.Publish(CreateStatus(verified: false, blocked: true) with
        {
            Revision = 5,
            Capabilities = DeviceCapabilities.Unavailable(),
            ObservationReason = DeviceObservationReason.None,
            Message = "Checking the laptop connection after a temporary device-access failure.",
        });
        await WaitUntilAsync(() => dispatcher.CompletedCalls > completedCalls
            && viewModel.IsReadinessError);

        Assert.False(viewModel.IsReadinessChecking);
        Assert.False(viewModel.CanControlHardware);
        Assert.False(viewModel.CanRequestHardwareControl);
        Assert.False(viewModel.CanControlLighting);
        Assert.Empty(viewModel.AvailablePerformancePresets);
        Assert.Empty(viewModel.AvailableFanModes);
        Assert.False(viewModel.SetLightingCommand.CanExecute(viewModel.LightingDraft));
    }

    [Fact]
    public async Task RetainedPowerSourceRecheck_KeepsPresentationWithoutBypassingWriteBlock()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        int completedCalls;

        ServiceStatusSnapshot ready = CreateStatus(verified: true, blocked: false) with
        {
            ConfirmedState = CreateStatus(true, false).ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                Fans = FanMode.Automatic,
            },
        };
        completedCalls = dispatcher.CompletedCalls;
        client.Publish(ready);
        await WaitUntilAsync(() => dispatcher.CompletedCalls > completedCalls
            && viewModel.CanControlHardware);

        completedCalls = dispatcher.CompletedCalls;
        client.Publish(ready with
        {
            Revision = 2,
            WritesBlocked = true,
            ObservationReason = DeviceObservationReason.RetainedPowerSource,
            Message = "Power observation is pending.",
            Capabilities = DeviceCapabilities.Unavailable(),
        });
        await WaitUntilAsync(() => dispatcher.CompletedCalls > completedCalls
            && viewModel.IsReadinessWarning && !viewModel.CanControlHardware);

        Assert.False(viewModel.CanRequestHardwareControl);
        Assert.False(viewModel.IsReadinessReady);
        Assert.True(viewModel.IsReadinessWarning);
        Assert.Equal("Controls unavailable", viewModel.ControlAccessStatus);
        Assert.Equal("Controls unavailable", viewModel.ProfileStateLabel);
        Assert.True(viewModel.HasHardwareControlUnavailableMessage);
        Assert.True(viewModel.IsPerformanceVisible);
        Assert.True(viewModel.IsFanControlVisible);
        Assert.NotEmpty(viewModel.AvailablePerformancePresets);
        Assert.NotEmpty(viewModel.AvailableFanModes);
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Balanced));
        Assert.False(viewModel.SetFanModeCommand.CanExecute(FanMode.Automatic));
        Assert.False(viewModel.CanChangeBatteryProtection);
        Assert.False(viewModel.CanAdjustChargeLimit);
        Assert.False(viewModel.ToggleFullChargeCommand.CanExecute(true));

        completedCalls = dispatcher.CompletedCalls;
        client.Publish(ready with
        {
            Revision = 3,
            WritesBlocked = true,
            ObservationReason = DeviceObservationReason.None,
            Message = "The last confirmed power source is retained.",
        });
        await WaitUntilAsync(() => dispatcher.CompletedCalls > completedCalls
            && viewModel.IsReadinessWarning);

        Assert.False(viewModel.CanRequestHardwareControl);
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Balanced));
        Assert.False(viewModel.SetFanModeCommand.CanExecute(FanMode.Automatic));
        Assert.False(viewModel.CanChangeBatteryProtection);
        Assert.False(viewModel.CanAdjustChargeLimit);
        Assert.False(viewModel.ToggleFullChargeCommand.CanExecute(true));
    }

    [Fact]
    public async Task TrayDashboardChargeLimitLabelReflectsProtectionState()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();

        ServiceStatusSnapshot enabled = CreateStatus(verified: true, blocked: false);
        client.Publish(enabled);
        await WaitUntilAsync(() =>
            viewModel.TrayDashboardChargeLimitLabel == "80 %");

        client.Publish(enabled with
        {
            Revision = 2,
            ConfirmedState = enabled.ConfirmedState! with
            {
                Battery = new ConfirmedBatteryState(false, null, false),
            },
            DesiredState = enabled.DesiredState with
            {
                Battery = new DesiredBatteryState(
                    enabled.DesiredState.Battery.ConfiguredPolicy,
                    protectionEnabled: false,
                    temporaryFullCharge: false),
            },
        });
        await WaitUntilAsync(() => viewModel.TrayDashboardChargeLimitLabel == "Off");

        Assert.False(viewModel.BatteryProtectionEnabled);
    }

    [Theory]
    [InlineData("performance")]
    [InlineData("fans")]
    [InlineData("battery")]
    public async Task HardwareEditorAvailability_RemainsModelOwnedWhenAccessChangesMidWrite(
        string operation)
    {
        var client = new FakeServiceClient { BlockMutations = true };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false);
        client.Publish(initial);
        await WaitUntilAsync(() => viewModel.CanControlHardware);

        Task apply = operation switch
        {
            "performance" => Assert.IsType<AsyncRelayCommand>(
                    viewModel.SetPerformanceCommand)
                .ExecuteAsync(PerformancePreset.Performance),
            "fans" => Assert.IsType<AsyncRelayCommand>(
                    viewModel.SetFanModeCommand)
                .ExecuteAsync(FanMode.Automatic),
            "battery" => Assert.IsType<AsyncRelayCommand>(
                    viewModel.ToggleBatteryProtectionCommand)
                .ExecuteAsync(null),
            _ => throw new InvalidOperationException(),
        };
        await client.MutationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));

        if (operation == "performance")
        {
            Assert.False(viewModel.CanEditPerformance);
        }
        if (operation == "fans")
        {
            Assert.False(viewModel.CanEditFanControl);
        }
        if (operation == "battery")
        {
            Assert.False(viewModel.CanChangeBatteryProtection);
        }

        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            WritesBlocked = true,
            Message = "Controls unavailable",
        });
        await WaitUntilAsync(() => !viewModel.CanControlHardware);
        client.CompleteMutation();
        await apply;

        Assert.False(viewModel.CanEditPerformance);
        Assert.False(viewModel.CanEditFanControl);
        Assert.False(viewModel.CanChangeBatteryProtection);
    }

    [Fact]
    public async Task GenericLaptopConnectionCheck_IsPresentedAsCheckingInsteadOfMissing()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.ProfileStateLabel == "Ready");

        client.Publish(status with
        {
            Revision = status.Revision + 1,
            DeviceVerified = false,
            WritesBlocked = true,
            ObservationReason = DeviceObservationReason.CheckingConnection,
            Message = "Checking laptop connection.",
        });
        await WaitUntilAsync(() =>
            viewModel.ProfileStateLabel == "Checking laptop"
            && viewModel.PerformanceSourceLabel == "Checking laptop"
            && viewModel.FanSourceLabel == "Checking laptop"
            && viewModel.LightingSourceLabel == "Checking laptop"
            && viewModel.BatterySourceLabel == "Checking laptop");

        Assert.Equal("Checking laptop", viewModel.ControlAccessStatus);
        Assert.True(viewModel.IsReadinessChecking);
        Assert.False(viewModel.IsReadinessError);
        Assert.False(viewModel.CanControlHardware);
        Assert.False(viewModel.CanControlLighting);
        Assert.False(viewModel.SetLightingCommand.CanExecute(viewModel.LightingDraft));
        Assert.Equal("Checking laptop", viewModel.PerformanceSourceLabel);
        Assert.Equal("Checking laptop", viewModel.FanSourceLabel);
        Assert.Equal("Checking laptop", viewModel.LightingSourceLabel);
        Assert.Equal("Checking laptop", viewModel.BatterySourceLabel);
    }

    [Fact]
    public async Task AboutVersions_KeepUiVersionAndTrackConnectedServiceVersion()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(
            client,
            new RecordingDispatcher(),
            new FakeDiagnosticArchiveSaver(),
            new FakeStartupRegistration(false),
            uiVersion: "2.0.0",
            sessionAgentVersion: "1.8.0",
            installedServiceVersion: "1.6.0");
        await viewModel.StartAsync();

        Assert.Equal("2.0.0", viewModel.AboutUiVersionStatus);
        Assert.Equal("1.8.0", viewModel.AboutSessionAgentVersionStatus);
        Assert.Equal("1.6.0", viewModel.AboutServiceVersionStatus);

        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ServiceVersion = "1.9.0",
        });
        await WaitUntilAsync(() => viewModel.IsConnected);
        Assert.Equal("1.9.0", viewModel.AboutServiceVersionStatus);

        client.PublishReconnecting();
        await WaitUntilAsync(() => !viewModel.IsConnected);
        Assert.Equal("1.6.0", viewModel.AboutServiceVersionStatus);
    }

    [Fact]
    public void AboutVersions_UseUnavailableForMissingInstalledComponents()
    {
        var viewModel = new MainViewModel(
            new FakeServiceClient(),
            new RecordingDispatcher(),
            new FakeDiagnosticArchiveSaver(),
            new FakeStartupRegistration(false),
            uiVersion: "2.0.0",
            sessionAgentVersion: " ");

        Assert.Equal("Unavailable", viewModel.AboutSessionAgentVersionStatus);
    }

    [Fact]
    public async Task AboutBatteryHealth_ShowsCapacityRatioAndTracksAvailability()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        int completedCallsBeforeBaseline = dispatcher.CompletedCalls;
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() =>
            viewModel.IsConnected
            && dispatcher.CompletedCalls > completedCallsBeforeBaseline);

        Assert.Equal("Unavailable", viewModel.AboutBatteryHealthStatus);

        int notificationCount = 0;
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName == nameof(MainViewModel.AboutBatteryHealthStatus))
            {
                Interlocked.Increment(ref notificationCount);
            }
        };
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            Revision = 2,
            BatteryHealth = new BatteryHealthStatus(95_200, 90_440),
        });
        await WaitUntilAsync(() => Volatile.Read(ref notificationCount) == 1);

        Assert.Equal("95% (90.4 Wh of 95.2 Wh)", viewModel.AboutBatteryHealthStatus);

        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            Revision = 3,
            BatteryHealth = null,
        });
        await WaitUntilAsync(() => Volatile.Read(ref notificationCount) == 2);

        Assert.Equal("Unavailable", viewModel.AboutBatteryHealthStatus);
    }

    [Theory]
    [InlineData("RZ09-0409")]
    [InlineData("RZ09-0409CE53")]
    [InlineData("RZ09-0370")]
    public async Task TestedPlatformWarning_SkipsPhysicalBaselineForSourceReviewedModels(
        string modelNumber)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();

        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            FirmwareCompatibility = FirmwareCompatibilityStatus.ModelScoped,
            Firmware = new FirmwareVersions("2.02", "1.02", "Unavailable", "Unavailable", modelNumber),
            IsExperimentalDevice = true,
        });
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.False(viewModel.HasUntestedPlatformVersion);
        Assert.False(viewModel.HasIncompatibleFirmware);
        Assert.Empty(viewModel.DashboardTestedPlatformWarningMessage);
        Assert.Empty(viewModel.AboutTestedPlatformWarningMessage);
    }

    [Fact]
    public async Task TestedPlatformWarning_TracksFirmwareAndHardwareMismatches()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();

        ServiceStatusSnapshot stable = CreateStatus(verified: true, blocked: false) with
        {
            FirmwareCompatibility = FirmwareCompatibilityStatus.Tested,
            Firmware = new FirmwareVersions(
                "3.01",
                "1.04",
                "1.6.0.0",
                "98.3.5c.40.3d",
                "RZ09-0581"),
        };
        client.Publish(stable);
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.False(viewModel.HasUntestedPlatformVersion);
        Assert.Equal("", viewModel.DashboardTestedPlatformWarningMessage);

        client.Publish(stable with
        {
            Revision = stable.Revision + 1,
            Firmware = stable.Firmware! with { McuVersion = "1.8.0.0" },
        });
        await WaitUntilAsync(() => viewModel.HasUntestedPlatformVersion);

        Assert.False(viewModel.HasIncompatibleFirmware);
        Assert.Equal(
            "Untested platform configuration",
            viewModel.PlatformCompatibilityWarningTitle);
        Assert.Equal(
            "OpenBlade has not tested this configuration: MCU 1.08.",
            viewModel.DashboardTestedPlatformWarningMessage);
        Assert.Contains(
            "Controls remain available, but behavior may differ from the tested configuration.",
            viewModel.AboutTestedPlatformWarningMessage,
            StringComparison.Ordinal);

        client.Publish(stable with
        {
            Revision = stable.Revision + 2,
            FirmwareCompatibility = FirmwareCompatibilityStatus.ModelScoped,
            Firmware = stable.Firmware! with { BiosVersion = "99.99" },
        });
        await WaitUntilAsync(() =>
            viewModel.DashboardTestedPlatformWarningMessage.Contains(
                "BIOS 99.99",
                StringComparison.Ordinal));

        Assert.True(viewModel.IsConnected);
        Assert.False(viewModel.HasIncompatibleFirmware);
        Assert.Equal(
            "Untested platform configuration",
            viewModel.PlatformCompatibilityWarningTitle);
        Assert.NotEqual("Incompatible firmware", viewModel.PerformanceSourceLabel);

        client.Publish(stable with
        {
            Revision = stable.Revision + 3,
            DeviceVerified = false,
            WritesBlocked = true,
            FirmwareCompatibility = FirmwareCompatibilityStatus.ModelScoped,
            Firmware = stable.Firmware! with { McuVersion = "Unavailable" },
        });
        await WaitUntilAsync(() =>
            viewModel.AboutTestedPlatformWarningMessage.Contains(
                "Laptop controls are currently unavailable",
                StringComparison.Ordinal));

        Assert.DoesNotContain(
            "Controls remain available",
            viewModel.AboutTestedPlatformWarningMessage,
            StringComparison.Ordinal);

        client.Publish(stable with
        {
            Revision = stable.Revision + 4,
            DeviceVerified = false,
            WritesBlocked = true,
            FirmwareCompatibility = FirmwareCompatibilityStatus.UntestedBlocked,
            Firmware = stable.Firmware! with { BiosVersion = "3.02" },
        });
        await WaitUntilAsync(() =>
            viewModel.BatterySourceLabel == "Incompatible firmware");

        Assert.Equal("Incompatible firmware", viewModel.PlatformCompatibilityWarningTitle);
        Assert.Equal("Incompatible firmware", viewModel.ProfileStateLabel);
        Assert.Equal("Incompatible firmware", viewModel.ControlAccessStatus);
        Assert.Equal("Incompatible firmware", viewModel.PerformanceSourceLabel);
        Assert.Equal("Incompatible firmware", viewModel.FanSourceLabel);
        Assert.Equal("Incompatible firmware", viewModel.LightingSourceLabel);
        Assert.Equal("Incompatible firmware", viewModel.BatterySourceLabel);
        Assert.Equal("Incompatible firmware", viewModel.TroubleshootingControlsStatus);
        Assert.Contains(
            "found a supported laptop with incompatible firmware",
            viewModel.LightingControlUnavailableMessage,
            StringComparison.Ordinal);
        Assert.True(viewModel.IsReadinessWarning);
        Assert.False(viewModel.IsReadinessError);
        Assert.DoesNotContain(
            "Laptop not found",
            string.Join(
                '|',
                viewModel.ProfileStateLabel,
                viewModel.ControlAccessStatus,
                viewModel.PerformanceSourceLabel,
                viewModel.FanSourceLabel,
                viewModel.LightingSourceLabel,
                viewModel.BatterySourceLabel),
            StringComparison.Ordinal);

        client.Publish(stable with
        {
            Revision = stable.Revision + 5,
            DeviceVerified = false,
            WritesBlocked = true,
            AllowUntestedFirmware = true,
            FirmwareCompatibility = FirmwareCompatibilityStatus.UntestedAllowed,
            Firmware = stable.Firmware! with { BiosVersion = "3.02" },
        });
        await WaitUntilAsync(() => viewModel.AllowUntestedFirmware);

        Assert.DoesNotContain(
            "unless you enable the firmware override",
            viewModel.LightingControlUnavailableMessage,
            StringComparison.Ordinal);
        Assert.Contains(
            "find a supported laptop",
            viewModel.LightingControlUnavailableMessage,
            StringComparison.Ordinal);

        client.Publish(stable with
        {
            Revision = stable.Revision + 6,
            DeviceVerified = false,
            FirmwareCompatibility = FirmwareCompatibilityStatus.Unknown,
            Firmware = stable.Firmware! with { ModelNumber = "RZ09-9999ABC" },
        });
        await WaitUntilAsync(() =>
            viewModel.PlatformCompatibilityWarningTitle == "Incompatible hardware");

        Assert.Equal("RZ09-9999ABC", viewModel.AboutDetectedLaptopStatus);
        Assert.Equal(
            "OpenBlade has not tested this configuration: Model RZ09-9999ABC.",
            viewModel.DashboardTestedPlatformWarningMessage);

        client.Publish(stable with
        {
            Revision = stable.Revision + 7,
            Firmware = new FirmwareVersions(
                "2.02",
                "1.09",
                "1.9.0.0",
                "Unavailable",
                RazerBladeModelCatalog.Rz090528ModelNumber),
        });
        await WaitUntilAsync(() =>
            viewModel.AboutDetectedLaptopStatus == "Razer Blade 16 (2025), RZ09-0528");

        Assert.Equal("VID 1532 · PID 02C6", viewModel.TroubleshootingUsbDeviceStatus);
        Assert.False(viewModel.HasUntestedPlatformVersion);
        Assert.Equal(string.Empty, viewModel.DashboardTestedPlatformWarningMessage);

        // Two USB products share this number, and status does not say which one it is.
        client.Publish(stable with
        {
            Revision = stable.Revision + 8,
            Firmware = stable.Firmware! with { ModelNumber = "RZ09-0238" },
        });
        await WaitUntilAsync(() =>
            viewModel.AboutDetectedLaptopStatus == "Razer Blade 15 Advanced (2018), RZ09-0238");
        Assert.Equal("Unavailable", viewModel.TroubleshootingUsbDeviceStatus);
    }

    [Fact]
    public async Task Command_SendsTypedTemporaryOverrideAndDisplaysOperationResult()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Blocked,
                "Intent stored without hardware application."),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanControlHardware);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);

        Assert.Equal(1, client.MutationCalls);
        Assert.Equal(["performance:Performance"], client.MutationOperations);
        Assert.Equal(PerformancePreset.Performance, client.PerformanceOverride!.Value);
        Assert.Equal(OverrideLifetime.UntilPowerSourceChange, client.PerformanceOverride.Lifetime);
        Assert.Equal("Intent stored without hardware application.", viewModel.OperationStatusMessage);
        Assert.Equal(
            "OpenBlade saved the change, but the laptop has not applied it.",
            viewModel.OperationFeedbackMessage);
        Assert.True(viewModel.HasOperationFeedback);
        Assert.False(viewModel.HasTroubleshootingRecentError);
        Assert.Empty(viewModel.TroubleshootingRecentErrorStatus);
    }

    [Fact]
    public async Task TroubleshootingRecentError_TracksFailuresAndClearsAfterSuccess()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Failed,
                "Firmware rejected the request."),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        var changed = new List<string?>();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName);
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanControlHardware);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);

        Assert.True(viewModel.HasTroubleshootingRecentError);
        Assert.Equal("Firmware rejected the request", viewModel.TroubleshootingRecentErrorStatus);
        Assert.Contains(nameof(MainViewModel.TroubleshootingRecentErrorStatus), changed);
        Assert.Contains(nameof(MainViewModel.HasTroubleshootingRecentError), changed);

        client.NextResult = new ControlOperationResult(ControlOperationStatus.Applied, "Applied");
        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Silent);

        Assert.False(viewModel.HasTroubleshootingRecentError);
        Assert.Empty(viewModel.TroubleshootingRecentErrorStatus);
    }

    [Fact]
    public async Task ActiveProfileCommand_AlwaysUsesPowerSourceScopedOverride()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanControlHardware);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetPerformanceCommand)
            .ExecuteAsync(PerformancePreset.Performance);

        Assert.Equal(
            OverrideLifetime.UntilPowerSourceChange,
            client.PerformanceOverride!.Lifetime);
        Assert.Empty(viewModel.OperationFeedbackMessage);
        Assert.False(viewModel.HasOperationFeedback);
    }

    [Fact]
    public async Task ThermalCommands_KeepPerformanceIntentAndFanTargetsEditableDuringManualFans()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false) with
        {
            ConfirmedState = CreateStatus(true, false).ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                Fans = FanMode.Maximum,
            },
        };
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.SelectedFanMode == FanMode.Maximum);

        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Silent));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Balanced));
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Performance));
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Maximum));
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Fixed));
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.ManualCurve));
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Automatic));
    }

    [Fact]
    public async Task GenericManualReadback_AllowsDirectFixedAndManualCurveChanges()
    {
        var client = new FakeServiceClient();
        var time = new MutableTimeProvider(
            new DateTimeOffset(2026, 8, 21, 12, 0, 0, TimeSpan.Zero));
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(
            client,
            dispatcher,
            time);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        var curve = new FanControlSettings(
            FanMode.ManualCurve,
            3700,
            ManualFanCurve.Default);
        client.Publish(baseline with
        {
            DesiredState = baseline.DesiredState with
            {
                Fans = new ResolvedSetting<FanMode>(
                    FanMode.ManualCurve,
                    SettingValueSource.TemporaryOverride),
                FanControl = curve,
            },
            FanOverride = new ManualOverride<FanMode>(
                FanMode.ManualCurve,
                OverrideLifetime.UntilPowerSourceChange),
            FanControlOverride = curve,
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = null,
                Fans = FanMode.Maximum,
            },
        });
        await WaitUntilAsync(() => viewModel.SelectedFanMode == FanMode.ManualCurve);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetFanModeCommand)
            .ExecuteAsync(FanMode.Fixed);

        Assert.Equal(FanMode.Fixed, viewModel.SelectedFanMode);
        Assert.Equal(FanMode.Fixed, client.LastFanControlSettings!.Mode);

        var fixedSettings = new FanControlSettings(
            FanMode.Fixed,
            3700,
            ManualFanCurve.Default);
        await PublishAndWaitForFanControlPresentationAsync(
            client,
            dispatcher,
            viewModel,
            baseline with
            {
                Revision = baseline.Revision + 1,
                Message = "Fixed fan readback applied",
                DesiredState = baseline.DesiredState with
                {
                    Fans = new ResolvedSetting<FanMode>(
                        FanMode.Fixed,
                        SettingValueSource.TemporaryOverride),
                    FanControl = fixedSettings,
                },
                FanOverride = new ManualOverride<FanMode>(
                    FanMode.Fixed,
                    OverrideLifetime.UntilPowerSourceChange),
                FanControlOverride = fixedSettings,
                ConfirmedState = baseline.ConfirmedState! with
                {
                    Performance = null,
                    Fans = FanMode.Maximum,
                },
            });

        Assert.Equal(FanMode.Fixed, viewModel.SelectedFanMode);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetFanModeCommand)
            .ExecuteAsync(FanMode.ManualCurve);

        await PublishAndWaitForFanControlPresentationAsync(
            client,
            dispatcher,
            viewModel,
            baseline with
            {
                Revision = baseline.Revision + 2,
                Message = "Lagging fixed fan readback",
                DesiredState = baseline.DesiredState with
                {
                    Fans = new ResolvedSetting<FanMode>(
                        FanMode.Fixed,
                        SettingValueSource.TemporaryOverride),
                    FanControl = fixedSettings,
                },
                FanOverride = new ManualOverride<FanMode>(
                    FanMode.Fixed,
                    OverrideLifetime.UntilPowerSourceChange),
                FanControlOverride = fixedSettings,
                ConfirmedState = baseline.ConfirmedState! with
                {
                    Performance = null,
                    Fans = FanMode.Maximum,
                },
            });

        Assert.Equal(FanMode.ManualCurve, viewModel.SelectedFanMode);
        Assert.Equal(FanMode.ManualCurve, client.LastFanControlSettings!.Mode);

        await PublishAndWaitForFanControlPresentationAsync(
            client,
            dispatcher,
            viewModel,
            baseline with
            {
                Revision = baseline.Revision + 3,
                Message = "Manual fan readback caught up",
                DesiredState = baseline.DesiredState with
                {
                    Fans = new ResolvedSetting<FanMode>(
                        FanMode.ManualCurve,
                        SettingValueSource.TemporaryOverride),
                    FanControl = curve,
                },
                FanOverride = new ManualOverride<FanMode>(
                    FanMode.ManualCurve,
                    OverrideLifetime.UntilPowerSourceChange),
                FanControlOverride = curve,
                ConfirmedState = baseline.ConfirmedState! with
                {
                    Performance = null,
                    Fans = FanMode.Maximum,
                },
            });

        Assert.Equal(FanMode.ManualCurve, viewModel.SelectedFanMode);

        await PublishAndWaitForFanControlPresentationAsync(
            client,
            dispatcher,
            viewModel,
            baseline with
            {
                Revision = baseline.Revision + 4,
                Message = "Later fixed fan readback",
                DesiredState = baseline.DesiredState with
                {
                    Fans = new ResolvedSetting<FanMode>(
                        FanMode.Fixed,
                        SettingValueSource.TemporaryOverride),
                    FanControl = fixedSettings,
                },
                FanOverride = new ManualOverride<FanMode>(
                    FanMode.Fixed,
                    OverrideLifetime.UntilPowerSourceChange),
                FanControlOverride = fixedSettings,
                ConfirmedState = baseline.ConfirmedState! with
                {
                    Performance = null,
                    Fans = FanMode.Maximum,
                },
            });

        Assert.Equal(FanMode.Fixed, viewModel.SelectedFanMode);
    }

    [Fact]
    public async Task FanControlSelection_StaysRequestedDuringInFlightStaleStatus()
    {
        var client = new FakeServiceClient { BlockMutations = true };
        var time = new MutableTimeProvider(
            new DateTimeOffset(2026, 8, 21, 12, 0, 0, TimeSpan.Zero));
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(
            client,
            dispatcher,
            time);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.CanControlHardware);

        Task apply = Assert.IsType<AsyncRelayCommand>(viewModel.SetFanModeCommand)
            .ExecuteAsync(FanMode.ManualCurve);
        await client.MutationStarted.Task.WaitAsync(TimeSpan.FromSeconds(2));
        FanControlSettings requested = Assert.IsType<FanControlSettings>(
            client.LastFanControlSettings);
        var laggingSettings = new FanControlSettings(
            FanMode.Fixed,
            3700,
            ManualFanCurve.Default);

        await PublishAndWaitForFanControlPresentationAsync(
            client,
            dispatcher,
            viewModel,
            baseline with
            {
                Revision = baseline.Revision + 1,
                Message = "Stale status during fan mutation",
                DesiredState = baseline.DesiredState with
                {
                    Fans = new ResolvedSetting<FanMode>(
                        FanMode.Fixed,
                        SettingValueSource.TemporaryOverride),
                    FanControl = laggingSettings,
                },
                FanControlOverride = laggingSettings,
            });

        Assert.True(viewModel.IsFanControlOperationInProgress);
        Assert.Equal(FanMode.ManualCurve, viewModel.SelectedFanMode);
        Assert.Equal(requested, viewModel.CurrentFanControlSettings);

        client.CompleteMutation();
        await apply;

        Assert.False(viewModel.IsFanControlOperationInProgress);
        Assert.Equal(requested, viewModel.CurrentFanControlSettings);
    }

    [Fact]
    public async Task FanControlSelection_ReleasesAfterReadbackGracePeriod()
    {
        var client = new FakeServiceClient();
        var time = new MutableTimeProvider(
            new DateTimeOffset(2026, 8, 21, 12, 0, 0, TimeSpan.Zero));
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(
            client,
            dispatcher,
            time);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.CanControlHardware);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetFanModeCommand)
            .ExecuteAsync(FanMode.ManualCurve);

        var laggingSettings = new FanControlSettings(
            FanMode.Fixed,
            3700,
            ManualFanCurve.Default);
        ServiceStatusSnapshot lagging = baseline with
        {
            Revision = baseline.Revision + 1,
            Message = "Lagging fan status",
            DesiredState = baseline.DesiredState with
            {
                Fans = new ResolvedSetting<FanMode>(
                    FanMode.Fixed,
                    SettingValueSource.TemporaryOverride),
                FanControl = laggingSettings,
            },
            FanControlOverride = laggingSettings,
        };
        await PublishAndWaitForFanControlPresentationAsync(
            client,
            dispatcher,
            viewModel,
            lagging);
        Assert.Equal(FanMode.ManualCurve, viewModel.SelectedFanMode);
        Assert.Equal(
            client.LastFanControlSettings,
            viewModel.CurrentFanControlSettings);

        time.Advance(TimeSpan.FromSeconds(3));
        await PublishAndWaitForFanControlPresentationAsync(
            client,
            dispatcher,
            viewModel,
            lagging with
            {
                Revision = baseline.Revision + 2,
                Message = "Fan readback hold expired",
            });

        Assert.Equal(FanMode.Fixed, viewModel.SelectedFanMode);
        Assert.Equal(laggingSettings, viewModel.CurrentFanControlSettings);
    }

    [Fact]
    public async Task FanControlSelection_ReleasesWhenPowerSourceChanges()
    {
        var client = new FakeServiceClient();
        var time = new MutableTimeProvider(
            new DateTimeOffset(2026, 8, 21, 12, 0, 0, TimeSpan.Zero));
        await using var viewModel = new MainViewModel(
            client,
            new RecordingDispatcher(),
            time);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline);
        await WaitUntilAsync(() => viewModel.CanControlHardware);

        await Assert.IsType<AsyncRelayCommand>(viewModel.SetFanModeCommand)
            .ExecuteAsync(FanMode.ManualCurve);

        client.Publish(baseline with
        {
            Revision = baseline.Revision + 1,
            ActivePowerSource = PowerSource.Battery,
            DesiredState = baseline.DesiredState with
            {
                Fans = new ResolvedSetting<FanMode>(
                    FanMode.Automatic,
                    SettingValueSource.PowerProfile),
                FanControl = FanControlSettings.Default,
            },
        });
        await WaitUntilAsync(() => viewModel.ActivePowerSource == PowerSource.Battery);

        Assert.Equal(FanMode.Automatic, viewModel.SelectedFanMode);
    }

    [Fact]
    public async Task DeviceFanRangeConstrainsLoadedAndEditedManualCurvePoints()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        DeviceCapabilities capabilities = DeviceCapabilities.SafeTargetDefaults() with
        {
            FanSpeedRange = new FanSpeedRange(2000, 5000, 100),
        };
        client.Publish(CreateStatus(
            verified: true,
            blocked: false,
            capabilities: capabilities));
        await WaitUntilAsync(() => viewModel.FixedFanSpeedMaximumRpm == 5000);

        Assert.All(
            viewModel.CpuFanCurveEditorPoints.Concat(
                viewModel.GpuFanCurveEditorPoints),
            point => Assert.InRange(point.SpeedRpm, 2000, 5000));

        FanCurveEditorPoint last = viewModel.CpuFanCurveEditorPoints[^1];
        viewModel.UpdateFanCurvePoint(last, 5400);

        Assert.Equal(5000, viewModel.CpuFanCurveEditorPoints[^1].SpeedRpm);
        Assert.Equal(5000, viewModel.CurrentFanControlSettings.ManualCurve.Cpu[^1].SpeedRpm);
    }

    [Fact]
    public async Task PerformanceIntent_RemainsEditableWhenMaximumIsEffectiveButNotConfirmed()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status with
        {
            DesiredState = status.DesiredState with
            {
                Fans = new ResolvedSetting<FanMode>(
                    FanMode.Maximum,
                    SettingValueSource.TemporaryOverride),
            },
        });
        await WaitUntilAsync(() => viewModel.SelectedFanMode == FanMode.Maximum);

        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Performance));
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Automatic));
    }

    [Fact]
    public async Task MaximumFans_RemainAvailableAcrossAcPerformanceIntents()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false) with
        {
            ConfirmedState = CreateStatus(true, false).ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                Fans = FanMode.Automatic,
            },
        };
        client.Publish(status);
        await WaitUntilAsync(() => viewModel.SetFanModeCommand.CanExecute(FanMode.Maximum));

        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Maximum));

        client.Publish(status with
        {
            Revision = status.Revision + 1,
            Message = "Performance active",
            DesiredState = status.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Performance,
                    SettingValueSource.PowerProfile),
            },
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "Performance active");

        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Maximum));
    }

    [Fact]
    public async Task MaximumFans_RemainAvailableWhenCachedThermalStateIsUnavailable()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status with { ConfirmedState = null });
        await WaitUntilAsync(() => viewModel.CanControlHardware);

        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Maximum));
        Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Automatic));
    }

    [Fact]
    public async Task ClearManualOverrides_WithNoOverrides_IsIdempotent()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: false, blocked: true));
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.True(viewModel.ClearManualOverridesCommand.CanExecute(null));
        await Assert.IsType<AsyncRelayCommand>(viewModel.ClearManualOverridesCommand)
            .ExecuteAsync(null);

        Assert.Equal(0, client.MutationCalls);
        Assert.Empty(client.MutationOperations);
        Assert.Null(client.PerformanceOverride);
        Assert.Null(client.FanOverride);
        Assert.Null(client.LightingOverride);
        Assert.Equal("Manual overrides cleared.", viewModel.OperationStatusMessage);
    }

    [Fact]
    public async Task ClearManualOverrides_ClearsOnlyActiveSubsystems()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            PerformanceOverride = new ManualOverride<PerformancePreset>(
                PerformancePreset.Performance,
                OverrideLifetime.Persistent),
            FanOverride = new ManualOverride<FanMode>(
                FanMode.Maximum,
                OverrideLifetime.UntilPowerSourceChange),
        });
        await WaitUntilAsync(() =>
            viewModel.PerformanceOverride is not null
            && viewModel.FanOverride is not null);

        await Assert.IsType<AsyncRelayCommand>(viewModel.ClearManualOverridesCommand)
            .ExecuteAsync(null);

        Assert.Equal(2, client.MutationCalls);
        Assert.Equal(["performance:<clear>", "fans:<clear>"], client.MutationOperations);
        Assert.Null(client.PerformanceOverride);
        Assert.Null(client.FanOverride);
        Assert.Null(client.LightingOverride);
        Assert.Equal("Manual overrides cleared.", viewModel.OperationStatusMessage);
    }

    // Performance clears before fans, so under manual fans the service stores
    // the profile preset, or a shared selector on battery blocks the preset
    // write, and the fan clear applies it once. That clear counts as restored
    // only when the service then confirms the performance it wants.
    [Theory]
    [InlineData(ControlOperationStatus.Stored, true)]
    [InlineData(ControlOperationStatus.Stored, false)]
    [InlineData(ControlOperationStatus.Blocked, true)]
    [InlineData(ControlOperationStatus.Blocked, false)]
    public async Task ClearManualOverrides_StoredPerformanceIsRestoredByAppliedFanClear(
        ControlOperationStatus performanceStatus,
        bool confirmed)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status with
        {
            PerformanceOverride = new ManualOverride<PerformancePreset>(
                PerformancePreset.Performance,
                OverrideLifetime.UntilPowerSourceChange),
            FanOverride = new ManualOverride<FanMode>(
                FanMode.Fixed,
                OverrideLifetime.UntilPowerSourceChange),
        });
        await WaitUntilAsync(() =>
            viewModel.PerformanceOverride is not null
            && viewModel.FanOverride is not null);
        client.MutationResults.Enqueue(new ControlOperationResult(
            performanceStatus,
            performanceStatus == ControlOperationStatus.Stored
                ? "Performance intent stored; it applies when fans return to Automatic."
                : "Performance override was cleared. Hardware result: Performance changes require Automatic fan mode."));
        client.MutationResults.Enqueue(new ControlOperationResult(
            ControlOperationStatus.Applied,
            "Fans returned to Automatic."));
        PerformancePreset desired = status.DesiredState.Performance.Value;
        client.GetStatusResponse = status with
        {
            ConfirmedState = status.ConfirmedState! with
            {
                Performance = confirmed ? desired : PerformancePreset.Performance,
            },
        };

        await Assert.IsType<AsyncRelayCommand>(viewModel.ClearManualOverridesCommand)
            .ExecuteAsync(null);

        Assert.Equal(["performance:<clear>", "fans:<clear>"], client.MutationOperations);
        Assert.Equal(
            confirmed
                ? "Manual overrides cleared."
                : "Manual overrides cleared; hardware restoration was not applied for performance.",
            viewModel.OperationStatusMessage);
    }

    [Fact]
    public async Task ClearManualOverrides_ReportsUnavailableRestorationForActiveLighting()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Blocked,
                "Lighting unavailable."),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: false, blocked: true) with
        {
            LightingOverride = new ManualOverride<LightingSettings>(
                ProfileDefaults.CreateSafeDefaults().Battery.Lighting,
                OverrideLifetime.Persistent),
        });
        await WaitUntilAsync(() => viewModel.LightingOverride is not null);

        await Assert.IsType<AsyncRelayCommand>(viewModel.ClearManualOverridesCommand)
            .ExecuteAsync(null);

        Assert.Equal(1, client.MutationCalls);
        Assert.Equal(["lighting:<clear>"], client.MutationOperations);
        Assert.Null(client.LightingOverride);
        Assert.Equal(
            "Manual overrides cleared; hardware restoration was not applied for lighting.",
            viewModel.OperationStatusMessage);
    }

    [Fact]
    public async Task FullChargeCommand_TogglesActiveOverrideOff()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ConfirmedState = new ConfirmedDeviceState(
                null,
                null,
                new ConfirmedBatteryState(true, 80, true),
                null),
            FullChargeOverride = true,
        });
        await WaitUntilAsync(() => viewModel.FullChargeOverride);

        await Assert.IsType<AsyncRelayCommand>(viewModel.ToggleFullChargeCommand)
            .ExecuteAsync(viewModel.EnableFullChargeOverride);

        Assert.False(client.FullChargeEnabled);
        Assert.Equal("Cancel charge to 100%", viewModel.FullChargeActionLabel);
    }

    [Fact]
    public async Task FullChargeCommand_CannotEnableWhileOnBattery()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ActivePowerSource = PowerSource.Battery,
        });
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.False(viewModel.ToggleFullChargeCommand.CanExecute(null));
    }

    [Theory]
    [InlineData(PowerSource.PluggedIn, true)]
    [InlineData(PowerSource.UsbC, true)]
    [InlineData(PowerSource.Battery, false)]
    [InlineData(PowerSource.ExternalUnknown, false)]
    public async Task FullChargeCommand_EnablesOnlyOnConfirmedExternalPower(
        PowerSource source,
        bool expected)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            ActivePowerSource = source,
        });
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.Equal(expected, viewModel.ToggleFullChargeCommand.CanExecute(true));
    }

    [Fact]
    public async Task FullChargeCommand_DisallowsCancellationWhenHardwareWritesAreBlocked()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: true) with
        {
            ConfirmedState = new ConfirmedDeviceState(
                null,
                null,
                new ConfirmedBatteryState(true, 80, true),
                null),
            FullChargeOverride = true,
        });
        await WaitUntilAsync(() => viewModel.FullChargeOverride);

        Assert.False(viewModel.ToggleFullChargeCommand.CanExecute(null));
        await Assert.IsType<AsyncRelayCommand>(viewModel.ToggleFullChargeCommand)
            .ExecuteAsync(null);

        Assert.Null(client.FullChargeEnabled);
    }

    [Theory]
    [InlineData(false, false, true)]
    [InlineData(true, true, true)]
    [InlineData(true, false, false)]
    public async Task Command_DoesNotRunWhenUnavailableBlockedOrUnsupported(
        bool verified,
        bool writesBlocked,
        bool capabilityIncludesPerformance)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        DeviceCapabilities capabilities = capabilityIncludesPerformance
            ? DeviceCapabilities.SafeTargetDefaults()
            : new DeviceCapabilities(
                new HashSet<PerformancePreset> { PerformancePreset.Balanced },
                new HashSet<FanMode> { FanMode.Automatic },
                new HashSet<LightingEffect> { LightingEffect.Off },
                ChargeLimits(), true, true);
        client.Publish(CreateStatus(
            verified,
            writesBlocked,
            capabilities: capabilities));
        await WaitUntilAsync(() => viewModel.IsConnected);

        AsyncRelayCommand command = Assert.IsType<AsyncRelayCommand>(
            viewModel.SetPerformanceCommand);
        Assert.False(command.CanExecute(PerformancePreset.Performance));
        await command.ExecuteAsync(PerformancePreset.Performance);

        Assert.Equal(0, client.MutationCalls);
        Assert.NotEqual("Applied", viewModel.OperationStatusMessage);
    }

    [Fact]
    public async Task AsyncCommand_PreventsReentrancyUntilOperationCompletes()
    {
        var client = new FakeServiceClient { BlockMutations = true };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false);
        client.Publish(status with
        {
            ConfirmedState = status.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                Fans = FanMode.Automatic,
            },
        });
        await WaitUntilAsync(() => viewModel.CanControlHardware);
        AsyncRelayCommand command = Assert.IsType<AsyncRelayCommand>(
            viewModel.SetFanModeCommand);

        Task first = command.ExecuteAsync(FanMode.Maximum);
        await client.MutationStarted.Task;
        Task second = command.ExecuteAsync(FanMode.Maximum);

        Assert.False(command.CanExecute(FanMode.Maximum));
        Assert.Equal(1, client.MutationCalls);
        client.CompleteMutation();
        await Task.WhenAll(first, second);
        Assert.True(command.CanExecute(FanMode.Maximum));
    }

    [Fact]
    public async Task DisposeAsync_CancelsWatchAndInFlightCommand()
    {
        var client = new FakeServiceClient { BlockMutations = true };
        var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.CanControlHardware);
        AsyncRelayCommand command = Assert.IsType<AsyncRelayCommand>(
            viewModel.SetPerformanceCommand);
        Task running = command.ExecuteAsync(PerformancePreset.Performance);
        await client.MutationStarted.Task;

        await viewModel.DisposeAsync();
        await running;

        Assert.True(client.WatchCanceled);
        Assert.True(client.MutationCanceled);
        Assert.False(command.CanExecute(PerformancePreset.Performance));
    }

    [Fact]
    public async Task StreamCompletion_RetainsLastSnapshotButDisablesCommands()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        int beforePublication = dispatcher.CompletedCalls;
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            DesiredState = CreateStatus(true, false).DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Performance,
                    SettingValueSource.PowerProfile),
            },
        });
        await WaitUntilAsync(() =>
            dispatcher.CompletedCalls > beforePublication
            && viewModel.SelectedPerformance == PerformancePreset.Performance);

        int beforeDisconnect = dispatcher.CompletedCalls;
        client.CompleteWatch();
        // IsConnected changes before the rest of the dispatcher-owned state.
        await WaitUntilAsync(() =>
            dispatcher.CompletedCalls > beforeDisconnect && !viewModel.IsConnected);

        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);
        Assert.Equal("Service disconnected", viewModel.ConnectionStatus);
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Balanced));
    }

    [Fact]
    public async Task ProtocolMismatch_DisablesCommandsAndShowsRepairAction()
    {
        var client = new FakeServiceClient
        {
            WatchFailure = new IpcProtocolVersionMismatchException(53, 51),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());

        await viewModel.StartAsync();
        await WaitUntilAsync(() =>
            viewModel.ConnectionStatus.Contains("Update or repair", StringComparison.Ordinal));

        Assert.False(viewModel.IsConnected);
        Assert.True(viewModel.IsReadOnly);
        Assert.False(viewModel.CanControlHardware);
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Balanced));
    }

    [Fact]
    public async Task InactiveSessionStatusStaysConnectedAndRestoresControl()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: false) with
        {
            Revision = 10,
            ControlAccess = SessionControlAccess.InactiveSession,
        };

        client.Publish(status);
        await WaitUntilAsync(() =>
            viewModel.ControlAccessStatus == "Another user is controlling OpenBlade");

        Assert.True(viewModel.IsConnected);
        Assert.False(viewModel.CanControlHardware);

        client.Publish(status with
        {
            Revision = 11,
            ControlAccess = SessionControlAccess.Active,
            Message = "Ready",
        });
        await WaitUntilAsync(() =>
            viewModel.ControlAccessStatus == "Ready"
            && viewModel.CanControlHardware);

        Assert.True(viewModel.IsConnected);
    }

    [Fact]
    public async Task InactiveSessionObservationRefreshesAccessBeforeHardwareObservation()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot inactive = CreateStatus(verified: true, blocked: false) with
        {
            Revision = 10,
            ControlAccess = SessionControlAccess.InactiveSession,
        };
        ServiceStatusSnapshot active = inactive with
        {
            ControlAccess = SessionControlAccess.Active,
            Message = "Ready",
        };
        client.Publish(inactive);
        await WaitUntilAsync(() =>
            viewModel.ControlAccessStatus == "Another user is controlling OpenBlade");
        client.GetStatusResponse = active;

        await viewModel.ObserveStateAsync(CancellationToken.None);

        Assert.Equal(1, client.GetStatusCalls);
        Assert.Equal(0, client.ObservationCalls);
        Assert.True(viewModel.CanControlHardware);
        Assert.Equal("Ready", viewModel.ControlAccessStatus);

        client.PendingObservation = new TaskCompletionSource<ServiceStatusSnapshot>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        client.PendingObservation.SetResult(active with { Revision = 11 });

        await viewModel.ObserveStateAsync(CancellationToken.None);

        Assert.Equal(1, client.ObservationCalls);
    }

    [Fact]
    public async Task ReconnectingUpdate_RetainsLastSnapshotAndCommandsDuringGrace()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            DesiredState = CreateStatus(true, false).DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Performance,
                    SettingValueSource.PowerProfile),
            },
        });
        await WaitUntilAsync(() =>
            viewModel.IsConnected
            && viewModel.SelectedPerformance == PerformancePreset.Performance);

        client.PublishReconnecting();
        await WaitUntilAsync(() =>
            viewModel.IsConnected
            && viewModel.ConnectionStatus == "Reconnecting to service");

        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);
        Assert.Equal("Reconnecting to service", viewModel.ConnectionStatus);
        Assert.Equal("Ready", viewModel.ProfileStateLabel);
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Balanced));
    }

    [Fact]
    public async Task ReconnectingUpdate_DisconnectsWhenGraceExpiresWithoutRecovery()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: true, blocked: false) with
        {
            DesiredState = CreateStatus(true, false).DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Performance,
                    SettingValueSource.PowerProfile),
            },
        });
        await WaitUntilAsync(() =>
            viewModel.IsConnected
            && viewModel.SelectedPerformance == PerformancePreset.Performance);

        client.PublishReconnecting();
        await WaitUntilAsync(() =>
            !viewModel.IsConnected
            && viewModel.ConnectionStatus == "Reconnecting to service");

        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);
        Assert.False(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Balanced));
    }

    [Fact]
    public async Task ReconnectingUpdate_DoesNotDisconnectWhenServiceRecoversDuringGrace()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot initial = CreateStatus(verified: true, blocked: false) with
        {
            DesiredState = CreateStatus(true, false).DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Performance,
                    SettingValueSource.PowerProfile),
            },
        };
        client.Publish(initial);
        await WaitUntilAsync(() =>
            viewModel.IsConnected
            && viewModel.SelectedPerformance == PerformancePreset.Performance);

        client.PublishReconnecting();
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "Reconnecting to service");
        client.Publish(initial with
        {
            Revision = initial.Revision + 1,
            Message = "Ready after reconnect.",
        });
        await WaitUntilAsync(() => viewModel.ConnectionStatus == "Ready after reconnect.");
        await Task.Delay(TimeSpan.FromSeconds(1));

        Assert.True(viewModel.IsConnected);
        Assert.Equal("Ready", viewModel.ProfileStateLabel);
        Assert.True(viewModel.SetPerformanceCommand.CanExecute(PerformancePreset.Balanced));
    }

    [Fact]
    public async Task Theme_RetainsLightDarkAndWindowsFollowingBehavior()
    {
        await using var viewModel = new MainViewModel(
            new FakeServiceClient(),
            new RecordingDispatcher());

        viewModel.Theme = ThemePreference.Dark;

        Assert.Equal(ThemePreference.Dark, viewModel.Theme);
        Assert.Contains(ThemePreference.Light, viewModel.ThemeOptions);
        Assert.Contains(ThemePreference.FollowWindows, viewModel.ThemeOptions);
        Assert.Equal("Dark", viewModel.SelectedThemeOption.Label);
        Assert.Contains(
            viewModel.ThemeSelectionOptions,
            option => option.Label == "Follow Windows");
    }

    [Fact]
    public async Task LanguagePreference_OffersSystemEnglishChineseAndRussianChoices()
    {
        await using var viewModel = new MainViewModel(
            new FakeServiceClient(),
            new RecordingDispatcher());
        var changed = new List<string?>();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName);

        viewModel.SelectedLanguageOption = viewModel.LanguageSelectionOptions.Single(option =>
            option.Preference == UiLanguagePreference.Russian);

        Assert.Equal(UiLanguagePreference.Russian, viewModel.LanguagePreference);
        Assert.Equal("Русский", viewModel.SelectedLanguageOption.Label);
        Assert.Equal(
            Enum.GetValues<UiLanguagePreference>(),
            viewModel.LanguageSelectionOptions.Select(option => option.Preference));
        Assert.Contains(nameof(MainViewModel.LanguagePreference), changed);
        Assert.Contains(nameof(MainViewModel.SelectedLanguageOption), changed);
    }

    [Theory]
    [InlineData("en-US", "Follow Windows")]
    [InlineData("zh-CN", "跟随 Windows 设置")]
    [InlineData("ru-RU", "Как в Windows")]
    public async Task LanguagePreference_LocalizesOnlyTheSystemChoice(
        string cultureName,
        string expectedSystemLabel)
    {
        using var culture = new CultureScope(cultureName);
        await using var viewModel = new MainViewModel(
            new FakeServiceClient(),
            new RecordingDispatcher());

        Assert.Equal(
            new[] { expectedSystemLabel, "English", "简体中文", "Русский" },
            viewModel.LanguageSelectionOptions.Select(option => option.Label));
    }

    [Fact]
    public async Task ExportDiagnosticsCommand_IsConnectedOnlyAndWorksDuringReadOnlyConflict()
    {
        var client = new FakeServiceClient();
        var saver = new FakeDiagnosticArchiveSaver
        {
            NextResult = new DiagnosticArchiveSaveResult(
                DiagnosticArchiveSaveStatus.Saved,
                @"C:\Users\Test\Desktop\chosen-diagnostics.zip"),
        };
        await using var viewModel = new MainViewModel(
            client,
            new RecordingDispatcher(),
            saver);
        AsyncRelayCommand command = Assert.IsType<AsyncRelayCommand>(
            viewModel.ExportDiagnosticsCommand);

        Assert.False(command.CanExecute(null));
        await viewModel.StartAsync();
        client.Publish(CreateStatus(
            verified: true,
            blocked: true,
            conflicts: ["RazerAppEngine"]));
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.True(viewModel.IsReadOnly);
        Assert.True(command.CanExecute(null));
        viewModel.LiveReadingsEnabled = false;
        await command.ExecuteAsync(null);

        Assert.Equal(1, client.ExportCalls);
        Assert.False(client.LastExportLiveReadingsEnabled);
        Assert.Equal(0, client.MutationCalls);
        Assert.Equal(1, saver.Calls);
        Assert.Equal(client.NextArchive, saver.Archive);
        Assert.Equal(
            @"Diagnostics exported to C:\Users\Test\Desktop\chosen-diagnostics.zip.",
            viewModel.OperationStatusMessage);

        client.PublishReconnecting();
        await WaitUntilAsync(() => !viewModel.IsConnected);
        Assert.False(command.CanExecute(null));
    }

    [Fact]
    public async Task ExportDiagnosticsCommand_ReportsCancellationWithoutFailure()
    {
        var client = new FakeServiceClient();
        var saver = new FakeDiagnosticArchiveSaver
        {
            NextResult = new DiagnosticArchiveSaveResult(
                DiagnosticArchiveSaveStatus.Canceled,
                null),
        };
        await using var viewModel = new MainViewModel(
            client,
            new RecordingDispatcher(),
            saver);
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: false, blocked: true));
        await WaitUntilAsync(() => viewModel.IsConnected);

        await Assert.IsType<AsyncRelayCommand>(viewModel.ExportDiagnosticsCommand)
            .ExecuteAsync(null);

        Assert.Equal("Diagnostic export canceled.", viewModel.OperationStatusMessage);
    }

    [Fact]
    public async Task ExportDiagnosticsCommand_ReportsSaveFailure()
    {
        var client = new FakeServiceClient();
        var saver = new FakeDiagnosticArchiveSaver
        {
            Failure = new IOException("disk full"),
        };
        await using var viewModel = new MainViewModel(
            client,
            new RecordingDispatcher(),
            saver);
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: false, blocked: true));
        await WaitUntilAsync(() => viewModel.IsConnected);

        await Assert.IsType<AsyncRelayCommand>(viewModel.ExportDiagnosticsCommand)
            .ExecuteAsync(null);

        Assert.Equal(
            "Diagnostic export failed: disk full",
            viewModel.OperationStatusMessage);
        Assert.True(viewModel.HasTroubleshootingRecentError);
        Assert.Equal(
            "Diagnostic export failed: disk full",
            viewModel.TroubleshootingRecentErrorStatus);
    }

    [Fact]
    public async Task ExportDiagnosticsCommand_PreventsReentrancy()
    {
        var client = new FakeServiceClient { BlockExports = true };
        var saver = new FakeDiagnosticArchiveSaver();
        await using var viewModel = new MainViewModel(
            client,
            new RecordingDispatcher(),
            saver);
        await viewModel.StartAsync();
        client.Publish(CreateStatus(verified: false, blocked: true));
        await WaitUntilAsync(() => viewModel.IsConnected);
        AsyncRelayCommand command = Assert.IsType<AsyncRelayCommand>(
            viewModel.ExportDiagnosticsCommand);

        Task first = command.ExecuteAsync(null);
        await client.ExportStarted.Task;
        Task second = command.ExecuteAsync(null);

        Assert.False(command.CanExecute(null));
        Assert.Equal(1, client.ExportCalls);
        client.CompleteExport();
        await Task.WhenAll(first, second);

        Assert.Equal(1, saver.Calls);
        Assert.True(command.CanExecute(null));
    }

    [Theory]
    [InlineData(PadlessHyperBoostEligibilityState.CoolingPadPresent, true)]
    [InlineData(PadlessHyperBoostEligibilityState.CoolingPadAbsent, false)]
    [InlineData(PadlessHyperBoostEligibilityState.Unknown, false)]
    public async Task HyperBoostPadRequired_OnlyExactConnectedPadAllowsToggle(
        PadlessHyperBoostEligibilityState padState, bool canToggle)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreatePadlessHyperBoostStatus(CreateStatus(verified: true, blocked: false));
        client.Publish(baseline with
        {
            Capabilities = baseline.Capabilities! with
            {
                HyperBoostWithoutCoolingPadAccess = null,
                HyperBoostBaseModes = new HyperBoostBaseModeCapabilities(
                    DeviceFeatureAccess.ObservedOnly, DeviceFeatureAccess.ObservedOnly, DeviceFeatureAccess.ReadWrite),
            },
            PadlessHyperBoostEligibility = padState,
        });
        await WaitUntilAsync(() => viewModel.HyperBoostDescription.Contains("stay connected", StringComparison.Ordinal));
        Assert.True(viewModel.IsHyperBoostWritable);
        Assert.Equal(canToggle, viewModel.CanToggleHyperBoost);
        if (!canToggle)
        {
            Assert.Contains("Connect the supported cooling pad", viewModel.HyperBoostUnavailableReason);
        }
    }

    [Theory]
    [InlineData(PadlessHyperBoostEligibilityState.CoolingPadPresent, true)]
    [InlineData(PadlessHyperBoostEligibilityState.CoolingPadAbsent, true)]
    [InlineData(PadlessHyperBoostEligibilityState.Unknown, false)]
    public async Task HyperBoostBothPadPaths_ConfirmedPadStateEitherWayAllowsToggle(
        PadlessHyperBoostEligibilityState padState, bool canToggle)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreatePadlessHyperBoostStatus(CreateStatus(verified: true, blocked: false));
        client.Publish(baseline with
        {
            Capabilities = baseline.Capabilities! with
            {
                HyperBoostWithoutCoolingPadAccess = DeviceFeatureAccess.ReadWrite,
                HyperBoostBaseModes = new HyperBoostBaseModeCapabilities(
                    DeviceFeatureAccess.ObservedOnly, DeviceFeatureAccess.ObservedOnly, DeviceFeatureAccess.ReadWrite),
            },
            PadlessHyperBoostEligibility = padState,
        });
        await WaitUntilAsync(() => canToggle
            ? viewModel.CanToggleHyperBoost
            : viewModel.HyperBoostUnavailableReason.Contains("connection could not be confirmed", StringComparison.Ordinal));

        Assert.True(viewModel.IsHyperBoostWritable);
        Assert.Equal(canToggle, viewModel.CanToggleHyperBoost);
        Assert.DoesNotContain("Disconnect the cooling pad", viewModel.HyperBoostDescription);
        Assert.DoesNotContain("stay connected", viewModel.HyperBoostDescription);
    }

    [Fact]
    public async Task UnknownThermalState_OffersNoHyperBoostPerformanceOrFanAction()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot known = CreatePadlessHyperBoostStatus(
            CreateStatus(verified: true, blocked: false));
        client.Publish(known);
        await WaitUntilAsync(() => viewModel.CanToggleHyperBoost);

        client.Publish(known with
        {
            Revision = known.Revision + 1,
            ConfirmedState = known.ConfirmedState! with
            {
                Performance = null,
                Fans = null,
                HyperBoostActive = null,
                CustomPerformance = null,
            },
        });
        await WaitUntilAsync(() => viewModel.IsThermalStateUnknown);

        Assert.False(viewModel.HyperBoostActive);
        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.False(viewModel.CanEditPerformance);
        Assert.False(viewModel.CanEditFanControl);
        Assert.False(viewModel.CanSelectLaptopPerformance);
        Assert.Equal(
            "OpenBlade is waiting for a fresh, complete read of the laptop state.",
            viewModel.HyperBoostUnavailableReason);
        Assert.Equal(
            "OpenBlade is waiting for a fresh, complete read of the laptop state.",
            viewModel.FanControlUnavailableMessage);

        client.Publish(known with { Revision = known.Revision + 2 });
        await WaitUntilAsync(() => !viewModel.IsThermalStateUnknown
            && viewModel.CanToggleHyperBoost);
    }

    [Fact]
    public async Task HyperBoostReadWrite_AdmittedPadlessBalancedPathCanToggle()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        var changed = new ConcurrentPropertySet();
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName is not null)
            {
                changed.Add(args.PropertyName);
            }
        };
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(CreatePadlessHyperBoostStatus(baseline));
        await WaitUntilAsync(() => viewModel.CanToggleHyperBoost
            && viewModel.AvailableLaptopPerformanceOptions.Count == 9);

        Assert.True(viewModel.IsHyperBoostVisible);
        Assert.True(viewModel.IsHyperBoostWritable);
        Assert.False(viewModel.HasHyperBoostUnavailableReason);
        Assert.Empty(viewModel.HyperBoostUnavailableReason);
        Assert.Equal(
            "Improves thermal performance so key components can sustain higher power limits.",
            viewModel.HyperBoostDescription);
        Assert.DoesNotContain(
            viewModel.AvailablePerformancePresets,
            preset => preset.ToString().Contains("Hyper", StringComparison.Ordinal));
        Assert.Equal(
            ["Balanced", "Silent", "Performance", "Turbo", "Maximum Power", "Custom",
                "Balanced (Battery)", "Battery Saver", "HyperBoost"],
            viewModel.AvailableLaptopPerformanceOptions.Select(option => option.Label));
        Assert.Equal(
            PerformancePreset.Balanced,
            Assert.IsType<LaptopPerformanceOption>(
                viewModel.SelectedLaptopPerformanceOption).Value);
        Assert.True(viewModel.CanSelectLaptopPerformance);
        Assert.True(viewModel.CanChangeFanMode);
        changed.Clear();

        await viewModel.SetLaptopPerformanceOptionAsync(
            viewModel.AvailableLaptopPerformanceOptions.Single(
                option => option.IsHyperBoost),
            default);
        await WaitUntilAsync(() => changed.Contains(nameof(viewModel.CanChangeFanMode)));

        Assert.True(client.HyperBoostEnabled);
        Assert.True(viewModel.HyperBoostActive);
        Assert.Equal(TrayIconState.AcHyperBoost, viewModel.TrayIconState);
        Assert.True(viewModel.SelectedLaptopPerformanceOption?.IsHyperBoost);
        Assert.Equal("HyperBoost", viewModel.ActivePerformanceLabel);
        Assert.Contains("HyperBoost", viewModel.TrayHoverLabelText, StringComparison.Ordinal);
        Assert.Contains(nameof(viewModel.TrayHoverLabelText), changed);
        Assert.True(viewModel.CanSelectLaptopPerformance);
        Assert.False(viewModel.CanEditPerformance);
        Assert.False(viewModel.CanEditFanControl);
        Assert.False(viewModel.CanChangeFanMode);
        Assert.Equal(
            "Improves thermal performance so key components can sustain higher power limits.",
            viewModel.HyperBoostDescription);
        changed.Clear();

        await viewModel.SetHyperBoostEnabledAsync(false, default);
        await WaitUntilAsync(() => changed.Contains(nameof(viewModel.CanChangeFanMode)));

        Assert.False(client.HyperBoostEnabled);
        Assert.False(viewModel.HyperBoostActive);
        Assert.Equal(TrayIconState.AcBalanced, viewModel.TrayIconState);
        Assert.Equal(
            PerformancePreset.Balanced,
            viewModel.SelectedLaptopPerformanceOption?.Value);
        Assert.True(viewModel.CanChangeFanMode);
    }

    [Fact]
    public async Task LaptopSelectors_RestoreAuthoritativeSelectionNotifiesBindings()
    {
        await using var viewModel = new MainViewModel(
            new FakeServiceClient(),
            new RecordingDispatcher());
        var changed = new ConcurrentPropertySet();
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName is not null)
            {
                changed.Add(args.PropertyName);
            }
        };

        viewModel.RestoreLaptopPerformanceSelection();
        viewModel.RestoreFanModeSelection();

        Assert.Contains(nameof(viewModel.SelectedLaptopPerformanceOption), changed);
        Assert.Contains(nameof(viewModel.SelectedFanModeOption), changed);
    }

    [Theory]
    [InlineData(PowerSource.PluggedIn)]
    [InlineData(PowerSource.UsbC)]
    public async Task HyperBoostFailedCommand_PreservesAuthoritativePresentation(PowerSource source)
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Failed,
                "The hardware write outcome is indeterminate."),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        ServiceStatusSnapshot active = CreatePadlessHyperBoostStatus(baseline) with
        {
            ActivePowerSource = source,
            ConfirmedState = baseline.ConfirmedState! with
            {
                HyperBoostActive = true,
            },
        };
        client.Publish(active);
        // Status applies HyperBoostActive before the icon; await the complete presentation.
        await WaitUntilAsync(() => viewModel.HyperBoostActive
            && viewModel.TrayIconState == TrayIconState.AcHyperBoost);
        await viewModel.SetHyperBoostEnabledAsync(false, default);

        Assert.True(viewModel.HyperBoostActive);
        Assert.Equal(TrayIconState.AcHyperBoost, viewModel.TrayIconState);
        Assert.Equal(
            "OpenBlade couldn’t complete that action. Check Troubleshooting for details.",
            viewModel.OperationFeedbackMessage);

        client.Publish(active with
        {
            Revision = active.Revision + 1,
            ConfirmedState = active.ConfirmedState! with
            {
                HyperBoostActive = false,
            },
        });
        await WaitUntilAsync(() => !viewModel.HyperBoostActive
            && viewModel.TrayIconState == (source == PowerSource.UsbC
                ? TrayIconState.UsbCBalanced : TrayIconState.AcBalanced));

        Assert.False(viewModel.HyperBoostActive);
        Assert.Equal(source == PowerSource.UsbC ? TrayIconState.UsbCBalanced : TrayIconState.AcBalanced,
            viewModel.TrayIconState);
    }

    [Fact]
    public async Task HyperBoostFailedEntry_PreservesCustomSelectionAndReportsFailure()
    {
        const string failure =
            "Fresh readback confirmed that HyperBoost stayed off and Custom was restored.";
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Failed,
                failure),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        ServiceStatusSnapshot custom = CreatePadlessHyperBoostStatus(baseline) with
        {
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Custom,
                CustomPerformance = new CustomPerformanceSettings(
                    CustomPerformanceLevel.Medium,
                    CustomPerformanceLevel.High),
                HyperBoostActive = false,
            },
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Custom,
                    SettingValueSource.TemporaryOverride),
                CustomPerformance = new CustomPerformanceSettings(
                    CustomPerformanceLevel.Medium,
                    CustomPerformanceLevel.High),
            },
        };
        client.Publish(custom);
        await WaitUntilAsync(() =>
            viewModel.SelectedPerformance == PerformancePreset.Custom
            && viewModel.CanToggleHyperBoost);
        LaptopPerformanceOption hyperBoost = viewModel.AvailableLaptopPerformanceOptions
            .Single(option => option.IsHyperBoost);

        await viewModel.SetLaptopPerformanceOptionAsync(hyperBoost, default);

        Assert.False(viewModel.HyperBoostActive);
        Assert.Equal(PerformancePreset.Custom, viewModel.SelectedPerformance);
        Assert.Equal(
            PerformancePreset.Custom,
            viewModel.SelectedLaptopPerformanceOption?.Value);
        Assert.Equal(
            "OpenBlade couldn’t complete that action. Check Troubleshooting for details.",
            viewModel.OperationFeedbackMessage);
        Assert.Equal(failure, viewModel.OperationStatusMessage);
        Assert.Equal(failure.TrimEnd('.'), viewModel.TroubleshootingRecentErrorStatus);
    }

    [Fact]
    public async Task LaptopPerformanceChoice_ExitsWithoutRewritingRestoredIntent()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Applied,
                "Applied")
            {
                HyperBoostRestoredPerformance = PerformancePreset.Silent,
            },
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        ServiceStatusSnapshot inactive = CreatePadlessHyperBoostStatus(baseline) with
        {
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Silent,
                    SettingValueSource.PowerProfile),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Silent,
                HyperBoostActive = false,
            },
        };
        client.Publish(inactive);
        await WaitUntilAsync(() => viewModel.SelectedPerformance == PerformancePreset.Silent);
        client.Publish(inactive with
        {
            Revision = inactive.Revision + 1,
            ConfirmedState = inactive.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                HyperBoostActive = true,
            },
        });
        await WaitUntilAsync(() => viewModel.HyperBoostActive);
        LaptopPerformanceOption silent = viewModel.AvailableLaptopPerformanceOptions
            .Single(option => option.Value == PerformancePreset.Silent);

        await viewModel.SetLaptopPerformanceOptionAsync(silent, default);

        Assert.Equal(["hyperBoost:False"], client.MutationOperations);
        Assert.False(viewModel.HyperBoostActive);
        Assert.Equal(PerformancePreset.Silent, viewModel.SelectedPerformance);
    }

    [Fact]
    public async Task LaptopPerformanceChoice_ExitsHyperBoostBeforeApplyingDifferentPreset()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Applied,
                "Applied")
            {
                HyperBoostRestoredPerformance = PerformancePreset.Silent,
            },
        };
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        ServiceStatusSnapshot inactive = CreatePadlessHyperBoostStatus(baseline) with
        {
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Silent,
                    SettingValueSource.PowerProfile),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Silent,
                HyperBoostActive = false,
            },
        };
        client.Publish(inactive);
        await WaitUntilAsync(() => viewModel.SelectedPerformance == PerformancePreset.Silent);
        ServiceStatusSnapshot active = inactive with
        {
            Revision = inactive.Revision + 1,
            ConfirmedState = inactive.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                HyperBoostActive = true,
            },
        };
        client.Publish(active);
        await WaitUntilAsync(() => viewModel.HyperBoostActive);
        int completedCalls = dispatcher.CompletedCalls;
        client.Publish(active with
        {
            Revision = active.Revision + 1,
            DesiredState = active.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Performance,
                    SettingValueSource.PowerProfile),
            },
        });
        await WaitUntilAsync(() => dispatcher.CompletedCalls > completedCalls);
        LaptopPerformanceOption performance = viewModel.AvailableLaptopPerformanceOptions
            .Single(option => option.Value == PerformancePreset.Performance);

        await viewModel.SetLaptopPerformanceOptionAsync(performance, default);

        Assert.Equal(
            ["hyperBoost:False", "performance:Performance"],
            client.MutationOperations);
        Assert.False(viewModel.HyperBoostActive);
        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);
    }

    [Fact]
    public async Task HyperBoostUnavailableReason_StaysHiddenWhileAPerformanceChangeRuns()
    {
        var client = new FakeServiceClient { BlockMutations = true };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreatePadlessHyperBoostStatus(CreateStatus(verified: true, blocked: false)));
        await WaitUntilAsync(() => viewModel.CanToggleHyperBoost
            && viewModel.AvailableLaptopPerformanceOptions.Any(option => option.Value == PerformancePreset.Silent));
        LaptopPerformanceOption silent = viewModel.AvailableLaptopPerformanceOptions
            .Single(option => option.Value == PerformancePreset.Silent);

        Task operation = viewModel.SetLaptopPerformanceOptionAsync(silent, default);
        await client.MutationStarted.Task;

        Assert.True(viewModel.IsPerformanceOperationInProgress);
        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.False(viewModel.HasHyperBoostUnavailableReason);
        Assert.Empty(viewModel.HyperBoostUnavailableReason);
        client.CompleteMutation();
        await operation;
    }

    [Fact]
    public async Task LaptopPerformanceChoice_PowerChangeDuringExitStopsBeforePresetWrite()
    {
        var client = new FakeServiceClient
        {
            BlockMutations = true,
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Applied,
                "Restored")
            {
                HyperBoostRestoredPerformance = PerformancePreset.Silent,
            },
        };
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        ServiceStatusSnapshot active = CreatePadlessHyperBoostStatus(baseline) with
        {
            Message = "HyperBoost active before power change",
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                HyperBoostActive = true,
            },
        };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, active);
        LaptopPerformanceOption performance = viewModel.AvailableLaptopPerformanceOptions
            .Single(option => option.Value == PerformancePreset.Performance);

        Task operation = viewModel.SetLaptopPerformanceOptionAsync(performance, default);
        await client.MutationStarted.Task;
        Assert.False(viewModel.HasHyperBoostUnavailableReason);
        Assert.Empty(viewModel.HyperBoostUnavailableReason);
        ServiceStatusSnapshot battery = active with
        {
            Revision = active.Revision + 1,
            Message = "Battery power during HyperBoost exit",
            ActivePowerSource = PowerSource.Battery,
            DesiredState = active.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.BatteryBalanced,
                    SettingValueSource.PowerProfile),
            },
            ConfirmedState = active.ConfirmedState! with
            {
                Performance = PerformancePreset.BatteryBalanced,
                HyperBoostActive = false,
            },
        };
        // ActivePowerSource changes before ApplyStatus finishes its notifications.
        // Wait for the whole dispatch before releasing the command continuation.
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, battery);
        client.CompleteMutation();

        await operation;

        Assert.Equal(["hyperBoost:False"], client.MutationOperations);
        Assert.False(viewModel.HyperBoostActive);
        Assert.Equal(PowerSource.Battery, viewModel.ActivePowerSource);
        Assert.Equal(PerformancePreset.BatteryBalanced, viewModel.SelectedPerformance);
        Assert.Equal(
            PerformancePreset.BatteryBalanced,
            viewModel.SelectedLaptopPerformanceOption?.Value);
    }

    [Fact]
    public async Task LaptopPerformanceChoice_StillActiveStatusDuringExitAppliesResult()
    {
        var client = new FakeServiceClient
        {
            BlockMutations = true,
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Applied,
                "Restored")
            {
                HyperBoostRestoredPerformance = PerformancePreset.Silent,
            },
        };
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        ServiceStatusSnapshot active = CreatePadlessHyperBoostStatus(baseline) with
        {
            Message = "HyperBoost exit baseline",
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                HyperBoostActive = true,
            },
        };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, active);
        LaptopPerformanceOption performance = viewModel.AvailableLaptopPerformanceOptions
            .Single(option => option.Value == PerformancePreset.Performance);

        Task operation = viewModel.SetLaptopPerformanceOptionAsync(performance, default);
        await client.MutationStarted.Task;
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, active with
        {
            Revision = active.Revision + 1,
            Message = "Still active",
        });
        client.CompleteMutation();

        await operation;

        Assert.Equal(
            ["hyperBoost:False", "performance:Performance"],
            client.MutationOperations);
        Assert.False(viewModel.HyperBoostActive);
        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);
    }

    [Fact]
    public async Task LaptopPerformanceChoice_UsesServiceRestoreResultWhenEntryStatusWasCoalesced()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Applied,
                "Applied")
            {
                HyperBoostRestoredPerformance = PerformancePreset.Performance,
            },
        };
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        ServiceStatusSnapshot inactive = CreatePadlessHyperBoostStatus(baseline) with
        {
            Message = "Coalesced entry: inactive baseline",
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Silent,
                    SettingValueSource.PowerProfile),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Silent,
                HyperBoostActive = false,
            },
        };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, inactive);
        Assert.Equal(PerformancePreset.Silent, viewModel.SelectedPerformance);
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, inactive with
        {
            Message = "Coalesced entry: active snapshot",
            Revision = inactive.Revision + 2,
            DesiredState = inactive.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Performance,
                    SettingValueSource.PowerProfile),
            },
            ConfirmedState = inactive.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                HyperBoostActive = true,
            },
        });
        Assert.True(viewModel.HyperBoostActive);
        LaptopPerformanceOption silent = viewModel.AvailableLaptopPerformanceOptions
            .Single(option => option.Value == PerformancePreset.Silent);

        await viewModel.SetLaptopPerformanceOptionAsync(silent, default);

        Assert.Equal(
            ["hyperBoost:False", "performance:Silent"],
            client.MutationOperations);
        Assert.False(viewModel.HyperBoostActive);
        Assert.Equal(PerformancePreset.Silent, viewModel.SelectedPerformance);
    }

    [Fact]
    public async Task LaptopPerformanceChoice_FailedFollowUpKeepsRestoredPresentation()
    {
        var client = new FakeServiceClient();
        client.MutationResults.Enqueue(new ControlOperationResult(
            ControlOperationStatus.Applied,
            "Restored")
        {
            HyperBoostRestoredPerformance = PerformancePreset.Silent,
        });
        client.MutationResults.Enqueue(new ControlOperationResult(
            ControlOperationStatus.Failed,
            "Performance write failed."));
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(CreatePadlessHyperBoostStatus(baseline) with
        {
            DesiredState = baseline.DesiredState with
            {
                Performance = new ResolvedSetting<PerformancePreset>(
                    PerformancePreset.Silent,
                    SettingValueSource.PowerProfile),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                HyperBoostActive = true,
            },
        });
        await WaitUntilAsync(() => viewModel.HyperBoostActive);
        LaptopPerformanceOption performance = viewModel.AvailableLaptopPerformanceOptions
            .Single(option => option.Value == PerformancePreset.Performance);

        await viewModel.SetLaptopPerformanceOptionAsync(performance, default);

        Assert.Equal(
            ["hyperBoost:False", "performance:Performance"],
            client.MutationOperations);
        Assert.False(viewModel.HyperBoostActive);
        Assert.Equal(PerformancePreset.Silent, viewModel.SelectedPerformance);
        Assert.Equal("Performance write failed.", viewModel.OperationStatusMessage);
    }

    [Fact]
    public async Task LaptopPerformanceChoice_AppliesSelectionWhenRestoreResultIsOmitted()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(CreatePadlessHyperBoostStatus(baseline) with
        {
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                HyperBoostActive = true,
            },
        });
        await WaitUntilAsync(() =>
            viewModel.HyperBoostActive
            && viewModel.AvailableLaptopPerformanceOptions.Any(
                option => option.Value == PerformancePreset.Performance));
        LaptopPerformanceOption performance = viewModel.AvailableLaptopPerformanceOptions
            .Single(option => option.Value == PerformancePreset.Performance);

        await viewModel.SetLaptopPerformanceOptionAsync(performance, default);

        Assert.Equal(
            ["hyperBoost:False", "performance:Performance"],
            client.MutationOperations);
        Assert.False(viewModel.HyperBoostActive);
        Assert.Equal(PerformancePreset.Performance, viewModel.SelectedPerformance);
    }

    [Fact]
    public async Task LaptopPerformanceChoice_StopsAfterUnconfirmedHyperBoostExit()
    {
        var client = new FakeServiceClient
        {
            NextResult = new ControlOperationResult(
                ControlOperationStatus.Failed,
                "The restore outcome is indeterminate."),
        };
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(CreatePadlessHyperBoostStatus(baseline) with
        {
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                HyperBoostActive = true,
            },
        });
        await WaitUntilAsync(() => viewModel.HyperBoostActive);
        LaptopPerformanceOption performance = viewModel.AvailableLaptopPerformanceOptions
            .Single(option => option.Value == PerformancePreset.Performance);

        await viewModel.SetLaptopPerformanceOptionAsync(performance, default);

        Assert.Equal(["hyperBoost:False"], client.MutationOperations);
        Assert.True(viewModel.HyperBoostActive);
        Assert.Equal(PerformancePreset.Balanced, viewModel.SelectedPerformance);
    }

    [Theory]
    [InlineData(
        "en-US",
        "Improves thermal performance so key components can sustain higher power limits.")]
    [InlineData(
        "zh-CN",
        "提升散热性能，使关键组件能够维持更高的功率上限。")]
    [InlineData(
        "ru-RU",
        "Улучшает охлаждение, позволяя ключевым компонентам поддерживать более высокие пределы мощности.")]
    public async Task HyperBoostPerformanceChoice_UsesSelectedLanguage(
        string cultureName,
        string expectedDescription)
    {
        using var culture = new CultureScope(cultureName);
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        client.Publish(CreatePadlessHyperBoostStatus(
            CreateStatus(verified: true, blocked: false)));
        await WaitUntilAsync(() =>
            viewModel.CanToggleHyperBoost
            && viewModel.AvailableLaptopPerformanceOptions.Any(
                option => option.IsHyperBoost));

        Assert.Equal(expectedDescription, viewModel.HyperBoostDescription);
        Assert.Equal(
            "HyperBoost",
            viewModel.AvailableLaptopPerformanceOptions.Single(
                option => option.IsHyperBoost).Label);

        await viewModel.SetHyperBoostEnabledAsync(true, default);

        Assert.Equal(expectedDescription, viewModel.HyperBoostDescription);
    }

    [Fact]
    public async Task HyperBoostPadlessEligibilityRefresh_FailsClosedWhenPadAppears()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        var changed = new ConcurrentPropertySet();
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName is not null)
            {
                changed.Add(args.PropertyName);
            }
        };
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        ServiceStatusSnapshot admitted = CreatePadlessHyperBoostStatus(baseline);
        client.Publish(admitted);
        await WaitUntilAsync(() => viewModel.CanToggleHyperBoost);
        changed.Clear();

        client.Publish(admitted with
        {
            Revision = admitted.Revision + 1,
            PadlessHyperBoostEligibility =
                PadlessHyperBoostEligibilityState.CoolingPadPresent,
        });
        await WaitUntilAsync(() => changed.Contains(nameof(viewModel.CanToggleHyperBoost)));

        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.DoesNotContain(
            viewModel.AvailableLaptopPerformanceOptions,
            option => option.IsHyperBoost);
        Assert.Contains(
            "Disconnect the cooling pad",
            viewModel.HyperBoostDescription,
            StringComparison.OrdinalIgnoreCase);
        Assert.Null(client.HyperBoostEnabled);
    }

    [Theory]
    [InlineData(PowerSource.PluggedIn)]
    [InlineData(PowerSource.UsbC)]
    public async Task HyperBoostUnavailableReason_TracksControllerGateTransitions(PowerSource source)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        var changed = new ConcurrentPropertySet();
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName is not null)
            {
                changed.Add(args.PropertyName);
            }
        };
        await viewModel.StartAsync();
        ServiceStatusSnapshot admitted = CreatePadlessHyperBoostStatus(
            CreateStatus(verified: true, blocked: false)) with
        {
            ActivePowerSource = source,
        };

        await PushAsync(client, dispatcher, admitted with
        {
            ControllerDetectionWarning = "Controller detection was incomplete.",
        });
        Assert.Contains("could not confirm", viewModel.HyperBoostUnavailableReason,
            StringComparison.OrdinalIgnoreCase);

        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.True(viewModel.HasHyperBoostUnavailableReason);
        Assert.DoesNotContain(
            viewModel.AvailableLaptopPerformanceOptions,
            option => option.IsHyperBoost);

        changed.Clear();
        await PushAsync(client, dispatcher, admitted with
        {
            Revision = admitted.Revision + 1,
            PotentialControllers = ["Razer Chroma SDK Service", "Razer Gaming Services Updater", "RazerAppEngine", "razerwdl"],
        });
        Assert.Contains("RazerAppEngine", viewModel.HyperBoostUnavailableReason,
            StringComparison.Ordinal);

        Assert.DoesNotContain(
            "Razer Chroma SDK Service",
            viewModel.HyperBoostUnavailableReason,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "Razer Gaming Services Updater",
            viewModel.HyperBoostUnavailableReason,
            StringComparison.Ordinal);
        Assert.DoesNotContain(
            "razerwdl",
            viewModel.HyperBoostUnavailableReason,
            StringComparison.Ordinal);
        Assert.Contains(nameof(viewModel.HyperBoostUnavailableReason), changed);

        changed.Clear();
        await PushAsync(client, dispatcher, admitted with
        {
            Revision = admitted.Revision + 2,
            PotentialControllers = ["Razer Chroma SDK Service", "Razer Gaming Services Updater", "razerwdl"],
        });

        Assert.False(viewModel.HasHyperBoostUnavailableReason);
        Assert.Empty(viewModel.HyperBoostUnavailableReason);
        Assert.Contains(
            viewModel.AvailableLaptopPerformanceOptions,
            option => option.IsHyperBoost);
        Assert.Contains(nameof(viewModel.HyperBoostUnavailableReason), changed);
        Assert.Contains(nameof(viewModel.HasHyperBoostUnavailableReason), changed);
    }

    [Fact]
    public async Task HyperBoostAvailability_UsesSourceAwareSynapseBlockerStatus()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot admitted = CreatePadlessHyperBoostStatus(
            CreateStatus(verified: true, blocked: false)) with
        {
            PotentialControllers = ["Razer Synapse Service"],
            HyperBoostBlockingControllers = [],
        };

        await PushAsync(client, dispatcher, admitted);

        Assert.True(viewModel.CanToggleHyperBoost);
        Assert.Empty(viewModel.HyperBoostUnavailableReason);

        await PushAsync(client, dispatcher, admitted with
        {
            Revision = admitted.Revision + 1,
            HyperBoostBlockingControllers = ["Razer Synapse Service"],
        });

        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.Contains("Razer Synapse Service", viewModel.HyperBoostUnavailableReason,
            StringComparison.Ordinal);
    }

    [Fact]
    public async Task ActiveHyperBoostSafetyBlockDoesNotSuggestEntryPrerequisites()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreatePadlessHyperBoostStatus(
            CreateStatus(verified: true, blocked: true));
        await PushAsync(client, dispatcher, status with
        {
            ConfirmedState = status.ConfirmedState! with
            {
                HyperBoostActive = true,
                Performance = null,
            },
            PadlessHyperBoostEligibility = PadlessHyperBoostEligibilityState.CoolingPadPresent,
        });

        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.Contains("Troubleshooting", viewModel.HyperBoostUnavailableReason,
            StringComparison.Ordinal);
        Assert.DoesNotContain("Disconnect", viewModel.HyperBoostUnavailableReason,
            StringComparison.Ordinal);
    }

    [Fact]
    public async Task UnsupportedLaptop_DoesNotShowHyperBoostUnavailableWarning()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();

        client.Publish(CreateStatus(verified: true, blocked: false));
        await WaitUntilAsync(() => viewModel.IsConnected);

        Assert.False(viewModel.IsHyperBoostVisible);
        Assert.False(viewModel.HasHyperBoostUnavailableReason);
        Assert.Empty(viewModel.HyperBoostUnavailableReason);
    }

    [Fact]
    public async Task ActiveHyperBoost_ControllerConflictBlocksExitUntilOnlyChromaRemains()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot admitted = CreatePadlessHyperBoostStatus(
            CreateStatus(verified: true, blocked: false));
        ServiceStatusSnapshot active = admitted with
        {
            PotentialControllers = ["RazerAppEngine"],
            ConfirmedState = admitted.ConfirmedState! with
            {
                HyperBoostActive = true,
                Performance = null,
            },
        };

        await PushAsync(client, dispatcher, active);

        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.False(viewModel.CanSelectLaptopPerformance);
        Assert.Contains(
            "RazerAppEngine",
            viewModel.HyperBoostUnavailableReason,
            StringComparison.Ordinal);

        await PushAsync(client, dispatcher, active with
        {
            Revision = active.Revision + 1,
            PotentialControllers = ["Razer Chroma SDK Service"],
        });

        Assert.True(viewModel.CanSelectLaptopPerformance);
        Assert.False(viewModel.HasHyperBoostUnavailableReason);
        Assert.Empty(viewModel.HyperBoostUnavailableReason);
    }

    [Fact]
    public async Task HyperBoostPadlessPath_BlocksInactiveSessionAndRetainedRecheck()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot admitted = CreatePadlessHyperBoostStatus(
            CreateStatus(verified: true, blocked: false));

        client.Publish(admitted with
        {
            ControlAccess = SessionControlAccess.InactiveSession,
        });
        await WaitUntilAsync(() => viewModel.IsHyperBoostWritable);
        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.Equal(
            "Another user is controlling OpenBlade",
            viewModel.HyperBoostUnavailableReason);
        Assert.DoesNotContain(
            viewModel.AvailableLaptopPerformanceOptions,
            option => option.IsHyperBoost);

        client.Publish(admitted with
        {
            Revision = admitted.Revision + 1,
            WritesBlocked = true,
            ObservationReason = DeviceObservationReason.RetainedPowerSource,
            Message =
                "Power adapter classification is temporarily unavailable; the last confirmed power source is retained and control writes are blocked.",
            ControlAccess = SessionControlAccess.Active,
        });
        await WaitUntilAsync(() => !viewModel.ControlAccessStatus.Contains(
            "Another user",
            StringComparison.OrdinalIgnoreCase));

        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.Contains(
            "reconfirms the retained power source",
            viewModel.HyperBoostUnavailableReason,
            StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public async Task HyperBoostUnknownEligibilityReportsUnconfirmedState()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot admitted = CreatePadlessHyperBoostStatus(
            CreateStatus(verified: true, blocked: false));

        client.Publish(admitted with
        {
            PadlessHyperBoostEligibility = PadlessHyperBoostEligibilityState.Unknown,
        });
        await WaitUntilAsync(() => viewModel.IsHyperBoostWritable);

        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.DoesNotContain(
            viewModel.AvailableLaptopPerformanceOptions,
            option => option.IsHyperBoost);
        Assert.Contains(
            "could not be confirmed",
            viewModel.HyperBoostDescription,
            StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain(
            "checking",
            viewModel.HyperBoostDescription,
            StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public async Task HyperBoostPendingRestore_OmitsEntryChoiceAndKeepsSelectorBlocked()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(CreatePadlessHyperBoostStatus(baseline) with
        {
            WritesBlocked = true,
            HyperBoostRestorePending = true,
        });
        await WaitUntilAsync(() => viewModel.HasPendingHyperBoostRestore);

        Assert.False(viewModel.HyperBoostActive);
        Assert.False(viewModel.CanSelectLaptopPerformance);
        Assert.True(viewModel.HasHyperBoostUnavailableReason);
        Assert.Contains(
            "saved performance and fan setting was not confirmed",
            viewModel.HyperBoostUnavailableReason,
            StringComparison.OrdinalIgnoreCase);
        Assert.DoesNotContain(
            viewModel.AvailableLaptopPerformanceOptions,
            option => option.IsHyperBoost);
        Assert.Equal(
            PerformancePreset.Balanced,
            viewModel.SelectedLaptopPerformanceOption?.Value);
    }

    public static IEnumerable<object[]> FullPowerHyperBoostTransitionMatrix()
    {
        PerformancePreset[] performancePresets =
        [
            PerformancePreset.Silent,
            PerformancePreset.Balanced,
            PerformancePreset.Performance,
            PerformancePreset.Custom,
        ];
        IReadOnlySet<FanMode> ordinaryFanModes = CreateStatus(verified: true, blocked: false).Capabilities!.FanModes;
        foreach (PerformancePreset performance in performancePresets)
        {
            foreach (FanMode fans in ordinaryFanModes)
            {
                yield return [performance, fans];
            }
        }
    }

    [Theory]
    [MemberData(nameof(FullPowerHyperBoostTransitionMatrix))]
    public async Task HyperBoostPadlessPath_AllowsEveryFullPowerProfileAndFanSetting(
        PerformancePreset performance,
        FanMode fans)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(CreatePadlessHyperBoostStatus(baseline) with
        {
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = performance,
                Fans = fans,
            },
        });
        await WaitUntilAsync(() => viewModel.SelectedPerformance == performance
            && viewModel.SelectedFanMode == fans
            && viewModel.ActivePowerSource == PowerSource.PluggedIn);
        await WaitUntilAsync(() => viewModel.CanToggleHyperBoost);

        Assert.True(viewModel.CanToggleHyperBoost);
        Assert.Contains(
            viewModel.AvailableLaptopPerformanceOptions,
            option => option.IsHyperBoost);
    }

    [Theory]
    [InlineData(PowerSource.Battery)]
    public async Task HyperBoostPadlessPath_HidesUnavailableBannerOnBattery(
        PowerSource powerSource)
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(CreatePadlessHyperBoostStatus(baseline) with
        {
            ActivePowerSource = powerSource,
        });
        await WaitUntilAsync(() => viewModel.ActivePowerSource == powerSource);

        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.False(viewModel.HasHyperBoostUnavailableReason);
        Assert.Empty(viewModel.HyperBoostUnavailableReason);
        Assert.DoesNotContain(
            viewModel.AvailableLaptopPerformanceOptions,
            option => option.IsHyperBoost);
    }

    [Theory]
    [InlineData(PowerSource.Battery)]
    public async Task HyperBoostUnavailableBanner_ReturnsWhenExternalPowerReturns(
        PowerSource powerSource)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot admitted = CreatePadlessHyperBoostStatus(
            CreateStatus(verified: true, blocked: false)) with
        {
            PotentialControllers = ["RazerAppEngine"],
        };

        await PushAsync(client, dispatcher, admitted);
        Assert.True(viewModel.HasHyperBoostUnavailableReason);

        await PushAsync(client, dispatcher, admitted with
        {
            Revision = admitted.Revision + 1,
            ActivePowerSource = powerSource,
        });
        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.False(viewModel.HasHyperBoostUnavailableReason);
        Assert.Empty(viewModel.HyperBoostUnavailableReason);

        await PushAsync(client, dispatcher, admitted with
        {
            Revision = admitted.Revision + 2,
        });
        Assert.True(viewModel.HasHyperBoostUnavailableReason);
        Assert.Contains("RazerAppEngine", viewModel.HyperBoostUnavailableReason,
            StringComparison.Ordinal);
    }

    [Fact]
    public async Task HyperBoostObservedOnly_IsVisibleButNotWritable()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(CreatePadlessHyperBoostStatus(baseline) with
        {
            Capabilities = baseline.Capabilities! with
            {
                HyperBoostAccess = DeviceFeatureAccess.ReadWrite,
                HyperBoostWithoutCoolingPadAccess = DeviceFeatureAccess.ObservedOnly,
                HyperBoostBaseModes = new HyperBoostBaseModeCapabilities(
                    DeviceFeatureAccess.ObservedOnly,
                    DeviceFeatureAccess.ReadWrite,
                    DeviceFeatureAccess.ObservedOnly),
            },
        });
        await WaitUntilAsync(() => viewModel.IsHyperBoostVisible);

        Assert.False(viewModel.IsHyperBoostWritable);
        Assert.False(viewModel.CanToggleHyperBoost);
        Assert.DoesNotContain(
            viewModel.AvailableLaptopPerformanceOptions,
            option => option.IsHyperBoost);
        Assert.Contains(
            "current admission evidence",
            viewModel.HyperBoostDescription,
            StringComparison.OrdinalIgnoreCase);
    }

    [Fact]
    public async Task ActiveHyperBoostWithoutPadlessAdmission_RemainsPresentedReadOnly()
    {
        var client = new FakeServiceClient();
        await using var viewModel = new MainViewModel(client, new RecordingDispatcher());
        await viewModel.StartAsync();
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        client.Publish(baseline with
        {
            Capabilities = baseline.Capabilities! with
            {
                HyperBoostAccess = DeviceFeatureAccess.ReadWrite,
                HyperBoostWithoutCoolingPadAccess = null,
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                Fans = FanMode.Automatic,
                HyperBoostActive = true,
            },
        });
        await WaitUntilAsync(() => viewModel.HyperBoostActive);

        Assert.True(viewModel.IsHyperBoostVisible);
        Assert.False(viewModel.IsHyperBoostWritable);
        Assert.False(viewModel.CanSelectLaptopPerformance);
        Assert.True(viewModel.SelectedLaptopPerformanceOption?.IsHyperBoost);
        Assert.Contains(
            viewModel.AvailableLaptopPerformanceOptions,
            option => option.IsHyperBoost);
        Assert.Equal("HyperBoost", viewModel.ActivePerformanceLabel);
        Assert.Contains(
            "cannot safely change",
            viewModel.HyperBoostDescription,
            StringComparison.OrdinalIgnoreCase);
    }

    private static ServiceStatusSnapshot CreatePadlessHyperBoostStatus(
        ServiceStatusSnapshot baseline) => baseline with
        {
            ActivePowerSource = PowerSource.PluggedIn,
            Capabilities = baseline.Capabilities! with
            {
                // This synthetic HyperBoost fixture admits an explicit preset set;
                // enum extensions must not grant unrelated firmware modes.
                PerformancePresets = new HashSet<PerformancePreset>
                {
                    PerformancePreset.Silent, PerformancePreset.Balanced, PerformancePreset.Performance,
                    PerformancePreset.BatterySaver, PerformancePreset.BatteryBalanced, PerformancePreset.Custom,
                    PerformancePreset.Turbo, PerformancePreset.MaximumPower,
                },
                HyperBoostAccess = DeviceFeatureAccess.ReadWrite,
                HyperBoostWithoutCoolingPadAccess = DeviceFeatureAccess.ReadWrite,
                HyperBoostBaseModes = new HyperBoostBaseModeCapabilities(
                    DeviceFeatureAccess.ObservedOnly,
                    DeviceFeatureAccess.ReadWrite,
                    DeviceFeatureAccess.ObservedOnly),
            },
            ConfirmedState = baseline.ConfirmedState! with
            {
                Performance = PerformancePreset.Balanced,
                Fans = FanMode.Automatic,
                HyperBoostActive = false,
            },
            PadlessHyperBoostEligibility =
                PadlessHyperBoostEligibilityState.CoolingPadAbsent,
        };

    private static async Task PublishAndWaitForFanControlPresentationAsync(
        FakeServiceClient client,
        RecordingDispatcher dispatcher,
        MainViewModel viewModel,
        ServiceStatusSnapshot status)
    {
        // Unchanged presentation is no longer re-announced, so no single
        // notification marks the end of an apply; the synchronous dispatcher
        // completes its call only after the whole snapshot was applied.
        await PushAsync(client, dispatcher, status);
        Assert.Equal(status.Message, viewModel.ConnectionStatus);
    }
    [Fact]
    public async Task UnavailableControlGuidance_ExplainsReadFailureAndClearsOnRecovery()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        Assert.Contains("Start service", viewModel.HardwareControlUnavailableMessage);
        Assert.False(viewModel.ShowHardwareControlStateCheck);

        ServiceStatusSnapshot failed = CreateStatus(verified: true, blocked: true) with
        {
            ConfirmedState = null,
            Message = "Battery protection query (07/92) failed protocol validation (PayloadValidator).",
        };
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, failed);
        Assert.True(viewModel.HasHardwareControlUnavailableMessage);
        Assert.Contains("Troubleshooting to check for running Razer software", viewModel.HardwareControlUnavailableMessage);
        Assert.Contains("Check current state", viewModel.HardwareControlUnavailableMessage);
        Assert.Contains("export diagnostics", viewModel.HardwareControlUnavailableMessage);
        Assert.DoesNotContain("PayloadValidator", viewModel.HardwareControlUnavailableMessage);
        Assert.Equal(failed.Message, viewModel.ConnectionStatus);
        Assert.False(viewModel.HasFanControlUnavailableMessage);
        Assert.False(viewModel.CanControlHardware);

        Assert.True(viewModel.CanCheckCurrentState);
        Assert.True(viewModel.ShowHardwareControlStateCheck);

        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, failed with
        {
            Message = "Checking connection",
            ObservationReason = DeviceObservationReason.RefreshingControls,
        });
        Assert.Contains("checking", viewModel.HardwareControlUnavailableMessage);
        Assert.DoesNotContain("Troubleshooting", viewModel.HardwareControlUnavailableMessage);

        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, failed with
        {
            ActivePowerSource = PowerSource.ExternalUnknown,
            Message = "Unclassified charger",
        });
        Assert.Contains("could not identify the charger", viewModel.HardwareControlUnavailableMessage);
        Assert.False(viewModel.CanControlHardware);

        client.PendingObservation = new TaskCompletionSource<ServiceStatusSnapshot>(
            TaskCreationOptions.RunContinuationsAsynchronously);
        Task<bool> check = viewModel.CheckCurrentStateAsync(CancellationToken.None);
        await client.ObservationStarted.Task;
        Assert.False(viewModel.CanCheckCurrentState);
        Assert.True(viewModel.ShowHardwareControlStateCheck);
        client.PendingObservation.SetResult(CreateStatus(verified: true, blocked: false) with
        {
            Revision = 2,
        });
        Assert.True(await check);
        Assert.Equal(LiveReadingSensors.None, client.RequestedLiveReadings.Last());
        Assert.Equal(0, client.ReapplyChangedSettingsCalls);
        Assert.False(viewModel.HasHardwareControlUnavailableMessage);
        Assert.Empty(viewModel.HardwareControlUnavailableMessage);
        Assert.True(viewModel.CanControlHardware);
        Assert.False(viewModel.ShowHardwareControlStateCheck);
    }

    [Fact]
    public async Task FanControlGuidance_TracksPowerAndHyperBoostRestrictions()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        var notifications = new ConcurrentPropertySet();
        viewModel.PropertyChanged += (_, args) =>
        {
            if (args.PropertyName is { } name)
            {
                notifications.Add(name);
            }
        };
        ServiceStatusSnapshot ready = CreateStatus(verified: true, blocked: false);
        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, ready);
        Assert.Empty(viewModel.FanControlUnavailableMessage);
        Assert.True(viewModel.CanChangeFanMode);

        foreach (PowerSource source in new[] { PowerSource.Battery, PowerSource.UsbC })
        {
            await PublishStatusAndWaitAsync(client, dispatcher, viewModel, ready with
            {
                ActivePowerSource = source,
                Message = source.ToString(),
            });
            Assert.True(viewModel.CanChangeFanMode);
            Assert.False(viewModel.HasFanControlUnavailableMessage);
            Assert.Contains(viewModel.AvailableActiveFanModeOptions,
                option => option.Value == FanMode.Fixed);
            Assert.Equal(source == PowerSource.UsbC,
                viewModel.AvailableActiveFanModeOptions.Any(option => option.Value == FanMode.ManualCurve));
            Assert.True(viewModel.SetFanModeCommand.CanExecute(FanMode.Fixed));
            Assert.Equal(source == PowerSource.UsbC,
                viewModel.SetFanModeCommand.CanExecute(FanMode.ManualCurve));
            Assert.False(viewModel.HasHardwareControlUnavailableMessage);
        }

        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, ready with
        {
            ConfirmedState = ready.ConfirmedState! with
            {
                HyperBoostActive = true,
            },
            Message = "HyperBoost active",
        });
        Assert.False(viewModel.CanChangeFanMode);
        Assert.Contains("Turn off HyperBoost", viewModel.FanControlUnavailableMessage);

        await PublishStatusAndWaitAsync(client, dispatcher, viewModel, ready);
        Assert.True(viewModel.CanChangeFanMode);
        Assert.False(viewModel.HasFanControlUnavailableMessage);
        Assert.Contains(nameof(viewModel.FanControlUnavailableMessage), notifications);
        Assert.Contains(nameof(viewModel.HasFanControlUnavailableMessage), notifications);
    }

    private static ServiceStatusSnapshot CreateStatus(
        bool verified,
        bool blocked,
        IReadOnlyList<string>? conflicts = null,
        string message = "Ready",
        DeviceCapabilities? capabilities = null)
    {
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        return new ServiceStatusSnapshot(
            1,
            verified,
            blocked,
            conflicts ?? [],
            null,
            [],
            message,
            capabilities ?? (verified
                ? DeviceCapabilities.SafeTargetDefaults() with
                {
                    ChargeLimits = ChargeLimits(),
                    SupportsBatteryProtectionOff = true,
                    SupportsTemporaryFullCharge = true,
                }
                : DeviceCapabilities.Unavailable()),
            verified
                ? new ConfirmedDeviceState(
                    null,
                    null,
                    new ConfirmedBatteryState(true, 80, false),
                    null)
                : null,
            profiles,
            new DesiredDeviceState(
                new ResolvedSetting<PerformancePreset>(
                    profiles.PluggedIn.Performance,
                    SettingValueSource.PowerProfile),
                new ResolvedSetting<FanMode>(
                    profiles.PluggedIn.Fans,
                    SettingValueSource.PowerProfile),
                new ResolvedSetting<LightingSettings>(
                    profiles.PluggedIn.Lighting,
                    SettingValueSource.PowerProfile),
                new DesiredBatteryState(profiles.BatteryPolicy, true, false)),
            PowerSource.PluggedIn,
            null,
            null,
            null,
            null,
            false,
            Firmware: null,
            ServiceVersion: "0.1.0-test");
    }

    private static Task WaitUntilAsync(Func<bool> condition) =>
        OpenBlade.Testing.AsyncTest.WaitUntilAsync(BetweenUpdates(UiUpdateLock, condition));

    private static async Task PublishStatusAndWaitAsync(
        FakeServiceClient client,
        RecordingDispatcher dispatcher,
        MainViewModel viewModel,
        ServiceStatusSnapshot status)
    {
        var applied = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        dispatcher.AfterInvoke = () =>
        {
            if (viewModel.ConnectionStatus == status.Message)
            {
                applied.TrySetResult();
            }
        };
        try
        {
            client.Publish(status);
            await applied.Task.WaitAsync(TimeSpan.FromSeconds(5));
        }
        finally
        {
            dispatcher.AfterInvoke = null;
        }
    }

    private static (
        ServiceStatusSnapshot Status,
        GpuClockOffsetSettings LegacyOffsets) CreateLegacyGpuTuningStatus(string message)
    {
        ServiceStatusSnapshot baseline = CreateStatus(verified: true, blocked: false);
        var legacyOffsets = new GpuClockOffsetSettings(100, 200);
        return (
            baseline with
            {
                Message = message,
                Capabilities = baseline.Capabilities! with
                {
                    GpuOverclock = new GpuOverclockCapabilities(
                        new DeviceNumericRange(-1000, 400, 10),
                        new DeviceNumericRange(-1000, 3000, 10),
                        DeviceFeatureAccess.ReadWrite),
                },
                Profiles = baseline.Profiles with
                {
                    PluggedIn = baseline.Profiles.PluggedIn with
                    {
                        CustomPerformance = CustomPerformanceSettings.Default with
                        {
                            GpuClockOffsets = legacyOffsets,
                        },
                    },
                },
            },
            legacyOffsets);
    }

    private static HashSet<int> ChargeLimits() => [50, 55, 60, 65, 70, 75, 80];

    private sealed class ConcurrentPropertySet : IReadOnlyCollection<string>
    {
        private readonly ConcurrentDictionary<string, byte> values = new();

        public int Count => values.Count;

        public bool Add(string value) => values.TryAdd(value, 0);

        public bool Contains(string value) => values.ContainsKey(value);

        public void Clear() => values.Clear();

        public IEnumerator<string> GetEnumerator() => values.Keys.GetEnumerator();

        IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();
    }

    private static readonly object UiUpdateLock = new();

    private sealed class RecordingDispatcher : IUiDispatcher
    {
        private Action? afterInvoke;
        private int calls;
        private int completedCalls;

        public int Calls => Volatile.Read(ref calls);

        public int CompletedCalls => Volatile.Read(ref completedCalls);

        public Action? AfterInvoke
        {
            get => Volatile.Read(ref afterInvoke);
            set => Volatile.Write(ref afterInvoke, value);
        }

        public Task InvokeAsync(Action action, CancellationToken token)
        {
            lock (UiUpdateLock)
            {
                token.ThrowIfCancellationRequested();
                calls++;
                action();
                completedCalls++;
                AfterInvoke?.Invoke();
            }
            return Task.CompletedTask;
        }
    }

    private sealed class PendingDispatcher : IUiDispatcher
    {
        private readonly TaskCompletionSource completion = new(
            TaskCreationOptions.RunContinuationsAsynchronously);
        private Action? queuedAction;

        public TaskCompletionSource InvocationStarted { get; } = new(
            TaskCreationOptions.RunContinuationsAsynchronously);

        public Task InvokeAsync(Action action, CancellationToken token)
        {
            token.ThrowIfCancellationRequested();
            Assert.Null(Interlocked.CompareExchange(ref queuedAction, action, null));
            InvocationStarted.TrySetResult();
            return completion.Task;
        }

        public void RunQueuedAction()
        {
            Action action = Interlocked.Exchange(ref queuedAction, null)
                ?? throw new InvalidOperationException("No dispatcher action was queued.");
            action();
            completion.TrySetResult();
        }
    }

    private sealed class StubFirmwareUpdateClient : IRazerFirmwareUpdateClient
    {
        public Task<RazerPublishedFirmwareVersions> GetPublishedVersionsAsync(
            RazerFirmwareSupportPage supportPage,
            CancellationToken cancellationToken) =>
            Task.FromResult(new RazerPublishedFirmwareVersions(null, null, null));
    }

    private sealed class MutableTimeProvider(DateTimeOffset now) : TimeProvider
    {
        private long timestamp;

        public override DateTimeOffset GetUtcNow() => now;

        public override long TimestampFrequency => TimeSpan.TicksPerSecond;

        public override long GetTimestamp() => timestamp;

        public void Advance(TimeSpan amount)
        {
            now += amount;
            timestamp += amount.Ticks;
        }
    }

    private sealed class FakeServiceClient : OpenBlade.Testing.UnavailableServiceClient, IServiceClient
    {
        private readonly Channel<ServiceWatchUpdate> statuses = Channel.CreateUnbounded<ServiceWatchUpdate>();
        private readonly TaskCompletionSource mutationCompletion = new(TaskCreationOptions.RunContinuationsAsynchronously);
        private readonly TaskCompletionSource exportCompletion = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public int WatchCalls { get; private set; }
        public int MutationCalls { get; private set; }
        public List<string> MutationOperations { get; } = [];
        public int ExportCalls { get; private set; }
        public bool? LastExportLiveReadingsEnabled { get; private set; }
        public int ObservationCalls { get; private set; }
        public int GetStatusCalls { get; private set; }
        public List<bool> IncludeLiveReadingsRequests { get; } = [];
        public List<LiveReadingSensors> RequestedLiveReadings { get; } = [];
        public TaskCompletionSource<ServiceStatusSnapshot>? PendingObservation { get; set; }
        public TaskCompletionSource ObservationStarted { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public bool BlockMutations { get; set; }
        public bool BlockExports { get; init; }
        public bool WatchCanceled { get; private set; }
        public bool MutationCanceled { get; private set; }
        public PerformanceOverride? PerformanceOverride { get; private set; }
        public GpuClockTuningSettings? GpuClockTuningRequest { get; private set; }
        public OverrideLifetime? GpuClockTuningLifetime { get; private set; }
        public ManualOverride<FanMode>? FanOverride { get; private set; }
        public FanControlSettings? LastFanControlSettings { get; private set; }
        public ManualOverride<LightingSettings>? LightingOverride { get; private set; }
        public int IndependentLightingMutationCalls { get; private set; }
        public ManualOverride<IndependentLightingSettings>? IndependentLightingOverride { get; private set; }
        public bool? ExternalLightingOverridePolicy { get; private set; }
        public ThermalControlPolicy? ThermalControlPolicyRequest { get; private set; }
        public int ThermalDisclosureAcknowledgementCalls { get; private set; }
        public LightingRefreshRate? LightingRefreshRate { get; private set; }
        public bool? FirmwareCompatibilityOverride { get; private set; }
        public int ResumeExperimentalWritesCalls { get; private set; }
        public int ReapplyChangedSettingsCalls { get; private set; }
        public int RecoverHyperBoostRestoreCalls { get; private set; }
        public bool? BatteryProtectionEnabled { get; private set; }
        public BatteryPolicy? BatteryPolicy { get; private set; }
        public bool? FullChargeEnabled { get; private set; }
        public bool? HyperBoostEnabled { get; private set; }
        public ProfileSet? LastProfiles { get; private set; }
        public TaskCompletionSource MutationStarted { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public TaskCompletionSource ExportStarted { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public ControlOperationResult NextResult { get; set; } = new(ControlOperationStatus.Applied, "Applied");
        public Exception? MutationFailure { get; init; }
        public Exception? WatchFailure { get; init; }
        public Queue<ControlOperationResult> MutationResults { get; } = [];
        public ServiceStatusSnapshot? CurrentStatus { get; private set; }
        public ServiceStatusSnapshot? GetStatusResponse { get; set; }
        public Exception? ExportFailure { get; init; }
        public DiagnosticArchive NextArchive { get; init; } = new(
            "OpenBlade-diagnostics.zip",
            [0x50, 0x4B, 0x03, 0x04]);
        public void Publish(ServiceStatusSnapshot status)
        {
            CurrentStatus = status;
            statuses.Writer.TryWrite(new ServiceWatchUpdate.Connected(status));
        }
        public void PublishReconnecting() => statuses.Writer.TryWrite(new ServiceWatchUpdate.Reconnecting());
        public void CompleteWatch() => statuses.Writer.TryComplete();
        public void CompleteMutation() => mutationCompletion.TrySetResult();
        public void CompleteExport() => exportCompletion.TrySetResult();

        public override async IAsyncEnumerable<ServiceWatchUpdate> WatchStatusAsync(
            [System.Runtime.CompilerServices.EnumeratorCancellation] CancellationToken token)
        {
            WatchCalls++;
            if (WatchFailure is not null)
            {
                await Task.Yield();
                throw WatchFailure;
            }
            try
            {
                await foreach (ServiceWatchUpdate status in statuses.Reader.ReadAllAsync(token))
                {
                    yield return status;
                }
            }
            finally
            {
                WatchCanceled = token.IsCancellationRequested;
            }
        }

        public override Task<ServiceStatusSnapshot> GetStatusAsync(CancellationToken token)
        {
            token.ThrowIfCancellationRequested();
            GetStatusCalls++;
            return Task.FromResult(GetStatusResponse ?? CurrentStatus ?? throw new InvalidOperationException(
                "No status has been published."));
        }

        public override Task<ServiceStatusSnapshot> ObserveStateAsync(
            bool includeLiveReadings,
            CancellationToken cancellationToken)
        {
            return ObserveStateAsync(
                includeLiveReadings ? LiveReadingSensors.All : LiveReadingSensors.None,
                cancellationToken);
        }

        public override Task<ServiceStatusSnapshot> ObserveStateAsync(
            LiveReadingSensors requestedLiveReadings,
            CancellationToken cancellationToken)
        {
            ObservationCalls++;
            RequestedLiveReadings.Add(requestedLiveReadings);
            IncludeLiveReadingsRequests.Add(requestedLiveReadings != LiveReadingSensors.None);
            ObservationStarted.TrySetResult();
            return PendingObservation is not null
                ? PendingObservation.Task.WaitAsync(cancellationToken)
                : throw new NotSupportedException();
        }

        public override async Task<DiagnosticArchive> ExportDiagnosticsAsync(
            bool liveReadingsEnabled,
            CancellationToken token)
        {
            ExportCalls++;
            LastExportLiveReadingsEnabled = liveReadingsEnabled;
            ExportStarted.TrySetResult();
            if (ExportFailure is not null)
            {
                throw ExportFailure;
            }
            if (BlockExports)
            {
                await exportCompletion.Task.WaitAsync(token);
            }
            return NextArchive;
        }

        public override Task<ControlOperationResult> UpdateProfilesAsync(
            ProfileSet profiles,
            CancellationToken token)
        {
            LastProfiles = profiles;
            if (CurrentStatus is not null)
            {
                PowerProfile active = CurrentStatus.ActivePowerSource switch
                {
                    PowerSource.Battery => profiles.Battery,
                    PowerSource.UsbC => profiles.UsbC,
                    _ => profiles.PluggedIn,
                };
                CurrentStatus = CurrentStatus with
                {
                    Profiles = profiles,
                    BatteryPolicyOverride = CurrentStatus.BatteryPolicyOverride
                        == profiles.BatteryPolicy
                            ? null
                            : CurrentStatus.BatteryPolicyOverride,
                    BatteryProtectionOverride = CurrentStatus.BatteryProtectionOverride
                        == active.EffectiveBatteryProtectionEnabled
                            ? null
                            : CurrentStatus.BatteryProtectionOverride,
                };
            }
            return MutateAsync(token);
        }

        public override Task<ControlOperationResult> SetPerformanceOverrideAsync(
            ManualOverride<PerformancePreset>? value,
            CancellationToken token)
            => SetPerformanceConfigurationOverrideAsync(value, token);

        public override Task<ControlOperationResult> SetPerformanceConfigurationOverrideAsync(
            PerformanceOverride? value,
            CancellationToken token)
        {
            PerformanceOverride = value;
            if (CurrentStatus is not null)
            {
                CurrentStatus = CurrentStatus with { PerformanceOverride = value };
            }
            MutationOperations.Add(value is null
                ? "performance:<clear>"
                : $"performance:{value.Value}");
            return MutateAsync(token);
        }

        public override Task<ControlOperationResult> SetGpuClockTuningAsync(
            GpuClockTuningSettings value,
            OverrideLifetime lifetime,
            CancellationToken token)
        {
            GpuClockTuningRequest = value;
            GpuClockTuningLifetime = lifetime;
            MutationOperations.Add($"gpuTuning:{value.Enabled}");
            return MutateAsync(token);
        }

        public override Task<ControlOperationResult> SetHyperBoostAsync(
            bool enabled,
            CancellationToken token)
        {
            HyperBoostEnabled = enabled;
            if (CurrentStatus?.ConfirmedState is { } confirmed)
            {
                CurrentStatus = CurrentStatus with
                {
                    ConfirmedState = confirmed with { HyperBoostActive = enabled },
                };
            }
            MutationOperations.Add($"hyperBoost:{enabled}");
            return MutateAsync(token);
        }

        public override Task<ControlOperationResult> SetFanOverrideAsync(
            ManualOverride<FanMode>? value,
            CancellationToken token)
        {
            FanOverride = value;
            if (CurrentStatus is not null)
            {
                CurrentStatus = CurrentStatus with { FanOverride = value };
            }
            MutationOperations.Add(value is null
                ? "fans:<clear>"
                : $"fans:{value.Value}");
            return MutateAsync(token);
        }

        public override Task<ControlOperationResult> SetFanControlOverrideAsync(
            ManualOverride<FanMode>? value,
            FanControlSettings? settings,
            CancellationToken token)
        {
            LastFanControlSettings = settings;
            return SetFanOverrideAsync(value, token);
        }

        public Task<ControlOperationResult> SetBatterySaverFanStopAsync(bool enabled, CancellationToken token)
        {
            MutationOperations.Add($"batterySaverFanStop:{enabled}");
            return MutateAsync(token);
        }

        public FanStopSettings? LastFanStopSettings { get; private set; }
        public Task<ControlOperationResult> SetFanStopSettingsAsync(FanStopSettings settings, CancellationToken token)
        {
            LastFanStopSettings = settings;
            MutationOperations.Add("fanStopSettings");
            return MutateAsync(token);
        }

        public Task<ControlOperationResult> ResumeAutomaticFanStopAsync(CancellationToken token)
        {
            MutationOperations.Add("resumeAutomaticFanStop");
            return MutateAsync(token);
        }

        public Task<ControlOperationResult> SetFanStopModeAsync(FanStopMode mode, CancellationToken token)
        {
            MutationOperations.Add($"fanStop:{mode}");
            return MutateAsync(token);
        }
        public override Task<ControlOperationResult> SetLightingOverrideAsync(
            ManualOverride<LightingSettings>? value,
            CancellationToken token)
        {
            LightingOverride = value;
            if (CurrentStatus is not null)
            {
                CurrentStatus = CurrentStatus with { LightingOverride = value };
            }
            MutationOperations.Add(value is null
                ? "lighting:<clear>"
                : $"lighting:{value.Value.Effect}");
            return MutateAsync(token);
        }

        public Task<ControlOperationResult> SetIndependentLightingOverrideAsync(
            ManualOverride<IndependentLightingSettings>? value,
            CancellationToken token)
        {
            IndependentLightingMutationCalls++;
            IndependentLightingOverride = value;
            return MutateAsync(token);
        }

        public override Task<ControlOperationResult> SetExternalLightingOverridePolicyAsync(
            bool enabled,
            CancellationToken token)
        {
            ExternalLightingOverridePolicy = enabled;
            return MutateAsync(token);
        }

        public override Task<ControlOperationResult> SetThermalControlPolicyAsync(
            ThermalControlPolicy policy,
            CancellationToken token)
        {
            ThermalControlPolicyRequest = policy;
            return MutateAsync(token);
        }

        public override Task<ControlOperationResult>
            AcknowledgeThermalPolicyUpgradeDisclosureAsync(CancellationToken token)
        {
            ThermalDisclosureAcknowledgementCalls++;
            return MutateAsync(token);
        }

        public override Task<ControlOperationResult> SetLightingRefreshRateAsync(
            LightingRefreshRate refreshRate,
            CancellationToken token)
        {
            LightingRefreshRate = refreshRate;
            return MutateAsync(token);
        }

        public Task<ControlOperationResult> ResumeExperimentalWritesAsync(
            CancellationToken token)
        {
            ResumeExperimentalWritesCalls++;
            return MutateAsync(token);
        }

        public int ClearLocalDimmingCalls { get; private set; }

        public Task<ControlOperationResult> ClearLocalDimmingAsync(CancellationToken token)
        {
            ClearLocalDimmingCalls++;
            return MutateAsync(token);
        }

        public override Task<ControlOperationResult> SetFirmwareCompatibilityOverrideAsync(
            bool enabled,
            CancellationToken token)
        {
            FirmwareCompatibilityOverride = enabled;
            return MutateAsync(token);
        }

        public override Task<ControlOperationResult> ReapplyChangedSettingsAsync(
            CancellationToken token)
        {
            ReapplyChangedSettingsCalls++;
            return MutateAsync(token);
        }

        public override Task<ControlOperationResult> RecoverHyperBoostRestoreAsync(
            CancellationToken token)
        {
            RecoverHyperBoostRestoreCalls++;
            return MutateAsync(token);
        }

        public override Task<ControlOperationResult> SetBatteryPolicyAsync(
            BatteryPolicy value,
            CancellationToken token)
        {
            BatteryPolicy = value;
            MutationOperations.Add($"battery-policy:{value.ChargeLimitPercent}");
            if (CurrentStatus is not null)
            {
                CurrentStatus = CurrentStatus with
                {
                    BatteryPolicyOverride = value == CurrentStatus.Profiles.BatteryPolicy
                        ? null
                        : value,
                };
            }
            return MutateAsync(token);
        }

        public override Task<ControlOperationResult> SetBatteryProtectionAsync(
            bool enabled,
            CancellationToken token)
        {
            BatteryProtectionEnabled = enabled;
            MutationOperations.Add(enabled ? "battery-protection:on" : "battery-protection:off");
            if (CurrentStatus is not null)
            {
                PowerProfile active = CurrentStatus.ActivePowerSource switch
                {
                    PowerSource.Battery => CurrentStatus.Profiles.Battery,
                    PowerSource.UsbC => CurrentStatus.Profiles.UsbC,
                    _ => CurrentStatus.Profiles.PluggedIn,
                };
                CurrentStatus = CurrentStatus with
                {
                    BatteryProtectionOverride =
                        enabled == active.EffectiveBatteryProtectionEnabled
                            ? null
                            : enabled,
                };
            }
            return BatteryProtectionReply is { } reply
                ? ReplyAfterAsync(reply.Task, MutateAsync(token), token)
                : MutateAsync(token);
        }

        // Holds only the protection reply, so it can arrive after other operations.
        public TaskCompletionSource? BatteryProtectionReply { get; set; }

        private static async Task<ControlOperationResult> ReplyAfterAsync(
            Task reply,
            Task<ControlOperationResult> operation,
            CancellationToken token)
        {
            await reply.WaitAsync(token);
            return await operation;
        }

        public override Task<ControlOperationResult> SetFullChargeOverrideAsync(
            bool enabled,
            CancellationToken token)
        {
            FullChargeEnabled = enabled;
            return MutateAsync(token);
        }

        public ApplyOneShotLaptopControl? OneShotLaptopControl { get; private set; }

        public override Task<ControlOperationResult> ApplyOneShotLaptopControlAsync(
            ApplyOneShotLaptopControl value,
            CancellationToken token)
        {
            OneShotLaptopControl = value;
            return MutateAsync(token);
        }

        private async Task<ControlOperationResult> MutateAsync(CancellationToken token)
        {
            bool shouldBlock = BlockMutations;
            MutationCalls++;
            // Readiness means this request's blocking decision is already latched.
            MutationStarted.TrySetResult();
            if (shouldBlock)
            {
                try
                {
                    await mutationCompletion.Task.WaitAsync(token);
                }
                catch (OperationCanceledException)
                {
                    MutationCanceled = true;
                    throw;
                }
            }
            if (MutationFailure is not null)
            {
                throw MutationFailure;
            }
            return MutationResults.Count > 0 ? MutationResults.Dequeue() : NextResult;
        }
    }

    private sealed class FakeDiagnosticArchiveSaver : IDiagnosticArchiveSaver
    {
        public int Calls { get; private set; }
        public DiagnosticArchive? Archive { get; private set; }
        public int ExactCalls { get; private set; }
        public DiagnosticArchive? ExactArchive { get; private set; }
        public Exception? Failure { get; init; }
        public DiagnosticArchiveSaveResult NextResult { get; init; } = new(
            DiagnosticArchiveSaveStatus.Saved,
            @"C:\Users\Test\Desktop\OpenBlade-diagnostics.zip");

        public Task<DiagnosticArchiveSaveResult> SaveAsync(
            DiagnosticArchive archive,
            CancellationToken token)
        {
            token.ThrowIfCancellationRequested();
            Calls++;
            Archive = archive;
            if (Failure is not null)
            {
                throw Failure;
            }
            return Task.FromResult(NextResult);
        }

        public Task<DiagnosticArchiveSaveResult> SaveExactAsync(
            DiagnosticArchive archive,
            CancellationToken token)
        {
            token.ThrowIfCancellationRequested();
            ExactCalls++;
            ExactArchive = archive;
            if (Failure is not null)
            {
                throw Failure;
            }
            return Task.FromResult(NextResult);
        }
    }

    private sealed class FakeExternalUriLauncher : IExternalUriLauncher
    {
        public List<Uri> Opened { get; } = [];
        public int SavesAtLaunch { get; set; }
        public Func<int>? SaveCounter { get; init; }
        public bool Result { get; init; } = true;
        public Exception? Failure { get; init; }

        public Task<bool> OpenAsync(Uri uri, CancellationToken token)
        {
            token.ThrowIfCancellationRequested();
            Opened.Add(uri);
            SavesAtLaunch = SaveCounter?.Invoke() ?? 0;
            return Failure is not null
                ? Task.FromException<bool>(Failure)
                : Task.FromResult(Result);
        }
    }

    private sealed class FakeStartupRegistration(bool enabled) : IStartupRegistration
    {
        public bool Enabled { get; private set; } = enabled;
        public Exception? Failure { get; init; }
        public TaskCompletionSource<bool>? PendingRead { get; init; }
        public bool IgnoreReadCancellation { get; init; }
        public TaskCompletionSource ReadStarted { get; } = new(
            TaskCreationOptions.RunContinuationsAsynchronously);
        public TaskCompletionSource ReadCompleted { get; } = new(
            TaskCreationOptions.RunContinuationsAsynchronously);
        public List<bool> Requests { get; } = [];

        public async Task<bool> IsEnabledAsync(CancellationToken cancellationToken)
        {
            ReadStarted.TrySetResult();
            try
            {
                cancellationToken.ThrowIfCancellationRequested();
                if (PendingRead is null)
                {
                    return Enabled;
                }

                return IgnoreReadCancellation
                    ? await PendingRead.Task
                    : await PendingRead.Task.WaitAsync(cancellationToken);
            }
            finally
            {
                ReadCompleted.TrySetResult();
            }
        }

        public Task SetEnabledAsync(bool enabled, CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            Requests.Add(enabled);
            if (Failure is not null)
            {
                throw Failure;
            }

            Enabled = enabled;
            return Task.CompletedTask;
        }
    }
}
