using System.Diagnostics;
using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

internal sealed partial class ExperimentalBladeFactory
{
    // A silent controller takes a full exchange timeout per query. No further query
    // starts after this budget, so a waiting change is held up by about one timeout.
    internal TimeSpan DisplayModeReadBudget { get; init; } = TimeSpan.FromSeconds(2);

    /// <summary>
    /// Reads the model's GPU mode and native panel mode once, with GET commands
    /// only. Each value is optional: a failed or unexpected reply leaves that value
    /// unknown and never pauses or blocks a write. The queries go to the laptop
    /// controller, not to the NVIDIA driver, so they do not wake a sleeping GPU.
    /// </summary>
    internal async Task<DisplayModeReadout> ReadDisplayModesAsync(CancellationToken cancellationToken)
    {
        if (DisplayModeProtocol.Find(model.ProductId) is not { } contract)
        {
            return default;
        }

        var reader = new DisplayModeReader(this, cancellationToken);
        await using (reader.ConfigureAwait(false))
        {
            FirmwareGpuMode? mode = await reader.ReadAsync(
                port => port.QueryGpuModeAsync(cancellationToken)).ConfigureAwait(false);
            bool? dynamicSwitch = await reader.ReadAsync(
                port => port.QueryGpuDynamicSwitchAsync(cancellationToken)).ConfigureAwait(false);
            // 0D/8B only feeds diagnostics: it shows which Synapse gate a real unit takes.
            _ = await reader.ReadAsync(
                port => port.QueryGpuSwitchInterfaceAsync(cancellationToken)).ConfigureAwait(false);

            NativePanelModeReadout? panel = null;
            if (contract.HighResolutionMode is not null
                && (!contract.RequiresMiniLedPanel
                    || (policy.MiniLedPanel ?? await reader.ReadAsync(
                        port => port.QueryMiniLedPanelAsync(cancellationToken)).ConfigureAwait(false)) == true))
            {
                panel = await reader.ReadAsync(
                    port => port.QueryNativePanelModeAsync(contract, cancellationToken)).ConfigureAwait(false);
            }

            return new(
                mode is { } confirmed
                    ? new(confirmed, DisplayModeProtocol.ChangesInNvidiaControlPanel(contract, confirmed, dynamicSwitch))
                    : null,
                panel);
        }
    }

    // A failed GET ends its session, so the next value gets a fresh one. Reading
    // stops when a session cannot open, its native work has not drained, or the
    // budget is spent.
    private sealed class DisplayModeReader(
        ExperimentalBladeFactory owner,
        CancellationToken cancellationToken) : IAsyncDisposable
    {
        private readonly long startedAt = Stopwatch.GetTimestamp();
        private ExperimentalBladePort? port;
        private bool stopped;

        internal async Task<T?> ReadAsync<T>(Func<ExperimentalBladePort, Task<T?>> read)
        {
            cancellationToken.ThrowIfCancellationRequested();
            if (stopped || Stopwatch.GetElapsedTime(startedAt) > owner.DisplayModeReadBudget)
            {
                return default;
            }

            try
            {
                port ??= await OpenPortAsync().ConfigureAwait(false);
                return await read(port).ConfigureAwait(false);
            }
            catch (Exception)
            {
                cancellationToken.ThrowIfCancellationRequested();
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
