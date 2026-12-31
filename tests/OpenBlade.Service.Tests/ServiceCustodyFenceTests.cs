using System.ComponentModel;
#if OPENBLADE_NATIVE_PACKAGE_TESTS
using System.Security.AccessControl;
using System.Security.Principal;
#endif
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;
using Microsoft.Extensions.Logging;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;
using OpenBlade.Testing;

namespace OpenBlade.Service.Tests;

// A fenced custody admission must not take over the laptop: report one reason,
// construct nothing after the custody startup, explain until something stops the
// Service, and stop through the host lifetime, which is what reports
// SERVICE_STOPPED to SCM. Contention is never a fence: it is retried, then fails
// startup so SCM restarts the Service. BlockedServiceTests has the explanation.
public sealed class ServiceCustodyFenceTests : IDisposable
{
    private readonly NativeFixtureRoots fixtures = new();
    public void Dispose() => fixtures.Dispose();

    public static TheoryData<string> Fences => ["refused", "structural", "invalid-data", "access"];

    [Theory]
    [MemberData(nameof(Fences))]
    public void CustodyFenceIsReportedOnceAndStopsThroughTheHostLifetime(string kind)
    {
        Exception fence = kind switch
        {
            "refused" => new NativePackageTrustRefusedException(RefusingNativePackageAuthenticator.Message),
            "structural" => new NativeRecoveryException(NativeRecoveryReason.ActiveOrUnknownCustody, "Native startup custody is unresolved."),
            "invalid-data" => new InvalidDataException("Native epoch differs from the issued record."),
            _ => new UnauthorizedAccessException("The native epoch path is outside its exact scratch tree."),
        };
        var events = new List<string>();
        using IHost host = Build(events, fence);
        var reports = new List<ServiceCustodyFencedException>();

        bool started = ServiceHostRun.Run(host, value => { reports.Add(value); events.Add("report"); }, Explain(events));

        Assert.False(started);
        Assert.Same(fence, Assert.Single(reports).InnerException);
        Assert.Equal(["start", "report", "explain", "stop"], events);
        Assert.StartsWith("OpenBlade Service did not take control of the laptop", reports[0].Message, StringComparison.Ordinal);
        Assert.Equal(kind == "refused", reports[0].Message.Contains("LocalDev", StringComparison.Ordinal));
        // The one critical entry carries the refusal's own detail.
        Assert.EndsWith(" Detail: " + fence.Message, reports[0].Message, StringComparison.Ordinal);
    }

