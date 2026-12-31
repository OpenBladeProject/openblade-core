using System.Collections;
using System.IO.Compression;
using System.IO.Pipes;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Security.Principal;
using System.Text.Json.Serialization;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;
using Microsoft.Extensions.Logging;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;

namespace OpenBlade.Service.Tests;

// A Service whose native records do not let it take over the laptop keeps its
// pipe and says why. It must not be able to reach the laptop. That follows from
// what is constructed, so these tests look at the constructed objects and not at
// a flag.
public sealed class BlockedServiceTests
{
    private static readonly IInteractiveSessionAuthority Session = new FixedSession(1);

    // The registrations of the product, started with records that it may not
    // take over from. Every registration records its construction.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task TheRealServiceConstructsNothingThatReachesTheLaptopAndAnswersItsPipeUntilItIsStopped(bool canShowItsSign)
    {
        string pipe = $"OpenBlade.Tests.{Guid.NewGuid():N}";
        List<string> constructed = [];
        HostApplicationBuilder builder = Host.CreateEmptyApplicationBuilder(new HostApplicationBuilderSettings());
        IServiceCollection registered = new ServiceCollection();
        registered.AddOpenBladeService(new ServiceStartupTiming(0, _ => { }));
        foreach (ServiceDescriptor service in registered) { builder.Services.Add(Recorded(service, constructed)); }
        using IHost host = builder.Build();
        var application = host.Services.GetRequiredService<IHostApplicationLifetime>();
        List<ServiceCustodyFencedException> reports = [];
        var sign = new Sign();
        bool? pipeCameFirst = null;

        Task<bool> run = Task.Run(() => ServiceHostRun.Run(host, reports.Add,
            (blocked, fence) => BlockedService.RunAsync(blocked, fence.Reason, pipe, new FixedClient(ServiceClientContext.TrustedTestClient), Session,
                (out string? failure) =>
                {
                    // Setup asks first and looks afterwards, so nobody can get an
                    // answer before this. Listeners that run already have the pipe soon.
                    pipeCameFirst = SpinWait.SpinUntil(() => Directory.EnumerateFiles(@"\\.\pipe\").Any(name => name.EndsWith(pipe, StringComparison.Ordinal)), TimeSpan.FromSeconds(1));
                    failure = canShowItsSign ? null : "taken";
                    sign.Shown = true;
                    return canShowItsSign ? sign : null;
                })));

        using CancellationTokenSource deadline = new(TimeSpan.FromSeconds(30));
        var status = await AskAsync(pipe, new GetStatusRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()), deadline.Token);
        Assert.Equal((false, true, ControlsOffReason.TakeoverRefused, SessionControlAccess.Active),
            (status.Status!.DeviceVerified, status.Status.WritesBlocked, status.Status.ControlsOffReason, status.Status.ControlAccess));
        var refused = await AskAsync(pipe, new SetPerformanceOverrideRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(),
            null), deadline.Token);
        Assert.Equal((ControlOperationStatus.Blocked, BlockedService.Message(ControlsOffReason.TakeoverRefused)), (refused.Result!.Status, refused.Result.Message));
        var exported = await AskAsync(pipe, new ExportDiagnosticsRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(), false), deadline.Token);
        Assert.NotEmpty(exported.Archive!.ZipBytes);
        // A client that listens for changes does not hold the stop back.
        await using NamedPipeClientStream listening = await ConnectAsync(pipe, deadline.Token);
        await IpcMessageCodec.WriteRequestAsync(listening, new SubscribeStatusRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()), deadline.Token);
        Assert.IsType<ServiceResponse>(await IpcMessageCodec.ReadServerFrameAsync(listening, deadline.Token));
        Assert.False(run.IsCompleted);
        // Setup may look as soon as it has an answer of any kind, and as long as the Service runs.
        Assert.Equal((true, false, false), (sign.Shown, pipeCameFirst, sign.Ended));

        application.StopApplication();

        Assert.False(await run.WaitAsync(deadline.Token));
        Assert.Equal(canShowItsSign, sign.Ended);
        Assert.Single(reports);
        Assert.True(application.ApplicationStopped.IsCancellationRequested);
        Assert.Equal(["DiagnosticHistory", "ILoggerProvider", "ServiceMailboxCustodyStartup", "ServiceMailboxHandoff"],
            constructed.Distinct().Order(StringComparer.Ordinal));
        // The recorder sees the registrations that this is about.
        Assert.Superset(new HashSet<string>(["IVerifiedBladeDeviceProvider", "IServiceControlRuntime", "IProductionBatteryPortFactory", "CpuTuningController", "Worker"]),
            registered.Select(Name).ToHashSet());
    }

    // What the tests above and below cannot start: the product's own entry, with
    // the pipe and the sign that only the installed Service may use.
    [Fact]
    public void TheProductStartsItWithTheInstalledPipeAndSign()
    {
        string directory = AppContext.BaseDirectory;
        while (!File.Exists(Path.Combine(directory, "OpenBlade.slnx"))) { directory = Path.GetDirectoryName(directory)!; }
        string Read(string file) => string.Join(' ', File.ReadAllText(Path.Combine(directory, "src", "OpenBlade.Service", file)).Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries));

        Assert.Contains("startupTiming.QueueReport(\"custody-fenced\"); }, BlockedService.RunAsync);", Read("Program.cs"), StringComparison.Ordinal);
        Assert.Contains("RunAsync(IHost host, ServiceCustodyFencedException fence) => RunAsync(host, fence.Reason, OpenBladeIpc.PipeName, "
            + "new WindowsServiceClientContextResolver(), new WindowsInteractiveSessionAuthority(), BlockedServiceSign.Show);", Read("BlockedService.cs"), StringComparison.Ordinal);
    }

    // The registrations that moved out of Program. What a constructor or a factory
    // asks the container for has to be registered. Nothing is constructed here.
    [Fact]
    public void EveryServiceThatARegistrationAsksForIsRegistered()
    {
        HostApplicationBuilder builder = Host.CreateEmptyApplicationBuilder(new HostApplicationBuilderSettings());
        builder.Services.AddOpenBladeService(new ServiceStartupTiming(0, _ => { }));
        using ServiceProvider provider = builder.Services.BuildServiceProvider(new ServiceProviderOptions { ValidateOnBuild = true });
        var registered = provider.GetRequiredService<IServiceProviderIsService>();

        Type composition = typeof(ServiceComposition);
        HashSet<Type> asked = [.. composition.GetNestedTypes(BindingFlags.NonPublic).Append(composition)
            .SelectMany(type => type.GetMethods(BindingFlags.Static | BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly))
            .SelectMany(RequiredServices)];

        Assert.Superset(new HashSet<Type>([typeof(LowPowerGate), typeof(IVerifiedBladeDeviceProvider)]), asked);
        Assert.All(asked, type => Assert.True(registered.IsService(type), type.FullName));
    }

    // Every object that the pipe of such a Service holds. A new one has to be
    // added here, and must not be a way to the laptop.
    [Fact]
    public void ThePipeHoldsOnlyObjectsThatDoNotReachTheLaptop()
    {
        HostApplicationBuilder builder = Host.CreateEmptyApplicationBuilder(new HostApplicationBuilderSettings());
        builder.Services.AddSingleton<DiagnosticHistory>();
        using IHost host = builder.Build();
        var server = BlockedService.CreateServer(host.Services, ControlsOffReason.TakeoverRefused, "unused", new WindowsServiceClientContextResolver(), new WindowsInteractiveSessionAuthority());

        Assert.Equal(
        [
            "BlockedDiagnostics", "BlockedRequestHandler", "DiagnosticArchiveProvider", "DiagnosticHistory", "FirmwareQueryDiagnostics",
            "HostServiceShutdownSignal", "NamedPipeControlServer", "NoLaptop", "StatusSubscriptionHub", "WindowsAuthorizedUserTokenSource",
            "WindowsDiagnosticMetadataSource", "WindowsInteractiveSessionAuthority", "WindowsServiceClientContextResolver",
        ], Reachable(server).Order(StringComparer.Ordinal));
    }

    public static TheoryData<string> RequestTypes =>
        [.. typeof(ServiceRequest).GetCustomAttributes<JsonDerivedTypeAttribute>().Select(derived => derived.DerivedType.Name)];

    // Every request type of the contract, also one that is added later.
    [Theory]
    [MemberData(nameof(RequestTypes))]
    public async Task OnlyStatusDiagnosticsAndTheStopAreAnswered(string type)
    {
        var request = (ServiceRequest)RuntimeHelpers.GetUninitializedObject(typeof(ServiceRequest).Assembly.GetType(typeof(ServiceRequest).Namespace + "." + type, throwOnError: true)!);
        typeof(ServiceRequest).GetProperty(nameof(ServiceRequest.Version))!.SetValue(request, OpenBladeIpc.ProtocolVersion);
        typeof(ServiceRequest).GetProperty(nameof(ServiceRequest.RequestId))!.SetValue(request, Guid.NewGuid());
        var services = new Services();

        ServiceResponse response = await services.Handler.HandleAsync(request, ServiceClientContext.TrustedTestClient, CancellationToken.None);

        Assert.True(response.Success, response.Error);
        Assert.Equal(request.RequestId, response.RequestId);
        switch (type)
        {
            case nameof(GetStatusRequest) or nameof(SubscribeStatusRequest) or nameof(ObserveStateRequest) or nameof(ReadCoolingPadStatusRequest):
                Assert.Equal(ControlsOffReason.TakeoverRefused, response.Status!.ControlsOffReason);
                break;
            case nameof(ExportDiagnosticsRequest):
                Assert.Same(services.Archive, response.Archive);
                break;
            case nameof(ShutdownOpenBladeRequest):
                Assert.Equal(ControlOperationStatus.Stored, response.Result!.Status);
                break;
            // This one asks to end a suppression. There is none.
            case nameof(SetLightingSuppressionRequest):
                Assert.Equal(ControlOperationStatus.Stored, response.Result!.Status);
                var suppress = (SetLightingSuppressionRequest)request with { Suppressed = true };
                Assert.Equal(ControlOperationStatus.Blocked, (await services.Handler.HandleAsync(suppress, ServiceClientContext.TrustedTestClient, CancellationToken.None)).Result!.Status);
                break;
            default:
                Assert.Equal(new ControlOperationResult(ControlOperationStatus.Blocked, BlockedService.Message(ControlsOffReason.TakeoverRefused)), response.Result);
                break;
        }
        Assert.Equal(type == nameof(ShutdownOpenBladeRequest) ? 1 : 0, services.Stops);
        Assert.Equal(type == nameof(ExportDiagnosticsRequest) ? 1 : 0, services.Exports);
    }

    // Who may ask is decided as in a Service that controls the laptop.
    [Fact]
    public async Task ItKeepsTheAccessRulesOfThePipe()
    {
        var services = new Services();
        ServiceClientContext user = ServiceClientContext.TrustedTestClient with { IsAdministrator = false };
        ServiceClientContext elsewhere = user with { SessionId = 2 };
        ServiceClientContext network = user with { LogonKind = ServiceClientLogonKind.Other };
        Task<ServiceResponse> AskAsync(ServiceRequest request, ServiceClientContext client) => services.Handler.HandleAsync(request, client, CancellationToken.None);
        var status = new GetStatusRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid());

        Assert.False((await AskAsync(new ShutdownOpenBladeRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()), user)).Success);
        Assert.False((await AskAsync(new ExportDiagnosticsRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(), false), elsewhere)).Success);
        Assert.False((await AskAsync(status, network)).Success);
        Assert.Equal(SessionControlAccess.InactiveSession, (await AskAsync(status, elsewhere)).Status!.ControlAccess);
        Assert.False((await AskAsync(status with { Version = OpenBladeIpc.ProtocolVersion + 1 }, user)).Success);
        Assert.False((await AskAsync(status with { RequestId = Guid.Empty }, user)).Success);
        Assert.Equal(ControlsOffReason.TakeoverRefused, (await services.Handler.HandleProtocol51ReadOnlyAsync(status, user, CancellationToken.None)).Status!.ControlsOffReason);
        await Assert.ThrowsAsync<ArgumentException>(() => services.Handler.HandleProtocol51ReadOnlyAsync(
            new ShutdownOpenBladeRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()), ServiceClientContext.TrustedTestClient, CancellationToken.None));
        Assert.Equal((0, 0), (services.Stops, services.Exports));
    }

    // Nothing in the status lets the Tray or the Session Agent act on the laptop
    // or on a profile that nobody selected.
    [Fact]
    public void TheStatusClaimsNothingAboutTheLaptop()
    {
        ServiceStatusSnapshot status = BlockedService.CreateStatus(ControlsOffReason.TakeoverRefused);

        // The Session Agent then has no suppression to ask for.
        Assert.Equal(LightingPowerPolicy.Disabled, status.Profiles.LightingPowerPolicyFor(PowerSourcePolicy.ProfileSource(status)));
        Assert.Equal((false, true, PowerSource.ExternalUnknown, false, false),
            (status.DeviceVerified, status.WritesBlocked, status.ActivePowerSource, status.ExternalPowerPresent, status.UnsupportedLaptop));
        Assert.Null(status.ConfirmedState);
        Assert.Equal(FirmwareVersions.Unavailable(), status.Firmware);
        Assert.Equal(PowerSource.ExternalUnknown, PowerSourcePolicy.ProfileSource(status));
    }

    // The export is what the user is asked for, so the reason and the log line
    // with the evidence have to be in it.
    [Fact]
    public async Task TheDiagnosticsNameTheReasonAndTheEvidence()
    {
        HostApplicationBuilder builder = Host.CreateEmptyApplicationBuilder(new HostApplicationBuilderSettings());
        builder.Services.AddDiagnostics();
        using IHost host = builder.Build();
        var fence = new ServiceCustodyFencedException(new InvalidDataException("Native epoch differs from the issued record."));
        host.Services.GetRequiredService<ILoggerFactory>().CreateLogger("OpenBlade.NativeCustody").LogCritical("{NativeCustodyFence}", fence.Message);
        string pipe = $"OpenBlade.Tests.{Guid.NewGuid():N}";
        using CancellationTokenSource deadline = new(TimeSpan.FromSeconds(30));
        Task serving = BlockedService.CreateServer(host.Services, fence.Reason, pipe, new FixedClient(ServiceClientContext.TrustedTestClient), Session).ServeOnceAsync(deadline.Token);

        var exported = await AskAsync(pipe, new ExportDiagnosticsRequest(OpenBladeIpc.ProtocolVersion, Guid.NewGuid(), false), deadline.Token);
        await serving;

        using var archive = new ZipArchive(new MemoryStream(exported.Archive!.ZipBytes));
        string Read(ZipArchiveEntry entry) { using var reader = new StreamReader(entry.Open()); return reader.ReadToEnd(); }
        Assert.Contains("TakeoverRefused", Read(archive.GetEntry("configuration.json")!), StringComparison.OrdinalIgnoreCase);
        Assert.Contains(archive.Entries, entry => Read(entry).Contains("Native epoch differs from the issued record.", StringComparison.Ordinal));
    }

    // The T of every GetRequiredService<T> that the compiled method calls. A byte
    // of an operand can look like a call, so what does not resolve is none.
    private static IEnumerable<Type> RequiredServices(MethodInfo method)
    {
        byte[] code = method.GetMethodBody()?.GetILAsByteArray() ?? [];
        for (int i = 0; i + 4 < code.Length; i++)
        {
            if (code[i] is not (0x28 or 0x6F) || code[i + 4] != 0x2B) { continue; }
            MethodBase? called = null;
            try { called = method.Module.ResolveMethod(BitConverter.ToInt32(code, i + 1), method.DeclaringType!.GetGenericArguments(), method.GetGenericArguments()); }
            catch (ArgumentException) { }
            if (called?.Name == nameof(ServiceProviderServiceExtensions.GetRequiredService)) { yield return called.GetGenericArguments()[0]; }
        }
    }

    private static string Name(ServiceDescriptor service) =>
        service.ServiceType == typeof(IHostedService) ? service.ImplementationType!.Name : service.ServiceType.Name;

    private static ServiceDescriptor Recorded(ServiceDescriptor service, List<string> constructed)
    {
        // Stands in for records that may not be taken over; it reads no real ones.
        if (service.ServiceType == typeof(ServiceMailboxHandoff))
        {
            service = ServiceDescriptor.Singleton(_ => new ServiceMailboxHandoff(
                () => throw new NativeRecoveryException(NativeRecoveryReason.ActiveOrUnknownCustody, "Native startup custody is unresolved."), _ => { }));
        }
        // The two stores and the timing that the product passes in ready made.
        if (service.ImplementationInstance is not null) { return service; }
        ServiceDescriptor original = service;
        string name = Name(service);
        return new(service.ServiceType, provider =>
        {
            lock (constructed) { constructed.Add(name); }
            return original.ImplementationFactory?.Invoke(provider) ?? ActivatorUtilities.CreateInstance(provider, original.ImplementationType!);
        }, service.Lifetime);
    }

    // The OpenBlade types that a constructed object holds, however deep. The
    // contract's records are data.
    private static HashSet<string> Reachable(object root)
    {
        HashSet<string> types = [];
        HashSet<object> seen = new(ReferenceEqualityComparer.Instance);
        Stack<object?> open = new([root]);
        while (open.TryPop(out object? value))
        {
            if (value is null or string || value.GetType().IsPrimitive || !seen.Add(value)) { continue; }
            Type type = value.GetType();
            if (value is Delegate callback) { foreach (Delegate single in callback.GetInvocationList()) { open.Push(single.Target); } continue; }
            if (value is IEnumerable items) { foreach (object? item in items) { open.Push(item); } continue; }
            if (type.Assembly.GetName().Name is not { } assembly || !assembly.StartsWith("OpenBlade.", StringComparison.Ordinal)
                || type.Assembly == typeof(ServiceRequest).Assembly) { continue; }
            if (!type.IsDefined(typeof(CompilerGeneratedAttribute), inherit: false)) { types.Add(type.Name); }
            for (Type? declared = type; declared is not null && declared != typeof(object); declared = declared.BaseType)
            {
                foreach (FieldInfo field in declared.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly))
                { open.Push(field.GetValue(value)); }
            }
        }
        return types;
    }

    private static async Task<ServiceResponse> AskAsync(string pipe, ServiceRequest request, CancellationToken token)
    {
        await using NamedPipeClientStream client = await ConnectAsync(pipe, token);
        await IpcMessageCodec.WriteRequestAsync(client, request, token);
        var response = Assert.IsType<ServiceResponse>(await IpcMessageCodec.ReadServerFrameAsync(client, token));
        Assert.True(response.Success, response.Error);
        return response;
    }

    private static async Task<NamedPipeClientStream> ConnectAsync(string pipe, CancellationToken token)
    {
        var client = new NamedPipeClientStream(".", pipe, PipeDirection.InOut, PipeOptions.Asynchronous, TokenImpersonationLevel.Identification);
        await client.ConnectAsync(token);
        return client;
    }

    private sealed class Services : IDiagnosticArchiveProvider, IServiceShutdownSignal
    {
        internal BlockedRequestHandler Handler { get; }
        internal DiagnosticArchive Archive { get; } = new("diagnostics.zip", [1]);
        internal int Stops { get; private set; }
        internal int Exports { get; private set; }
        internal Services() => Handler = new(BlockedService.CreateStatus(ControlsOffReason.TakeoverRefused), this, this, Session);
        public Task<DiagnosticArchive> CreateAsync(bool liveReadingsEnabled, CancellationToken cancellationToken) { Exports++; return Task.FromResult(Archive); }
        public CancellationToken Stopping => CancellationToken.None;
        public void RequestShutdownAfterResponse() => Stops++;
    }

    private sealed class Sign : IDisposable
    {
        internal bool Shown { get; set; }
        internal bool Ended { get; private set; }
        public void Dispose() => Ended = true;
    }

    private sealed class FixedSession(int id) : IInteractiveSessionAuthority { public int? GetControlSessionId() => id; }
    private sealed class FixedClient(ServiceClientContext client) : IServiceClientContextResolver
    { public ServiceClientContext Resolve(NamedPipeServerStream pipe) => client; }
}
