using System.Buffers.Binary;
using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.Tray;

namespace OpenBlade.Tray.Tests;

public sealed partial class MainViewModelTests
{
    private const string FansNotReturnedMessage =
        "Laptop controls are off because OpenBlade closed without returning the fans to automatic control. Restarting won’t turn them back on. In About, select Export diagnostics, then Report a problem and attach the file.";

    // A restart is offered only where the next start can find the cause gone.
    [Theory]
    [InlineData(1, false)]
    [InlineData(2, true)]
    [InlineData(3, false)]
    [InlineData(4, false)]
    [InlineData(5, false)]
    [InlineData(6, true)]
    [InlineData(7, true)]
    [InlineData(9, true)]
    [InlineData(12, true)]
    public void ControlsOffMessage_SaysWhyAndWhatToDo(int value, bool restartCanHelp)
    {
        using var culture = new CultureScope("en-US");
        string message = ControlsOffPresentation.Message((ControlsOffReason)value);

        Assert.StartsWith("Laptop controls are off because OpenBlade", message, StringComparison.Ordinal);
        Assert.Contains("select Export diagnostics, then Report a problem and attach the file.", message, StringComparison.Ordinal);
        Assert.Equal(restartCanHelp, message.Contains("Restart the laptop. If controls stay off,", StringComparison.Ordinal));
        Assert.Equal(!restartCanHelp, message.Contains("Restarting won’t turn them back on.", StringComparison.Ordinal));
    }

    // Only here can the owner fix the cause, so the text asks for no report.
    [Fact]
    public void ControlsOffMessage_AsksToRepairAnInstallationThatNoLongerVerifies()
    {
        using var culture = new CultureScope("en-US");
        Assert.Equal(
            "Laptop controls are off because OpenBlade could no longer verify its installed files. Restart the laptop. If controls stay off, repair the installation.",
            ControlsOffPresentation.Message(ControlsOffReason.InstallationUnverified));
    }

    // Nothing is wrong here, so the text asks for no report and no repair.
    [Fact]
    public void ControlsOffMessage_SaysThatThisVersionCannotChangeTheLaptop()
    {
        using var culture = new CultureScope("en-US");
        Assert.Equal(
            "Laptop controls are off because this version of OpenBlade can show this laptop’s settings but can’t change them yet. Restarting won’t turn them on.",
            ControlsOffPresentation.Message(ControlsOffReason.ChangesNotSupported));
    }

    // The user ends this one, so the text leads to where the two actions are.
    [Fact]
    public void ControlsOffMessage_LeadsToTheActionsAfterDataWasSetAside()
    {
        using var culture = new CultureScope("en-US");
        Assert.Equal(
            "Laptop controls are off because Setup moved OpenBlade’s damaged records to a separate folder. Nothing was deleted, but OpenBlade doesn’t know how the fans and other settings were left. On the Dashboard, check the fans first, then select Apply my settings.",
            ControlsOffPresentation.Message(ControlsOffReason.RecordsSetAside));
    }

    // A newer version may read the records, so it comes first. Nothing promises
    // that it does.
    [Theory]
    [InlineData("en-US", "Laptop controls are off because OpenBlade couldn’t confirm the records that another version of OpenBlade left on this computer. Restarting won’t turn them back on. Install the newest version of OpenBlade. If controls stay off, open About and select Export diagnostics, then Report a problem and attach the file.")]
    [InlineData("ru-RU", "Управление ноутбуком отключено, поскольку OpenBlade не удалось подтвердить записи, которые оставила на этом компьютере другая версия OpenBlade. Перезагрузка не поможет. Установите самую новую версию OpenBlade. Если управление не восстановится, откройте раздел «О программе» и выберите «Экспорт диагностики», затем «Сообщить о проблеме» и приложите файл.")]
    [InlineData("zh-CN", "由于 OpenBlade 无法确认另一个 OpenBlade 版本在这台电脑上留下的记录，笔记本控制功能已禁用。重新启动后也不会恢复。请安装最新版本的 OpenBlade。如果控制功能仍未恢复，请在“关于”中选择“导出诊断信息”，然后选择“报告问题”并附加该文件。")]
    public void ControlsOffMessage_NamesTheNewestVersionForRecordsOfAnotherOne(string culture, string message)
    {
        using var scope = new CultureScope(culture);
        Assert.Equal(message, ControlsOffPresentation.Message(ControlsOffReason.TakeoverRefused));
    }

    // Here nothing says that another version left them.
    [Theory]
    [InlineData("en-US", "another version")]
    [InlineData("ru-RU", "другая версия")]
    [InlineData("zh-CN", "另一个 OpenBlade 版本")]
    public void ControlsOffMessage_BlamesNoVersionForRecordsThatCouldNotBeRead(string culture, string blame)
    {
        using var scope = new CultureScope(culture);
        Assert.Contains(blame, ControlsOffPresentation.Message(ControlsOffReason.TakeoverRefused), StringComparison.Ordinal);
        Assert.DoesNotContain(blame, ControlsOffPresentation.Message(ControlsOffReason.TakeoverRecordsUnavailable), StringComparison.Ordinal);
    }

