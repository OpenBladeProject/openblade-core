using System.ComponentModel;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;
using OpenBlade.NativeCustody;

namespace OpenBlade.Service.Tests;

// A fenced custody admission must stop the Service deliberately: report one
// reason, construct nothing after the custody startup, and stop through the
// host lifetime, which is what reports SERVICE_STOPPED to SCM. Contention is
// never a fence: it is retried, then fails startup so SCM restarts the Service.
public sealed class ServiceCustodyFenceTests
{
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

        bool started = ServiceHostRun.Run(host, value => { reports.Add(value); events.Add("report"); });

        Assert.False(started);
        Assert.Same(fence, Assert.Single(reports).InnerException);
        Assert.Equal(["start", "report", "stop"], events);
        Assert.StartsWith("OpenBlade Service stopped without taking control", reports[0].Message, StringComparison.Ordinal);
        Assert.Equal(kind == "refused", reports[0].Message.Contains("LocalDev", StringComparison.Ordinal));
        // The one critical entry carries the refusal's own detail.
        Assert.EndsWith(" Detail: " + fence.Message, reports[0].Message, StringComparison.Ordinal);
    }

    // Other startup failures keep their crash behavior and are never reported
    // or stopped as a deliberate fence.
    [Fact]
    public void OtherAdmissionFailuresAreNotFences()
    {
        var failure = new InvalidOperationException("unexpected");
        var events = new List<string>();
        using IHost host = Build(events, failure);

        Assert.Same(failure, Assert.Throws<InvalidOperationException>(() => ServiceHostRun.Run(host, _ => events.Add("report"))));
        Assert.Equal(["start"], events);
    }

    // A custody lock that another process keeps holding is retried, then fails
    // startup without a fence report or a deliberate stop.
    [Fact]
    public void ContentionThatOutlastsTheRetryFailsStartupWithoutAFence()
    {
        var events = new List<string>();
        var waits = new List<TimeSpan>();
        int attempts = 0;
        using IHost host = Build(events, () =>
        {
            attempts++;
            throw new IOException("The native epoch path could not be retained.", new Win32Exception(32));
        }, waits.Add);

        var error = Assert.Throws<NativeCustodyContentionException>(() => ServiceHostRun.Run(host, _ => events.Add("report")));

        Assert.IsType<IOException>(error.InnerException);
        Assert.Equal(NativeCustodyAdmission.ContentionWaits, waits);
        Assert.Equal(waits.Count + 1, attempts);
        Assert.Equal(["start"], events);
    }

    private static IHost Build(List<string> events, Exception admission) => Build(events, () => throw admission);

    private static IHost Build(List<string> events, Func<ManagedMailboxStartup.Admission> admit, Action<TimeSpan>? contentionWait = null)
    {
        HostApplicationBuilder builder = Host.CreateEmptyApplicationBuilder(new HostApplicationBuilderSettings());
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

    // Stands in for Worker: registered after the custody startup, so a fenced
    // admission must prevent its construction.
    private sealed class LaterHostedService : IHostedService
    {
        public LaterHostedService(List<string> events) => events.Add("later-constructed");
        public Task StartAsync(CancellationToken cancellationToken) => Task.CompletedTask;
        public Task StopAsync(CancellationToken cancellationToken) => Task.CompletedTask;
    }
}
