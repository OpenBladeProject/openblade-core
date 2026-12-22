using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

internal sealed partial class ExperimentalBladeFactory
{
    /// <summary>
    /// Reads the model's GPU mode and native panel mode once, with GET commands
    /// only. Each value is optional: a failed or unexpected reply leaves that value
    /// unknown and never pauses or blocks a write. The queries go to the laptop
    /// controller, not to the NVIDIA driver, so they do not wake a sleeping GPU.
    /// Cancellation ends the read and returns the values it already has.
    /// </summary>
    internal async Task<DisplayModeReadout> ReadDisplayModesAsync(
        Func<bool> mayContinue, CancellationToken cancellationToken)
    {
        if (DisplayModeProtocol.Find(model.ProductId) is not { } contract)
        {
            return default;
        }

        var reader = new DisplayModeReader(this, mayContinue, cancellationToken);
        await using (reader.ConfigureAwait(false))
        {
            FirmwareGpuMode? mode = await reader.ReadAsync(
                port => port.QueryGpuModeAsync(cancellationToken)).ConfigureAwait(false);
            bool? dynamicSwitch = contract.ReadsDynamicSwitch
                ? await reader.ReadAsync(
                    port => port.QueryGpuDynamicSwitchAsync(cancellationToken)).ConfigureAwait(false)
                : null;

            NativePanelModeReadout? panel = null;
            if (contract.HighResolutionMode is not null
                && (!contract.RequiresMiniLedPanel
                    || (policy.MiniLedPanel ?? await reader.ReadAsync(
                        port => port.QueryMiniLedPanelAsync(cancellationToken)).ConfigureAwait(false)) == true))
            {
                panel = await reader.ReadAsync(
                    port => port.QueryNativePanelModeAsync(cancellationToken)).ConfigureAwait(false);
            }

            return new(
                mode is { } confirmed
                    ? new(confirmed, DisplayModeProtocol.ChangesInNvidiaControlPanel(contract, confirmed, dynamicSwitch))
                    : null,
                panel,
                reader.Complete);
        }
    }

    // A failed GET ends its session, so the next value gets a fresh one. Reading
    // stops when the caller ends it, a session cannot open, or its native work has
    // not drained.
    private sealed class DisplayModeReader(
        ExperimentalBladeFactory owner,
        Func<bool> mayContinue,
        CancellationToken cancellationToken) : IAsyncDisposable
    {
        private ExperimentalBladePort? port;
        private bool stopped;

        internal bool Complete { get; private set; } = true;

        internal async Task<T?> ReadAsync<T>(Func<ExperimentalBladePort, Task<T?>> read)
        {
            if (stopped || cancellationToken.IsCancellationRequested || !mayContinue())
            {
                Complete = false;
                return default;
            }

            try
            {
                port ??= await OpenPortAsync().ConfigureAwait(false);
                return await read(port).ConfigureAwait(false);
            }
            catch (Exception)
            {
                Complete = false;
                await ReleaseFailedPortAsync().ConfigureAwait(false);
                return default;
            }
        }

        private async Task<ExperimentalBladePort> OpenPortAsync()
        {
            HidSessionResult<IProductionBatteryPort> opened =
                await owner.OpenAsync(cancellationToken).ConfigureAwait(false);
            if (opened.Value is ExperimentalBladePort admitted && opened.Failure is null)
            {
                return admitted;
            }
            if (opened.Value is not null)
            {
                await opened.Value.DisposeAsync().ConfigureAwait(false);
            }
            throw new IOException($"The display-mode session could not open: {opened.Failure}.");
        }

        private async Task ReleaseFailedPortAsync()
        {
            ExperimentalBladePort? failed = port;
            if (failed is { IsRecoverySessionHealthy: true })
            {
                return;
            }

            port = null;
            stopped = true;
            if (failed is not null)
            {
                try
                {
                    await failed.DisposeAsync().ConfigureAwait(false);
                    stopped = !failed.IsRecoverySessionDrained;
                }
                catch (Exception)
                {
                    // Keep the values already read; no further session is opened.
                }
            }
        }

        public async ValueTask DisposeAsync()
        {
            if (port is not null)
            {
                await port.DisposeAsync().ConfigureAwait(false);
            }
        }
    }
}