    // Records that could not be read say nothing about another version, and a
    // restart can help. These are the failures as Windows and custody throw them.
    [Theory]
    [InlineData("refused", ControlsOffReason.TakeoverRefused)]
    [InlineData("structural", ControlsOffReason.TakeoverRefused)]
    [InlineData("record", ControlsOffReason.TakeoverRefused)]
    [InlineData("missing", ControlsOffReason.TakeoverRefused)]
    [InlineData("no file", ControlsOffReason.TakeoverRefused)]
    [InlineData("no folder", ControlsOffReason.TakeoverRefused)]
    [InlineData("denied beside a missing one", ControlsOffReason.TakeoverRecordsUnavailable)]
    [InlineData("read error", ControlsOffReason.TakeoverRecordsUnavailable)]
    [InlineData("permissions", ControlsOffReason.TakeoverRecordsUnavailable)]
    [InlineData("denied", ControlsOffReason.TakeoverRecordsUnavailable)]
    [InlineData("denied record", ControlsOffReason.TakeoverRecordsUnavailable)]
    [InlineData("disk", ControlsOffReason.TakeoverRecordsUnavailable)]
    public void OnlyARefusalThatIsAboutTheRecordsBlamesThem(string kind, ControlsOffReason reason)
    {
        Exception cause = kind switch
        {
            "refused" => new NativePackageTrustRefusedException(RefusingNativePackageAuthenticator.Message),
            "structural" => new NativeRecoveryException(NativeRecoveryReason.ActiveOrUnknownCustody, "Native startup custody is unresolved."),
            "record" => new InvalidDataException("Native epoch differs from the issued record."),
            "missing" => new IOException("Required immutable transfer evidence is missing."),
            "no file" => new IOException("Native epoch evidence could not be read.", new FileNotFoundException()),
            "no folder" => new DirectoryNotFoundException(),
            "denied beside a missing one" => new FileNotFoundException("The record is missing.", new UnauthorizedAccessException()),
            "read error" => new IOException("The native epoch path could not be retained: C:\\custody", new Win32Exception(1117)),
            "permissions" => new UnauthorizedAccessException("Native epoch owner or DACL is untrusted."),
            "denied" => new IOException("The native epoch path could not be retained: C:\\custody", new Win32Exception(5)),
            "denied record" => new NativeRecoveryException(NativeRecoveryReason.ActiveOrUnknownCustody, "Native startup custody is unresolved.", new UnauthorizedAccessException()),
            _ => new IOException("The device is not ready.", unchecked((int)0x80070015)),
        };

        var fence = new ServiceCustodyFencedException(cause);

        Assert.Equal(reason, fence.Reason);
        ServiceStatusSnapshot status = BlockedService.CreateStatus(fence.Reason);
        Assert.Equal((reason, BlockedService.Message(reason)), (status.ControlsOffReason, status.Message));
        bool blames = reason == ControlsOffReason.TakeoverRefused;
        Assert.Equal(blames, BlockedService.Message(fence.Reason).Contains("another version of OpenBlade", StringComparison.Ordinal));
        Assert.Equal(!blames, BlockedService.Message(fence.Reason).Contains("Restart the computer.", StringComparison.Ordinal));
        Assert.Equal(!blames, fence.Message.Contains("it could not check its records on this computer.", StringComparison.Ordinal));
    }

    // Other startup failures keep their crash behavior and are never reported
    // or stopped as a deliberate fence.
    [Fact]
    public void OtherAdmissionFailuresAreNotFences()
    {
        var failure = new InvalidOperationException("unexpected");
        var events = new List<string>();
        using IHost host = Build(events, failure);

        Assert.Same(failure, Assert.Throws<InvalidOperationException>(() => ServiceHostRun.Run(host, _ => events.Add("report"), Explain(events))));
        Assert.Equal(["start"], events);
    }

    // When it cannot even explain, it still stops through the lifetime.
    [Fact]
    public void AFailedExplanationStillStopsThroughTheHostLifetime()
    {
        var events = new List<string>();
        using IHost host = Build(events, new InvalidDataException("unreadable"));
        var failure = new InvalidOperationException("no pipe");

        Assert.Same(failure, Assert.Throws<InvalidOperationException>(() => ServiceHostRun.Run(host, _ => events.Add("report"), (_, _) => throw failure)));
        Assert.Equal(["start", "report", "stop"], events);
    }

    // This is every computer without native records: the rest of the Service is
    // constructed and started, and nothing is reported or explained.
    [Fact]
    public void AnAdmittedStartRunsTheWholeServiceAndExplainsNothing()
    {
        var events = new List<string>();
        using IHost host = Build(events, () => new ManagedMailboxStartup.Admission(null, null, null, NativeHandbackBinding.None));
        host.Services.GetRequiredService<IHostApplicationLifetime>().ApplicationStarted.Register(() =>
        {
            events.Add("started");
            host.Services.GetRequiredService<IHostApplicationLifetime>().StopApplication();
        });

        Assert.True(ServiceHostRun.Run(host, _ => events.Add("report"), Explain(events)));

        Assert.Equal(["start", "later-constructed", "started"], events.Take(3));
        Assert.DoesNotContain("report", events);
        Assert.DoesNotContain("explain", events);
    }

