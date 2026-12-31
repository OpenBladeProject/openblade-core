using System.ComponentModel;
using System.Diagnostics;
using System.IO.Pipes;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;
using OpenBlade.Setup;

namespace OpenBlade.Setup.Tests;

// This class captures process-wide Trace output; other collections must not emit into its log.
[Collection(nameof(SetupDiagnosticTraceCollection))]
public sealed class WindowsSetupPlatformServiceTests
{
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task CandidateReadiness_BindsBothObservationsToTypedExchange(bool closeAfterResponse)
    {
        await using var fixture = new CandidateReadinessFixture();
        Task verification = fixture.VerifyAsync();
        Assert.Equal(fixture.Request, await fixture.ReadRequestAsync());
        Assert.Equal(1, fixture.ServiceReads);
        Assert.Equal(1, fixture.LaunchReads);

        await fixture.SendResponseAsync();
        if (closeAfterResponse)
        {
            fixture.Server.Close();
        }
        await verification;

        Assert.Equal(1, fixture.Connections);
        Assert.Equal(2, fixture.ServiceReads);
        Assert.Equal(2, fixture.LaunchReads);
        Assert.Empty(fixture.ServiceControl.Commands);
    }

    [Theory]
    [InlineData("pipe peer")]
    [InlineData("outgoing service PID")]
    [InlineData("stopped service")]
    [InlineData("service type")]
    [InlineData("start type")]
    [InlineData("service account")]
    [InlineData("service command")]
    [InlineData("process generation")]
    [InlineData("image path")]
    [InlineData("build digest")]
    [InlineData("lost retained handle")]
    public async Task CandidateReadiness_RejectsUnboundEvidenceBeforeWriting(string mismatch)
    {
        await using var fixture = new CandidateReadinessFixture(wrongPeer: mismatch == "pipe peer");
        switch (mismatch)
        {
            case "outgoing service PID": fixture.Service = fixture.Service with { ProcessId = fixture.Launch.ProcessId + 1 }; break;
            case "stopped service": fixture.Service = fixture.Service with { Running = false }; break;
            case "service type": fixture.Service = fixture.Service with { ServiceType = 0x20 }; break;
            case "start type": fixture.Service = fixture.Service with { StartType = 3 }; break;
            case "service account": fixture.Service = fixture.Service with { Account = "LocalService" }; break;
            case "service command": fixture.Service = fixture.Service with { CommandLine = fixture.Service.CommandLine + " --other" }; break;
            case "process generation": fixture.ObservedLaunch = fixture.Launch with { CreationFileTimeUtc = 2 }; break;
            case "image path": fixture.ObservedLaunch = fixture.Launch with { ExecutablePath = fixture.Launch.ExecutablePath + ".old" }; break;
            case "build digest": fixture.ObservedLaunch = fixture.Launch with { ExecutableSha256 = new string('b', 64) }; break;
            case "lost retained handle": fixture.ObservedLaunch = null; break;
        }

        Task verification = fixture.VerifyAsync();
        await fixture.AcceptAsync();
        await Assert.ThrowsAsync<IOException>(() => verification);

        Assert.Equal(0, await fixture.Server.ReadAsync(new byte[1], fixture.Deadline.Token));
        Assert.Equal(1, fixture.Connections);
        Assert.Empty(fixture.ServiceControl.Commands);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task CandidateReadiness_RejectsReplacementAfterAValidResponse(bool serviceChanged)
    {
        await using var fixture = new CandidateReadinessFixture();
        Task verification = fixture.VerifyAsync();
        Assert.Equal(fixture.Request, await fixture.ReadRequestAsync());

        if (serviceChanged)
        {
            fixture.Service = fixture.Service with { ProcessId = fixture.Launch.ProcessId + 1 };
        }
        else
        {
            fixture.ObservedLaunch = fixture.Launch with { CreationFileTimeUtc = 2 };
        }
        await fixture.SendResponseAsync();

        await Assert.ThrowsAsync<IOException>(() => verification);
        Assert.Equal(1, fixture.Connections);
        Assert.Equal(2, fixture.ServiceReads);
        Assert.Empty(fixture.ServiceControl.Commands);
    }

    [Theory]
    [InlineData("disconnect")]
    [InlineData("request ID")]
    [InlineData("protocol version")]
    [InlineData("missing status")]
    [InlineData("caller cancellation")]
    public async Task CandidateReadiness_RequiresCompleteValidResponse(string failure)
    {
        await using var fixture = new CandidateReadinessFixture();
        using var caller = CancellationTokenSource.CreateLinkedTokenSource(fixture.Deadline.Token);
        Task verification = fixture.VerifyAsync(caller.Token);
        Assert.Equal(fixture.Request, await fixture.ReadRequestAsync());

        ServiceResponse response = SetupServiceHealthProbeTests.CreateStatusResponse(fixture.Request);
        switch (failure)
        {
            case "disconnect":
                fixture.Server.Close();
                await Assert.ThrowsAnyAsync<IOException>(() => verification);
                break;
            case "request ID":
                await fixture.SendResponseAsync(response with { RequestId = Guid.NewGuid() });
                await Assert.ThrowsAsync<InvalidDataException>(() => verification);
                break;
            case "protocol version":
                await IpcMessageCodec.WriteProtocol51ReadOnlyServerFrameAsync(fixture.Server, response, fixture.Deadline.Token);
                await Assert.ThrowsAsync<IpcProtocolVersionMismatchException>(() => verification);
                break;
            case "missing status":
                await fixture.SendResponseAsync(response with { Status = null, Success = false, Error = "Status unavailable." });
                await Assert.ThrowsAsync<InvalidDataException>(() => verification);
                break;
            case "caller cancellation":
                caller.Cancel();
                await Assert.ThrowsAnyAsync<OperationCanceledException>(() => verification);
                break;
        }

        Assert.Equal(1, fixture.Connections);
        Assert.Equal(1, fixture.ServiceReads);
        Assert.Empty(fixture.ServiceControl.Commands);
    }

    [Fact]
    public async Task CandidateReadiness_BoundsAnUnansweredPipe()
    {
        await using var fixture = new CandidateReadinessFixture();
        Task verification = fixture.VerifyAsync();
        Assert.Equal(fixture.Request, await fixture.ReadRequestAsync());

        await Assert.ThrowsAsync<TimeoutException>(() => verification);
        Assert.Equal(1, fixture.Connections);
        Assert.Equal(1, fixture.ServiceReads);
        Assert.Empty(fixture.ServiceControl.Commands);
    }

    private sealed class CandidateReadinessFixture : ISetupRetainedCandidateLaunch, IAsyncDisposable
    {
        private readonly string pipeName = $"OpenBlade-candidate-test-{Guid.NewGuid():N}";
        internal readonly CancellationTokenSource Deadline = new(TimeSpan.FromSeconds(20));
        internal readonly NamedPipeServerStream Server;
        internal readonly GetStatusRequest Request = new(OpenBladeIpc.ProtocolVersion, Guid.NewGuid());
        internal readonly RecordingServiceControl ServiceControl = new();
        internal readonly SetupCandidateLaunch Launch;
        internal SetupCandidateLaunch? ObservedLaunch;
        internal SetupCandidateServiceObservation Service;
        internal int Connections, ServiceReads, LaunchReads;
        private readonly Task accept;
        private readonly WindowsSetupPlatform platform;

        internal CandidateReadinessFixture(bool wrongPeer = false)
        {
            Server = new(pipeName, PipeDirection.InOut, 1, PipeTransmissionMode.Byte,
                PipeOptions.Asynchronous | PipeOptions.CurrentUserOnly);
            accept = Server.WaitForConnectionAsync(Deadline.Token);
            uint pid = (uint)Environment.ProcessId + (wrongPeer ? 1u : 0u);
            string image = Path.Combine(Path.GetTempPath(), "phase9d-test", "OpenBlade.Service.exe");
            Launch = new(pid, 1, image, new string('a', 64));
            ObservedLaunch = Launch;
            Service = new(pid, true, 0x10, 2, "LocalSystem", $"\"{image}\"");
            platform = WindowsSetupPlatformTestFactory.Create(ServiceControl);
        }

        internal Task VerifyAsync(CancellationToken cancellationToken = default)
            => platform.VerifyCandidateServiceHealthAsync(Launch, this, ReadServiceAsync,
                new SetupServiceHealthProbe(ConnectAsync, () => Request),
                cancellationToken == default ? Deadline.Token : cancellationToken);

        private async ValueTask<Stream> ConnectAsync(CancellationToken token)
        {
            Connections++;
            var client = new NamedPipeClientStream(".", pipeName, PipeDirection.InOut,
                PipeOptions.Asynchronous | PipeOptions.CurrentUserOnly);
            try
            {
                await client.ConnectAsync(token);
                return client;
            }
            catch
            {
                await client.DisposeAsync();
                throw;
            }
        }

        private Task<SetupCandidateServiceObservation> ReadServiceAsync(CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            ServiceReads++;
            return Task.FromResult(Service);
        }

        public ValueTask<SetupCandidateLaunch?> ReadLiveAsync(CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            LaunchReads++;
            return ValueTask.FromResult(ObservedLaunch);
        }

        internal Task AcceptAsync() => accept;

        internal async Task<ServiceRequest> ReadRequestAsync()
        {
            await accept;
            return await IpcMessageCodec.ReadRequestAsync(Server, Deadline.Token);
        }

        internal Task SendResponseAsync(ServiceResponse? response = null)
            => IpcMessageCodec.WriteServerFrameAsync(Server,
                response ?? SetupServiceHealthProbeTests.CreateStatusResponse(Request), Deadline.Token);

        public async ValueTask DisposeAsync()
        {
            await Server.DisposeAsync();
            Deadline.Dispose();
        }
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task ServiceShutdownPaths_WaitForProcessExitBeforeCompletingOrDeleting(bool remove)
    {
        SetupPaths paths = UserPaths();
        ServiceExitProcess process = new(Path.Combine(paths.InstallDirectory, "OpenBlade.Service.exe"));
        ServiceExitControl control = new(SetupServiceState.Running);
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            serviceControl: control, processOperations: new ServiceExitProcesses(process), paths: paths);
        Task operation = remove
            ? platform.RemoveServiceAsync(CancellationToken.None)
            : platform.RestoreServiceInstallStateAsync(new SetupServiceInstallState(true, false), CancellationToken.None);
        await process.WaitStarted.Task.WaitAsync(TimeSpan.FromSeconds(5));
        Assert.False(operation.IsCompleted);
        Assert.False(control.Deleted);
        process.Exit.SetResult();
        await operation;
        Assert.Equal(remove, control.Deleted);
        Assert.True(process.Disposed);
    }

    [Fact]
    public void ServiceControlExecutable_IsPinnedToWindowsSystemDirectory()
    {
        Assert.Equal(
            Path.Combine(Environment.SystemDirectory, "sc.exe"),
            ScSetupServiceControl.ExecutablePath,
            ignoreCase: true);
    }

    [Fact]
    public async Task InstallService_NewService_RegistersLiteralQuotedImagePath()
    {
        RecordingServiceControl serviceControl = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(serviceControl, paths: UserPaths());

        await platform.InstallServiceAsync(CancellationToken.None);

        string executable = Path.Combine(UserPaths().InstallDirectory, "OpenBlade.Service.exe");
        RecordedCommand create = Assert.Single(
            serviceControl.Commands,
            command => command.Arguments[0] == "create");
        Assert.Contains($"\"{executable}\"", create.Arguments);
        Assert.Contains("OpenBlade Service", create.Arguments);
        Assert.All(serviceControl.Commands, command => Assert.Equal("OpenBlade", command.Arguments[1]));
    }

    [Fact]
    public async Task InstallService_SetsExactDescription()
    {
        RecordingServiceControl serviceControl = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(serviceControl);

        await platform.InstallServiceAsync(CancellationToken.None);

        RecordedCommand description = Assert.Single(
            serviceControl.Commands,
            command => command.Arguments[0] == "description");
        Assert.Equal(
            ["description", "OpenBlade", "OpenBlade hardware control and profile service"],
            description.Arguments);
    }

    [Fact]
    public async Task InstallService_ExistingService_UpdatesConfigurationInsteadOfCreating()
    {
        RecordingServiceControl serviceControl = new() { Exists = true };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(serviceControl);

        await platform.InstallServiceAsync(CancellationToken.None);

        Assert.DoesNotContain(serviceControl.Commands, command => command.Arguments[0] == "create");
        Assert.Contains(serviceControl.Commands, command => command.Arguments[0] == "config");
    }

    [Fact]
    public async Task InstallService_ConfiguresBoundedRestartRecovery()
    {
        RecordingServiceControl serviceControl = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(serviceControl);

        await platform.InstallServiceAsync(CancellationToken.None);

        RecordedCommand recovery = Assert.Single(
            serviceControl.Commands,
            command => command.Arguments[0] == "failure");
        Assert.Equal(
            ["failure", "OpenBlade", "reset=", "86400", "actions=", "restart/5000/restart/15000/restart/60000"],
            recovery.Arguments);
        Assert.Contains(
            serviceControl.Commands,
            command => command.Arguments.SequenceEqual(["failureflag", "OpenBlade", "1"]));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task InstallService_ProtectsMachineDataBeforeRegistrationOrStart(bool existingService)
    {
        RecordingServiceControl serviceControl = new() { Exists = existingService };
        RecordingMachineDataDirectorySecurity machineDataSecurity = new()
        {
            OnProtect = () => Assert.Empty(serviceControl.Commands),
        };
        RecordingAuthorizedSidWriter sidWriter = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            serviceControl, sidWriter: sidWriter, paths: UserPaths(), machineDataDirectorySecurity: machineDataSecurity);

        await platform.InstallServiceAsync(CancellationToken.None);

        Assert.Equal(
            UserPaths().MachineDataDirectory,
            Assert.Single(machineDataSecurity.ProtectedDirectories),
            ignoreCase: true);
        Assert.False(Assert.Single(machineDataSecurity.IncludeDescendants));
        Assert.Empty(sidWriter.Requests);
        Assert.Contains(serviceControl.Commands, command => command.Arguments[0] == "start");
    }

    [Fact]
    public async Task InstallService_MachineDataSecurityFailure_DoesNotConfigureOrStartService()
    {
        RecordingServiceControl serviceControl = new() { Exists = true };
        RecordingMachineDataDirectorySecurity machineDataSecurity = new()
        {
            Failure = new UnauthorizedAccessException("ACL write denied."),
        };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            serviceControl, machineDataDirectorySecurity: machineDataSecurity);

        await Assert.ThrowsAsync<UnauthorizedAccessException>(
            () => platform.InstallServiceAsync(CancellationToken.None));

        Assert.Empty(serviceControl.Commands);
    }

