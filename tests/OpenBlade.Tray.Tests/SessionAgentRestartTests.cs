using System.Diagnostics;
using OpenBlade.Contracts;

namespace OpenBlade.Tray.Tests;

// The waits, the running check and the start are the test's own: no process is
// started and no installed store or service is read.
public sealed class SessionAgentRestartTests : IDisposable
{
    private readonly string trayDirectory = Directory.CreateTempSubdirectory("OpenBlade.TrayAgentRestart-").FullName + Path.DirectorySeparatorChar;
    private readonly string agent;
    private readonly CancellationTokenSource stop = new();
    private readonly List<string> steps = [];
    private Func<string, bool> isRunning = _ => false;
    private Func<ActiveSessionAgent>? resolve;
    private Action<TimeSpan> onDelay = _ => { };

    public SessionAgentRestartTests()
    {
        agent = ActiveSessionAgent.SiblingPath(trayDirectory);
        File.WriteAllText(agent, "agent");
    }

    [Fact]
    public async Task AnAgentThatKeepsEndingIsStartedThreeTimesWithGrowingWaits()
    {
        await RunAsync();
        Assert.Equal(["wait 1", "start", "wait 5", "start", "wait 15", "start"], steps);
    }

    [Fact]
    public async Task ARunningAgentIsNeverStartedASecondTime()
    {
        // It runs at the first look, has ended by the second and runs again.
        var running = new Queue<bool>([true, false, true]);
        isRunning = path =>
        {
            Assert.Equal(agent, path);
            return running.Dequeue();
        };
        await RunAsync();
        Assert.Equal(["wait 1", "wait 5", "start", "wait 15"], steps);
    }

    [Fact]
    public async Task AnAgentWhoseStateCannotBeReadIsNotStarted()
    {
        isRunning = _ => throw new UnauthorizedAccessException();
        await RunAsync();
        Assert.Equal(["wait 1", "wait 5", "wait 15"], steps);
    }

    [Fact]
    public async Task AStopDuringAWaitEndsIt()
    {
        onDelay = wait =>
        {
            if (wait == TimeSpan.FromMinutes(5))
            {
                stop.Cancel();
                throw new OperationCanceledException(stop.Token);
            }
        };
        await RunAsync();
        Assert.Equal(["wait 1", "start", "wait 5"], steps);
    }

    // Resolving verifies the whole image, so a stop can arrive after the wait.
    [Fact]
    public async Task AStopWhileTheAgentIsVerifiedStartsNothing()
    {
        isRunning = _ =>
        {
            stop.Cancel();
            return false;
        };
        await RunAsync();
        Assert.Equal(["wait 1"], steps);
    }

    [Fact]
    public async Task ARefusedInstallationStartsNothingAndIsLookedAtAgain()
    {
        int resolved = 0;
        resolve = () => ++resolved == 1
            ? ActiveSessionAgent.Resolve(trayDirectory, () => throw new IOException("changing"))
            : ActiveSessionAgent.Resolve(trayDirectory, () => null);
        await RunAsync();
        Assert.Equal(["wait 1", "wait 5", "start", "wait 15", "start"], steps);
        Assert.Equal(3, resolved);
    }

    [Fact]
    public async Task AnElevatedTrayNeverStartsIt()
    {
        await RunAsync(elevated: true);
        Assert.Empty(steps);
    }

    [Fact]
    public void TheShutdownEventTellsARunningAgentAndIsNotKept()
    {
        string name = SessionAgentShutdownEndpoint.ForExecutablePath(agent);
        Assert.False(SessionAgentRestart.IsRunning(agent));
        using (new EventWaitHandle(false, EventResetMode.ManualReset, name))
        {
            Assert.True(SessionAgentRestart.IsRunning(agent));
        }

        // The agent refuses an event that already exists.
        using var next = new EventWaitHandle(false, EventResetMode.ManualReset, name, out bool created);
        Assert.True(created);
    }

    [Fact]
    public void TheAppRunsItUntilItExitsOrShutsDown()
    {
        string app = File.ReadAllText(Path.Combine(
            CanonicalLocalizedXaml.RepositoryRoot(), "src", "OpenBlade.Tray", "App.xaml.cs"));
        int start = app.IndexOf("        StartSessionAgent();", StringComparison.Ordinal);
        int restart = app.IndexOf("Task.Run(() => SessionAgentRestart.RunAsync(exiting), exiting)", StringComparison.Ordinal);
        Assert.Contains("CancellationToken exiting = serviceStartupCancellation.Token;", app, StringComparison.Ordinal);
        Assert.InRange(start, 0, restart);
        foreach (string stopping in new[] { "public Task ExitTrayAsync()", "public async Task ShutdownOpenBladeAsync()" })
        {
            string body = app[app.IndexOf(stopping, StringComparison.Ordinal)..];
            Assert.StartsWith(
                "serviceStartupCancellation.Cancel();",
                body[(body.IndexOf('{') + 1)..].TrimStart(),
                StringComparison.Ordinal);
        }
    }

    public void Dispose()
    {
        stop.Dispose();
        Directory.Delete(trayDirectory, recursive: true);
    }

    private Task RunAsync(bool elevated = false) => SessionAgentRestart.RunAsync(
        elevated,
        (wait, token) =>
        {
            Assert.Equal(stop.Token, token);
            steps.Add($"wait {wait.TotalMinutes}");
            onDelay(wait);
            return Task.CompletedTask;
        },
        resolve ?? (() => ActiveSessionAgent.Resolve(trayDirectory, () => null)),
        isRunning,
        info =>
        {
            Assert.Equal(agent, info.FileName);
            Assert.Empty(info.Verb);
            Assert.False(info.UseShellExecute);
            steps.Add("start");
            return new Process();
        },
        stop.Token);
}
