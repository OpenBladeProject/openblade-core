using OpenBlade.Contracts;

namespace OpenBlade.Service;

/// <summary>
/// Decides when apps are kept off the NVIDIA GPU. It touches nothing in Windows. The block starts
/// only once the GPU has slept for a while, so nothing that already uses it, such as an external
/// display, is disturbed. It lifts when the GPU stays awake anyway, because then something needs it.
/// </summary>
internal sealed class DiscreteGpuBlockPolicy
{
    internal static readonly TimeSpan SleepBeforeBlocking = TimeSpan.FromSeconds(5);
    internal static readonly TimeSpan AwakeBeforeLifting = TimeSpan.FromSeconds(20);
    // Long enough for Windows to open the GPU for a display that was just connected. From then
    // on the display keeps the GPU awake, which holds the block off without this grace period.
    internal static readonly TimeSpan DisplayConnectionGrace = TimeSpan.FromSeconds(15);

    private bool? asleep;
    private TimeSpan powerSince;
    private TimeSpan? displayConnectedAt;
    private bool blocking;

    internal void DisplayConnected(TimeSpan now)
    {
        displayConnectedAt = now;
        blocking = false;
    }

    internal void Reset()
    {
        asleep = null;
        blocking = false;
    }

    /// <summary>Unknown power counts as awake: without proof of sleep there is no block.</summary>
    internal bool ShouldBlock(TimeSpan now, FanStopGpuPowerState power)
    {
        bool sleeping = power == FanStopGpuPowerState.PoweredDown;
        if (asleep != sleeping)
        {
            asleep = sleeping;
            powerSince = now;
        }
        if (displayConnectedAt is { } connected)
        {
            if (now - connected < DisplayConnectionGrace) { return blocking = false; }
            displayConnectedAt = null;
        }
        TimeSpan held = now - powerSince;
        return blocking = blocking
            ? sleeping || held < AwakeBeforeLifting
            : sleeping && held >= SleepBeforeBlocking;
    }
}
