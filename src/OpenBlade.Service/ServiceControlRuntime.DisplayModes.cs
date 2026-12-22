using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service;

public sealed partial class ServiceControlRuntime
{
    // Set at startup, on resume and when the verified device is lost, so each
    // hardware session reads the modes once. Never part of the telemetry loop.
    private volatile bool displayModeReadPending = true;

    // Runs last in an observation, after it published its state and finished any
    // profile transition, so these reads never precede a write decision. A failed
    // read uses the attempt and leaves its field unknown until the next session.
    // The caller holds operationGate.
    private async Task ReadPendingDisplayModesAsync(CancellationToken cancellationToken)
    {
        ServiceStatusSnapshot current = GetStatus();
        if (!displayModeReadPending
            || current is not { DeviceVerified: true, Capabilities.GpuModeAccess: DeviceFeatureAccess.ReadOnly }
            || resumeStateValidation.ResumeStarted
            || lowPowerGate.IsActive
            || fanStopController.BlocksOrdinaryHardware
            || !deviceProvider.TryGetVerifiedDevice(out IBladeDevice device))
        {
            return;
        }

        DisplayModeReadout readout = default;
        try
        {
            readout = await device.ReadDisplayModesAsync(cancellationToken).ConfigureAwait(false);
        }
        catch (Exception)
        {
            // A canceled read stays pending. Any other failure is only an unknown value.
            cancellationToken.ThrowIfCancellationRequested();
        }

        displayModeReadPending = false;
        ServiceStatusSnapshot latest = GetStatus();
        PublishIfChanged(latest with
        {
            GpuMode = readout.GpuMode,
            NativePanelMode = readout.NativePanelMode,
            // The read itself may have confirmed the panel that admits this row.
            Capabilities = latest.Capabilities is { } capabilities && readout.NativePanelMode is not null
                ? capabilities with { NativePanelModeAccess = DeviceFeatureAccess.ReadOnly }
                : latest.Capabilities,
        });
    }
}
