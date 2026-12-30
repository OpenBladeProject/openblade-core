using System.Collections.Concurrent;
using System.Security.Cryptography;
using System.Text.Json;
using OpenBlade.Contracts;

namespace OpenBlade.Service;

// Machine-owned service storage, never the active user's profile directory. A
// missing record and an unreadable/unknown record have intentionally different meanings.
internal sealed class LaptopControlPendingStore
{
    private static readonly ConcurrentDictionary<string, SemaphoreSlim> Gates = new(StringComparer.OrdinalIgnoreCase);
    private readonly string path;
    private readonly SemaphoreSlim gate;

    internal LaptopControlPendingStore(string path)
    {
        this.path = Path.GetFullPath(path);
        gate = Gates.GetOrAdd(this.path, static _ => new SemaphoreSlim(1, 1));
    }

    internal LaptopControlPendingLoad Load()
    {
        try
        {
            using var stream = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read);
            if (stream.Length is <= 0 or > LaptopControlPendingReader.MaximumBytes)
            {
                throw new InvalidDataException(LaptopControlPendingReader.InvalidSize);
            }
            byte[] bytes = new byte[(int)stream.Length];
            stream.ReadExactly(bytes);
            return LaptopControlPendingReader.Read(bytes);
        }
        catch (FileNotFoundException)
        {
            return new(null, null, null);
        }
        catch (DirectoryNotFoundException)
        {
            return new(null, null, null);
        }
        catch (Exception exception) when (exception is IOException or InvalidDataException or UnauthorizedAccessException)
        {
            return LaptopControlPendingReader.Refused(exception);
        }
    }

    internal async Task<bool> TrySaveAsync(string? expectedSha256,
        LaptopControlPendingDocument document, CancellationToken token)
    {
        await gate.WaitAsync(token).ConfigureAwait(false);
        try
        {
            LaptopControlPendingLoad current = Load();
            if (current.Failure is not null || !string.Equals(current.Sha256, expectedSha256, StringComparison.Ordinal))
            {
                return false;
            }
            await AtomicFile.WriteAsync(path, JsonSerializer.SerializeToUtf8Bytes(document), token).ConfigureAwait(false);
            return true;
        }
        finally
        {
            gate.Release();
        }
    }

    internal static string DocumentHash(LaptopControlPendingDocument document) =>
        Convert.ToHexString(SHA256.HashData(JsonSerializer.SerializeToUtf8Bytes(document)));
}
