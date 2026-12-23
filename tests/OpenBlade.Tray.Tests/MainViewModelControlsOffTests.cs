using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.Tray.Tests;

public sealed partial class MainViewModelTests
{
    private const string FansNotReturnedMessage =
        "Laptop controls are off because OpenBlade closed without returning the fans to automatic control. Restarting won’t turn them back on. In About, select Export diagnostics, then Report a problem.";

    // A restart is offered only where the reason can be a read that failed for a moment.
    [Theory]
    [InlineData(1, false)]
    [InlineData(2, true)]
    [InlineData(3, false)]
    [InlineData(4, false)]
    [InlineData(5, false)]
    [InlineData(6, true)]
    [InlineData(7, true)]
    public void ControlsOffMessage_SaysWhyAndWhatToDo(int value, bool restartCanHelp)
    {
        using var culture = new CultureScope("en-US");
        string message = ControlsOffPresentation.Message((ControlsOffReason)value);

        Assert.StartsWith("Laptop controls are off because OpenBlade", message, StringComparison.Ordinal);
        Assert.Contains("select Export diagnostics, then Report a problem.", message, StringComparison.Ordinal);
        Assert.Equal(restartCanHelp, message.Contains("Restart the laptop. If controls stay off,", StringComparison.Ordinal));
        Assert.Equal(!restartCanHelp, message.Contains("Restarting won’t turn them back on.", StringComparison.Ordinal));
    }

    [Theory]
    [InlineData("zh-CN", "“导出诊断信息”", "“报告问题”")]
    [InlineData("ru-RU", "«Экспорт диагностики»", "«Сообщить о проблеме»")]
    public void ControlsOffMessage_IsTranslatedForEveryReason(string culture, string export, string report)
    {
        using var scope = new CultureScope(culture);
        ControlsOffReason[] reasons = [.. Enum.GetValues<ControlsOffReason>().Skip(1)];
        string[] messages = [.. reasons.Select(ControlsOffPresentation.Message)];

        Assert.Equal(reasons.Length, messages.Distinct(StringComparer.Ordinal).Count());
        Assert.All(messages, message =>
        {
            Assert.DoesNotContain("Laptop controls", message, StringComparison.Ordinal);
            Assert.Contains(export, message, StringComparison.Ordinal);
            Assert.Contains(report, message, StringComparison.Ordinal);
        });
        Assert.Empty(ControlsOffPresentation.Message(ControlsOffReason.None));
    }

    [Fact]
    public async Task ControlsOffReason_ReplacesEveryPagesOwnReasonAndNotifies()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        ControlsOffReason reason = ControlsOffReason.None;
        viewModel.ReadControlsOffReason = status =>
            status.Revision >= 2 ? reason : ControlsOffReason.None;
        await viewModel.StartAsync();
        ServiceStatusSnapshot blocked = CreatePadlessHyperBoostStatus(
            CreateStatus(verified: true, blocked: true)) with
        {
            WritesBlocked = true,
        };
        await PushAsync(client, dispatcher, blocked);

        Assert.False(viewModel.HasControlsOffMessage);
        Assert.Empty(viewModel.ControlsOffMessage);
        Assert.Contains("Select Check current state", viewModel.HardwareControlUnavailableMessage);
        Assert.True(viewModel.CanCheckCurrentState);
        Assert.True(viewModel.ShowHardwareControlStateCheck);
        Assert.True(viewModel.HasHyperBoostUnavailableReason);
        Assert.NotEqual(FansNotReturnedMessage, viewModel.LightingControlUnavailableMessage);

