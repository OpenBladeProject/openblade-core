using System.Security.Cryptography;
using System.Text.Json;

namespace OpenBlade.Service;

internal readonly record struct HyperBoostOwnershipJournalMutationResult(
    bool Applied,
    string? Sha256 = null);

public interface IServiceOwnershipJournalCleaner
{
    Task ClearAsync(CancellationToken cancellationToken);
}

internal interface IHyperBoostOwnershipJournalStore
    : IServiceOwnershipJournalCleaner
{
    Task<HyperBoostOwnershipJournalLoadResult> LoadAsync(
        CancellationToken cancellationToken);

    Task<string?> WriteAsync(
        HyperBoostOwnershipJournal journal,
        CancellationToken cancellationToken);

    Task<HyperBoostOwnershipJournalMutationResult> TryReplaceAsync(
        HyperBoostOwnershipJournal expectedJournal,
        string? expectedSha256,
        HyperBoostOwnershipJournal replacementJournal,
        CancellationToken cancellationToken);

    Task<bool> TryClearAsync(
        HyperBoostOwnershipJournal expectedJournal,
        string? expectedSha256,
        CancellationToken cancellationToken);
}

internal sealed class UnavailableHyperBoostOwnershipJournalStore
    : IHyperBoostOwnershipJournalStore
{
    internal static UnavailableHyperBoostOwnershipJournalStore Instance { get; } = new();

    private UnavailableHyperBoostOwnershipJournalStore()
    {
    }

    public Task<HyperBoostOwnershipJournalLoadResult> LoadAsync(
        CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        return Task.FromResult(new HyperBoostOwnershipJournalLoadResult(null, false));
    }

    public Task<string?> WriteAsync(
        HyperBoostOwnershipJournal journal,
        CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        return Task.FromResult<string?>(null);
    }

    public Task<HyperBoostOwnershipJournalMutationResult> TryReplaceAsync(
        HyperBoostOwnershipJournal expectedJournal,
        string? expectedSha256,
        HyperBoostOwnershipJournal replacementJournal,
        CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        return Task.FromResult(new HyperBoostOwnershipJournalMutationResult(false));
    }

    public Task<bool> TryClearAsync(
        HyperBoostOwnershipJournal expectedJournal,
        string? expectedSha256,
        CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        return Task.FromResult(false);
    }

    public Task ClearAsync(CancellationToken cancellationToken)
    {
        cancellationToken.ThrowIfCancellationRequested();
        return Task.CompletedTask;
    }
}

internal sealed class HyperBoostOwnershipJournalStore : IHyperBoostOwnershipJournalStore
{
    private readonly string path;
    private readonly SemaphoreSlim gate = new(1, 1);

    internal HyperBoostOwnershipJournalStore(string path)
    {
        this.path = string.IsNullOrWhiteSpace(path)
            ? throw new ArgumentException(
                "A HyperBoost ownership-journal path is required.",
                nameof(path))
            : Path.GetFullPath(path);
    }

