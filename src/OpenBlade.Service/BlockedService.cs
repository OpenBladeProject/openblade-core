using OpenBlade.Contracts;
using OpenBlade.NativeCustody;
using OpenBlade.Protocol;

namespace OpenBlade.Service;

// The Service of a computer whose native records do not let it take over the
// laptop. It keeps the control pipe open to say so, and does nothing else.
//
// What it cannot do follows from what is constructed here. This is not the
// Service's own composition with the writes turned off: that one is never
// resolved, because the host failed before it reached Worker. From the host
// this takes the log and the lifetime. There is no runtime, device provider,
// worker, guardian client or driver backend that a request could reach.
internal static class BlockedService
{
    internal delegate IDisposable? ShowSign(out string? failure);

    // For the status and the log. The Tray shows its own translated text for the
    // typed reason and does not read this one.
    internal static string Message(ControlsOffReason reason) => reason == ControlsOffReason.TakeoverRefused
        ? "OpenBlade did not take control of the laptop, because the records that another version of OpenBlade left on this computer could not be confirmed. "
            + "No laptop setting is read or changed. Install the newest version of OpenBlade. If controls stay off, export the diagnostics and report a problem."
        : "OpenBlade did not take control of the laptop, because it could not check its records on this computer. "
            + "No laptop setting is read or changed. Restart the computer. If controls stay off, export the diagnostics and report a problem.";

    // Until the host is told to stop.
    internal static Task RunAsync(IHost host, ServiceCustodyFencedException fence) =>
        RunAsync(host, fence.Reason, OpenBladeIpc.PipeName, new WindowsServiceClientContextResolver(), new WindowsInteractiveSessionAuthority(), BlockedServiceSign.Show);

    internal static async Task RunAsync(IHost host, ControlsOffReason reason, string pipeName, IServiceClientContextResolver clients,
        IInteractiveSessionAuthority sessions, ShowSign showSign)
    {
        ILogger logger = host.Services.GetRequiredService<ILoggerFactory>().CreateLogger("OpenBlade.BlockedService");
        // Before the pipe, so that whoever got an answer also finds the sign.
        using IDisposable? sign = showSign(out string? failure);
        if (sign is null) { logger.LogWarning("Setup cannot recognize that this Service is blocked. {Failure}", failure); }
        await ServiceBackgroundTaskGroup.RunAsync(
            Worker.PipeListeners(CreateServer(host.Services, reason, pipeName, clients, sessions), logger),
            host.Services.GetRequiredService<IHostApplicationLifetime>().ApplicationStopping).ConfigureAwait(false);
    }

    internal static NamedPipeControlServer CreateServer(IServiceProvider host, ControlsOffReason reason, string pipeName, IServiceClientContextResolver clients,
        IInteractiveSessionAuthority sessions)
    {
        ServiceStatusSnapshot status = CreateStatus(reason);
        return new(pipeName,
            new BlockedRequestHandler(status, CreateDiagnostics(status, host.GetRequiredService<DiagnosticHistory>()),
                new HostServiceShutdownSignal(host.GetRequiredService<IHostApplicationLifetime>()), sessions),
            new StatusSubscriptionHub(status, TimeProvider.System), clients);
    }

    internal static ServiceStatusSnapshot CreateStatus(ControlsOffReason reason)
    {
        // The laptop, its power source and the saved settings are not read. An
        // unknown power source also keeps the Session Agent's display automation
        // and the Tray from acting on a profile that nobody selected.
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        const PowerSource source = PowerSource.ExternalUnknown;
        return new(
            Revision: 0,
            DeviceVerified: false,
            WritesBlocked: true,
            PotentialControllers: [],
            ControllerDetectionWarning: null,
            ExternalChanges: [],
            Message: Message(reason),
            Capabilities: DeviceCapabilities.Unavailable(),
            ConfirmedState: null,
            Profiles: profiles,
            DesiredState: new ProfileAutomationState(profiles, new BatteryAutomationPreferences(), source)
                .Resolve(new ConfirmedDeviceState(null, null, null, null)),
            ActivePowerSource: source,
            LiveReadings: null,
            PerformanceOverride: null,
            FanOverride: null,
            LightingOverride: null,
            FullChargeOverride: false,
            Firmware: FirmwareVersions.Unavailable(),
            ServiceVersion: OpenBladeProductVersion.Read(typeof(BlockedService).Assembly))
        {
            ControlsOffReason = reason,
        };
    }

