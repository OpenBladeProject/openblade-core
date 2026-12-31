using System.Security.Principal;
using OpenBlade.Contracts;
using OpenBlade.Protocol;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

public sealed partial class ControlRequestHandlerTests
{
    [Fact]
    public async Task HandleAsync_DispatchesEveryClosedRequestToExactlyOneRuntimeMethod()
    {
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        ServiceRequest[] requests =
        [
            new GetStatusRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()),
            new SubscribeStatusRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()),
            new UpdateProfilesRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(), profiles),
            new ReportApplicationContextRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                Guid.NewGuid(),
                1,
                @"C:\Games\game.exe"),
            new ReportWindowsDynamicLightingAdvisoryRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                "RZ09-0529",
                WindowsDynamicLightingAdvisory.MayControl),
            new SetPerformanceOverrideRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(),
                new ManualOverride<PerformancePreset>(PerformancePreset.Silent, OverrideLifetime.Persistent)),
            new CyclePerformanceShortcutRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                PerformanceShortcutSource.FunctionP),
            new SetFanOverrideRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(),
                new ManualOverride<FanMode>(FanMode.Maximum, OverrideLifetime.UntilPowerSourceChange)),
            new SetBatterySaverFanStopRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(), true),
            new SetFanStopModeRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(), FanStopMode.Stop),
            new SetFanStopSettingsRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(),
                FanStopSettings.Default with { AutomaticEnabled = true, SecondsBelowLimits = 17 }),
            new ResumeAutomaticFanStopRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()),
            new SetLightingOverrideRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(), null),
            new StepKeyboardBrightnessRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                KeyboardBrightnessDirection.Increase,
                OverrideLifetime.UntilPowerSourceChange),
            new SetDisplayBrightnessHidUsageRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                DisplayBrightnessHidUsage.Increment),
            new SetExternalLightingOverridePolicyRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                Enabled: true),
            new SetLightingRefreshRateRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                LightingRefreshRate.SixtyHz),
            new SetFirmwareCompatibilityOverrideRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                Enabled: true),
            new SetExperimentalFeaturesRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                Enabled: true),
            new ResumeExperimentalWritesRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()),
            new ApplySettingsAfterSetAsideRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()),
            new SetThermalControlPolicyRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                ThermalControlPolicy.Strict),
            new AcknowledgeThermalPolicyUpgradeDisclosureRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid()),
            new ValidateThermalExternalDriftRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                Guid.NewGuid(),
                new string('A', 40),
                new string('B', 64),
                new string('C', 64),
                new string('D', 64)),
            new ReapplyChangedSettingsRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid()),
            new RecoverHyperBoostRestoreRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid()),
            new SetLightingSuppressionRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                LightingSuppressionReason.DisplayOff,
                Suppressed: true),
            new PulseReactiveKeyRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                new ReactiveKeyPulse(77)),
            new PushAmbientLightingFrameRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                new AmbientLightingFrame(
                    new RgbColor[AmbientLightingFrame.SlotCount]).ToRgbBytes()),
            new PushUniformLightingFrameRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                new UniformLightingFrame(new RgbColor(12, 34, 56))),
            new SetPlaybackMuteIndicatorRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                Muted: true),
            new SetBatteryPolicyRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                BatteryPolicy.Create(75)),
            new SetBatteryProtectionRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                Enabled: false),
            new SetFullChargeOverrideRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(), true),
            new ApplyOneShotLaptopControlRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                new ApplyOneShotLaptopControl(
                    OneShotLaptopControl.FunctionKeyPrimary,
                    FunctionKeyMode: FunctionKeyPrimaryMode.FunctionKeys)),
            new ClearLocalDimmingRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()),
            new ExportDiagnosticsRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                LiveReadingsEnabled: true),
            new ShutdownOpenBladeRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()),
        ];
        string[] expectedCalls =
        [
            "GetStatus", "GetStatus", "UpdateProfiles", "ReportApplicationContext",
            "ReportWindowsDynamicLightingAdvisory",
            "SetPerformanceOverride",
            "CyclePerformanceShortcut", "SetFanOverride", "SetBatterySaverFanStop", "SetFanStopMode",
            "SetFanStopSettings", "ResumeAutomaticFanStop", "SetLightingOverride",
            "StepKeyboardBrightness", "SetDisplayBrightnessHidUsage",
            "SetExternalLightingOverridePolicy", "SetLightingRefreshRate",
            "SetFirmwareCompatibilityOverride",
            "SetExperimentalFeatures",
            "ResumeExperimentalWrites",
            "ApplySettingsAfterSetAside",
            "SetThermalControlPolicy", "AcknowledgeThermalPolicyUpgradeDisclosure",
            "ValidateThermalExternalDrift",
            "ReapplyChangedSettings",
            "RecoverHyperBoostRestore",
            "SetLightingSuppression",
            "PulseReactiveKey", "PushAmbientLightingFrame", "PushUniformLightingFrame",
            "SetPlaybackMuteIndicator", "SetBatteryPolicy",
            "SetBatteryProtection", "SetFullChargeOverride", "ApplyOneShotLaptopControl",
            "ClearLocalDimming",
            "ExportDiagnostics", "Shutdown",
        ];

        for (int index = 0; index < requests.Length; index++)
        {
            var runtime = new RecordingRuntime();
            var archives = new RecordingArchiveProvider();
            var shutdown = new RecordingShutdownSignal();
            var handler = new ControlRequestHandler(
                runtime,
                archives,
                shutdown);

            ServiceResponse response = await handler.HandleAsync(
                requests[index],
                CancellationToken.None);

            Assert.Equal(OpenBladeIpc.ProtocolVersion, response.Version);
            Assert.Equal(requests[index].RequestId, response.RequestId);
            Assert.True(
                response.Success,
                $"Request {index} ({requests[index].GetType().Name}) failed: {response.Error}");
            Assert.Equal(
                [expectedCalls[index]],
                runtime.Calls
                    .Concat(archives.Calls)
                    .Concat(shutdown.Calls));
            if (requests[index] is GetStatusRequest or SubscribeStatusRequest)
            {
                Assert.NotNull(response.Status);
                Assert.Null(response.Result);
            }
            else if (requests[index] is ExportDiagnosticsRequest)
            {
                Assert.Null(response.Status);
                Assert.Null(response.Result);
                Assert.NotNull(response.Archive);
            }
            else
            {
                Assert.Null(response.Status);
                Assert.NotNull(response.Result);
                Assert.Null(response.Archive);
            }
        }
    }

    [Theory]
    [InlineData(1, "23c09fe2-cbb8-4b74-a175-78dfb7831cf1")]
    [InlineData(3, "00000000-0000-0000-0000-000000000000")]
    public async Task HandleAsync_RejectsInvalidEnvelopeWithoutRuntimeDispatch(
        int version,
        string requestId)
    {
        var runtime = new RecordingRuntime();
        var handler = new ControlRequestHandler(runtime, new ThrowingArchiveProvider());
        var request = new GetStatusRequest(version, Guid.Parse(requestId));

        ServiceResponse response = await handler.HandleAsync(request, CancellationToken.None);

        Assert.False(response.Success);
        Assert.Equal(OpenBladeIpc.ProtocolVersion, response.Version);
        Assert.Empty(runtime.Calls);
    }

    [Fact]
    public async Task HandleAsync_BackgroundSessionReceivesRedactedReadOnlyStatus()
    {
        var runtime = new RecordingRuntime();
        var handler = new ControlRequestHandler(
            runtime,
            new ThrowingArchiveProvider(),
            NullServiceShutdownSignal.Instance,
            new FixedSessionAuthority(4));
        var client = new ServiceClientContext(
            new SecurityIdentifier("S-1-5-21-1-2-3-1001"),
            SessionId: 3,
            IsAdministrator: false,
            ServiceClientLogonKind.Interactive);

        ServiceResponse response = await handler.HandleAsync(
            new GetStatusRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()),
            client,
            CancellationToken.None);

        Assert.True(response.Success);
        Assert.Equal(SessionControlAccess.InactiveSession, response.Status!.ControlAccess);
        Assert.Equal(ProfileDefaults.CreateSafeDefaults(), response.Status.Profiles);
        Assert.Null(response.Status.PerformanceOverride);
        Assert.Null(response.Status.FanOverride);
        Assert.Null(response.Status.LightingOverride);
        Assert.Null(response.Status.ThermalConvergence);
        Assert.Equal(["GetStatus"], runtime.Calls);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task HandleAsync_SessionChangeDuringActivationRedactsInitialStatus(
        bool subscription)
    {
        var authority = new MutableSessionAuthority(4);
        var runtime = new RecordingRuntime
        {
            AfterActivation = () => authority.SessionId = 5,
        };
        var handler = new ControlRequestHandler(
            runtime,
            new ThrowingArchiveProvider(),
            NullServiceShutdownSignal.Instance,
            authority);
        var client = new ServiceClientContext(
            new SecurityIdentifier("S-1-5-21-1-2-3-1001"),
            SessionId: 4,
            IsAdministrator: false,
            ServiceClientLogonKind.Interactive);
        ServiceRequest request = subscription
            ? new SubscribeStatusRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid())
            : new GetStatusRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid());

        ServiceResponse response = await handler.HandleAsync(
            request,
            client,
            CancellationToken.None);

        Assert.True(response.Success);
        Assert.Equal(1, runtime.ActivationCalls);
        Assert.Equal(SessionControlAccess.InactiveSession, response.Status!.ControlAccess);
        Assert.Null(response.Status.ThermalConvergence);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Protocol51ReadOnlyStatusNeverActivatesUserConfiguration(
        bool subscription)
    {
        var runtime = new RecordingRuntime();
        var handler = new ControlRequestHandler(
            runtime,
            new ThrowingArchiveProvider(),
            NullServiceShutdownSignal.Instance,
            new FixedSessionAuthority(4));
        var client = new ServiceClientContext(
            new SecurityIdentifier("S-1-5-21-1-2-3-1001"),
            SessionId: 4,
            IsAdministrator: false,
            ServiceClientLogonKind.Interactive);
        ServiceRequest request = subscription
            ? new SubscribeStatusRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid())
            : new GetStatusRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid());

        ServiceResponse response = await handler.HandleProtocol51ReadOnlyAsync(
            request,
            client,
            CancellationToken.None);

        Assert.True(response.Success);
        Assert.Equal(0, runtime.ActivationCalls);
        Assert.NotNull(response.Status);
    }

    // The runtime needs both, because the request can be cancelled without the service.
    [Fact]
    public async Task ApplySettingsAfterSetAside_KeepsTheClientApartFromTheServicesStop()
    {
        using var request = new CancellationTokenSource();
        using var stop = new CancellationTokenSource();
        var runtime = new RecordingRuntime();
        var handler = new ControlRequestHandler(runtime, new ThrowingArchiveProvider(), new RecordingShutdownSignal { Stopping = stop.Token });

        await handler.HandleAsync(new ApplySettingsAfterSetAsideRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()), request.Token);

        (CancellationToken client, CancellationToken serviceStop) = Assert.NotNull(runtime.ApplyTokens);
        request.Cancel();
        Assert.Equal((true, false), (client.IsCancellationRequested, serviceStop.IsCancellationRequested));
        stop.Cancel();
        Assert.True(serviceStop.IsCancellationRequested);
    }

    // It is an ordinary change of the user in front of the laptop, and no more than that.
    [Fact]
    public async Task ApplySettingsAfterSetAside_IsRefusedForAnInactiveSession()
    {
        var runtime = new RecordingRuntime();
        var handler = new ControlRequestHandler(runtime, new ThrowingArchiveProvider(), NullServiceShutdownSignal.Instance, new FixedSessionAuthority(4));

        ServiceResponse response = await handler.HandleAsync(
            new ApplySettingsAfterSetAsideRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()),
            new ServiceClientContext(new SecurityIdentifier("S-1-5-21-1-2-3-1001"), SessionId: 5, IsAdministrator: true, ServiceClientLogonKind.Interactive),
            CancellationToken.None);

        Assert.False(response.Success);
        Assert.Empty(runtime.Calls);
    }

    // The session can change while the request waits, so the runtime asks again.
    [Fact]
    public async Task ApplySettingsAfterSetAside_GivesTheRuntimeTheLiveSessionCheck()
    {
        var runtime = new RecordingRuntime();
        var authority = new MutableSessionAuthority(4);
        var handler = new ControlRequestHandler(runtime, new ThrowingArchiveProvider(), NullServiceShutdownSignal.Instance, authority);

        await handler.HandleAsync(
            new ApplySettingsAfterSetAsideRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()),
            new ServiceClientContext(new SecurityIdentifier("S-1-5-21-1-2-3-1001"), SessionId: 4, IsAdministrator: false, ServiceClientLogonKind.Interactive),
            CancellationToken.None);

        Func<bool>? controls = runtime.ApplyControls;
        Assert.NotNull(controls);
        Assert.True(controls());
        authority.SessionId = 5;
        Assert.False(controls());
    }

    [Fact]
    public async Task HandleAsync_RejectsLocalSystemThermalPolicyChanges()
    {
        var runtime = new RecordingRuntime();
        var handler = new ControlRequestHandler(
            runtime,
            new ThrowingArchiveProvider(),
            NullServiceShutdownSignal.Instance,
            new FixedSessionAuthority(4));
        var client = new ServiceClientContext(
            new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null),
            SessionId: 0,
            IsAdministrator: true,
            ServiceClientLogonKind.LocalSystem);
        ServiceRequest[] requests =
        [
            new ResumeExperimentalWritesRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()),
            new SetFanStopSettingsRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(), FanStopSettings.Default),
            new ResumeAutomaticFanStopRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()),
            new SetThermalControlPolicyRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                ThermalControlPolicy.MaintainDesiredState),
            new AcknowledgeThermalPolicyUpgradeDisclosureRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid()),
        ];

        foreach (ServiceRequest request in requests)
        {
            ServiceResponse response = await handler.HandleAsync(
                request,
                client,
                CancellationToken.None);

            Assert.False(response.Success);
            Assert.Contains("active local interactive", response.Error);
        }

        Assert.Empty(runtime.Calls);
    }

    [Fact]
    public async Task HandleAsync_RejectsInactiveObservationWithoutRuntimeDispatch()
    {
        var runtime = new RecordingRuntime();
        var handler = new ControlRequestHandler(
            runtime,
            new ThrowingArchiveProvider(),
            NullServiceShutdownSignal.Instance,
            new FixedSessionAuthority(4));
        var client = new ServiceClientContext(
            new SecurityIdentifier("S-1-5-21-1-2-3-1001"),
            SessionId: 3,
            IsAdministrator: false,
            ServiceClientLogonKind.Interactive);

        ServiceResponse response = await handler.HandleAsync(
            new ObserveStateRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                IncludeLiveReadings: true),
            client,
            CancellationToken.None);

        Assert.False(response.Success);
        Assert.Contains("another Windows session", response.Error, StringComparison.OrdinalIgnoreCase);
        Assert.Empty(runtime.Calls);
    }

    [Fact]
    public async Task HandleAsync_RechecksAccessAfterActivationBeforeStatusProjection()
    {
        var runtime = new RecordingRuntime();
        var authority = new CountingSessionAuthority(4);
        var handler = new ControlRequestHandler(
            runtime,
            new ThrowingArchiveProvider(),
            NullServiceShutdownSignal.Instance,
            authority);
        var client = new ServiceClientContext(
            new SecurityIdentifier("S-1-5-21-1-2-3-1001"),
            SessionId: 4,
            IsAdministrator: false,
            ServiceClientLogonKind.Interactive);

        ServiceResponse response = await handler.HandleAsync(
            new GetStatusRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()),
            client,
            CancellationToken.None);

        Assert.True(response.Success);
        Assert.Equal(2, authority.Calls);
    }

    [Fact]
    public async Task HandleAsync_PerformanceRequestRechecksSessionAfterActivation()
    {
        var authority = new MutableSessionAuthority(4);
        var runtime = new RecordingRuntime
        {
            AfterActivation = () => authority.SessionId = 5,
        };
        var handler = new ControlRequestHandler(
            runtime,
            new ThrowingArchiveProvider(),
            NullServiceShutdownSignal.Instance,
            authority);
        var client = new ServiceClientContext(
            new SecurityIdentifier("S-1-5-21-1-2-3-1001"),
            SessionId: 4,
            IsAdministrator: false,
            ServiceClientLogonKind.Interactive);

        ServiceResponse response = await handler.HandleAsync(
            new SetPerformanceOverrideRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                new PerformanceOverride(
                    PerformancePreset.Silent,
                    OverrideLifetime.Persistent)),
            client,
            CancellationToken.None);

        Assert.True(response.Success);
        Assert.Equal(ControlOperationStatus.Blocked, response.Result!.Status);
        Assert.Contains("active Windows session changed", response.Result.Message);
        Assert.DoesNotContain("SetPerformanceOverride", runtime.Calls);
    }

    [Fact]
    public async Task HandleAsync_FanRequestRechecksSessionAfterActivation()
    {
        var authority = new MutableSessionAuthority(4);
        var runtime = new RecordingRuntime
        {
            AfterActivation = () => authority.SessionId = 5,
        };
        var handler = new ControlRequestHandler(
            runtime,
            new ThrowingArchiveProvider(),
            NullServiceShutdownSignal.Instance,
            authority);
        var client = new ServiceClientContext(
            new SecurityIdentifier("S-1-5-21-1-2-3-1001"),
            SessionId: 4,
            IsAdministrator: false,
            ServiceClientLogonKind.Interactive);

        ServiceResponse response = await handler.HandleAsync(
            new SetFanOverrideRequest(
                OpenBladeIpc.ProtocolVersion,
                Guid.NewGuid(),
                new ManualOverride<FanMode>(
                    FanMode.Maximum,
                    OverrideLifetime.Persistent)),
            client,
            CancellationToken.None);

        Assert.True(response.Success);
        Assert.Equal(ControlOperationStatus.Blocked, response.Result!.Status);
        Assert.Contains("active Windows session changed", response.Result.Message);
        Assert.DoesNotContain("SetFanOverride", runtime.Calls);
    }

    [Fact]
    public async Task HandleAsync_InvalidActiveUserConfigurationReturnsFailure()
    {
        var runtime = new RecordingRuntime
        {
            ActivationFailure = new InvalidDataException("Invalid profiles."),
        };
        var handler = new ControlRequestHandler(
            runtime,
            new ThrowingArchiveProvider(),
            NullServiceShutdownSignal.Instance,
            new FixedSessionAuthority(4));
        var client = new ServiceClientContext(
            new SecurityIdentifier("S-1-5-21-1-2-3-1001"),
            SessionId: 4,
            IsAdministrator: false,
            ServiceClientLogonKind.Interactive);

        ServiceResponse response = await handler.HandleAsync(
            new GetStatusRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()),
            client,
            CancellationToken.None);

        Assert.False(response.Success);
        Assert.Contains("configuration", response.Error, StringComparison.OrdinalIgnoreCase);
        Assert.Empty(runtime.Calls);
    }

    [Theory]
    [InlineData(false, false)]
    [InlineData(true, true)]
    public async Task HandleAsync_UnavailableOrAdvisoryControllerRuntime_UsesVerifiedProviderOnly(
        bool providerAvailable,
        bool conflict)
    {
        string path = Path.Combine(Path.GetTempPath(), $"OpenBlade.Handler.{Guid.NewGuid():N}.json");
        try
        {
            var device = new CountingDevice();
            var provider = new CountingProvider(providerAvailable, device);
            string preferencesPath = path + ".preferences";
            string markerPath = path + ".commit";
            var store = new BatteryConfigurationStore(path, preferencesPath, markerPath);
            var overrideStore = new PersistentOverrideStore(path + ".overrides");
            BatteryConfiguration configuration = await store.LoadAsync(CancellationToken.None);
            using var runtime = new ServiceControlRuntime(
                store,
                overrideStore,
                new FixedTelemetry(),
                new NullHub(),
                provider,
                new DiagnosticHistory(),
                new LowPowerGate(),
                new FixedControllerPresenceMonitor(conflict ? ["RazerAppEngine"] : []));
            runtime.Initialize(configuration, PowerSource.PluggedIn);
            var handler = new ControlRequestHandler(runtime, new ThrowingArchiveProvider());

            ServiceResponse response = await handler.HandleAsync(
                new SetFullChargeOverrideRequest(
                    OpenBladeIpc.ProtocolVersion,
                    Guid.NewGuid(),
                    true),
                CancellationToken.None);

            Assert.True(response.Success);
            Assert.Equal(ControlOperationStatus.Blocked, response.Result!.Status);
            Assert.Equal(providerAvailable ? 2 : 0, device.Calls);
            Assert.Equal(1, provider.Calls);
        }
        finally
        {
            File.Delete(path);
            File.Delete(path + ".preferences");
            File.Delete(path + ".commit");
        }
    }

    [Fact]
    public async Task HandleAsync_ArchiveFailureReturnsTypedFailureAfterExactlyOneAttempt()
    {
        var runtime = new RecordingRuntime();
        var archives = new FailingArchiveProvider();
        var handler = new ControlRequestHandler(runtime, archives);
        var request = new ExportDiagnosticsRequest(
            OpenBladeIpc.ProtocolVersion,
            Guid.NewGuid(),
            LiveReadingsEnabled: false);

        ServiceResponse response = await handler.HandleAsync(request, CancellationToken.None);

        Assert.False(response.Success);
        Assert.Contains("diagnostic", response.Error!, StringComparison.OrdinalIgnoreCase);
        Assert.Equal(1, archives.Calls);
        Assert.Empty(runtime.Calls);
        Assert.Null(response.Archive);
    }

    [Fact]
    public async Task HandleAsync_ObserveStateObservesOnceThenReturnsUpdatedStatus()
    {
        var runtime = new RecordingRuntime();
        var handler = new ControlRequestHandler(runtime, new ThrowingArchiveProvider());
        var request = new ObserveStateRequest(
            OpenBladeIpc.ProtocolVersion,
            Guid.NewGuid(),
            IncludeLiveReadings: true)
        {
            RequestedLiveReadings = LiveReadingSensors.BatteryPower,
        };

        ServiceResponse response = await handler.HandleAsync(
            request,
            CancellationToken.None);

        Assert.True(response.Success);
        Assert.Equal(["Observe", "GetStatus"], runtime.Calls);
        Assert.True(runtime.LastIncludeLiveReadings);
        Assert.Equal(LiveReadingSensors.BatteryPower, runtime.LastRequestedLiveReadings);
        Assert.Equal(1, response.Status!.Revision);
        Assert.Null(response.Result);
    }

    [Fact]
    public async Task HandleAsync_CancellationAtAcquiredAdmissionBoundaryCannotDispatchAndReleasesGate()
    {
        using var cancellation = new CancellationTokenSource();
        var runtime = new CancelingAdmissionRuntime(cancellation);
        var handler = new ControlRequestHandler(runtime, new ThrowingArchiveProvider());

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => handler.HandleAsync(
            new GetStatusRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()), cancellation.Token));

        Assert.Equal(0, runtime.ActivationCalls);
        Assert.Empty(runtime.Calls);
        ServiceResponse later = await handler.HandleAsync(
            new GetStatusRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()), CancellationToken.None);
        Assert.True(later.Success);
        Assert.Equal(1, runtime.ActivationCalls);
    }

    private sealed class CancelingAdmissionRuntime(CancellationTokenSource cancellation)
        : RecordingRuntime, IServiceUserAdmission
    {
        public IDisposable BeginUserAdmission(ServiceClientContext client, Func<bool> stillControlsSession,
            ServiceUserRequestOwner? requestOwner) => new CancelingAdmissionLease(cancellation);

        public bool TryReadCurrentUserStatus(SecurityIdentifier userSid, Func<bool> stillControlsSession,
            out ServiceStatusSnapshot? snapshot)
        {
            snapshot = null;
            return false;
        }

        private sealed class CancelingAdmissionLease(CancellationTokenSource cancellation) : IDisposable
        {
            private int disposed;
            public void Dispose()
            {
                if (Interlocked.Exchange(ref disposed, 1) == 0) { cancellation.Cancel(); }
            }
        }
    }

    private class RecordingRuntime : IServiceControlRuntime
    {
        private long revision;

        public List<string> Calls { get; } = [];

        public Exception? ActivationFailure { get; init; }

        public Action? AfterActivation { get; init; }

        public int ActivationCalls { get; private set; }

        public Task ActivateUserAsync(
            SecurityIdentifier userSid,
            CancellationToken cancellationToken) => ActivationFailure is null
                ? Task.CompletedTask
                : Task.FromException(ActivationFailure);

        public Task ActivateUserAsync(
            SecurityIdentifier userSid,
            Func<bool> stillControlsSession,
            CancellationToken cancellationToken)
        {
            ActivationCalls++;
            Task activation = ActivateUserAsync(userSid, cancellationToken);
            if (activation.IsCompletedSuccessfully)
            {
                AfterActivation?.Invoke();
            }

            return activation;
        }

        public ServiceStatusSnapshot GetStatus()
        {
            Calls.Add("GetStatus");
            ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
            return new ServiceStatusSnapshot(
                revision, false, true, [], null, [], "Unavailable",
                DeviceCapabilities.Unavailable(), null,
                profiles,
                new DesiredDeviceState(
                    new ResolvedSetting<PerformancePreset>(PerformancePreset.Balanced, SettingValueSource.PowerProfile),
                    new ResolvedSetting<FanMode>(FanMode.Automatic, SettingValueSource.PowerProfile),
                    new ResolvedSetting<LightingSettings>(profiles.PluggedIn.Lighting, SettingValueSource.PowerProfile),
                    new DesiredBatteryState(profiles.BatteryPolicy, true, false)),
                PowerSource.PluggedIn,
                new LiveReadings(-18_000, 2_400, 2_500),
                null, null, null, false)
            {
                ThermalConvergence = new ThermalConvergenceStatus(
                    ThermalControlPolicy.MaintainDesiredState,
                    ThermalPolicyUpgradeDisclosureState.NotRequired,
                    ThermalConvergenceState.Matched,
                    [],
                    ThermalConvergenceReason.None,
                    ExplicitReapplyRequired: false),
            };
        }

        public Task<ControlOperationResult> UpdateProfilesAsync(ProfileSet profiles, CancellationToken token) =>
            Record("UpdateProfiles");

        public Task<ControlOperationResult> ReportApplicationContextAsync(
            ReportApplicationContextRequest request,
            Func<bool> stillControlsSession,
            CancellationToken token)
        {
            Assert.True(stillControlsSession());
            return Record("ReportApplicationContext");
        }

        public Task<ControlOperationResult> ReportWindowsDynamicLightingAdvisoryAsync(
            ReportWindowsDynamicLightingAdvisoryRequest request,
            string reportingUserSid,
            Func<bool> stillControlsSession,
            CancellationToken token)
        {
            Assert.False(string.IsNullOrWhiteSpace(reportingUserSid));
            Assert.True(stillControlsSession());
            return Record("ReportWindowsDynamicLightingAdvisory");
        }

        public Task<ControlOperationResult> SetPerformanceOverrideAsync(ManualOverride<PerformancePreset>? value, CancellationToken token) =>
            Record("SetPerformanceOverride");

        public Task<ControlOperationResult> CyclePerformanceShortcutAsync(
            PerformanceShortcutSource source,
            CancellationToken token)
        {
            Assert.Equal(PerformanceShortcutSource.FunctionP, source);
            return Record("CyclePerformanceShortcut");
        }

        public Task<ControlOperationResult> SetFanOverrideAsync(ManualOverride<FanMode>? value, CancellationToken token) =>
            Record("SetFanOverride");

        public Task<ControlOperationResult> SetBatterySaverFanStopAsync(
            bool enabled, Func<bool> stillControlsSession, CancellationToken token)
        {
            Assert.True(enabled);
            Assert.True(stillControlsSession());
            return Record("SetBatterySaverFanStop");
        }

        public Task<ControlOperationResult> SetFanStopModeAsync(
            FanStopMode mode, Func<bool> stillControlsSession, CancellationToken token)
        {
            Assert.Equal(FanStopMode.Stop, mode);
            Assert.True(stillControlsSession());
            return Record("SetFanStopMode");
        }

        public Task<ControlOperationResult> SetFanStopSettingsAsync(
            FanStopSettings settings, Func<bool> stillControlsSession, CancellationToken token)
        {
            Assert.Equal(FanStopSettings.Default with { AutomaticEnabled = true, SecondsBelowLimits = 17 }, settings);
            Assert.True(stillControlsSession());
            return Record("SetFanStopSettings");
        }

        public Task<ControlOperationResult> ResumeAutomaticFanStopAsync(
            Func<bool> stillControlsSession, CancellationToken token)
        {
            Assert.True(stillControlsSession());
            return Record("ResumeAutomaticFanStop");
        }

        public Task<ControlOperationResult> SetLightingOverrideAsync(ManualOverride<LightingSettings>? value, CancellationToken token) =>
            Record("SetLightingOverride");

        public Task<ControlOperationResult> StepKeyboardBrightnessAsync(
            KeyboardBrightnessDirection direction,
            OverrideLifetime lifetime,
            CancellationToken token)
        {
            Assert.Equal(KeyboardBrightnessDirection.Increase, direction);
            Assert.Equal(OverrideLifetime.UntilPowerSourceChange, lifetime);
            return Record("StepKeyboardBrightness");
        }

        public Task<ControlOperationResult> SetDisplayBrightnessHidUsageAsync(
            DisplayBrightnessHidUsage usage,
            CancellationToken token)
        {
            Assert.Equal(DisplayBrightnessHidUsage.Increment, usage);
            return Record("SetDisplayBrightnessHidUsage");
        }

        public Task<ControlOperationResult> SetExternalLightingOverridePolicyAsync(
            bool enabled,
            CancellationToken token)
        {
            Assert.True(enabled);
            return Record("SetExternalLightingOverridePolicy");
        }

        public Task<ControlOperationResult> SetLightingRefreshRateAsync(
            LightingRefreshRate refreshRate,
            CancellationToken token)
        {
            Assert.Equal(LightingRefreshRate.SixtyHz, refreshRate);
            return Record("SetLightingRefreshRate");
        }

        public Task<ControlOperationResult> SetFirmwareCompatibilityOverrideAsync(
            bool enabled,
            CancellationToken token)
        {
            Assert.True(enabled);
            return Record("SetFirmwareCompatibilityOverride");
        }

        public Task<ControlOperationResult> SetExperimentalFeaturesAsync(
            bool enabled,
            CancellationToken token)
        {
            Assert.True(enabled);
            return Record("SetExperimentalFeatures");
        }

        public Task<ControlOperationResult> ResumeExperimentalWritesAsync(
            Func<bool> stillControlsSession, CancellationToken token)
        {
            Assert.True(stillControlsSession());
            return Record("ResumeExperimentalWrites");
        }

        public (CancellationToken Request, CancellationToken ServiceStop)? ApplyTokens { get; private set; }

        public Func<bool>? ApplyControls { get; private set; }

        public Task<ControlOperationResult> ApplySettingsAfterSetAsideAsync(
            Func<bool> stillControlsSession, CancellationToken token, CancellationToken serviceStop)
        {
            Assert.True(stillControlsSession());
            ApplyTokens = (token, serviceStop);
            ApplyControls = stillControlsSession;
            return Record("ApplySettingsAfterSetAside");
        }

        public Task<ControlOperationResult> SetThermalControlPolicyAsync(
            ThermalControlPolicy policy,
            Func<bool> stillControlsSession,
            CancellationToken cancellationToken)
        {
            Assert.Equal(ThermalControlPolicy.Strict, policy);
            Assert.True(stillControlsSession());
            return Record("SetThermalControlPolicy");
        }

        public Task<ControlOperationResult>
            AcknowledgeThermalPolicyUpgradeDisclosureAsync(
            Func<bool> stillControlsSession,
            CancellationToken cancellationToken)
        {
            Assert.True(stillControlsSession());
            return Record("AcknowledgeThermalPolicyUpgradeDisclosure");
        }

        public Task<ControlOperationResult> ValidateThermalExternalDriftAsync(
            ValidateThermalExternalDriftRequest request,
            Func<bool> stillControlsSession,
            CancellationToken cancellationToken)
        {
            Assert.NotEqual(Guid.Empty, request.ValidationRunId);
            Assert.True(stillControlsSession());
            return Record("ValidateThermalExternalDrift");
        }

        public Task<ControlOperationResult> ReapplyChangedSettingsAsync(
            CancellationToken token) => Record("ReapplyChangedSettings");

        public Task<ControlOperationResult> RecoverHyperBoostRestoreAsync(
            CancellationToken token) => Record("RecoverHyperBoostRestore");

        public Task<ControlOperationResult> SetLightingSuppressionAsync(
            LightingSuppressionReason reason,
            bool suppressed,
            CancellationToken token) => Record("SetLightingSuppression");

        public Task<ControlOperationResult> PulseReactiveKeyAsync(
            ReactiveKeyPulse pulse,
            CancellationToken token)
        {
            Assert.Equal(77, pulse.MatrixSlot);
            return Record("PulseReactiveKey");
        }

        public Task<ControlOperationResult> PushAmbientLightingFrameAsync(
            AmbientLightingFrame frame,
            CancellationToken token)
        {
            Assert.True(frame.IsWellFormed());
            return Record("PushAmbientLightingFrame");
        }

        public Task<ControlOperationResult> PushUniformLightingFrameAsync(
            UniformLightingFrame frame,
            CancellationToken token)
        {
            Assert.Equal(new RgbColor(12, 34, 56), frame.Color);
            return Record("PushUniformLightingFrame");
        }

        public Task<ControlOperationResult> SetPlaybackMuteIndicatorAsync(
            bool muted,
            CancellationToken token)
        {
            Assert.True(muted);
            return Record("SetPlaybackMuteIndicator");
        }

        public Task<ControlOperationResult> SetBatteryPolicyAsync(BatteryPolicy value, CancellationToken token) =>
            Record("SetBatteryPolicy");

        public Task<ControlOperationResult> SetBatteryProtectionAsync(bool enabled, CancellationToken token) =>
            Record("SetBatteryProtection");

        public Task<ControlOperationResult> SetFullChargeOverrideAsync(bool enabled, CancellationToken token) =>
            Record("SetFullChargeOverride");

        public Task<ControlOperationResult> ApplyOneShotLaptopControlAsync(
            ApplyOneShotLaptopControl value,
            CancellationToken token)
        {
            Assert.Equal(OneShotLaptopControl.FunctionKeyPrimary, value.Control);
            Assert.Equal(FunctionKeyPrimaryMode.FunctionKeys, value.FunctionKeyMode);
            return Record("ApplyOneShotLaptopControl");
        }

        public Task<ControlOperationResult> ClearLocalDimmingAsync(CancellationToken token) =>
            Record("ClearLocalDimming");

        public bool LastIncludeLiveReadings { get; private set; }

        public LiveReadingSensors LastRequestedLiveReadings { get; private set; }

        public Task ObserveAsync(
            bool includeLiveReadings,
            CancellationToken cancellationToken)
        {
            Calls.Add("Observe");
            LastIncludeLiveReadings = includeLiveReadings;
            revision++;
            return Task.CompletedTask;
        }

        public Task ObserveAsync(
            LiveReadingSensors requestedLiveReadings,
            CancellationToken cancellationToken)
        {
            LastRequestedLiveReadings = requestedLiveReadings;
            return ObserveAsync(
                requestedLiveReadings != LiveReadingSensors.None,
                cancellationToken);
        }
        public Task HandlePowerSourceChangedAsync(CancellationToken cancellationToken) => Task.CompletedTask;
        public Task RefreshControllerPresenceAsync(CancellationToken cancellationToken) => Task.CompletedTask;

        private Task<ControlOperationResult> Record(string name)
        {
            Calls.Add(name);
            return Task.FromResult(new ControlOperationResult(ControlOperationStatus.Stored, "Stored"));
        }
    }

    private sealed class FixedSessionAuthority(int? sessionId)
        : IInteractiveSessionAuthority
    {
        public int? GetControlSessionId() => sessionId;
    }

    private sealed class CountingSessionAuthority(int? sessionId)
        : IInteractiveSessionAuthority
    {
        public int Calls { get; private set; }

        public int? GetControlSessionId()
        {
            Calls++;
            return sessionId;
        }
    }

    private sealed class MutableSessionAuthority(int? sessionId)
        : IInteractiveSessionAuthority
    {
        public int? SessionId { get; set; } = sessionId;

        public int? GetControlSessionId() => SessionId;
    }

    private sealed class FixedControllerPresenceMonitor(IReadOnlyList<string> controllers)
        : IControllerPresenceMonitor
    {
        public ControllerPresenceObservation Observe() => new(controllers, null);
    }

    private sealed class RecordingShutdownSignal : IServiceShutdownSignal
    {
        public List<string> Calls { get; } = [];

        public CancellationToken Stopping { get; init; }

        public void RequestShutdownAfterResponse() => Calls.Add("Shutdown");
    }

    private sealed class FixedTelemetry : IPowerStateProvider
    {
        public PowerSource CapturePowerSource() => PowerSource.PluggedIn;

        public int? CaptureBatteryPowerFlowMilliwatts() => null;
    }

    private sealed class NullHub : IStatusSubscriptionHub
    {
        public StatusSubscriptionLease Subscribe(CancellationToken cancellationToken) =>
            throw new NotSupportedException();
        public void Publish(ServiceStatusSnapshot snapshot) { }
    }

    private sealed class CountingProvider(bool available, IBladeDevice device)
        : IVerifiedBladeDeviceProvider
    {
        public FirmwareCompatibilityStatus FirmwareCompatibility =>
            available
                ? FirmwareCompatibilityStatus.Tested
                : FirmwareCompatibilityStatus.Unknown;

        public bool RequiresUntestedFirmwareOverride => false;

        public int Calls { get; private set; }

        public void SetAllowUntestedFirmware(bool enabled)
        {
        }

        public bool TryGetVerifiedDevice(out IBladeDevice verified)
        {
            Calls++;
            verified = device;
            return available;
        }
    }

    private sealed class CountingDevice : IBladeDevice, IGpuClockOffsetManagementDevice
    {
        public GpuClockOffsetManagementState GpuClockOffsetManagementState =>
            GpuClockOffsetManagementState.Relinquished;
        public int Calls { get; private set; }
        public Task<DeviceCapabilities> ReadCapabilitiesAsync(CancellationToken cancellationToken) => Count(DeviceCapabilities.Unavailable());
        public Task<ConfirmedDeviceState> ReadStateAsync(CancellationToken cancellationToken) => Count(new ConfirmedDeviceState(null, null, null, null));
        public Task<PowerTransitionDeviceStateReadResult>
            ReadStateForPowerTransitionAsync(CancellationToken cancellationToken) =>
            Count(new PowerTransitionDeviceStateReadResult(
                new ConfirmedDeviceState(null, null, null, null),
                LightingOffConfirmationUnavailable: false));
        public Task<FanRpmReadings?> ReadFanRpmAsync(CancellationToken cancellationToken) =>
            Count<FanRpmReadings?>(null);
        public Task<AdapterPowerState> ReadAdapterPowerStateAsync(CancellationToken cancellationToken) =>
            Count(AdapterPowerState.FullPower280W);
        public Task SetPerformanceAsync(PerformancePreset value, CancellationToken cancellationToken) => Count();
        public Task SetPerformanceAsync(
            PerformancePreset value,
            CustomPerformanceSettings? customPerformance,
            CancellationToken cancellationToken) => Count();
        public Task SetPerformanceAsync(
            PerformancePreset value,
            CustomPerformanceSettings? customPerformance,
            GpuClockOffsetSettings? gpuClockOffsets,
            CancellationToken cancellationToken) => Count();
        public Task SetGpuClockOffsetsAsync(
            GpuClockOffsetSettings value,
            CancellationToken cancellationToken) => Count();
        public Task SetPerformanceAsync(
            PerformancePreset value,
            CustomPerformanceSettings? customPerformance,
            GpuClockOffsetSettings? gpuClockOffsets,
            bool retainGpuClockOffsetManagement,
            CancellationToken cancellationToken) => Count();
        public Task SetGpuClockOffsetsAsync(
            GpuClockOffsetSettings value,
            bool retainManagement,
            CancellationToken cancellationToken) => Count();
        public Task RelinquishGpuClockOffsetManagementAsync(
            CancellationToken cancellationToken) => Count();
        public Task<bool> InvalidateGpuClockOffsetConfirmationAsync(
            CancellationToken cancellationToken) => Task.FromResult(false);
        public Task SetFanModeAsync(FanMode value, CancellationToken cancellationToken) => Count();
        public Task SetFanControlAsync(
            FanControlSettings value,
            CancellationToken cancellationToken) => Count();
        public Task SetFanTargetsAsync(
            int fan1Rpm,
            int fan2Rpm,
            CancellationToken cancellationToken) => Count();
        public Task SetChargeLimitAsync(BatteryPolicy value, CancellationToken cancellationToken) => Count();
        public Task SetBatteryProtectionOffAsync(CancellationToken cancellationToken) => Count();
        public Task SetTemporaryFullChargeAsync(bool enabled, CancellationToken cancellationToken) => Count();
        public Task SetLightingAsync(LightingSettings value, CancellationToken cancellationToken) => Count();
        public Task<byte> StepKeyboardBrightnessAsync(
            KeyboardBrightnessDirection direction,
            CancellationToken cancellationToken) => Count((byte)0);
        public Task ApplyOneShotLaptopControlAsync(
            ApplyOneShotLaptopControl value,
            CancellationToken cancellationToken) => Count();
        public Task PulseReactiveKeyAsync(
            ReactiveKeyPulse pulse,
            CancellationToken cancellationToken) => Count();
        public Task PushAmbientLightingFrameAsync(
            AmbientLightingFrame frame,
            CancellationToken cancellationToken) => Count();
        public Task SetPlaybackMuteIndicatorAsync(
            bool muted,
            CancellationToken cancellationToken) => Count();
        private Task<T> Count<T>(T value) { Calls++; return Task.FromResult(value); }
        private Task Count() { Calls++; return Task.CompletedTask; }
    }

    private sealed class ThrowingArchiveProvider : IDiagnosticArchiveProvider
    {
        public Task<DiagnosticArchive> CreateAsync(
            bool liveReadingsEnabled,
            CancellationToken cancellationToken) =>
            throw new InvalidOperationException("Archive export was not expected.");
    }

    private sealed class RecordingArchiveProvider : IDiagnosticArchiveProvider
    {
        public List<string> Calls { get; } = [];

        public Task<DiagnosticArchive> CreateAsync(
            bool liveReadingsEnabled,
            CancellationToken cancellationToken)
        {
            Calls.Add("ExportDiagnostics");
            return Task.FromResult(new DiagnosticArchive(
                "OpenBlade-diagnostics.zip",
                [0x50, 0x4B, 0x03, 0x04]));
        }
    }

    private sealed class FailingArchiveProvider : IDiagnosticArchiveProvider
    {
        public int Calls { get; private set; }

        public Task<DiagnosticArchive> CreateAsync(
            bool liveReadingsEnabled,
            CancellationToken cancellationToken)
        {
            Calls++;
            throw new InvalidDataException("Diagnostic archive exceeds the 32 KiB limit.");
        }
    }
}