    // A custody lock that another process keeps holding is retried, then fails
    // startup without a fence report or a deliberate stop.
    [Fact]
    public void ContentionThatOutlastsTheRetryFailsStartupWithoutAFence()
    {
        var events = new List<string>();
        var waits = new List<TimeSpan>();
        var logs = new RecordingLoggerProvider();
        int attempts = 0;
        using IHost host = Build(events, () =>
        {
            attempts++;
            throw new IOException("The native epoch path could not be retained: C:\\custody\\exclusion.lock", new Win32Exception(32));
        }, waits.Add, logs);

        var error = Assert.Throws<NativeCustodyContentionException>(() => ServiceHostRun.Run(host, _ => events.Add("report"), Explain(events)));

        Assert.IsType<IOException>(error.InnerException);
        Assert.Equal(NativeCustodyAdmission.ContentionWaits, waits);
        Assert.Equal(waits.Count + 1, attempts);
        Assert.Equal(["start"], events);
        // The custody startup leaves one durable critical reason naming the
        // held path and its Win32 error.
        var critical = Assert.Single(logs.Entries, entry => entry.Level == LogLevel.Critical);
        Assert.Equal(error.Message, critical.Message);
        Assert.Contains("exclusion.lock (Win32 error 32)", critical.Message, StringComparison.Ordinal);
    }

#if OPENBLADE_NATIVE_PACKAGE_TESTS
    // The same with the store and custody that the Service reads. Windows reports
    // a missing record by its code, which says nothing about access to it.
    [Theory]
    [InlineData("root.bin", 2)]
    [InlineData("owner", 2)]
    [InlineData("permissions", null)]
    public void AMissingRecordInTheStoreIsAboutTheRecords(string damage, int? code)
    {
        using var epochs = WindowsNativeEpochFiles.CreatePrivateFixture();
        string root = Path.Combine(epochs.Root, "root.bin");
        epochs.Publish(root, NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent"));
        epochs.EnsureOwnerStore();
        switch (damage)
        {
            case "root.bin": File.Delete(root); break;
            case "owner": Directory.Delete(Path.Combine(epochs.Root, "owner"), recursive: true); break;
            default:
                var file = new FileInfo(root);
                FileSecurity security = file.GetAccessControl();
                security.AddAccessRule(new(new SecurityIdentifier(WellKnownSidType.WorldSid, null), FileSystemRights.Modify, AccessControlType.Allow));
                file.SetAccessControl(security);
                break;
        }
        var events = new List<string>();
        using IHost host = Build(events, () =>
        {
            ManagedMailboxNativeCustody.AcquireForTests(RefusingNativePackageAuthenticator.Instance, epochs.RetainFixtureView()).Dispose();
            throw new InvalidOperationException("admitted");
        });
        var reports = new List<ServiceCustodyFencedException>();

        ServiceHostRun.Run(host, reports.Add, Explain(events));

        ServiceCustodyFencedException fence = Assert.Single(reports);
        Exception? cause = fence;
        while (cause is not (null or Win32Exception)) { cause = cause.InnerException; }
        Assert.Equal(code, (cause as Win32Exception)?.NativeErrorCode);
        Assert.Equal(code is null ? ControlsOffReason.TakeoverRecordsUnavailable : ControlsOffReason.TakeoverRefused, fence.Reason);
    }

    // Optional mailbox storage that another process holds, here by its anchor's
    // writer lock, is the same contention: retried, then startup fails with
    // one critical reason. It is never adopted as absent storage.
    [Fact]
    public void HeldOptionalMailboxStorageIsRetriedThenFailsStartupWithItsReason()
    {
        using var epochs = WindowsNativeEpochFiles.CreatePrivateFixture();
        epochs.Publish(Path.Combine(epochs.Root, "root.bin"), NativeCanonical.Lines("OpenBlade.NativeRoot.v1", "legacy-store-absent"));
        epochs.EnsureOwnerStore();
        using var anchor = WindowsNativeEpochFiles.CreatePrivateFixture();
        var storage = new ManagedMailboxStorage(() => false, () => throw new InvalidOperationException("No legacy root"),
            anchor.CreateOrOpenManagedHandoffChild);
        var events = new List<string>();
        var waits = new List<TimeSpan>();
        var logs = new RecordingLoggerProvider();
        NativeCustodyContentionException error;
        using (anchor.AcquireWriter())
        {
            using IHost host = Build(events, () => ManagedMailboxStartup.Open(
                () => ManagedMailboxNativeCustody.AcquireForTests(RefusingNativePackageAuthenticator.Instance, epochs.RetainFixtureView()),
                native => WindowsManagedMailboxRun.AcquireLegacyExclusion(native, storage), _ => null,
                native => WindowsManagedMailboxRun.AcquireUnenrolledExclusion(native, storage)), waits.Add, logs);
            error = Assert.Throws<NativeCustodyContentionException>(() => ServiceHostRun.Run(host, _ => events.Add("report"), Explain(events)));
        }

        Assert.Equal(NativeCustodyAdmission.ContentionWaits, waits);
        Assert.Equal(["start"], events);
        var critical = Assert.Single(logs.Entries, entry => entry.Level == LogLevel.Critical);
        Assert.Equal(error.Message, critical.Message);
        Assert.Contains("writer.lock (Win32 error 32)", critical.Message, StringComparison.Ordinal);
        Assert.False(Directory.Exists(Path.Combine(anchor.Root, "ManagedHandoff")));
    }
#endif

    private static Func<IHost, ServiceCustodyFencedException, Task> Explain(List<string> events) => (_, _) => { events.Add("explain"); return Task.CompletedTask; };

    private static IHost Build(List<string> events, Exception admission) => Build(events, () => throw admission);

    private static IHost Build(List<string> events, Func<ManagedMailboxStartup.Admission> admit, Action<TimeSpan>? contentionWait = null,
        RecordingLoggerProvider? logs = null)
    {
        HostApplicationBuilder builder = Host.CreateEmptyApplicationBuilder(new HostApplicationBuilderSettings());
        if (logs is not null) { builder.Logging.AddProvider(logs); }
        builder.Services.AddSingleton(events);
        builder.Services.AddSingleton<IHostLifetime, RecordingLifetime>();
        builder.Services.AddSingleton(new ServiceMailboxHandoff(admit, contentionWait));
        builder.Services.AddHostedService<ServiceMailboxCustodyStartup>();
        builder.Services.AddHostedService<LaterHostedService>();
        return builder.Build();
    }

    // WindowsServiceLifetime reports SERVICE_STOPPED from StopAsync once the
    // application has signaled stopped, so this records that ordering.
    private sealed class RecordingLifetime(List<string> events, IHostApplicationLifetime application) : IHostLifetime
    {
        public Task WaitForStartAsync(CancellationToken cancellationToken) { events.Add("start"); return Task.CompletedTask; }
        public Task StopAsync(CancellationToken cancellationToken)
        {
            events.Add(application.ApplicationStopping.IsCancellationRequested && application.ApplicationStopped.IsCancellationRequested
                ? "stop" : "stop-before-stopped");
            return Task.CompletedTask;
        }
    }

    private sealed class RecordingLoggerProvider : ILoggerProvider
    {
        internal List<(LogLevel Level, string Message)> Entries { get; } = [];
        public ILogger CreateLogger(string categoryName) => new Logger(Entries);
        public void Dispose() { }

        private sealed class Logger(List<(LogLevel Level, string Message)> entries) : ILogger
        {
            public IDisposable? BeginScope<TState>(TState state) where TState : notnull => null;
            public bool IsEnabled(LogLevel logLevel) => true;
            public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter)
            { lock (entries) { entries.Add((logLevel, formatter(state, exception))); } }
        }
    }

    // Stands in for Worker: registered after the custody startup, so a fenced
    // admission must prevent its construction.
    private sealed class LaterHostedService : IHostedService
    {
        public LaterHostedService(List<string> events) => events.Add("later-constructed");
        public Task StartAsync(CancellationToken cancellationToken) => Task.CompletedTask;
        public Task StopAsync(CancellationToken cancellationToken) => Task.CompletedTask;
    }
}
