using System.Buffers.Binary;
using System.ComponentModel;
using System.Globalization;
using System.Text.RegularExpressions;
using OpenBlade.Contracts;

namespace OpenBlade.Protocol;

internal enum HidDescriptorDiagnosticStatus
{
    Collected,
    NoMatchingCollections,
    ModelNotRecognized,
    EnumerationFailed,
    Unsupported,
}

internal enum HidDescriptorCollectionStatus
{
    Read,
    OpenFailed,
    ReadFailed,
}

/// <summary>
/// Static HID report-descriptor capabilities of the recognized model's
/// collections. Built only from zero-access opens and preparsed descriptor
/// data: no input report is read and no report is sent. The record carries no
/// device path, instance ID, or serial; collections are identified only by
/// the hardware-ID interface (MI_xx) and collection (Colxx) tokens.
/// </summary>
internal sealed record HidDescriptorDiagnosticReport(
    HidDescriptorDiagnosticStatus Status,
    string VendorId,
    string ProductId,
    IReadOnlyList<HidDescriptorCollectionDiagnostic> Collections)
{
    public int MatchedPathCount { get; init; }

    public int IdentityMismatchCount { get; init; }

    public bool CollectionsTruncated { get; init; }

    public string? FailureType { get; init; }

    public int? Win32Error { get; init; }

    public static HidDescriptorDiagnosticReport ModelNotRecognized() =>
        new(HidDescriptorDiagnosticStatus.ModelNotRecognized, "Unavailable", "Unavailable", []);

    internal static HidDescriptorDiagnosticReport Unsupported(ushort vendorId, ushort productId) =>
        new(HidDescriptorDiagnosticStatus.Unsupported, FormatId(vendorId), FormatId(productId), []);

    public static HidDescriptorDiagnosticReport CollectionFailed(
        string vendorId,
        string productId,
        Exception exception)
    {
        ArgumentNullException.ThrowIfNull(exception);
        return new(HidDescriptorDiagnosticStatus.EnumerationFailed, vendorId, productId, [])
        {
            FailureType = exception.GetType().Name,
            Win32Error = (exception as Win32Exception)?.NativeErrorCode,
        };
    }

    internal static string FormatId(ushort value) =>
        value.ToString("X4", CultureInfo.InvariantCulture);
}

internal sealed record HidDescriptorCollectionDiagnostic(
    string? Interface,
    string? Collection,
    HidDescriptorCollectionStatus Status)
{
    public int? Win32Error { get; init; }

    public string? FailureType { get; init; }

    public string? NtStatus { get; init; }

    public string? UsagePage { get; init; }

    public string? Usage { get; init; }

    public int? InputReportByteLength { get; init; }

    public int? OutputReportByteLength { get; init; }

    public int? FeatureReportByteLength { get; init; }

    public int? InputButtonCapCount { get; init; }

    public int? InputValueCapCount { get; init; }

    public IReadOnlyList<HidDescriptorReportCap> InputButtonCaps { get; init; } = [];

    public IReadOnlyList<HidDescriptorReportCap> InputValueCaps { get; init; } = [];
}

/// <summary>
/// One HIDP_BUTTON_CAPS or HIDP_VALUE_CAPS entry. Report ID, usage page, usage
/// or usage range, and the main-item bit field locate the field in its input
/// report; value-only members are null for button caps.
/// </summary>
internal sealed record HidDescriptorReportCap(
    int ReportId,
    string UsagePage,
    string? Usage,
    string? UsageMinimum,
    string? UsageMaximum,
    string BitField,
    int LinkCollection,
    bool IsAlias,
    bool IsAbsolute,
    int ReportCount)
{
    public int? BitSize { get; init; }

    public int? LogicalMinimum { get; init; }

    public int? LogicalMaximum { get; init; }

    public bool? HasNull { get; init; }
}

internal sealed record HidDescriptorRead(
    ushort VendorId,
    ushort ProductId,
    ushort UsagePage,
    ushort Usage,
    ushort InputReportByteLength,
    ushort OutputReportByteLength,
    ushort FeatureReportByteLength,
    int InputButtonCapCount,
    IReadOnlyList<HidDescriptorReportCap> InputButtonCaps,
    int InputValueCapCount,
    IReadOnlyList<HidDescriptorReportCap> InputValueCaps);

