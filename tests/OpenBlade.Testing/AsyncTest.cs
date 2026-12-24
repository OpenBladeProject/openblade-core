namespace OpenBlade.Testing;

internal static class AsyncTest
{
    private static readonly TimeSpan DefaultTimeout = TimeSpan.FromSeconds(2);
    private const string TimeoutMessage = "The asynchronous condition was not reached.";

    public static Task WaitUntilAsync(Func<bool> condition) =>
        WaitUntilAsync(condition, DefaultTimeout);

    // A test dispatcher runs each view-model update under updateLock. A property can
    // reach its awaited value halfway through an update, so the condition counts only
    // while no update is running. Otherwise the test and the update race.
    public static Func<bool> BetweenUpdates(object updateLock, Func<bool> condition) => () =>
    {
        if (!Monitor.TryEnter(updateLock))
        {
            return false;
        }
        try
        {
            return condition();
        }
        finally
        {
            Monitor.Exit(updateLock);
        }
    };

    public static async Task WaitUntilAsync(
        Func<bool> condition,
        TimeSpan timeout)
    {
        ArgumentNullException.ThrowIfNull(condition);
        using var cancellation = new CancellationTokenSource(timeout);
        try
        {
            await WaitUntilAsync(condition, cancellation.Token);
        }
        catch (OperationCanceledException) when (cancellation.IsCancellationRequested)
        {
            Assert.True(condition(), TimeoutMessage);
        }
    }

    public static async Task WaitUntilAsync(
        Func<bool> condition,
        CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(condition);
        while (!condition())
        {
            await Task.Delay(10, cancellationToken);
        }
    }
}
