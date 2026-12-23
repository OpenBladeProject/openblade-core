namespace OpenBlade.Capture.Tests;

// Runs a call that a test holds open on its own thread. On a loaded runner the
// thread pool can take seconds to start a queued task, which failed these tests
// before they reached the behavior they check.
internal static class BlockingCall
{
    // Only bounds a real hang, so it can be generous.
    internal static readonly TimeSpan Limit = TimeSpan.FromSeconds(30);

    internal static Task<T> Start<T>(Func<T> call) => Task.Factory.StartNew(
        call, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);

    internal static Task Start(Action call) => Task.Factory.StartNew(
        call, CancellationToken.None, TaskCreationOptions.LongRunning, TaskScheduler.Default);
}