internal sealed class HidDescriptorParseException(string operation, int ntStatus)
    : InvalidOperationException(
        $"{operation} failed with NTSTATUS 0x{unchecked((uint)ntStatus):X8}.")
{
    public int NtStatus { get; } = ntStatus;
}

/// <summary>
/// Reads static descriptor metadata through a zero-access handle. Implementations
/// must not read input reports, send reports, or open with read or write access.
/// </summary>
internal interface IHidDescriptorNative
{
    IReadOnlyList<string> EnumerateDevicePaths();

    HidCandidateOpenResult TryOpen(string path, HidOpenParameters parameters);

    HidDescriptorRead ReadDescriptor(OpenedCandidateHandle handle);
}

internal readonly record struct HidDevicePathIdentity(
    ushort VendorId,
    ushort ProductId,
    string? Interface,
    string? Collection);

internal static partial class HidDevicePathIdentityParser
{
    /// <summary>
    /// Parses only the hardware-ID segment of a HID interface path, for example
    /// <c>\\?\hid#vid_1532&amp;pid_0270&amp;mi_01&amp;col02#instance#{guid}</c>.
    /// The instance segment, which can carry serial-derived data, is never
    /// returned.
    /// </summary>
    internal static bool TryParse(string? path, out HidDevicePathIdentity identity)
    {
        identity = default;
        if (string.IsNullOrEmpty(path))
        {
            return false;
        }

        string[] segments = path.Split('#');
        if (segments.Length < 3
            || !segments[0].EndsWith("hid", StringComparison.OrdinalIgnoreCase))
        {
            return false;
        }

        Match match = HardwareIdPattern().Match(segments[1]);
        if (!match.Success)
        {
            return false;
        }

        identity = new HidDevicePathIdentity(
            ushort.Parse(match.Groups["vid"].ValueSpan, NumberStyles.HexNumber, CultureInfo.InvariantCulture),
            ushort.Parse(match.Groups["pid"].ValueSpan, NumberStyles.HexNumber, CultureInfo.InvariantCulture),
            match.Groups["mi"].Success
                ? "MI_" + match.Groups["mi"].Value.ToUpperInvariant()
                : null,
            match.Groups["col"].Success
                ? "Col" + match.Groups["col"].Value.ToUpperInvariant()
                : null);
        return true;
    }

    [GeneratedRegex(
        "^vid_(?<vid>[0-9a-f]{4})&pid_(?<pid>[0-9a-f]{4})(?:&rev_[0-9a-f]{4})?(?:&mi_(?<mi>[0-9a-f]{2}))?(?:&col(?<col>[0-9a-f]{2}))?$",
        RegexOptions.IgnoreCase | RegexOptions.CultureInvariant)]
    private static partial Regex HardwareIdPattern();
}

internal static class HidDescriptorCapsParser
{
    // sizeof(HIDP_BUTTON_CAPS) and sizeof(HIDP_VALUE_CAPS) in hidpi.h.
    internal const int CapsStructureSize = 72;
    private const int UnionOffset = 56;

    internal static IReadOnlyList<HidDescriptorReportCap> ParseButtonCaps(
        ReadOnlySpan<byte> buffer,
        int count,
        int maximum)
    {
        List<HidDescriptorReportCap> caps = [];
        foreach (ReadOnlySpan<byte> entry in Entries(buffer, count, maximum))
        {
            caps.Add(ParseCommon(entry, reportCount: BinaryPrimitives.ReadUInt16LittleEndian(entry[16..])));
        }

        return caps;
    }

