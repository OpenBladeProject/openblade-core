using System.Security.Cryptography;
using System.Text.Json;
using OpenBlade.Contracts;

// The Service owns this record. Setup compiles this source too and only reads it,
// before a switch to the native Service.
namespace OpenBlade.Service;

internal sealed record LaptopControlPendingEntry(
    ApplyOneShotLaptopControl Requested, bool ReconciliationRequired)
{
    // A write-only control has no getter, so no readback can ever resolve its
    // uncertainty. Its entry is advisory: a newer request for the same control
    // supersedes it, and it must not pause other control writes. Entries saved
    // as blocking by earlier releases are read the same way.
    internal bool BlocksWrites => ReconciliationRequired && !IsWriteOnly(Requested.Control);

    internal static bool IsWriteOnly(OneShotLaptopControl control) =>
        control == OneShotLaptopControl.MicrophoneMuteIndicator;
}

internal sealed record LaptopControlPendingDocument(
    int Version, string Machine, string Identity, LaptopControlPendingEntry[] Entries);

internal sealed record LaptopControlPendingLoad(
    LaptopControlPendingDocument? Document, string? Sha256, string? Failure)
{
    internal bool RequiresReconciliation => Failure is not null
        || Document?.Entries.Any(entry => entry.BlocksWrites) == true;
}

internal static class LaptopControlPendingReader
{
    internal const int MaximumBytes = 8192;
    internal const string InvalidSize = "The laptop-control recovery record has an invalid size.";

    internal static LaptopControlPendingLoad Read(byte[] bytes)
    {
        try
        {
            if (bytes.Length is 0 or > MaximumBytes) { throw new InvalidDataException(InvalidSize); }
            LaptopControlPendingDocument? document = JsonSerializer.Deserialize<LaptopControlPendingDocument>(bytes);
            if (document is null || document.Version != 1 || string.IsNullOrWhiteSpace(document.Machine)
                || document.Machine.Length > 256 || string.IsNullOrWhiteSpace(document.Identity)
                || document.Identity.Length > 256 || document.Entries is null || document.Entries.Length > 4
                || document.Entries.Any(entry => entry?.Requested?.IsWellFormed() != true)
                || document.Entries.Select(entry => entry.Requested.Control).Distinct().Count() != document.Entries.Length)
            {
                throw new InvalidDataException("The laptop-control recovery record is unsupported or invalid.");
            }
            return new(document, Convert.ToHexString(SHA256.HashData(bytes)), null);
        }
        catch (Exception exception) when (exception is InvalidDataException or JsonException)
        {
            return Refused(exception);
        }
    }

    internal static LaptopControlPendingLoad Refused(Exception exception) =>
        new(null, null, $"Laptop-control recovery is paused: {exception.Message}");
}