    // Its profiles are the defaults and not the user's. Every other reason comes from
    // a service that read them.
    [Fact]
    public async Task ProfilesOfAServiceThatDidNotTakeOverTheLaptopAreNotExported()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot status = CreateStatus(verified: true, blocked: true) with { WritesBlocked = true };
        long revision = 1;
        foreach (ControlsOffReason reason in Enum.GetValues<ControlsOffReason>())
        {
            await PushAsync(client, dispatcher, status with { Revision = ++revision, ControlsOffReason = reason });
            Assert.Equal(reason is not (ControlsOffReason.TakeoverRefused or ControlsOffReason.TakeoverRecordsUnavailable), viewModel.CanExportProfiles);
        }

        await PushAsync(client, dispatcher, status with { Revision = ++revision, ControlsOffReason = ControlsOffReason.TakeoverRefused });
        var changed = new List<string?>();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName);
        await PushAsync(client, dispatcher, status with { Revision = ++revision });
        Assert.True(viewModel.CanExportProfiles);
        Assert.Contains(nameof(MainViewModel.CanExportProfiles), changed);
    }

    [Theory]
    [InlineData("zh-CN", "“导出诊断信息”", "“报告问题”", "修复安装")]
    [InlineData("ru-RU", "«Экспорт диагностики»", "«Сообщить о проблеме»", "восстановите установку")]
    public void ControlsOffMessage_IsTranslatedForEveryReason(
        string culture, string export, string report, string repair)
    {
        using var scope = new CultureScope(culture);
        ControlsOffReason[] reasons = [.. Enum.GetValues<ControlsOffReason>().Skip(1)];
        string[] messages = [.. reasons.Select(ControlsOffPresentation.Message)];

        Assert.Equal(reasons.Length, messages.Distinct(StringComparer.Ordinal).Count());
        Assert.All(reasons, reason =>
        {
            string message = ControlsOffPresentation.Message(reason);
            bool repairs = reason == ControlsOffReason.InstallationUnverified;
            bool reports = !repairs && reason is not (ControlsOffReason.ChangesNotSupported or ControlsOffReason.RecordsSetAside);
            Assert.DoesNotContain("Laptop controls", message, StringComparison.Ordinal);
            Assert.Equal(reports, message.Contains(export, StringComparison.Ordinal));
            Assert.Equal(reports, message.Contains(report, StringComparison.Ordinal));
            Assert.Equal(repairs, message.Contains(repair, StringComparison.Ordinal));
        });
        Assert.Empty(ControlsOffPresentation.Message(ControlsOffReason.None));
    }

    [Fact]
    public async Task ControlsOffReason_ReplacesEveryPagesOwnReasonAndNotifies()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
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
        blocked = blocked with { ControlsOffReason = ControlsOffReason.FansNotReturned };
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

    // One status event per reason, recorded from the native Service
    // (`writes_blocked_reasons::recorded`), through the strict codec to the page text.
    // Only a managed Service gives the last three reasons.
    [Fact]
    public async Task NativeControlsOffFrames_ShowTheirReason()
    {
        using var culture = new CultureScope("en-US");
        string path = Path.Combine(AppContext.BaseDirectory, "controls-off-native-frames.json");
        JsonArray frames = JsonNode.Parse(await File.ReadAllTextAsync(path))!["frames"]!.AsArray();
        Assert.Equal(
            Enum.GetValues<ControlsOffReason>().Where(reason => reason is not (ControlsOffReason.TakeoverRefused
                or ControlsOffReason.TakeoverRecordsUnavailable or ControlsOffReason.RecordsSetAside)),
            frames.Select(frame => (ControlsOffReason)(int)frame!["reason"]!));

        foreach (JsonNode? frame in frames)
        {
            string name = (string)frame!["name"]!;
            var reason = (ControlsOffReason)(int)frame["reason"]!;
            byte[] json = Encoding.UTF8.GetBytes((string)frame["frame"]!);
            byte[] framed = new byte[json.Length + sizeof(int)];
            BinaryPrimitives.WriteInt32LittleEndian(framed, json.Length);
            json.CopyTo(framed, sizeof(int));
            using var stream = new MemoryStream(framed, writable: false);
            ServiceStatusSnapshot status = Assert.IsType<ServiceStatusEvent>(
                await IpcMessageCodec.ReadServerFrameAsync(stream, CancellationToken.None)).Status;
            Assert.Equal(reason, status.ControlsOffReason);
            Assert.True(status.WritesBlocked == (reason != ControlsOffReason.None), name);

            var client = new FakeServiceClient();
            var dispatcher = new RecordingDispatcher();
            await using var viewModel = new MainViewModel(client, dispatcher);
            await viewModel.StartAsync();
            await PushAsync(client, dispatcher, status);
            Assert.Equal(ControlsOffPresentation.Message(reason), viewModel.ControlsOffMessage);
            Assert.Equal(reason != ControlsOffReason.None, viewModel.HasControlsOffMessage);
            if (viewModel.HasControlsOffMessage)
            {
                Assert.Equal(viewModel.ControlsOffMessage, viewModel.HardwareControlUnavailableMessage);
                Assert.False(viewModel.CanControlHardware);
                bool check = reason == ControlsOffReason.ChangesNotSupported;
                Assert.Equal(check, viewModel.CanCheckCurrentState);
                Assert.Equal(check, viewModel.ShowHardwareControlStateCheck);
            }
        }
    }

    // A managed Service that did not take over the laptop (`BlockedService.CreateStatus`)
    // has verified no laptop. The Tray must not say that there is none, and offers
    // the export that the text asks for.
    [Fact]
    public async Task AServiceThatDidNotTakeOverTheLaptopIsNotShownAsAMissingOne()
    {
        using var culture = new CultureScope("en-US");
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        await PushAsync(client, dispatcher, CreateStatus(verified: false, blocked: true) with
        {
            Revision = 0,
            ActivePowerSource = PowerSource.ExternalUnknown,
            ControlsOffReason = ControlsOffReason.TakeoverRefused,
        });

        string expected = ControlsOffPresentation.Message(ControlsOffReason.TakeoverRefused);
        Assert.Equal(expected, viewModel.ControlsOffMessage);
        Assert.Equal(expected, viewModel.HardwareControlUnavailableMessage);
        Assert.Equal(expected, viewModel.LightingControlUnavailableMessage);
        Assert.Equal("Controls unavailable", viewModel.ProfileStateLabel);
        Assert.True(viewModel.IsReadinessWarning);
        Assert.False(viewModel.IsReadinessError);
        Assert.False(viewModel.CanControlHardware);
        Assert.False(viewModel.CanCheckCurrentState);
        Assert.False(viewModel.ShowHardwareControlStateCheck);
        Assert.True(viewModel.ExportDiagnosticsCommand.CanExecute(null));
    }

    // The native service names a write it could not confirm, and Check current state
    // cannot settle that one. The managed service sends no reason, and there it can.
    // A laptop without a writer can still be read again.
    [Theory]
    [InlineData(ControlsOffReason.ChangeUnconfirmed, false)]
    [InlineData(ControlsOffReason.ChangesNotSupported, true)]
    [InlineData(ControlsOffReason.RecordsSetAside, true)]
    [InlineData(ControlsOffReason.None, true)]
    public async Task BlockedControls_OfferCheckCurrentStateOnlyWhereItWorks(
        ControlsOffReason reason, bool offered)
    {
        using var culture = new CultureScope("en-US");
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        await PushAsync(client, dispatcher, CreateStatus(verified: true, blocked: true) with
        {
            WritesBlocked = true,
            UnconfirmedWrites = reason == ControlsOffReason.ChangesNotSupported ? [] : [DeviceSubsystem.Fans],
            ControlsOffReason = reason,
        });

        Assert.Equal(offered, viewModel.CanCheckCurrentState);
        Assert.Equal(offered, viewModel.ShowHardwareControlStateCheck);
        Assert.Equal(
            reason == ControlsOffReason.None,
            viewModel.HardwareControlUnavailableMessage.Contains(
                "Select Check current state", StringComparison.Ordinal));
    }

    // A service that could not start reading has not verified the laptop either.
    [Fact]
    public async Task ControlsOffReason_ExplainsAnUnverifiedLaptopAndNotifies()
    {
        var client = new FakeServiceClient();
        var dispatcher = new RecordingDispatcher();
        await using var viewModel = new MainViewModel(client, dispatcher);
        await viewModel.StartAsync();
        ServiceStatusSnapshot unread = CreateStatus(verified: false, blocked: true);
        await PushAsync(client, dispatcher, unread);
        Assert.Equal("Laptop not found", viewModel.ProfileStateLabel);
        Assert.True(viewModel.IsReadinessError);

        var changed = new List<string?>();
        viewModel.PropertyChanged += (_, args) => changed.Add(args.PropertyName);
        await PushAsync(client, dispatcher, unread with
        {
            Revision = 2,
            ControlsOffReason = ControlsOffReason.LaptopReadUnavailable,
        });

        Assert.Contains("couldn’t read the laptop’s settings", viewModel.HardwareControlUnavailableMessage);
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
        await viewModel.StartAsync();
        await PushAsync(client, dispatcher, CreateStatus(verified, blocked) with
        {
            ControlsOffReason = ControlsOffReason.SessionInterrupted,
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
        pending = pending with { ControlsOffReason = ControlsOffReason.ChangeUnconfirmed };
        await PushAsync(client, dispatcher, pending with { Revision = 2 });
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
            await viewModel.StartAsync();
            await PushAsync(client, dispatcher, CreateStatus(verified: true, blocked: true) with
            {
                ControlsOffReason = ControlsOffReason.SessionInterrupted,
            });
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