    internal static IReadOnlyList<HidDescriptorReportCap> ParseValueCaps(
        ReadOnlySpan<byte> buffer,
        int count,
        int maximum)
    {
        List<HidDescriptorReportCap> caps = [];
        foreach (ReadOnlySpan<byte> entry in Entries(buffer, count, maximum))
        {
            caps.Add(ParseCommon(entry, reportCount: BinaryPrimitives.ReadUInt16LittleEndian(entry[20..])) with
            {
                HasNull = entry[16] != 0,
                BitSize = BinaryPrimitives.ReadUInt16LittleEndian(entry[18..]),
                LogicalMinimum = BinaryPrimitives.ReadInt32LittleEndian(entry[40..]),
                LogicalMaximum = BinaryPrimitives.ReadInt32LittleEndian(entry[44..]),
            });
        }

        return caps;
    }

    private static List<byte[]> Entries(ReadOnlySpan<byte> buffer, int count, int maximum)
    {
        ArgumentOutOfRangeException.ThrowIfNegative(count);
        ArgumentOutOfRangeException.ThrowIfNegative(maximum);
        if ((long)count * CapsStructureSize > buffer.Length)
        {
            throw new ArgumentException("The caps buffer is shorter than its entry count.", nameof(buffer));
        }

        List<byte[]> entries = [];
        for (int index = 0; index < Math.Min(count, maximum); index++)
        {
            entries.Add(buffer.Slice(index * CapsStructureSize, CapsStructureSize).ToArray());
        }

        return entries;
    }

    private static HidDescriptorReportCap ParseCommon(ReadOnlySpan<byte> entry, ushort reportCount)
    {
        bool isRange = entry[12] != 0;
        ushort first = BinaryPrimitives.ReadUInt16LittleEndian(entry[UnionOffset..]);
        ushort second = BinaryPrimitives.ReadUInt16LittleEndian(entry[(UnionOffset + 2)..]);
        return new HidDescriptorReportCap(
            ReportId: entry[2],
            UsagePage: Hex(BinaryPrimitives.ReadUInt16LittleEndian(entry)),
            Usage: isRange ? null : Hex(first),
            UsageMinimum: isRange ? Hex(first) : null,
            UsageMaximum: isRange ? Hex(second) : null,
            BitField: Hex(BinaryPrimitives.ReadUInt16LittleEndian(entry[4..])),
            LinkCollection: BinaryPrimitives.ReadUInt16LittleEndian(entry[6..]),
            IsAlias: entry[3] != 0,
            IsAbsolute: entry[15] != 0,
            ReportCount: reportCount);
    }

    internal static string Hex(ushort value) =>
        "0x" + value.ToString("X4", CultureInfo.InvariantCulture);
}

internal static class HidDescriptorDiagnosticsCollector
{
    internal const int MaximumCollections = 64;
    internal const int MaximumCapsPerKind = 128;

    // Zero desired access: HidD_GetAttributes and HidD_GetPreparsedData work
    // without read or write rights, and Windows skips share-access checks for
    // such opens, so they never contend with the service's control handle, the
    // keyboard class driver, or the Session Agent's raw input.
    internal static readonly HidOpenParameters DescriptorOpenParameters = new(
        DesiredAccess: 0,
        ShareMode: 0x00000003u,
        CreationDisposition: 3u,
        FlagsAndAttributes: 0,
        Inheritable: false);

