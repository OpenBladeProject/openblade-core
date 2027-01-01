using System.Text.Json;
using System.Text.Json.Serialization;
using OpenBlade.Contracts;

namespace OpenBlade.Service;

internal sealed record DiscreteGpuBlockDocument(int SchemaVersion, DiscreteGpuBlockSettings Settings);

/// <summary>One machine-wide document. Anything unreadable leaves the block off.</summary>
internal sealed class DiscreteGpuBlockStore(string path)
{
    // Schema 2 adds the method. A document without it means the block.
    private const int CurrentSchemaVersion = 2;
    private const int MaximumBytes = 64 * 1024;
    private static readonly JsonSerializerOptions Options = new(JsonSerializerDefaults.Web)
    {
        RespectRequiredConstructorParameters = true,
        UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
        WriteIndented = true,
    };

    /// <summary>
    /// Null when a newer OpenBlade wrote the document. It is then preserved, not replaced.
    /// </summary>
    internal async Task<DiscreteGpuBlockSettings?> LoadAsync(CancellationToken token)
    {
        try
        {
            var file = new FileInfo(path);
            if (!file.Exists) { return DiscreteGpuBlockSettings.Default; }
            if (file.Length is <= 0 or > MaximumBytes)
            {
                throw new InvalidDataException("The saved GPU block settings have an invalid size.");
            }
            byte[] bytes = await File.ReadAllBytesAsync(path, token).ConfigureAwait(false);
            IpcJsonValidation.ValidateNoDuplicateMembers(bytes);
            using (JsonDocument parsed = JsonDocument.Parse(bytes))
            {
                if (parsed.RootElement.ValueKind == JsonValueKind.Object
                    && parsed.RootElement.TryGetProperty("schemaVersion", out JsonElement schema)
                    && schema.ValueKind == JsonValueKind.Number
                    && schema.TryGetInt32(out int version) && version > CurrentSchemaVersion)
                {
                    return null;
                }
            }
            DiscreteGpuBlockDocument? document =
                JsonSerializer.Deserialize<DiscreteGpuBlockDocument>(bytes, Options);
            return document is { SchemaVersion: >= 1 and <= CurrentSchemaVersion }
                && DiscreteGpuBlockSettings.IsWellFormed(document.Settings)
                    ? document.Settings
                    : throw new InvalidDataException("The saved GPU block settings are invalid.");
        }
        catch (Exception exception) when (exception is
            InvalidDataException or JsonException or IOException or UnauthorizedAccessException)
        {
            DiagnosticTrace.TraceException(nameof(DiscreteGpuBlockStore), nameof(LoadAsync), exception,
                "Saved GPU block settings could not be read; the block stays off.");
            return DiscreteGpuBlockSettings.Default;
        }
    }

    internal Task SaveAsync(DiscreteGpuBlockSettings settings, CancellationToken token) =>
        AtomicFile.WriteAsync(path,
            JsonSerializer.SerializeToUtf8Bytes(
                new DiscreteGpuBlockDocument(CurrentSchemaVersion, settings), Options),
            token);
}