    [Fact]
    public async Task InstallService_StartsThenWaitsForRunning()
    {
        RecordingServiceControl serviceControl = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(serviceControl);

        await platform.InstallServiceAsync(CancellationToken.None);

        Assert.Equal(
            ["run:start", "wait:Running:00:00:30"],
            serviceControl.Operations.Where(operation =>
                operation == "run:start" || operation.StartsWith("wait:", StringComparison.Ordinal)));
    }

    [Fact]
    public async Task CaptureThenPrepareService_RunningService_RecordsStateBeforeStopping()
    {
        RecordingServiceControl serviceControl = new() { State = SetupServiceState.Running };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(serviceControl);

        SetupInstallLifecycleState prior = await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);
        await platform.PrepareServiceForInstallAsync(CancellationToken.None);

        Assert.Equal(new SetupServiceInstallState(true, true), prior.Service);
        Assert.Equal(["run:stop", "wait:Stopped:00:00:30"], serviceControl.Operations);
    }

    // What a managed Service leaves on every computer, and native records. Setup
    // looks at the running process and at none of these, and asks the Service
    // nothing.
    [Theory]
    [InlineData(new string[0], false)]
    [InlineData(new string[0], true)]
    [InlineData(new[] { "ManagedHandoff/exclusion.lock", "ManagedHandoff/handoff-root.bin", "ManagedHandoff/writer.lock" }, false)]
    [InlineData(new[] { "ManagedHandoff/exclusion.lock", "ManagedHandoff/handoff-root.bin", "ManagedHandoff/writer.lock" }, true)]
    [InlineData(new[] { "../OpenBlade.NativeEpochs/root.bin", "../OpenBlade.NativeEpochs/current.bin" }, false)]
    [InlineData(new[] { "../OpenBlade.NativeEpochs/root.bin", "../OpenBlade.NativeEpochs/current.bin" }, true)]
    public async Task CaptureInstallLifecycle_RecordsABlockedServiceFromItsProcessAlone(string[] records, bool blocked)
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        Assert.Equal(Path.Combine(tree.Paths.MachineDataRoot, "OpenBlade.NativeEpochs"), tree.Paths.NativeStoreDirectory);
        foreach (string record in records)
        {
            string path = Path.GetFullPath(Path.Combine(tree.Paths.MachineDataDirectory, record));
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllText(path, "record");
        }
        RecordingHealthProbe health = new();
        List<int> looked = [];
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            new RecordingServiceControl { State = SetupServiceState.Running }, healthProbe: health, paths: tree.Paths);
        platform.IsBlockedServiceProcess = process => { looked.Add(process); return blocked; };
        platform.ReadPredecessorService = _ => Task.FromResult(
            new SetupCandidateServiceObservation(1, true, 0x10, 2, "LocalSystem", $"\"{Path.Combine(tree.Install, "OpenBlade.Service.exe")}\""));

        SetupInstallLifecycleState prior = await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);

        Assert.Equal(blocked, prior.Service.WasBlocked);
        Assert.Equal([123], looked);
        Assert.Equal(0, health.Verifications);
    }

    [Fact]
    public void TheProductLooksForTheSignOfThatProcess() =>
        Assert.Equal(((Func<int, bool>)OpenBlade.NativeCustody.BlockedServiceSign.IsShownBy).Method,
            WindowsSetupPlatformTestFactory.CreateWithProductSeams().IsBlockedServiceProcess.Method);

    // What cannot be read does not say that the Service is blocked, and it does not
    // end an install that worked before.
    [Fact]
    public async Task CaptureInstallLifecycle_GoesOnWhenItCannotTellWhetherTheServiceIsBlocked()
    {
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(new RecordingServiceControl { State = SetupServiceState.Running });
        platform.IsBlockedServiceProcess = _ => throw new UnauthorizedAccessException();

        Assert.False((await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None)).Service.WasBlocked);
        Assert.False((await WindowsSetupPlatformTestFactory.Create(new RecordingServiceControl { State = SetupServiceState.Stopped })
            .CaptureInstallLifecycleStateAsync(CancellationToken.None)).Service.WasBlocked);
        using CancellationTokenSource caller = new();
        platform.IsBlockedServiceProcess = _ => { caller.Cancel(); throw new OperationCanceledException(caller.Token); };
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => platform.CaptureInstallLifecycleStateAsync(caller.Token));
    }

    // The restored Service is often of another version than this Setup, which then
    // does not understand its answer. The sign decides about a blocked one. The
    // others are judged as before.
    [Theory]
    [InlineData(true, true, typeof(IpcProtocolVersionMismatchException), null)]
    [InlineData(true, true, typeof(TaskCanceledException), null)]
    [InlineData(true, true, typeof(SetupServiceBlockedException), null)]
    [InlineData(true, false, null, null)]
    [InlineData(true, false, typeof(SetupServiceBlockedException), null)]
    [InlineData(true, false, typeof(IpcProtocolVersionMismatchException), typeof(IpcProtocolVersionMismatchException))]
    [InlineData(false, true, null, typeof(SetupServiceBlockedException))]
    [InlineData(false, true, typeof(IpcProtocolVersionMismatchException), typeof(SetupServiceBlockedException))]
    [InlineData(false, true, typeof(SetupServiceBlockedException), typeof(SetupServiceBlockedException))]
    [InlineData(false, false, null, null)]
    [InlineData(false, false, typeof(IpcProtocolVersionMismatchException), typeof(IpcProtocolVersionMismatchException))]
    [InlineData(false, false, typeof(TaskCanceledException), typeof(TimeoutException))]
    public async Task RestoreServiceInstallState_AcceptsABlockedServiceOnlyWhereItWasBlockedBefore(bool before, bool after, Type? answer, Type? reported)
    {
        RecordingHealthProbe health = new() { Failure = Answer(answer) };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            new RecordingServiceControl { State = SetupServiceState.Running }, healthProbe: health);
        platform.IsBlockedServiceProcess = _ => after;

        Exception? failure = await Record.ExceptionAsync(() =>
            platform.RestoreServiceInstallStateAsync(new(true, true) { WasBlocked = before }, CancellationToken.None));

        Assert.Equal(reported, failure?.GetType());
        // The Service itself gave the more exact reason.
        if (answer == typeof(SetupServiceBlockedException) && reported is not null) { Assert.Same(health.Failure, failure); }
    }

    private static Exception? Answer(Type? type) => type is null ? null
        : type == typeof(IpcProtocolVersionMismatchException) ? new IpcProtocolVersionMismatchException(1, 2)
        : type == typeof(SetupServiceBlockedException) ? new SetupServiceBlockedException(recordsUnconfirmed: true)
        : (Exception)Activator.CreateInstance(type)!;

    [Fact]
    public async Task CaptureThenPrepareService_StoppedService_RecordsStateWithoutStartingOrStoppingIt()
    {
        RecordingServiceControl serviceControl = new() { State = SetupServiceState.Stopped };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(serviceControl);

        SetupInstallLifecycleState prior = await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);
        await platform.PrepareServiceForInstallAsync(CancellationToken.None);

        Assert.Equal(new SetupServiceInstallState(true, false), prior.Service);
        Assert.Empty(serviceControl.Operations);
    }

    // Every published release registers the quoted path in Program Files. A
    // computer's owner may have changed the service by hand since, and Setup
    // still replaces it. Only an image in the native store is a native Service.
    [Theory]
    [InlineData("\"{install}\\OpenBlade.Service.exe\"", 2, "LocalSystem", false)]
    [InlineData("{install}\\OpenBlade.Service.exe", 2, "LocalSystem", false)]
    [InlineData("\"{install}\\OpenBlade.Service.exe\" --verbose", 3, "LocalSystem", false)]
    [InlineData("\"{install}\\OpenBlade.Service.exe\"", 4, "NT AUTHORITY\\LocalService", false)]
    [InlineData("\"D:\\Tools\\OpenBlade\\OpenBlade.Service.exe\"", 2, "LocalSystem", false)]
    [InlineData("\"{store}.old\\0123456789abcdef0123456789abcdef\\app\\OpenBlade.Service.exe\"", 2, "LocalSystem", false)]
    [InlineData("", 2, "LocalSystem", false)]
    [InlineData("\"{store}\\0123456789abcdef0123456789abcdef\\app\\OpenBlade.Service.exe\"", 2, "LocalSystem", true)]
    [InlineData("\"{STORE}\\0123456789ABCDEF0123456789ABCDEF\\APP\\OPENBLADE.SERVICE.EXE\"", 2, "LocalSystem", true)]
    [InlineData("\"{store}\\0123456789abcdef0123456789abcdef\\app\\OpenBlade.Service.exe\"", 3, "NT AUTHORITY\\LocalService", true)]
    public async Task CaptureInstallLifecycle_RecognizesOnlyANativeServiceItDidNotOpen(
        string commandLine, uint startType, string account, bool native)
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        Directory.CreateDirectory(tree.Paths.NativeStoreDirectory);
        RecordingServiceControl serviceControl = new() { State = SetupServiceState.Stopped };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(serviceControl, paths: tree.Paths);
        string command = commandLine.Replace("{install}", tree.Paths.InstallDirectory, StringComparison.Ordinal)
            .Replace("{store}", tree.Paths.NativeStoreDirectory, StringComparison.Ordinal)
            .Replace("{STORE}", tree.Paths.NativeStoreDirectory.ToUpperInvariant(), StringComparison.Ordinal);
        platform.ReadPredecessorService = _ => Task.FromResult(
            new SetupCandidateServiceObservation(0, false, 0x10, startType, account, command));

        SetupInstallLifecycleState prior = await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);

        Assert.Equal(native ? SetupServicePredecessorKind.UnopenedNative : SetupServicePredecessorKind.Managed, prior.Service.Kind);
        Assert.Empty(serviceControl.Operations);
    }

    // The platform under test throws when it reads the service configuration.
    // It is not asked without a store, and never opens one.
    [Theory]
    [InlineData(true, false, SetupServicePredecessorKind.Managed)]
    [InlineData(false, true, SetupServicePredecessorKind.Absent)]
    public async Task CaptureInstallLifecycle_ReadsTheServiceConfigurationOnlyWithAServiceAndAStore(
        bool service, bool store, SetupServicePredecessorKind expected)
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        if (store) { Directory.CreateDirectory(tree.Paths.NativeStoreDirectory); }
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            new RecordingServiceControl { Exists = service }, paths: tree.Paths);
        platform.ReadNativeStore = _ => throw new InvalidOperationException("The capture opened the native store.");

        SetupInstallLifecycleState prior = await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);

        Assert.Equal(expected, prior.Service.Kind);
    }

    // What Setup asks after the capture. The default platform finds no store in
    // its private folder; no test reads the records of this computer.
    [Theory]
    [InlineData(null, false, null)]
    [InlineData(nameof(NativeStorePresence.Absent), false, null)]
    [InlineData(nameof(NativeStorePresence.Foreign), false, null)]
    // Its owner is unknown, so only the Service can say what it is.
    [InlineData(nameof(NativeStorePresence.Unreadable), false, null)]
    [InlineData(nameof(NativeStorePresence.Present), true, "This version of OpenBlade cannot start on this computer")]
    [InlineData(nameof(NativeStorePresence.DeletePending), false, "Another program still holds the deleted folder")]
    public async Task ManagedServiceCheck_OpensOnlyAStoreThatSetupCreated(string? presence, bool read, string? refusal)
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(new RecordingServiceControl { Exists = false }, paths: tree.Paths);
        int looks = 0, reads = 0;
        if (presence is not null) { platform.ObserveNativeStore = _ => { looks++; return Enum.Parse<NativeStorePresence>(presence); }; }
        platform.ReadNativeStore = _ => { reads++; throw new IOException("unreadable"); };
        _ = await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);

        Exception? refused = await Record.ExceptionAsync(() => platform.RequireManagedServiceCanStartAsync(CancellationToken.None));

        if (refusal is null) { Assert.Null(refused); }
        else { Assert.StartsWith(refusal, Assert.IsAssignableFrom<InvalidOperationException>(refused).Message, StringComparison.Ordinal); }
        Assert.Equal(presence is null ? 0 : 1, looks);
        // The refusal reads the selection once more to choose its text.
        Assert.Equal(read ? 2 : 0, reads);
    }

    // A LocalDev Setup without the LocalDev keys cannot judge a history that its
    // Service can. Only a refused signature is left to that Service.
    [Theory]
    [InlineData(true, true, false)]
    [InlineData(true, false, true)]
    [InlineData(false, true, true)]
    public async Task ManagedServiceCheck_LeavesOnlyKeysItDoesNotHaveToTheService(bool serviceTrustsMore, bool signature, bool refuses)
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(new RecordingServiceControl { Exists = false }, paths: tree.Paths);
        platform.ObserveNativeStore = _ => NativeStorePresence.Present;
        // Only the check itself asks for a signature.
        platform.ReadNativeStore = _ =>
        {
            Exception refusal = signature ? new NativePackageTrustRefusedException("no keys") : new IOException("unreadable");
            signature = false;
            throw refusal;
        };
        platform.ManagedServiceTrustsMore = serviceTrustsMore;
        _ = await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);

        Assert.Equal(refuses, await Record.ExceptionAsync(() => platform.RequireManagedServiceCanStartAsync(CancellationToken.None)) is SetupNativeRecordsRefusedException);
    }

    // An open can fail with the plain Windows error, which stops the Service.
    // Only a failure that is about the records names another version; the
    // Service splits its two reasons in the same way. The text names the setup
    // log only when this run writes one.
    [Theory]
    [InlineData("denied", null)]
    [InlineData("denied", "setup.log")]
    // Nothing can be appended to a folder.
    [InlineData("denied", "")]
    [InlineData("wrong permissions", "setup.log")]
    [InlineData("denied behind another failure", null)]
    [InlineData("read error", null)]
    [InlineData("missing", null)]
    [InlineData("missing", "setup.log")]
    [InlineData("missing", "")]
    [InlineData("damaged", "setup.log")]
    public async Task ManagedServiceCheck_BlamesTheRecordsOnlyWhenTheFailureIsAboutThem(string failure, string? log)
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        var setupLog = new SetupLog(log is null ? null : Path.Combine(tree.Root, log));
        using var progress = new LoggingSetupProgressReporter(new RecordingSetupProgressReporter(), setupLog);
        setupLog.Write("Started");
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(new RecordingServiceControl { Exists = false }, paths: tree.Paths, progressReporter: progress);
        platform.ObserveNativeStore = _ => NativeStorePresence.Present;
        (Exception error, bool aboutRecords) = failure switch
        {
            "denied" => (new Win32Exception(5), false),
            "wrong permissions" => (new UnauthorizedAccessException("others may change it"), false),
            "denied behind another failure" => (new IOException("custody", new Win32Exception(5)), false),
            "read error" => (new IOException("read", unchecked((int)0x8007045D)), false),
            "missing" => (new Win32Exception(2), true),
            _ => ((Exception)new InvalidDataException("damaged"), true),
        };
        platform.ReadNativeStore = _ => throw error;
        _ = await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);

        string text = (await Assert.ThrowsAsync<SetupNativeRecordsRefusedException>(() => platform.RequireManagedServiceCanStartAsync(CancellationToken.None))).Message;

        Assert.Equal((aboutRecords
            ? "This version of OpenBlade cannot start on this computer, because it cannot read the records that another version left here. Nothing was changed. Install the newest OpenBlade version. If this is already the newest version, report a problem on GitHub"
            : "Setup could not check OpenBlade's records on this computer. Nothing was changed. Restart the computer, then run this installer again. If this happens again, report a problem on GitHub")
            + (log == "setup.log" ? " and attach the setup log." : "."), text);
    }

    // A failure that the Service does not take for a fence says nothing about
    // the records. It ends Setup as it is, before any change.
    [Fact]
    public async Task ManagedServiceCheck_DoesNotHideAnUnexpectedFailure()
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(new RecordingServiceControl { Exists = false }, paths: tree.Paths);
        platform.ObserveNativeStore = _ => NativeStorePresence.Present;
        platform.ReadNativeStore = _ => throw new NotSupportedException("unexpected");
        _ = await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);
        Assert.Equal("unexpected", (await Assert.ThrowsAsync<NotSupportedException>(() => platform.RequireManagedServiceCanStartAsync(CancellationToken.None))).Message);
    }

    // The Service would wait for the deleted store to go, so an update that
    // stops it now could not start it again.
    [Fact]
    public async Task CaptureInstallLifecycle_SaysWhenTheNativeStoreIsStillBeingDeleted()
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        Directory.CreateDirectory(tree.Paths.MachineDataRoot);
        string store = tree.Paths.NativeStoreDirectory;
        File.WriteAllText(store, "deleted while a program has it open");
        const FileShare shared = FileShare.ReadWrite | FileShare.Delete;
        using var holder = new FileStream(store, FileMode.Open, FileAccess.Read, shared);
        new FileStream(store, FileMode.Open, FileAccess.Read, shared, bufferSize: 1, FileOptions.DeleteOnClose).Dispose();
        RecordingServiceControl serviceControl = new() { State = SetupServiceState.Running };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(serviceControl, paths: tree.Paths);
        platform.ReadPredecessorService = _ => Task.FromResult(
            new SetupCandidateServiceObservation(1, true, 0x10, 2, "LocalSystem", $"\"{Path.Combine(tree.Install, "OpenBlade.Service.exe")}\""));

        SetupInstallLifecycleState prior = await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);

        Assert.Equal(SetupServicePredecessorKind.Managed, prior.Service.Kind);
        Assert.Equal($"Another program still holds the deleted folder {store} open. The installed version was not changed. "
            + "Restart the computer, then run Setup again.",
            (await Assert.ThrowsAsync<InvalidOperationException>(() => platform.RequireManagedServiceCanStartAsync(CancellationToken.None))).Message);
        holder.Dispose();
        _ = await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);
        await platform.RequireManagedServiceCanStartAsync(CancellationToken.None);
        Assert.Empty(serviceControl.Operations);
    }

    [Fact]
    public async Task TestPlatform_NeverReachesTheInstalledServiceUnscripted()
    {
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create();

        await RequireUnscriptedAsync("the service configuration", () => platform.ReadPredecessorService(CancellationToken.None));
        await RequireUnscriptedAsync("the Service's process", () => Task.FromResult(
            platform.RetainPredecessorProcess(new(1, true, 0x10, 2, "LocalSystem", "unused"), "unused", "unused")));
        await RequireUnscriptedAsync("service control", () => platform.InstallServiceAsync(CancellationToken.None));
        await RequireUnscriptedAsync("the Service's pipe", () => platform.VerifyServiceHealthAsync(CancellationToken.None));
        await RequireUnscriptedAsync("the native store", () => Task.FromResult(platform.OpenNativeProductStore()));
        await RequireUnscriptedAsync("the handoff store", () => Task.FromResult(platform.OpenManagedHandoffStore()));
        await RequireUnscriptedAsync("Installed apps", () => platform.RemoveUninstallRegistrationAsync(CancellationToken.None));
        await RequireUnscriptedAsync("the bundle registration", () => platform.RemoveBundleOwnershipAsync(CancellationToken.None));
        await RequireUnscriptedAsync("the lighting identity", () => platform.RemoveDynamicLightingIdentityAsync(CancellationToken.None));
        await RequireUnscriptedAsync("PawnIO", () => platform.EnsureCpuTemperaturePrerequisiteAsync("unused", CancellationToken.None));

        static async Task RequireUnscriptedAsync(string part, Func<Task> reach) => Assert.Equal(
            $"This test reached {part} without a script for it.", (await Assert.ThrowsAsync<InvalidOperationException>(reach)).Message);
    }

    // The capture runs before any change, and its failure is all the user sees.
    [Fact]
    public async Task CaptureInstallLifecycle_SaysWhenTheServiceConfigurationCannotBeRead()
    {
        using var tree = new SetupPayloadTransactionTests.TestTree();
        Directory.CreateDirectory(tree.Paths.NativeStoreDirectory);
        RecordingServiceControl serviceControl = new() { State = SetupServiceState.Running };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(serviceControl, paths: tree.Paths);
        var cause = new Win32Exception(5, "The OpenBlade service could not be opened.");
        platform.ReadPredecessorService = _ => Task.FromException<SetupCandidateServiceObservation>(cause);

        var reported = await Assert.ThrowsAsync<InvalidOperationException>(() => platform.CaptureInstallLifecycleStateAsync(CancellationToken.None));

        Assert.Same(cause, reported.InnerException);
        Assert.Equal("Setup could not read the settings of the installed OpenBlade service. The installed version was not changed. Restart Windows, then try again.; "
            + "The OpenBlade service could not be opened. (Win32 5, HRESULT 0x80004005)",
            SetupFailureDetails.Create(SetupProgressEvent.Create(SetupProgressCode.ReadInstallState), reported).Arguments[2]);
        Assert.Empty(serviceControl.Operations);

        // Closing Setup during the read is still a cancellation.
        platform.ReadPredecessorService = _ => Task.FromException<SetupCandidateServiceObservation>(new OperationCanceledException());
        await Assert.ThrowsAsync<OperationCanceledException>(() => platform.CaptureInstallLifecycleStateAsync(CancellationToken.None));
    }

    [Fact]
    public async Task CaptureInstallLifecycle_ReadsShortcutExistenceWithoutMutatingIt()
    {
        RecordingFileOperations files = new() { FileExistsResult = true };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(fileOperations: files);

        SetupInstallLifecycleState prior =
            await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);

        Assert.Equal(SetupStartupRegistration.Shortcut, prior.Startup.Tray);
        Assert.Equal(SetupStartupRegistration.Shortcut, prior.Startup.SessionAgent);
        Assert.Empty(files.DeletedFiles);
    }

    [Fact]
    public async Task RestoreServiceInstallState_PriorRunningAndStillRunning_DoesNotStartAgainAndChecksHealth()
    {
        RecordingServiceControl serviceControl = new() { State = SetupServiceState.Running };
        RecordingHealthProbe health = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            serviceControl,
            healthProbe: health);

        await platform.RestoreServiceInstallStateAsync(new(true, true), CancellationToken.None);

        Assert.DoesNotContain(serviceControl.Commands, command => command.Arguments[0] == "start");
        Assert.Equal(1, health.Verifications);
    }

    [Fact]
    public async Task HealthFailures_RetainDistinctInstallAndRollbackTimings()
    {
        string logPath = Path.GetTempFileName();
        using var listener = new SetupDiagnosticTraceListener(new SetupLog(logPath));
        Trace.Listeners.Add(listener);
        try
        {
            var serviceControl = new RecordingServiceControl { State = SetupServiceState.Running };
            int attempts = 0;
            Exception[] failures =
            [
                new TaskCanceledException("Private failure message"),
                new IOException("Private failure message"),
            ];
            var probe = new SetupServiceHealthProbe(
                _ => ValueTask.FromException<Stream>(failures[attempts++]),
                () => new(OpenBladeIpc.ProtocolVersion, Guid.NewGuid()));
            WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(serviceControl, healthProbe: probe);

            TimeoutException timeout = await Assert.ThrowsAsync<TimeoutException>(
                () => platform.VerifyServiceHealthAsync(CancellationToken.None));
            Assert.IsType<TaskCanceledException>(timeout.InnerException);
            await Assert.ThrowsAsync<IOException>(() => platform.RestoreServiceInstallStateAsync(
                new(true, true), CancellationToken.None));
            var customProbe = new RecordingHealthProbe();
            await WindowsSetupPlatformTestFactory.Create(serviceControl, healthProbe: customProbe)
                .VerifyServiceHealthAsync(CancellationToken.None);

            string[] entries = (await File.ReadAllLinesAsync(logPath))
                .Where(line => line.Contains("OpenBlade setup service health timing.", StringComparison.Ordinal))
                .ToArray();
            Assert.Collection(entries,
                install =>
                {
                    Assert.Contains("Purpose=install", install);
                    Assert.Contains("Outcome=TimeoutException Cause=TaskCanceledException", install);
                },
                rollback =>
                {
                    Assert.Contains("Purpose=rollback", rollback);
                    Assert.Contains("Outcome=IOException", rollback);
                },
                custom => Assert.Contains("StageTiming=unavailable", custom));
            Assert.All(entries.Take(2), entry =>
            {
                Assert.Contains("BudgetMs=30000", entry);
                Assert.Contains("Connect=[", entry);
                Assert.Contains("Succeeded=False", entry);
                Assert.Contains("HeaderWrite=not-entered", entry);
                Assert.DoesNotContain("Private failure message", entry);
            });
            Assert.Equal(1, customProbe.Verifications);
            Assert.Empty(serviceControl.Commands);
        }
        finally
        {
            Trace.Listeners.Remove(listener);
            File.Delete(logPath);
        }
    }

    [Fact]
    public async Task RestoreServiceInstallState_PriorStoppedAndRegistrationMissing_RecreatesWithoutStarting()
    {
        RecordingServiceControl serviceControl = new();
        RecordingHealthProbe health = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            serviceControl,
            healthProbe: health);

        await platform.RestoreServiceInstallStateAsync(new(true, false), CancellationToken.None);

        Assert.Contains(serviceControl.Commands, command => command.Arguments[0] == "create");
        Assert.DoesNotContain(serviceControl.Commands, command => command.Arguments[0] == "start");
        Assert.Equal(0, health.Verifications);
    }

    [Fact]
    public async Task StopTray_FreshInstallWithNoTrayProcesses_IsSafe()
    {
        RecordingProcessOperations processes = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(processOperations: processes);

        await platform.StopTrayAsync(CancellationToken.None);

        Assert.Equal(["query:OpenBlade.Tray"], processes.Operations);
    }

    [Fact]
    public async Task StopTray_InstalledTray_SignalsAndWaitsForExit()
    {
        string installedTray = Path.Combine(UserPaths().InstallDirectory, "OpenBlade.Tray.exe");
        RecordingProcess process = new(installedTray);
        RecordingProcessOperations processes = new(process);
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(processOperations: processes, paths: UserPaths());

        await platform.StopTrayAsync(CancellationToken.None);

        Assert.Collection(
            processes.Operations,
            operation => Assert.Equal("query:OpenBlade.Tray", operation),
            operation => Assert.StartsWith("signal:Local\\OpenBlade.Tray.Shutdown.", operation, StringComparison.Ordinal));
        Assert.True(process.WaitedForExit);
        Assert.True(process.Disposed);
    }

    [Fact]
    public async Task StopSessionAgent_InstalledAgent_SignalsDistinctPathBoundEndpointAndWaits()
    {
        string installedAgent = Path.Combine(UserPaths().InstallDirectory, "OpenBlade.SessionAgent.exe");
        RecordingProcess process = new(installedAgent);
        RecordingProcessOperations processes = new(process);
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(processOperations: processes, paths: UserPaths());

        await platform.StopSessionAgentAsync(CancellationToken.None);

        Assert.Collection(
            processes.Operations,
            operation => Assert.Equal("query:OpenBlade.SessionAgent", operation),
            operation => Assert.StartsWith(
                "signal:Local\\OpenBlade.SessionAgent.Shutdown.",
                operation,
                StringComparison.Ordinal));
        Assert.True(process.WaitedForExit);
        Assert.True(process.Disposed);
    }

    [Fact]
    public async Task StopSessionAgent_SameNamedForeignProcess_IsDisposedWithoutSignalOrWait()
    {
        RecordingProcess foreign = new(@"C:\worktree\OpenBlade.SessionAgent.exe");
        RecordingProcessOperations processes = new(foreign);
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(processOperations: processes);

        await platform.StopSessionAgentAsync(CancellationToken.None);

        Assert.Equal(["query:OpenBlade.SessionAgent"], processes.Operations);
        Assert.False(foreign.WaitedForExit);
        Assert.True(foreign.Disposed);
    }

    [Fact]
    public async Task StopSessionAgent_MissingGracefulEndpoint_FailsWithoutForceTermination()
    {
        string installedAgent = Path.Combine(UserPaths().InstallDirectory, "OpenBlade.SessionAgent.exe");
        RecordingProcess process = new(installedAgent);
        RecordingProcessOperations processes = new(process) { SignalResult = false };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(processOperations: processes, paths: UserPaths());

        InvalidOperationException failure = await Assert.ThrowsAsync<InvalidOperationException>(
            () => platform.StopSessionAgentAsync(CancellationToken.None));

        Assert.Contains("does not expose its shutdown event", failure.Message, StringComparison.Ordinal);
        Assert.False(process.WaitedForExit);
        Assert.True(process.Disposed);
    }

    [Fact]
    public async Task RemoveService_StopsWaitsDeletesThenWaitsForDeletion()
    {
        RecordingServiceControl serviceControl = new() { Exists = true };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(serviceControl);

        await platform.RemoveServiceAsync(CancellationToken.None);

        Assert.Equal(
            ["run:stop", "wait:Stopped:00:00:30", "run:delete", "wait-deleted:00:00:30"],
            serviceControl.Operations);
    }

    // Laid out like Windows, below a folder that does not exist.
    private static SetupPaths UserPaths() => SetupPaths.Create(
        @"C:\Offline\Program Files",
        @"C:\Offline\ProgramData",
        @"C:\Offline\User\AppData\Local",
        @"C:\Offline\User\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup",
        @"C:\Offline\ProgramData\Microsoft\Windows\Start Menu\Programs\Startup");

    private static SetupPaths SystemPaths() => SetupPaths.CreateLocalSystem(
        @"C:\Offline\Program Files",
        @"C:\Offline\ProgramData",
        @"C:\Offline\Windows\System32\config\systemprofile\AppData\Local",
        @"C:\Offline\ProgramData\Microsoft\Windows\Start Menu\Programs\Startup");

    [Fact]
    public async Task InstallTrayStartup_RegistersExactSignInTask()
    {
        RecordingSignInTaskScheduler scheduler = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: new RecordingFileOperations(),
            paths: UserPaths(),
            signInTaskScheduler: scheduler);

        await platform.InstallTrayStartupAsync(CancellationToken.None);

        SignInTaskDefinition definition = Assert.Single(scheduler.Registered);
        Assert.Equal(
            new SignInTaskDefinition(
                "OpenBlade Tray",
                @"C:\Offline\Program Files\OpenBlade\OpenBlade.Tray.exe",
                @"C:\Offline\Program Files\OpenBlade",
                StartupShortcutArguments.Tray,
                "Starts OpenBlade when you sign in."),
            definition);
    }

    [Fact]
    public async Task InstallTrayStartup_RemovesCommonLegacyPerUserAndCmdEntries()
    {
        RecordingFileOperations files = new();
        SetupPaths paths = UserPaths();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: files,
            paths: paths);

        await platform.InstallTrayStartupAsync(CancellationToken.None);

        Assert.Equal(
            [paths.StartupFile, paths.LegacyTrayStartupFile, paths.LegacyStartupFile],
            files.DeletedFiles);
    }

    [Fact]
    public async Task InstallTrayStartup_LocalSystemPathsDeleteEachFileOnce()
    {
        RecordingFileOperations files = new();
        SetupPaths paths = SystemPaths();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: files,
            paths: paths);

        await platform.InstallTrayStartupAsync(CancellationToken.None);

        Assert.Equal([paths.StartupFile, paths.LegacyStartupFile], files.DeletedFiles);
    }

    [Fact]
    public async Task InstallTrayStartup_RegisterFailureKeepsExistingFiles()
    {
        RecordingFileOperations files = new();
        RecordingSignInTaskScheduler scheduler = new()
        {
            RegisterFailure = new InvalidOperationException("register failed"),
        };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: files,
            signInTaskScheduler: scheduler);

        await Assert.ThrowsAsync<InvalidOperationException>(() =>
            platform.InstallTrayStartupAsync(CancellationToken.None));

        Assert.Empty(files.DeletedFiles);
    }

    [Fact]
    public async Task InstallSessionAgentStartup_RegistersExactSignInTaskWithoutArguments()
    {
        RecordingSignInTaskScheduler scheduler = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: new RecordingFileOperations(),
            paths: UserPaths(),
            signInTaskScheduler: scheduler);

        await platform.InstallSessionAgentStartupAsync(CancellationToken.None);

        SignInTaskDefinition definition = Assert.Single(scheduler.Registered);
        Assert.Equal(
            new SignInTaskDefinition(
                "OpenBlade Session Agent",
                @"C:\Offline\Program Files\OpenBlade\OpenBlade.SessionAgent.exe",
                @"C:\Offline\Program Files\OpenBlade",
                null,
                "Starts the OpenBlade Session Agent when you sign in."),
            definition);
    }

    [Fact]
    public async Task InstallSessionAgentStartup_RemovesCommonAndLegacyLinks()
    {
        RecordingFileOperations files = new();
        SetupPaths paths = UserPaths();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: files,
            paths: paths);

        await platform.InstallSessionAgentStartupAsync(CancellationToken.None);

        Assert.Equal(
            [paths.SessionAgentStartupFile, paths.LegacySessionAgentStartupFile],
            files.DeletedFiles);
    }

    [Fact]
    public async Task InstallSessionAgentStartup_RegisterFailureKeepsExistingFiles()
    {
        RecordingFileOperations files = new();
        RecordingSignInTaskScheduler scheduler = new()
        {
            RegisterFailure = new InvalidOperationException("register failed"),
        };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: files,
            signInTaskScheduler: scheduler);

        await Assert.ThrowsAsync<InvalidOperationException>(() =>
            platform.InstallSessionAgentStartupAsync(CancellationToken.None));

        Assert.Empty(files.DeletedFiles);
    }

    [Fact]
    public async Task RemoveTrayStartup_DeletesTaskAndAllStartupFiles()
    {
        RecordingFileOperations files = new();
        RecordingSignInTaskScheduler scheduler = new();
        SetupPaths paths = UserPaths();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: files,
            paths: paths,
            signInTaskScheduler: scheduler);

        await platform.RemoveTrayStartupAsync(CancellationToken.None);

        Assert.Equal(["OpenBlade Tray"], scheduler.Deleted);
        Assert.Equal(
            [paths.StartupFile, paths.LegacyTrayStartupFile, paths.LegacyStartupFile],
            files.DeletedFiles);
    }

    [Fact]
    public async Task RemoveSessionAgentStartup_DeletesOnlyAgentTaskAndFiles()
    {
        RecordingFileOperations files = new();
        RecordingSignInTaskScheduler scheduler = new();
        SetupPaths paths = UserPaths();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: files,
            paths: paths,
            signInTaskScheduler: scheduler);

        await platform.RemoveSessionAgentStartupAsync(CancellationToken.None);

        Assert.Equal(["OpenBlade Session Agent"], scheduler.Deleted);
        Assert.Equal(
            [paths.SessionAgentStartupFile, paths.LegacySessionAgentStartupFile],
            files.DeletedFiles);
    }

    [Fact]
    public async Task CaptureInstallLifecycle_NothingPresent_ReportsNone()
    {
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(paths: UserPaths());

        SetupInstallLifecycleState prior =
            await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);

        Assert.Equal(SetupStartupRegistration.None, prior.Startup.Tray);
        Assert.Equal(SetupStartupRegistration.None, prior.Startup.SessionAgent);
    }

    [Theory]
    [InlineData(SignInTaskState.Enabled)]
    [InlineData(SignInTaskState.Disabled)]
    public async Task CaptureInstallLifecycle_TaskPresent_BeatsShortcutPerComponent(
        SignInTaskState state)
    {
        RecordingFileOperations files = new() { FileExistsResult = true };
        RecordingSignInTaskScheduler scheduler = new();
        scheduler.States["OpenBlade Tray"] = state;
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: files,
            paths: UserPaths(),
            signInTaskScheduler: scheduler);

        SetupInstallLifecycleState prior =
            await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);

        Assert.Equal(SetupStartupRegistration.SignInTask, prior.Startup.Tray);
        Assert.Equal(SetupStartupRegistration.Shortcut, prior.Startup.SessionAgent);
        Assert.Empty(files.DeletedFiles);
        Assert.Empty(scheduler.Registered);
    }

    [Fact]
    public async Task CaptureInstallLifecycle_SessionAgentTaskOnly_DoesNotAffectTray()
    {
        RecordingSignInTaskScheduler scheduler = new();
        scheduler.States["OpenBlade Session Agent"] = SignInTaskState.Enabled;
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: new RecordingFileOperations(),
            paths: UserPaths(),
            signInTaskScheduler: scheduler);

        SetupInstallLifecycleState prior =
            await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);

        Assert.Equal(SetupStartupRegistration.None, prior.Startup.Tray);
        Assert.Equal(SetupStartupRegistration.SignInTask, prior.Startup.SessionAgent);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task CaptureInstallLifecycle_LegacyShortcutOnly_ReportsShortcut(bool localSystem)
    {
        SetupPaths paths = localSystem ? SystemPaths() : UserPaths();
        RecordingFileOperations trayFiles = new();
        trayFiles.ExistingFiles.Add(paths.LegacyTrayStartupFile);
        WindowsSetupPlatform trayPlatform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: trayFiles,
            paths: paths);
        RecordingFileOperations agentFiles = new();
        agentFiles.ExistingFiles.Add(paths.LegacySessionAgentStartupFile);
        WindowsSetupPlatform agentPlatform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: agentFiles,
            paths: paths);

        SetupInstallLifecycleState tray =
            await trayPlatform.CaptureInstallLifecycleStateAsync(CancellationToken.None);
        SetupInstallLifecycleState agent =
            await agentPlatform.CaptureInstallLifecycleStateAsync(CancellationToken.None);

        Assert.Equal(SetupStartupRegistration.Shortcut, tray.Startup.Tray);
        Assert.Equal(SetupStartupRegistration.None, tray.Startup.SessionAgent);
        Assert.Equal(SetupStartupRegistration.None, agent.Startup.Tray);
        Assert.Equal(SetupStartupRegistration.Shortcut, agent.Startup.SessionAgent);
    }

    [Fact]
    public async Task CaptureInstallLifecycle_LegacyCmdOnly_ReportsTrayShortcut()
    {
        SetupPaths paths = UserPaths();
        RecordingFileOperations files = new();
        files.ExistingFiles.Add(paths.LegacyStartupFile);
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: files,
            paths: paths);

        SetupInstallLifecycleState prior =
            await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);

        Assert.Equal(SetupStartupRegistration.Shortcut, prior.Startup.Tray);
        Assert.Equal(SetupStartupRegistration.None, prior.Startup.SessionAgent);
    }

    [Fact]
    public async Task RestoreTrayStartup_Shortcut_WritesOnlyCommonLinkAndNoTask()
    {
        RecordingShortcutWriter shortcutWriter = new();
        RecordingSignInTaskScheduler scheduler = new();
        SetupPaths paths = UserPaths();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            shortcutWriter: shortcutWriter,
            paths: paths,
            signInTaskScheduler: scheduler);

        await platform.RestoreTrayStartupAsync(
            SetupStartupRegistration.Shortcut,
            CancellationToken.None);

        ShortcutRequest request = Assert.Single(shortcutWriter.Requests);
        Assert.Equal(paths.StartupFile, request.ShortcutPath);
        Assert.Equal(@"C:\Offline\Program Files\OpenBlade\OpenBlade.Tray.exe", request.TargetPath);
        Assert.Equal(@"C:\Offline\Program Files\OpenBlade", request.WorkingDirectory);
        Assert.Equal(StartupShortcutArguments.Tray, request.Arguments);
        Assert.Empty(scheduler.Registered);
    }

    [Fact]
    public async Task RestoreSessionAgentStartup_Shortcut_WritesOnlyCommonLinkAndNoTask()
    {
        RecordingShortcutWriter shortcutWriter = new();
        RecordingSignInTaskScheduler scheduler = new();
        SetupPaths paths = UserPaths();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            shortcutWriter: shortcutWriter,
            paths: paths,
            signInTaskScheduler: scheduler);

        await platform.RestoreSessionAgentStartupAsync(
            SetupStartupRegistration.Shortcut,
            CancellationToken.None);

        ShortcutRequest request = Assert.Single(shortcutWriter.Requests);
        Assert.Equal(paths.SessionAgentStartupFile, request.ShortcutPath);
        Assert.Equal(
            @"C:\Offline\Program Files\OpenBlade\OpenBlade.SessionAgent.exe",
            request.TargetPath);
        Assert.Equal(@"C:\Offline\Program Files\OpenBlade", request.WorkingDirectory);
        Assert.Null(request.Arguments);
        Assert.Empty(scheduler.Registered);
    }

    [Fact]
    public async Task RestoreStartup_SignInTask_RegistersBothTasksWithoutShortcuts()
    {
        RecordingShortcutWriter shortcutWriter = new();
        RecordingSignInTaskScheduler scheduler = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            shortcutWriter: shortcutWriter,
            fileOperations: new RecordingFileOperations(),
            paths: UserPaths(),
            signInTaskScheduler: scheduler);

        await platform.RestoreTrayStartupAsync(
            SetupStartupRegistration.SignInTask,
            CancellationToken.None);
        await platform.RestoreSessionAgentStartupAsync(
            SetupStartupRegistration.SignInTask,
            CancellationToken.None);

        Assert.Equal(
            ["OpenBlade Tray", "OpenBlade Session Agent"],
            scheduler.Registered.Select(task => task.TaskName));
        Assert.Empty(shortcutWriter.Requests);
    }

    [Fact]
    public async Task RestoreStartup_None_DoesNothing()
    {
        RecordingShortcutWriter shortcutWriter = new();
        RecordingSignInTaskScheduler scheduler = new();
        RecordingFileOperations files = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            shortcutWriter: shortcutWriter,
            fileOperations: files,
            signInTaskScheduler: scheduler);

        await platform.RestoreTrayStartupAsync(SetupStartupRegistration.None, CancellationToken.None);
        await platform.RestoreSessionAgentStartupAsync(
            SetupStartupRegistration.None,
            CancellationToken.None);

        Assert.Empty(shortcutWriter.Requests);
        Assert.Empty(scheduler.Registered);
        Assert.Empty(scheduler.Deleted);
        Assert.Empty(files.DeletedFiles);
    }

    [Fact]
    public async Task InstallStartMenuShortcut_CreatesSearchableLinkToTray()
    {
        RecordingShortcutWriter shortcutWriter = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            new RecordingServiceControl(),
            shortcutWriter,
            paths: UserPaths());

        await platform.InstallStartMenuShortcutAsync(CancellationToken.None);

        string installDirectory = UserPaths().InstallDirectory;
        ShortcutRequest request = Assert.Single(shortcutWriter.Requests);
        Assert.Equal(
            UserPaths().StartMenuFile,
            request.ShortcutPath);
        Assert.Equal(Path.Combine(installDirectory, "OpenBlade.Tray.exe"), request.TargetPath);
        Assert.Equal(installDirectory, request.WorkingDirectory);
    }

    [Fact]
    public async Task RemoveStartMenuShortcut_RemovesSearchableEntry()
    {
        RecordingFileOperations files = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(fileOperations: files, paths: UserPaths());

        await platform.RemoveStartMenuShortcutAsync(CancellationToken.None);

        string removed = Assert.Single(files.DeletedFiles);
        Assert.Equal(
            UserPaths().StartMenuFile,
            removed);
    }

    [Fact]
    public async Task InstallUninstallShortcut_TargetsInstalledSetupAndPreservesProfilesByDefault()
    {
        RecordingShortcutWriter shortcutWriter = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            new RecordingServiceControl(),
            shortcutWriter);

        await platform.InstallUninstallShortcutAsync(CancellationToken.None);

        ShortcutRequest request = Assert.Single(shortcutWriter.Requests);
        Assert.EndsWith("Uninstall OpenBlade.lnk", request.ShortcutPath, StringComparison.OrdinalIgnoreCase);
        Assert.EndsWith("OpenBlade.Setup.exe", request.TargetPath, StringComparison.OrdinalIgnoreCase);
        Assert.Equal("uninstall --interactive", request.Arguments);
        Assert.Contains("keep saved profiles", request.Description, StringComparison.OrdinalIgnoreCase);
        Assert.Equal(7, request.WindowStyle);
    }

    [Fact]
    public async Task InstallUninstallRegistration_CreatesInstalledAppsEntryForInstalledSetup()
    {
        RecordingUninstallRegistration registration = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            uninstallRegistration: registration);

        await platform.InstallUninstallRegistrationAsync(CancellationToken.None);

        UninstallRegistrationRequest request = Assert.Single(registration.Installs);
        Assert.EndsWith(@"\OpenBlade", request.InstallLocation, StringComparison.OrdinalIgnoreCase);
        Assert.EndsWith(@"\OpenBlade.Tray.exe", request.DisplayIcon, StringComparison.OrdinalIgnoreCase);
        Assert.Contains("\\OpenBlade.Setup.exe\" uninstall --interactive", request.UninstallCommand, StringComparison.OrdinalIgnoreCase);
        Assert.False(string.IsNullOrWhiteSpace(request.DisplayVersion));
    }

    [Fact]
    public async Task InstallUninstaller_CopiesRunningSetupIntoActivatedInstallDirectory()
    {
        RecordingInstalledUninstallerWriter writer = new();
        const string source = @"C:\Downloads\OpenBlade.Setup.exe";
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            installedUninstallerWriter: writer,
            setupExecutablePath: source,
            paths: UserPaths());

        await platform.InstallUninstallerAsync(CancellationToken.None);

        InstalledUninstallerWriteRequest request = Assert.Single(writer.Requests);
        Assert.Equal(source, request.SourceExecutable);
        Assert.Equal(
            Path.Combine(UserPaths().InstallDirectory, "OpenBlade.Setup.exe"),
            request.DestinationExecutable);
    }

    [Fact]
    public async Task RemoveUninstallArtifacts_RemovesShortcutAndInstalledAppsEntry()
    {
        RecordingFileOperations files = new();
        RecordingUninstallRegistration registration = new() { EntryExists = true };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: files,
            uninstallRegistration: registration);

        await platform.RemoveUninstallShortcutAsync(CancellationToken.None);
        await platform.RemoveUninstallRegistrationAsync(CancellationToken.None);

        Assert.EndsWith(
            "Uninstall OpenBlade.lnk",
            Assert.Single(files.DeletedFiles),
            StringComparison.OrdinalIgnoreCase);
        Assert.Equal(1, registration.Removals);
    }

    [Fact]
    public async Task CaptureInstallLifecycle_RecordsUninstallArtifactExistence()
    {
        RecordingFileOperations files = new() { FileExistsResult = true };
        RecordingUninstallRegistration registration = new() { EntryExists = true };
        RecordingBundleOwnershipRegistration bundleOwnership = new()
        {
            EntryExists = true,
            OwnedByCurrentBuild = false,
        };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            fileOperations: files,
            uninstallRegistration: registration,
            bundleOwnershipRegistration: bundleOwnership);

        SetupInstallLifecycleState state =
            await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);

        Assert.True(state.Startup.UninstallShortcutExisted);
        Assert.True(state.Startup.UninstallRegistrationExisted);
        Assert.True(state.BundleOwnershipExisted);
        Assert.False(state.BundleOwnershipMatchesCurrentBuild);
        Assert.Equal(bundleOwnership.Ownership, state.BundleOwnership);
    }

    [Fact]
    public async Task BundleOwnershipOperations_ForwardToRegistration()
    {
        RecordingBundleOwnershipRegistration bundleOwnership = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            bundleOwnershipRegistration: bundleOwnership);

        await platform.InstallBundleOwnershipAsync(CancellationToken.None);
        await platform.RestoreBundleOwnershipAsync(
            bundleOwnership.Ownership,
            CancellationToken.None);
        await platform.RemoveBundleOwnershipAsync(CancellationToken.None);

        Assert.Equal(1, bundleOwnership.Installs);
        Assert.Equal([bundleOwnership.Ownership], bundleOwnership.Restores);
        Assert.Equal(1, bundleOwnership.Removals);
    }

    [Fact]
    public async Task DynamicLightingIdentityOperations_UseInstallDirectoryAndInstallingUser()
    {
        const string enrolledUserSid = "S-1-5-21-1-2-3-1001";
        RecordingDynamicLightingIdentityRegistration identity = new()
        {
            Registered = true,
        };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            dynamicLightingIdentityRegistration: identity,
            currentUserSid: enrolledUserSid,
            paths: UserPaths());

        SetupInstallLifecycleState state =
            await platform.CaptureInstallLifecycleStateAsync(CancellationToken.None);
        await platform.RemoveDynamicLightingIdentityAsync(CancellationToken.None);
        await platform.RestoreDynamicLightingIdentityAsync(CancellationToken.None);

        Assert.True(state.DynamicLightingIdentityRegistered);
        DynamicLightingIdentityRequest query = Assert.Single(identity.Queries);
        DynamicLightingIdentityRequest removal = Assert.Single(identity.Removals);
        DynamicLightingIdentityRequest install = Assert.Single(identity.Installs);
        Assert.Equal(query, removal);
        Assert.Equal(query, install);
        Assert.True(Path.IsPathFullyQualified(query.InstallDirectory));
        Assert.Equal(UserPaths().InstallDirectory, query.InstallDirectory);
        Assert.Equal(enrolledUserSid, platform.CurrentUserSid);
        Assert.Equal(enrolledUserSid, query.UserSid);
    }

    [Theory]
    [InlineData("")]
    [InlineData("not-a-sid")]
    [InlineData("S-1-1-0")]
    [InlineData("s-1-5-21-1-2-3-1001")]
    public void EnrolledUserOverride_RejectsNoncanonicalAccountSid(string sid) =>
        Assert.Throws<InvalidDataException>(
            () => WindowsSetupPlatformTestFactory.Create(currentUserSid: sid));

    [Theory]
    [InlineData("")]
    [InlineData("not-a-sid")]
    [InlineData("S-1-1-0")]
    public async Task WriteAuthorizedUserSid_InvalidOrNonAccountSid_FailsClosed(string sid)
    {
        RecordingAuthorizedSidWriter sidWriter = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            new RecordingServiceControl(),
            new RecordingShortcutWriter(),
            sidWriter);

        ArgumentException exception = await Assert.ThrowsAsync<ArgumentException>(
            () => platform.WriteAuthorizedUserSidAsync(sid, CancellationToken.None));

        Assert.Contains("valid Windows account SID", exception.Message, StringComparison.Ordinal);
        Assert.Empty(sidWriter.Requests);
    }

    [Fact]
    public async Task WriteAuthorizedUserSid_ValidSid_UsesCanonicalValueAndMachineDataPath()
    {
        RecordingAuthorizedSidWriter sidWriter = new();
        RecordingMachineDataDirectorySecurity machineDataSecurity = new();
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            new RecordingServiceControl(),
            new RecordingShortcutWriter(),
            sidWriter,
            machineDataDirectorySecurity: machineDataSecurity);

        await platform.WriteAuthorizedUserSidAsync(
            " S-1-5-21-1-2-3-1001 ",
            CancellationToken.None);

        AuthorizedSidWriteRequest request = Assert.Single(sidWriter.Requests);
        Assert.Equal("S-1-5-21-1-2-3-1001", request.Sid);
        Assert.EndsWith(
            Path.Combine("OpenBlade", "authorized-user.sid"),
            request.Path,
            StringComparison.OrdinalIgnoreCase);
        Assert.Equal(
            Path.GetDirectoryName(request.Path),
            Assert.Single(machineDataSecurity.ProtectedDirectories));
    }

    [Fact]
    public async Task WriteAuthorizedUserSid_MachineDataSecurityFailure_DoesNotWriteSid()
    {
        RecordingAuthorizedSidWriter sidWriter = new();
        RecordingMachineDataDirectorySecurity machineDataSecurity = new()
        {
            Failure = new UnauthorizedAccessException("ACL write denied."),
        };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(
            new RecordingServiceControl(),
            new RecordingShortcutWriter(),
            sidWriter,
            machineDataDirectorySecurity: machineDataSecurity);

        UnauthorizedAccessException failure = await Assert.ThrowsAsync<UnauthorizedAccessException>(
            () => platform.WriteAuthorizedUserSidAsync(
                "S-1-5-21-1-2-3-1001",
                CancellationToken.None));

        Assert.Equal("ACL write denied.", failure.Message);
        Assert.Single(machineDataSecurity.ProtectedDirectories);
        Assert.Empty(sidWriter.Requests);
    }

    [Fact]
    public async Task InstallAndRemoveService_NeverTargetsFormerServiceIdentity()
    {
        RecordingServiceControl serviceControl = new() { Exists = true };
        WindowsSetupPlatform platform = WindowsSetupPlatformTestFactory.Create(serviceControl);

        await platform.PrepareServiceForInstallAsync(CancellationToken.None);
        await platform.InstallServiceAsync(CancellationToken.None);
        await platform.RemoveServiceAsync(CancellationToken.None);

        Assert.DoesNotContain(
            serviceControl.Commands.SelectMany(command => command.Arguments),
            argument => argument.Contains("Open" + "Synapse", StringComparison.OrdinalIgnoreCase));
    }

    private sealed record RecordedCommand(string[] Arguments, int[] ToleratedExitCodes);

    private sealed class RecordingServiceControl : ISetupServiceControl
    {
        public bool Exists { get; init; }
        public SetupServiceState? State { get; init; }
        public List<RecordedCommand> Commands { get; } = [];
        public List<string> Operations { get; } = [];

        public Task<bool> ExistsAsync(string serviceName, CancellationToken cancellationToken) =>
            Task.FromResult(Exists || State is not null);

        public Task<SetupServiceState?> GetStateAsync(string serviceName, CancellationToken cancellationToken) =>
            Task.FromResult(State ?? (Exists ? SetupServiceState.Running : null));

        public async Task<SetupServiceStatus?> GetStatusAsync(string serviceName, CancellationToken cancellationToken)
        {
            SetupServiceState? state = await GetStateAsync(serviceName, cancellationToken);
            return state is null ? null : new(state.Value, state == SetupServiceState.Running ? 123 : null);
        }

        public Task RunAsync(
            IReadOnlyList<string> arguments,
            IReadOnlyCollection<int> toleratedExitCodes,
            CancellationToken cancellationToken)
        {
            Commands.Add(new(arguments.ToArray(), toleratedExitCodes.ToArray()));
            Operations.Add($"run:{arguments[0]}");
            return Task.CompletedTask;
        }

        public Task WaitForStateAsync(
            string serviceName,
            SetupServiceState state,
            TimeSpan timeout,
            CancellationToken cancellationToken)
        {
            Operations.Add($"wait:{state}:{timeout}");
            return Task.CompletedTask;
        }

        public Task WaitForDeletionAsync(
            string serviceName,
            TimeSpan timeout,
            CancellationToken cancellationToken)
        {
            Operations.Add($"wait-deleted:{timeout}");
            return Task.CompletedTask;
        }
    }

    private sealed class RecordingSignInTaskScheduler : ISignInTaskScheduler
    {
        public Dictionary<string, SignInTaskState> States { get; } = [];
        public List<SignInTaskDefinition> Registered { get; } = [];
        public List<string> Deleted { get; } = [];
        public Exception? RegisterFailure { get; init; }

        public SignInTaskState GetState(string taskName) =>
            States.TryGetValue(taskName, out SignInTaskState state)
                ? state
                : SignInTaskState.Missing;

        public void Register(SignInTaskDefinition definition)
        {
            if (RegisterFailure is not null)
            {
                throw RegisterFailure;
            }

            Registered.Add(definition);
            States[definition.TaskName] = SignInTaskState.Enabled;
        }

        public void Delete(string taskName)
        {
            Deleted.Add(taskName);
            States.Remove(taskName);
        }
    }

    private sealed class RecordingShortcutWriter : IStartupShortcutWriter
    {
        public List<ShortcutRequest> Requests { get; } = [];

        public Exception? Failure { get; init; }

        public Task CreateAsync(ShortcutRequest request, CancellationToken cancellationToken)
        {
            Requests.Add(request);
            return Failure is null
                ? Task.CompletedTask
                : Task.FromException(Failure);
        }
    }

    private sealed class RecordingAuthorizedSidWriter : IAuthorizedUserSidWriter
    {
        public List<AuthorizedSidWriteRequest> Requests { get; } = [];

        public Task WriteAsync(AuthorizedSidWriteRequest request, CancellationToken cancellationToken)
        {
            Requests.Add(request);
            return Task.CompletedTask;
        }
    }

    private sealed class RecordingMachineDataDirectorySecurity
        : IMachineDataDirectorySecurity
    {
        public List<string> ProtectedDirectories { get; } = [];
        public List<bool> IncludeDescendants { get; } = [];
        public Exception? Failure { get; init; }
        public Action? OnProtect { get; init; }

        public Task ProtectAsync(string directory, CancellationToken cancellationToken, bool includeDescendants = true)
        {
            OnProtect?.Invoke();
            ProtectedDirectories.Add(directory);
            IncludeDescendants.Add(includeDescendants);
            return Failure is null
                ? Task.CompletedTask
                : Task.FromException(Failure);
        }
    }

    private sealed class RecordingFileOperations : ISetupFileOperations
    {
        public List<string> DeletedFiles { get; } = [];
        public bool FileExistsResult { get; init; }
        public HashSet<string> ExistingFiles { get; } = new(StringComparer.OrdinalIgnoreCase);

        public bool FileExists(string path) => FileExistsResult || ExistingFiles.Contains(path);

        public void DeleteFile(string path) => DeletedFiles.Add(path);
    }

    private sealed class RecordingUninstallRegistration : IUninstallRegistration
    {
        public bool EntryExists { get; init; }
        public List<UninstallRegistrationRequest> Installs { get; } = [];
        public int Removals { get; private set; }

        public bool Exists() => EntryExists;
        public void Install(UninstallRegistrationRequest request) => Installs.Add(request);
        public void Remove() => Removals++;
    }

    private sealed class RecordingBundleOwnershipRegistration : IBundleOwnershipRegistration
    {
        public bool EntryExists { get; init; }
        public bool OwnedByCurrentBuild { get; init; } = true;
        public BundleOwnershipIdentity Ownership { get; init; } = new(
            "WiX Burn",
            "0.1.0",
            "0.1.0+captured");
        public int Installs { get; private set; }
        public List<BundleOwnershipIdentity> Restores { get; } = [];
        public int Removals { get; private set; }

        public BundleOwnershipIdentity? Capture() =>
            EntryExists ? Ownership : null;
        public bool IsOwnedByCurrentBuild(BundleOwnershipIdentity ownership) =>
            OwnedByCurrentBuild;
        public void Install() => Installs++;
        public void Restore(BundleOwnershipIdentity ownership) =>
            Restores.Add(ownership);
        public void Remove() => Removals++;
    }

    private sealed class RecordingInstalledUninstallerWriter : IInstalledUninstallerWriter
    {
        public List<InstalledUninstallerWriteRequest> Requests { get; } = [];

        public Task WriteVerifiedAsync(
            InstalledUninstallerWriteRequest request,
            CancellationToken cancellationToken)
        {
            Requests.Add(request);
            return Task.CompletedTask;
        }
    }

    private sealed record DynamicLightingIdentityRequest(
        string InstallDirectory,
        string UserSid);

    private sealed class RecordingDynamicLightingIdentityRegistration
        : IDynamicLightingIdentityRegistration
    {
        public bool Registered { get; init; }
        public List<DynamicLightingIdentityRequest> Queries { get; } = [];
        public List<DynamicLightingIdentityRequest> Installs { get; } = [];
        public List<DynamicLightingIdentityRequest> Removals { get; } = [];

        public Task<bool> IsRegisteredAsync(
            string installDirectory,
            string userSid,
            CancellationToken cancellationToken)
        {
            Queries.Add(new(installDirectory, userSid));
            return Task.FromResult(Registered);
        }

        public Task InstallIfPresentAsync(
            string installDirectory,
            string userSid,
            CancellationToken cancellationToken)
        {
            Installs.Add(new(installDirectory, userSid));
            return Task.CompletedTask;
        }

        public Task RemoveIfPresentAsync(
            string installDirectory,
            string userSid,
            CancellationToken cancellationToken)
        {
            Removals.Add(new(installDirectory, userSid));
            return Task.CompletedTask;
        }
    }

    private sealed class RecordingHealthProbe : ISetupServiceHealthProbe
    {
        public int Verifications { get; private set; }
        public Exception? Failure { get; init; }

        public Task VerifyAsync(CancellationToken cancellationToken)
        {
            Verifications++;
            cancellationToken.ThrowIfCancellationRequested();
            return Failure is null ? Task.CompletedTask : Task.FromException(Failure);
        }
    }

    private sealed class RecordingProcessOperations(params ISetupProcess[] processes) : ISetupProcessOperations
    {
        public ISetupProcess GetProcessById(int processId) => Assert.Single(processes, process => process.Id == processId);
        public List<string> Operations { get; } = [];
        public bool SignalResult { get; init; } = true;

        public IReadOnlyList<ISetupProcess> GetProcessesByName(string processName)
        {
            Operations.Add($"query:{processName}");
            return processes;
        }

        public bool TrySignalEvent(string eventName)
        {
            Operations.Add($"signal:{eventName}");
            return SignalResult;
        }
    }

    private sealed class RecordingProcess(string executablePath) : ISetupProcess
    {
        public int Id => 123;
        public bool TryRetainLifetime() => true;
        public string? ExecutablePath => executablePath;
        public DateTime? StartTimeUtc => throw new NotSupportedException();
        public bool Disposed { get; private set; }
        public bool WaitedForExit { get; private set; }

        public Task WaitForExitAsync(CancellationToken cancellationToken)
        {
            WaitedForExit = true;
            return Task.CompletedTask;
        }

        public void Dispose() => Disposed = true;
    }
}

[CollectionDefinition(nameof(SetupDiagnosticTraceCollection), DisableParallelization = true)]
public sealed class SetupDiagnosticTraceCollection;
