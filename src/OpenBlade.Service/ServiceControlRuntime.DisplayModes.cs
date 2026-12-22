using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service;

public sealed partial class ServiceControlRuntime
{
    private const int MaximumDisplayModeReadAttempts = 3;

    // Bounds one whole attempt: the device lock, the session open and every query. A
    // silent controller is canceled in mid-exchange, which the HID session treats
    // like its own exchange timeout: it ends the session and releases the shared gate
    // once the native request has finished.
    private static readonly TimeSpan DisplayModeReadBudget = TimeSpan.FromSeconds(2);

    // Reset on resume and when the verified device is lost, so each hardware session
    // reads the modes once and retries a failed read a bounded number of times. Never
    // part of the telemetry loop.
    private int displayModeReadAttempts;

    private bool DisplayModeReadAllowed() =>
        !lowPowerGate.IsActive && !Volatile.Read(ref thermalConvergenceShutdown);

    // Runs last in an observation, after it published its state and finished any
    // profile transition. The caller holds operationGate, so a write requested in the
    // meantime waits for at most DisplayModeReadBudget, plus the time Windows takes to
    // finish a canceled request.
    private async Task ReadPendingDisplayModesAsync(CancellationToken cancellationToken)
    {
        ServiceStatusSnapshot current = GetStatus();
        if (displayModeReadAttempts >= MaximumDisplayModeReadAttempts
            || current is not { DeviceVerified: true, Capabilities.GpuModeAccess: DeviceFeatureAccess.ReadOnly }
            || resumeStateValidation.ResumeStarted
            || !DisplayModeReadAllowed()
            || fanStopController.BlocksOrdinaryHardware
            || !deviceProvider.TryGetVerifiedDevice(out IBladeDevice device))
        {
            return;
        }

        int attempt = ++displayModeReadAttempts;
        DisplayModeReadout readout = default;
        using var budget = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        budget.CancelAfter(DisplayModeReadBudget);
        try
        {
            readout = await device.ReadDisplayModesAsync(DisplayModeReadAllowed, budget.Token).ConfigureAwait(false);
        }
        catch (Exception)
        {
            // An optional read that failed only uses its attempt.
        }

        bool interrupted = cancellationToken.IsCancellationRequested || !DisplayModeReadAllowed();
        if (displayModeReadAttempts != attempt || interrupted)
        {
            // A resume or a lost device already started over. An interrupted read does
            // not count as an attempt.
            if (displayModeReadAttempts == attempt)
            {
                displayModeReadAttempts--;
            }
            cancellationToken.ThrowIfCancellationRequested();
            return;
        }

        if (readout.Complete)
        {
            displayModeReadAttempts = MaximumDisplayModeReadAttempts;
        }
        // A fresh value always wins. While attempts remain, a value this one missed stays.
        bool settled = displayModeReadAttempts >= MaximumDisplayModeReadAttempts;
        ServiceStatusSnapshot latest = GetStatus();
        GpuModeReadout? gpuMode = readout.GpuMode ?? (settled ? null : latest.GpuMode);
        if (!settled && latest.GpuMode is { ChangesInNvidiaControlPanel: true } known && gpuMode?.Mode == known.Mode)
        {
            // The mode may have been read without the query behind this hint.
            gpuMode = known;
        }
        PublishIfChanged(latest with
        {
            GpuMode = gpuMode,
            NativePanelMode = readout.NativePanelMode ?? (settled ? null : latest.NativePanelMode),
            // The read itself may have confirmed the panel that admits this row.
            Capabilities = latest.Capabilities is { } capabilities && readout.NativePanelMode is not null
                ? capabilities with { NativePanelModeAccess = DeviceFeatureAccess.ReadOnly }
                : latest.Capabilities,
        });
    }
}