        // Only the reason changes, so nothing else can trigger the notifications.
        reason = ControlsOffReason.FansNotReturned;
        var changed = new List<string?>();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName);
        await PushAsync(client, dispatcher, blocked with { Revision = 2 });

        Assert.True(viewModel.HasControlsOffMessage);
        Assert.Equal(FansNotReturnedMessage, viewModel.ControlsOffMessage);
        Assert.Equal(FansNotReturnedMessage, viewModel.HardwareControlUnavailableMessage);
        Assert.Equal(FansNotReturnedMessage, viewModel.LightingControlUnavailableMessage);
        Assert.True(viewModel.IsLightingControlUnavailableNoticeVisible);
        Assert.Empty(viewModel.HyperBoostUnavailableReason);
        Assert.False(viewModel.HasHyperBoostUnavailableReason);
        Assert.Empty(viewModel.FanControlUnavailableMessage);
        Assert.False(viewModel.CanCheckCurrentState);
        Assert.False(viewModel.ShowHardwareControlStateCheck);
        Assert.False(viewModel.CanControlHardware);
        Assert.Equal("Controls unavailable", viewModel.ControlAccessStatus);
        string[] properties =
        [
            nameof(MainViewModel.ControlsOffMessage),
            nameof(MainViewModel.HasControlsOffMessage),
            nameof(MainViewModel.HardwareControlUnavailableMessage),
            nameof(MainViewModel.LightingControlUnavailableMessage),
            nameof(MainViewModel.HyperBoostUnavailableReason),
            nameof(MainViewModel.HasHyperBoostUnavailableReason),
            nameof(MainViewModel.CanCheckCurrentState),
            nameof(MainViewModel.ShowHardwareControlStateCheck),
        ];
        foreach (string property in properties)
        {
            Assert.Contains(property, changed);
        }

        // The reason outlasts a repeated reading, and an unchanged status is silent.
        await PushAsync(client, dispatcher, blocked with
        {
            Revision = 3,
            ObservationReason = DeviceObservationReason.RefreshingControls,
        });
        Assert.Equal(FansNotReturnedMessage, viewModel.HardwareControlUnavailableMessage);
        changed.Clear();
        await PushAsync(client, dispatcher, blocked with
        {
            Revision = 4,
            ObservationReason = DeviceObservationReason.RefreshingControls,
        });
        Assert.Empty(changed);

        client.PublishReconnecting();
        await WaitUntilAsync(() => !viewModel.IsConnected);
        Assert.False(viewModel.HasControlsOffMessage);
        Assert.Contains("Start service", viewModel.HardwareControlUnavailableMessage);
        Assert.Contains(nameof(MainViewModel.ControlsOffMessage), changed);
        Assert.Contains(nameof(MainViewModel.HasControlsOffMessage), changed);
    }

    // A service that could not start reading has not verified the laptop either.
    [Fact]
    public async Task ControlsOffReason_ExplainsAnUnverifiedLaptopAndNotifies()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        viewModel.ReadControlsOffReason = status =>
            status.Revision == 2 ? ControlsOffReason.LaptopReadUnavailable : ControlsOffReason.None;
        await viewModel.StartAsync();
        ServiceStatusSnapshot unread = CreateStatus(verified: false, blocked: true);
        await PushAsync(client, dispatcher, unread);
        Assert.Equal("Laptop not found", viewModel.ProfileStateLabel);
        Assert.True(viewModel.IsReadinessError);

        var changed = new List<string?>();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName);
        await PushAsync(client, dispatcher, unread with { Revision = 2 });

        Assert.Contains("couldn’t start reading the laptop’s settings", viewModel.HardwareControlUnavailableMessage);
        Assert.Equal(viewModel.ControlsOffMessage, viewModel.HardwareControlUnavailableMessage);
        Assert.Equal(viewModel.ControlsOffMessage, viewModel.LightingControlUnavailableMessage);
        Assert.Equal("Controls unavailable", viewModel.ProfileStateLabel);
        Assert.Equal("Controls unavailable", viewModel.ControlAccessStatus);
        Assert.Equal("Controls unavailable", viewModel.PerformanceSourceLabel);
        Assert.True(viewModel.IsReadinessWarning);
        Assert.False(viewModel.IsReadinessError);
        Assert.True(viewModel.ExportDiagnosticsCommand.CanExecute(null));
        string[] properties =
        [
            nameof(MainViewModel.ProfileStateLabel),
            nameof(MainViewModel.ControlAccessStatus),
            nameof(MainViewModel.PerformanceSourceLabel),
            nameof(MainViewModel.IsReadinessWarning),
            nameof(MainViewModel.IsReadinessError),
        ];
        foreach (string property in properties)
        {
            Assert.Contains(property, changed);
        }
    }

    // Another session, an unsupported laptop and working controls keep their own state.
    [Theory]
    [InlineData(true, true, SessionControlAccess.InactiveSession, false)]
    [InlineData(true, true, SessionControlAccess.NotInteractive, false)]
    [InlineData(true, false, SessionControlAccess.Active, false)]
    [InlineData(false, true, SessionControlAccess.Active, true)]
    public async Task ControlsOffReason_DoesNotHideAStateTheUserCanActOn(
        bool verified,
        bool blocked,
        SessionControlAccess access,
        bool unsupported)
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        viewModel.ReadControlsOffReason = _ => ControlsOffReason.SessionInterrupted;
        await viewModel.StartAsync();
        await PushAsync(client, dispatcher, CreateStatus(verified, blocked) with
        {
            ControlAccess = access,
            UnsupportedLaptop = unsupported,
        });

        Assert.False(viewModel.HasControlsOffMessage);
        Assert.DoesNotContain("Laptop controls are off", viewModel.HardwareControlUnavailableMessage);
    }

    [Fact]
    public async Task ControlsOffReason_OutranksUncertainWritesAndHyperBoostRecovery()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        ControlsOffReason reason = ControlsOffReason.None;
        viewModel.ReadControlsOffReason = _ => reason;
        await viewModel.StartAsync();
        ServiceStatusSnapshot pending = CreatePadlessHyperBoostStatus(
            CreateStatus(verified: true, blocked: true)) with
        {
            WritesBlocked = true,
            HyperBoostRestorePending = true,
        };
        await PushAsync(client, dispatcher, pending);
        Assert.True(viewModel.CanRecoverHyperBoostRestore);

        var changed = new List<string?>();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName);
        reason = ControlsOffReason.ChangeUnconfirmed;
        await PushAsync(client, dispatcher, pending with { Revision = 2, Message = "Unclean end" });
        Assert.False(viewModel.CanRecoverHyperBoostRestore);
        Assert.Contains(nameof(MainViewModel.CanRecoverHyperBoostRestore), changed);
        Assert.Contains("couldn’t confirm an earlier change", viewModel.HardwareControlUnavailableMessage);

        await PushAsync(client, dispatcher, pending with
        {
            Revision = 3,
            HyperBoostRestorePending = false,
            UnconfirmedWrites = [DeviceSubsystem.Fans],
        });
        Assert.Contains("couldn’t confirm an earlier change", viewModel.HardwareControlUnavailableMessage);
        Assert.False(viewModel.CanCheckCurrentState);
    }

    // The service that ships today reports no reason: its texts and states stay as they are.
    [Fact]
    public async Task ControlsOffReason_IsNeverReadFromTheStatusText()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        await PushAsync(client, dispatcher, CreateStatus(
            verified: true,
            blocked: true,
            message: "Laptop controls are off because OpenBlade closed without returning the fans to automatic control."));

        Assert.False(viewModel.HasControlsOffMessage);
        Assert.Equal(
            "OpenBlade cannot apply changes right now. Select Check current state. If controls stay unavailable, export diagnostics.",
            viewModel.HardwareControlUnavailableMessage);
        Assert.True(viewModel.ShowHardwareControlStateCheck);
    }

    [Fact]
    public async Task ControlsOffReason_ExportsThroughTheSameCommandAndReportsARefusal()
    {
        const string refusal = "The requested operation is not supported by this service build.";
        foreach (bool refused in (bool[])[false, true])
        {
            var client = new FakeServiceClient
            {
                ExportFailure = refused ? new InvalidDataException(refusal) : null,
            };
            var saver = new FakeDiagnosticArchiveSaver
            {
                NextResult = new DiagnosticArchiveSaveResult(
                    DiagnosticArchiveSaveStatus.Saved, @"C:\Users\Test\Desktop\diagnostics.zip"),
            };
            var dispatcher = new RecordingDispatcher();
            await using var viewModel = new MainViewModel(client, dispatcher, saver);
            viewModel.ReadControlsOffReason = _ => ControlsOffReason.SessionInterrupted;
            await viewModel.StartAsync();
            await PushAsync(client, dispatcher, CreateStatus(verified: true, blocked: true));
            Assert.True(viewModel.HasControlsOffMessage);

            await Assert.IsType<AsyncRelayCommand>(viewModel.ExportDiagnosticsCommand).ExecuteAsync(null);

            Assert.Equal(1, client.ExportCalls);
            Assert.Equal(0, client.MutationCalls);
            Assert.Equal(refused ? 0 : 1, saver.Calls);
            Assert.Equal(
                refused
                    ? $"Diagnostic export failed: {refusal}"
                    : @"Diagnostics exported to C:\Users\Test\Desktop\diagnostics.zip.",
                viewModel.OperationStatusMessage);
        }
    }
}
