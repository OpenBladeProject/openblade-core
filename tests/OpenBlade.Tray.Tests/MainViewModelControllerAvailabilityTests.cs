using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.Tray.Tests;

public sealed partial class MainViewModelTests
{
    [Theory]
    [InlineData("RazerAppEngine", "razerwdl", "Razer Synapse is running")]
    [InlineData("Razer Chroma SDK Server", "Razer Gaming Services Updater", "Other Razer software is running")]
    public async Task UnverifiedLaptopWithControllers_ShowsUnavailableControlsAndRecovers(
        string firstController,
        string secondController,
        string attentionSummary)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();

        // A competing controller can stop the initial probe before HID enumeration.
        ServiceStatusSnapshot blocked = CreateStatus(
            verified: false,
            blocked: true,
            conflicts: [firstController, secondController]);
        await PushAsync(client, dispatcher, blocked);

        Assert.Equal("Controls unavailable", viewModel.ProfileStateLabel);
        Assert.Equal("Controls unavailable", viewModel.ControlAccessStatus);
        Assert.Equal("Controls unavailable", viewModel.TroubleshootingControlsStatus);
        Assert.Equal("Controls unavailable", viewModel.PerformanceSourceLabel);
        Assert.Equal("Controls unavailable", viewModel.FanSourceLabel);
        Assert.Equal("Controls unavailable", viewModel.LightingSourceLabel);
        Assert.Equal("Controls unavailable", viewModel.BatterySourceLabel);
        Assert.True(viewModel.IsReadinessWarning);
        Assert.False(viewModel.IsReadinessError);
        Assert.False(viewModel.IsReadinessReady);
        Assert.False(viewModel.CanControlHardware);
        Assert.False(viewModel.CanRequestHardwareControl);
        Assert.True(viewModel.CanOfferRazerControllerStop);
        Assert.True(viewModel.CanCheckCurrentState);
        Assert.True(viewModel.HasAttention);
        Assert.Equal(attentionSummary, viewModel.AttentionSummary);
        Assert.Equal($"{firstController}, {secondController}", viewModel.TroubleshootingOtherRazerSoftwareStatus);
        Assert.Contains("open Troubleshooting", viewModel.HardwareControlUnavailableMessage);
        Assert.Contains("running Razer software", viewModel.HardwareControlUnavailableMessage);
        Assert.Contains("Check current state", viewModel.HardwareControlUnavailableMessage);
        Assert.False(viewModel.HasLightingCapability);
        Assert.True(viewModel.IsLightingControlUnavailableNoticeVisible);
        Assert.Equal(viewModel.HardwareControlUnavailableMessage, viewModel.LightingControlUnavailableMessage);

        // Clearing a controller does not prove that the laptop is present.
        await PushAsync(client, dispatcher, blocked with
        {
            Revision = 2,
            PotentialControllers = [],
        });
        Assert.Equal("Laptop not found", viewModel.ProfileStateLabel);
        Assert.Equal("Laptop not found", viewModel.ControlAccessStatus);
        Assert.False(viewModel.IsReadinessWarning);
        Assert.True(viewModel.IsReadinessError);
        Assert.False(viewModel.CanControlHardware);
        Assert.False(viewModel.HasAttention);
        Assert.False(viewModel.CanOfferRazerControllerStop);
        Assert.DoesNotContain("running Razer software", viewModel.HardwareControlUnavailableMessage);