    internal static HidDescriptorDiagnosticReport Collect(
        IHidDescriptorNative native,
        ushort vendorId,
        ushort productId,
        CancellationToken cancellationToken)
    {
        ArgumentNullException.ThrowIfNull(native);
        cancellationToken.ThrowIfCancellationRequested();
        string vendor = HidDescriptorDiagnosticReport.FormatId(vendorId);
        string product = HidDescriptorDiagnosticReport.FormatId(productId);
        IReadOnlyList<string> paths;
        try
        {
            paths = native.EnumerateDevicePaths();
        }
        catch (Exception exception) when (exception is not OperationCanceledException)
        {
            DiagnosticTrace.TraceException(nameof(HidDescriptorDiagnosticsCollector), nameof(Collect), exception,
                "HID descriptor enumeration failed.");
            return HidDescriptorDiagnosticReport.CollectionFailed(vendor, product, exception);
        }

        List<HidDescriptorCollectionDiagnostic> collections = [];
        int matched = 0;
        int mismatched = 0;
        bool truncated = false;
        foreach (string path in paths)
        {
            cancellationToken.ThrowIfCancellationRequested();
            // Filter on the hardware-ID segment before opening, so no other
            // vendor's or model's HID collection is opened at all.
            if (!HidDevicePathIdentityParser.TryParse(path, out HidDevicePathIdentity identity)
                || identity.VendorId != vendorId
                || identity.ProductId != productId)
            {
                continue;
            }

            matched++;
            if (collections.Count >= MaximumCollections)
            {
                truncated = true;
                continue;
            }

            HidDescriptorCollectionDiagnostic? collection = ReadCollection(
                native,
                path,
                identity,
                vendorId,
                productId);
            if (collection is null)
            {
                mismatched++;
                continue;
            }

            collections.Add(collection);
        }

        return new HidDescriptorDiagnosticReport(
            collections.Count == 0
                ? HidDescriptorDiagnosticStatus.NoMatchingCollections
                : HidDescriptorDiagnosticStatus.Collected,
            vendor,
            product,
            collections
                .OrderBy(item => item.Interface ?? string.Empty, StringComparer.Ordinal)
                .ThenBy(item => item.Collection ?? string.Empty, StringComparer.Ordinal)
                .ToArray())
        {
            MatchedPathCount = matched,
            IdentityMismatchCount = mismatched,
            CollectionsTruncated = truncated,
        };
    }

    private static HidDescriptorCollectionDiagnostic? ReadCollection(
        IHidDescriptorNative native,
        string path,
        HidDevicePathIdentity identity,
        ushort vendorId,
        ushort productId)
    {
        var failed = new HidDescriptorCollectionDiagnostic(
            identity.Interface,
            identity.Collection,
            HidDescriptorCollectionStatus.OpenFailed);
        HidCandidateOpenResult opened;
        try
        {
            opened = native.TryOpen(path, DescriptorOpenParameters);
        }
        catch (Exception exception) when (exception is not OperationCanceledException)
        {
            DiagnosticTrace.TraceException(nameof(HidDescriptorDiagnosticsCollector), nameof(ReadCollection), exception,
                "HID descriptor open failed.");
            return WithFailure(failed, exception);
        }

        if (opened.Candidate is not { } candidate)
        {
            // The collection can disappear between enumeration and open.
            return failed with { Win32Error = opened.Win32Error };
        }

        using (candidate)
        {
            HidDescriptorRead read;
            try
            {
                read = native.ReadDescriptor(candidate);
            }
            catch (Exception exception) when (exception is not OperationCanceledException)
            {
                DiagnosticTrace.TraceException(nameof(HidDescriptorDiagnosticsCollector), nameof(ReadCollection), exception,
                    "HID descriptor read failed.");
                return WithFailure(failed with { Status = HidDescriptorCollectionStatus.ReadFailed }, exception);
            }

            if (read.VendorId != vendorId || read.ProductId != productId)
            {
                return null;
            }

            return new HidDescriptorCollectionDiagnostic(
                identity.Interface,
                identity.Collection,
                HidDescriptorCollectionStatus.Read)
            {
                UsagePage = HidDescriptorCapsParser.Hex(read.UsagePage),
                Usage = HidDescriptorCapsParser.Hex(read.Usage),
                InputReportByteLength = read.InputReportByteLength,
                OutputReportByteLength = read.OutputReportByteLength,
                FeatureReportByteLength = read.FeatureReportByteLength,
                InputButtonCapCount = read.InputButtonCapCount,
                InputValueCapCount = read.InputValueCapCount,
                InputButtonCaps = read.InputButtonCaps.Take(MaximumCapsPerKind).ToArray(),
                InputValueCaps = read.InputValueCaps.Take(MaximumCapsPerKind).ToArray(),
            };
        }
    }

    private static HidDescriptorCollectionDiagnostic WithFailure(
        HidDescriptorCollectionDiagnostic collection,
        Exception exception) =>
        collection with
        {
            FailureType = exception.GetType().Name,
            Win32Error = (exception as Win32Exception)?.NativeErrorCode,
            NtStatus = exception is HidDescriptorParseException parse
                ? $"0x{unchecked((uint)parse.NtStatus):X8}"
                : null,
        };
}
