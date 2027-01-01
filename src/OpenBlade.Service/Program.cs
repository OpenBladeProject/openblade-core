using System.Diagnostics;
using Microsoft.Extensions.Hosting.WindowsServices;
using OpenBlade.Core.Native;
using OpenBlade.Service;

using var startupTiming = new ServiceStartupTiming(Stopwatch.GetTimestamp(), WriteStartupTiming);
HostApplicationBuilder builder = Host.CreateApplicationBuilder(args);
builder.Services.AddWindowsService(options => options.ServiceName = "OpenBlade Service");
startupTiming.NativeCheckStartQpc = Stopwatch.GetTimestamp();
try
{
    ProductNativeRuntime.EnsureAvailable();
    startupTiming.NativeCheckEndQpc = Stopwatch.GetTimestamp();
}
catch (NativeComponentException exception)
{
    startupTiming.NativeCheckEndQpc = Stopwatch.GetTimestamp();
    startupTiming.HostTerminal = "native-check-failed";
    // Build only the logging/lifetime host on failure: no hardware providers,
    // runtime, worker or power/session monitors have been registered yet.
    using IHost failedHost = builder.Build();
    failedHost.Services.GetRequiredService<ILoggerFactory>().CreateLogger("OpenBlade.Native")
        .LogCritical("{NativeComponentFailure}", exception.Message);
    Environment.ExitCode = 1;
    return;
}
builder.Services.AddOpenBladeService(startupTiming);

startupTiming.HostBuildStartQpc = Stopwatch.GetTimestamp();
using IHost host = builder.Build();
startupTiming.HostBuildEndQpc = Stopwatch.GetTimestamp();
var diagnosticTraceListener = new DiagnosticHistoryTraceListener(
    host.Services.GetRequiredService<DiagnosticHistory>());
Trace.Listeners.Add(diagnosticTraceListener);
try
{
    startupTiming.HostRunStartQpc = Stopwatch.GetTimestamp();
    bool started = ServiceHostRun.Run(host, fence =>
    {
        host.Services.GetRequiredService<ILoggerFactory>().CreateLogger("OpenBlade.NativeCustody")
            .LogCritical("{NativeCustodyFence}", fence.Message);
        startupTiming.QueueReport("custody-fenced");
    }, BlockedService.RunAsync);
    startupTiming.HostTerminal = started ? "host-exited" : "custody-fenced";
}
catch (NativeComponentException exception)
{
    startupTiming.HostTerminal = "host-native-failed";
    host.Services.GetRequiredService<ILoggerFactory>().CreateLogger("OpenBlade.Native")
        .LogCritical("{NativeComponentFailure}", exception.Message);
    Environment.ExitCode = 1;
}
finally
{
    Trace.Listeners.Remove(diagnosticTraceListener);
    diagnosticTraceListener.Dispose();
}

static void WriteStartupTiming(string message)
{
    if (WindowsServiceHelpers.IsWindowsService())
    {
        // Keep startup diagnostics independent of host initialization, disposal
        // and Event Log logger filters. The SCM service runs as LocalSystem.
        EventLog.WriteEntry("OpenBlade.Service", message, EventLogEntryType.Information, 4901);
    }
}