        await PushAsync(client, dispatcher,
            CreateStatus(verified: true, blocked: false) with { Revision = 3 });
        Assert.Equal("Ready", viewModel.ProfileStateLabel);
        Assert.Equal("Ready", viewModel.ControlAccessStatus);
        Assert.True(viewModel.IsReadinessReady);
        Assert.False(viewModel.IsReadinessWarning);
        Assert.False(viewModel.IsReadinessError);
        Assert.True(viewModel.CanControlHardware);
        Assert.False(viewModel.CanOfferRazerControllerStop);
        Assert.Empty(viewModel.HardwareControlUnavailableMessage);
    }

    [Fact]
    public async Task UnverifiedLaptopWithDetectionWarning_ShowsUnavailableControlsAndNotifiesWhenCleared()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot blocked = CreateStatus(verified: false, blocked: true) with
        {
            ControllerDetectionWarning = "Controller inventory failed.",
        };
        await PushAsync(client, dispatcher, blocked);

        Assert.Equal("Controls unavailable", viewModel.ProfileStateLabel);
        Assert.Equal("Controls unavailable", viewModel.ControlAccessStatus);
        Assert.Equal("Controls unavailable", viewModel.PerformanceSourceLabel);
        Assert.True(viewModel.IsReadinessWarning);
        Assert.False(viewModel.IsReadinessError);
        Assert.False(viewModel.CanControlHardware);
        Assert.Equal("Controller detection needs attention", viewModel.AttentionSummary);
        Assert.False(viewModel.CanOfferRazerControllerStop);
        Assert.Contains("Check current state", viewModel.HardwareControlUnavailableMessage);
        Assert.Equal(viewModel.HardwareControlUnavailableMessage, viewModel.LightingControlUnavailableMessage);

        var changed = new List<string?>();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName);
        await PushAsync(client, dispatcher, blocked with
        {
            Revision = 2,
            ControllerDetectionWarning = null,
        });
        Assert.Equal("Laptop not found", viewModel.ProfileStateLabel);
        Assert.True(viewModel.IsReadinessError);
        Assert.False(viewModel.IsReadinessWarning);
        Assert.DoesNotContain("running Razer software", viewModel.HardwareControlUnavailableMessage);
        Assert.DoesNotContain("running Razer software", viewModel.LightingControlUnavailableMessage);
        Assert.Contains(nameof(MainViewModel.ProfileStateLabel), changed);
        Assert.Contains(nameof(MainViewModel.ControlAccessStatus), changed);
        Assert.Contains(nameof(MainViewModel.HardwareControlUnavailableMessage), changed);
        Assert.Contains(nameof(MainViewModel.LightingControlUnavailableMessage), changed);
        Assert.Contains(nameof(MainViewModel.IsReadinessWarning), changed);
        Assert.Contains(nameof(MainViewModel.IsReadinessError), changed);
    }

    [Theory]
    [InlineData(SessionControlAccess.InactiveSession, "Another user is controlling OpenBlade", "active Windows user session")]
    [InlineData(SessionControlAccess.NotInteractive, "Interactive session required", "interactive Windows session")]
    public async Task UnverifiedLaptopWithControllers_PreservesSessionSpecificGuidance(
        SessionControlAccess access,
        string expectedStatus,
        string expectedGuidance)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        await PushAsync(client, dispatcher,
            CreateStatus(verified: false, blocked: true, conflicts: ["RazerAppEngine"]) with
            {
                ControlAccess = access,
            });

        Assert.Equal("Controls unavailable", viewModel.ProfileStateLabel);
        Assert.Equal(expectedStatus, viewModel.ControlAccessStatus);
        Assert.Contains(expectedGuidance, viewModel.HardwareControlUnavailableMessage);
        Assert.DoesNotContain("running Razer software", viewModel.HardwareControlUnavailableMessage);
        Assert.False(viewModel.CanRequestHardwareControl);
        Assert.False(viewModel.CanControlHardware);
        Assert.False(viewModel.CanOfferRazerControllerStop);
    }

    [Theory]
    [InlineData(true, FirmwareCompatibilityStatus.ModelScoped, "Laptop not supported", false)]
    [InlineData(false, FirmwareCompatibilityStatus.UntestedBlocked, "Incompatible firmware", true)]
    [InlineData(false, FirmwareCompatibilityStatus.ModelScoped, "Checking laptop", false)]
    public async Task UnverifiedLaptopWithControllers_PreservesSpecificAdmissionStates(
        bool unsupported,
        FirmwareCompatibilityStatus firmware,
        string expected,
        bool warning)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();

        await PushAsync(client, dispatcher,
            CreateStatus(verified: false, blocked: true, conflicts: ["RazerAppEngine"]) with
            {
                UnsupportedLaptop = unsupported,
                FirmwareCompatibility = firmware,
                ObservationReason = expected == "Checking laptop"
                    ? DeviceObservationReason.CheckingConnection
                    : DeviceObservationReason.None,
            });

        Assert.Equal(expected, viewModel.ProfileStateLabel);
        Assert.Equal(expected, viewModel.ControlAccessStatus);
        Assert.Equal(expected, viewModel.PerformanceSourceLabel);
        Assert.Equal(warning, viewModel.IsReadinessWarning);
        Assert.False(viewModel.CanControlHardware);
        Assert.False(viewModel.CanOfferRazerControllerStop);
    }

    // An unconfirmed performance change on a laptop with GPU clock tuning may be
    // waiting for a driver read, which an idle GPU defers; say when it resolves.
    [Theory]
    [InlineData(DeviceSubsystem.Performance, true, false, true)]
    [InlineData(DeviceSubsystem.Performance, false, true, true)]
    [InlineData(DeviceSubsystem.Performance, false, false, false)]
    [InlineData(DeviceSubsystem.Fans, true, true, false)]
    public async Task UnconfirmedWrite_MessageSaysWhenGpuClockTuningIsCheckedAgain(
        DeviceSubsystem unconfirmed,
        bool gpuTuning,
        bool gpuCapability,
        bool mentionsGpu)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: true);
        status = status with
        {
            UnconfirmedWrites = [unconfirmed],
            Capabilities = status.Capabilities! with
            {
                GpuOverclock = gpuCapability
                    ? new GpuOverclockCapabilities(
                        new DeviceNumericRange(-1000, 400, 1),
                        new DeviceNumericRange(-1000, 3000, 1),
                        DeviceFeatureAccess.ReadWrite)
                    : null,
            },
            DesiredState = status.DesiredState with
            {
                GpuClockTuning = gpuTuning
                    ? new GpuClockTuningSettings(true, new GpuClockOffsetSettings(200, 500))
                    : null,
            },
        };

        await PushAsync(client, dispatcher, status);

        string message = viewModel.HardwareControlUnavailableMessage;
        Assert.StartsWith("OpenBlade could not confirm a previous change.", message, StringComparison.Ordinal);
        Assert.Equal(mentionsGpu, message.Contains("when the GPU is next in use or the power source changes", StringComparison.Ordinal));
    }
}
