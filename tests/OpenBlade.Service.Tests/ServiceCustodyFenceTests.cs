using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Hosting;
using OpenBlade.NativeCustody;

namespace OpenBlade.Service.Tests;

// A fenced custody admission must stop the Service deliberately: report one
// reason, construct nothing after the custody startup, and stop through the
// host lifetime, which is what reports SERVICE_STOPPED to SCM.
public sealed class ServiceCustodyFenceTests
{
    public static TheoryData<string> Fences => ["refused", "structural"];

    [Theory]
    [MemberData(nameof(Fences))]
    public void CustodyFenceIsReportedOnceAndStopsThroughTheHostLifetime(string kind)
    {
        Exception fence = kind == "refused"
            ? new NativePackageTrustRefusedException(RefusingNativePackageAuthenticator.Message)
            : new NativeRecoveryException(NativeRecoveryReason.ActiveOrUnknownCustody, "Native startup custody is unresolved.");
        var events = new List<string>();
        using IHost host = Build(events, fence);
        var reports = new List<ServiceCustodyFencedException>();

        bool started = ServiceHostRun.Run(host, value => { reports.Add(value); events.Add("report"); });

        Assert.False(started);
        Assert.Same(fence, Assert.Single(reports).InnerException);
        Assert.Equal(["start", "report", "stop"], events);
        Assert.StartsWith("OpenBlade Service stopped without taking control", reports[0].Message, StringComparison.Ordinal);
        Assert.Equal(kind == "refused", reports[0].Message.Contains("LocalDev", StringComparison.Ordinal));
    }

    // Other startup failures keep their crash behavior and are never reported
    // or stopped as a deliberate fence.
    [Fact]
    public void OtherAdmissionFailuresAreNotFences()
    {
        var failure = new InvalidDataException("unexpected");
        var events = new List<string>();
        using IHost host = Build(events, failure);

        Assert.Same(failure, Assert.Throws<InvalidDataException>(() => ServiceHostRun.Run(host, _ => events.Add("report"))));
        Assert.Equal(["start"], events);
    }

    private static IHost Build(List<string> events, Exception admission)
    {
        HostApplicationBuilder builder = Host.CreateEmptyApplicationBuilder(new HostApplicationBuilderSettings());
        builder.Services.AddSingleton(events);
        builder.Services.AddSingleton<IHostLifetime, RecordingLifetime>();
        builder.Services.AddSingleton(new ServiceMailboxHandoff(() => throw admission));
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