    public async Task<HyperBoostOwnershipJournalLoadResult> LoadAsync(
        CancellationToken cancellationToken)
    {
        await gate.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            if (!File.Exists(path))
            {
                return new HyperBoostOwnershipJournalLoadResult(null, false);
            }

            try
            {
                byte[] json = await File.ReadAllBytesAsync(path, cancellationToken)
                    .ConfigureAwait(false);
                return HyperBoostOwnershipJournalReader.Read(json);
            }
            catch (OperationCanceledException)
                when (cancellationToken.IsCancellationRequested)
            {
                throw;
            }
            catch
            {
                return new HyperBoostOwnershipJournalLoadResult(null, true);
            }
        }
        finally
        {
            gate.Release();
        }
    }

    public async Task<string?> WriteAsync(
        HyperBoostOwnershipJournal journal,
        CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(journal);
        if (!journal.IsWellFormed)
        {
            throw new ArgumentException(
                "The HyperBoost ownership journal is invalid.",
                nameof(journal));
        }

        await gate.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            byte[] json = Serialize(journal);
            await AtomicFile.WriteAsync(path, json, cancellationToken)
                .ConfigureAwait(false);
            return Convert.ToHexString(SHA256.HashData(json));
        }
        finally
        {
            gate.Release();
        }
    }

    public async Task<HyperBoostOwnershipJournalMutationResult> TryReplaceAsync(
        HyperBoostOwnershipJournal expectedJournal,
        string? expectedSha256,
        HyperBoostOwnershipJournal replacementJournal,
        CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(expectedJournal);
        ArgumentNullException.ThrowIfNull(replacementJournal);
        if (!expectedJournal.IsWellFormed)
        {
            throw new ArgumentException(
                "The expected HyperBoost ownership journal is invalid.",
                nameof(expectedJournal));
        }
        if (!replacementJournal.IsWellFormed)
        {
            throw new ArgumentException(
                "The replacement HyperBoost ownership journal is invalid.",
                nameof(replacementJournal));
        }

        await gate.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            if (expectedSha256 is null || !File.Exists(path))
            {
                return new HyperBoostOwnershipJournalMutationResult(false);
            }

            byte[] current = await File.ReadAllBytesAsync(path, cancellationToken)
                .ConfigureAwait(false);
            string currentSha256 = Convert.ToHexString(SHA256.HashData(current));
            if (!StringComparer.Ordinal.Equals(currentSha256, expectedSha256))
            {
                return new HyperBoostOwnershipJournalMutationResult(false);
            }

            byte[] replacement = Serialize(replacementJournal);
            await AtomicFile.WriteAsync(path, replacement, cancellationToken)
                .ConfigureAwait(false);
            return new HyperBoostOwnershipJournalMutationResult(
                Applied: true,
                Convert.ToHexString(SHA256.HashData(replacement)));
        }
        finally
        {
            gate.Release();
        }
    }

    public async Task<bool> TryClearAsync(
        HyperBoostOwnershipJournal expectedJournal,
        string? expectedSha256,
        CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(expectedJournal);
        if (!expectedJournal.IsWellFormed)
        {
            throw new ArgumentException(
                "The expected HyperBoost ownership journal is invalid.",
                nameof(expectedJournal));
        }

        await gate.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            if (expectedSha256 is null || !File.Exists(path))
            {
                return false;
            }

            byte[] current = await File.ReadAllBytesAsync(path, cancellationToken)
                .ConfigureAwait(false);
            string currentSha256 = Convert.ToHexString(SHA256.HashData(current));
            if (!StringComparer.Ordinal.Equals(currentSha256, expectedSha256))
            {
                return false;
            }

            cancellationToken.ThrowIfCancellationRequested();
            File.Delete(path);
            return true;
        }
        finally
        {
            gate.Release();
        }
    }

    public async Task ClearAsync(CancellationToken cancellationToken)
    {
        await gate.WaitAsync(cancellationToken).ConfigureAwait(false);
        try
        {
            cancellationToken.ThrowIfCancellationRequested();
            File.Delete(path);
        }
        finally
        {
            gate.Release();
        }
    }

    private static byte[] Serialize(HyperBoostOwnershipJournal journal) =>
        JsonSerializer.SerializeToUtf8Bytes(
            new HyperBoostOwnershipJournalDocument(
                HyperBoostOwnershipJournalReader.CurrentSchemaVersion,
                journal.State,
                journal.BaseMode,
                journal.UpdatedAtUtc,
                journal.RequiresCoolingPad,
                journal.RestoreIntent.Performance,
                journal.RestoreIntent.CustomPerformance,
                journal.RestoreIntent.GpuClockTuning,
                journal.RestoreIntent.FanControl,
                journal.RecoveryBaseline,
                journal.RestoreRetryDisposition,
                journal.RestoreRetryTarget,
                journal.TransitionId,
                journal.RestorePowerSource,
                journal.RestoreUsesCurrentPowerDestination),
            HyperBoostOwnershipJournalReader.SerializerOptions);
}