    private static DiagnosticArchiveProvider CreateDiagnostics(ServiceStatusSnapshot status, DiagnosticHistory history) => new(
        new BlockedDiagnostics(status), history,
        new WindowsDiagnosticMetadataSource(new WindowsAuthorizedUserTokenSource(), NoLaptop.Instance),
        FirmwareQueryDiagnostics.Process, NoLaptop.Instance);

    private sealed class BlockedDiagnostics(ServiceStatusSnapshot status) : IServiceDiagnosticState
    {
        public ServiceStatusSnapshot GetStatus() => status;
    }

    // The product's own sources ask the laptop's devices.
    private sealed class NoLaptop : IFirmwareVersionSource, IHidDescriptorDiagnosticSource
    {
        internal static readonly NoLaptop Instance = new();
        public FirmwareVersions Capture() => FirmwareVersions.Unavailable();
        public HidDescriptorDiagnosticReport Capture(ushort vendorId, ushort productId, CancellationToken cancellationToken) =>
            HidDescriptorDiagnosticReport.ModelNotRecognized();
    }
}

// Answers what the pipe can be asked. Everything that is not named here is
// refused, so a request type added later is refused too.
internal sealed class BlockedRequestHandler(ServiceStatusSnapshot status, IDiagnosticArchiveProvider diagnostics,
    IServiceShutdownSignal shutdownSignal, IInteractiveSessionAuthority sessionAuthority) : IControlRequestHandler
{
    public async Task<ServiceResponse> HandleAsync(ServiceRequest request, ServiceClientContext client, CancellationToken cancellationToken)
    {
        if (ControlRequestHandler.DescribeMalformed(request) is { } malformed) { return malformed; }
        if (ServiceRequestAccessPolicy.Evaluate(request, client, sessionAuthority).Rejection is { } rejection)
        { return ControlRequestHandler.Failure(request.RequestId, rejection); }
        switch (request)
        {
            case GetStatusRequest or SubscribeStatusRequest or ObserveStateRequest or ReadCoolingPadStatusRequest:
                return ControlRequestHandler.Status(request.RequestId, ProjectStatus(status, client));
            case ExportDiagnosticsRequest export:
                return await ControlRequestHandler.ExportDiagnosticsAsync(diagnostics, export.RequestId, export.LiveReadingsEnabled, cancellationToken).ConfigureAwait(false);
            case ShutdownOpenBladeRequest:
                return ControlRequestHandler.RequestShutdown(shutdownSignal, request.RequestId);
            // The Session Agent sends this once after it connects and repeats what
            // is refused. Nothing is suppressed, so this is already so.
            case SetLightingSuppressionRequest { Suppressed: false }:
                return ControlRequestHandler.Result(request.RequestId, new(ControlOperationStatus.Stored, "Lighting power policy state is already current."));
            default:
                return ControlRequestHandler.Result(request.RequestId, new(ControlOperationStatus.Blocked, status.Message));
        }
    }

    public Task<ServiceResponse> HandleProtocol51ReadOnlyAsync(ServiceRequest request, ServiceClientContext client, CancellationToken cancellationToken)
    {
        ControlRequestHandler.RequireProtocol51ReadOnly(request);
        return HandleAsync(request, client, cancellationToken);
    }

    public ServiceStatusSnapshot ProjectStatus(ServiceStatusSnapshot snapshot, ServiceClientContext client) =>
        ControlRequestHandler.ProjectStatus(snapshot, ServiceRequestAccessPolicy.GetAccess(client, sessionAuthority));

    // An older client only keeps the Service's own writes away, and there are none.
    public IDisposable RegisterProtocolCompatibilityClient() => NoLease.Instance;

    private sealed class NoLease : IDisposable
    {
        internal static readonly NoLease Instance = new();
        public void Dispose() { }
    }
}
