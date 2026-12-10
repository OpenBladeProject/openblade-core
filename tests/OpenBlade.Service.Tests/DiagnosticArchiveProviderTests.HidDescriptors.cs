using System.ComponentModel;
using System.IO.Compression;
using System.Text.Json;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

public sealed partial class DiagnosticArchiveProviderTests
{
    [Fact]
    public async Task CreateAsync_WritesHidDescriptorCapsForTheRecognizedModelOnly()
    {
        var runtime = new SnapshotOnlyRuntime(CreateStatus());
        var source = new RecordingHidDescriptorSource(
            (vendorId, productId) => new HidDescriptorDiagnosticReport(
                HidDescriptorDiagnosticStatus.Collected,
                "1532",
                "02C6",
                [
                    new HidDescriptorCollectionDiagnostic("MI_01", "Col02", HidDescriptorCollectionStatus.Read)
                    {
                        UsagePage = "0xFFAB",
                        Usage = "0x0001",
                        InputReportByteLength = 16,
                        OutputReportByteLength = 0,
                        FeatureReportByteLength = 0,
                        InputButtonCapCount = 1,
                        InputValueCapCount = 0,
                        InputButtonCaps =
                        [
                            new HidDescriptorReportCap(2, "0x000C", null, "0x0000", "0x02AB", "0x0000", 0, false, true, 1),
                        ],
                    },
                ])
            {
                MatchedPathCount = 1,
            });
        var provider = CreateProvider(
            runtime,
            new DiagnosticHistory(),
            new FixedMetadataSource("AB"),
            new FirmwareQueryDiagnostics(),
            source);

        DiagnosticArchive result = await provider.CreateAsync(false, CancellationToken.None);

        Assert.Equal([((ushort)0x1532, (ushort)0x02C6)], source.Calls);
        Assert.Equal(0, runtime.HardwareOrMutationCalls);
        using var archive = new ZipArchive(new MemoryStream(result.ZipBytes), ZipArchiveMode.Read);
        using JsonDocument json = JsonDocument.Parse(await ReadEntryAsync(archive, "hid-descriptors.json"));
        JsonElement root = json.RootElement;
        Assert.Equal("Collected", root.GetProperty("status").GetString());
        Assert.Equal("02C6", root.GetProperty("productId").GetString());
        JsonElement collection = Assert.Single(root.GetProperty("collections").EnumerateArray());
        Assert.Equal("MI_01", collection.GetProperty("interface").GetString());
        Assert.Equal("Col02", collection.GetProperty("collection").GetString());
        Assert.Equal("Read", collection.GetProperty("status").GetString());
        Assert.Equal(16, collection.GetProperty("inputReportByteLength").GetInt32());
        JsonElement cap = Assert.Single(collection.GetProperty("inputButtonCaps").EnumerateArray());
        Assert.Equal(2, cap.GetProperty("reportId").GetInt32());
        // The short sensitive token "AB" occurs inside these hex values; the
        // entry must bypass substring redaction or they would be corrupted.
        Assert.Equal("0xFFAB", collection.GetProperty("usagePage").GetString());
        Assert.Equal("0x02AB", cap.GetProperty("usageMaximum").GetString());
        Assert.Equal("0x000C", cap.GetProperty("usagePage").GetString());
    }

    [Fact]
    public async Task CreateAsync_DoesNotEnumerateHidForAnUnrecognizedModel()
    {
        ServiceStatusSnapshot snapshot = CreateStatus();
        var runtime = new SnapshotOnlyRuntime(snapshot with
        {
            Firmware = snapshot.Firmware! with { ModelNumber = "RZ09-9999" },
        });
        var source = new RecordingHidDescriptorSource(
            (_, _) => throw new InvalidOperationException("Must not enumerate."));
        var provider = CreateProvider(
            runtime,
            new DiagnosticHistory(),
            new FixedMetadataSource(),
            new FirmwareQueryDiagnostics(),
            source);

        DiagnosticArchive result = await provider.CreateAsync(false, CancellationToken.None);

        Assert.Empty(source.Calls);
        using var archive = new ZipArchive(new MemoryStream(result.ZipBytes), ZipArchiveMode.Read);
        using JsonDocument json = JsonDocument.Parse(await ReadEntryAsync(archive, "hid-descriptors.json"));
        Assert.Equal("ModelNotRecognized", json.RootElement.GetProperty("status").GetString());
        Assert.Empty(json.RootElement.GetProperty("collections").EnumerateArray());
    }

    [Fact]
    public async Task CreateAsync_KeepsTheExportWhenHidDescriptorCollectionThrows()
    {
        var runtime = new SnapshotOnlyRuntime(CreateStatus());
        var source = new RecordingHidDescriptorSource(
            (_, _) => throw new Win32Exception(31, @"C:\Users\someone\private detail"));
        var provider = CreateProvider(
            runtime,
            new DiagnosticHistory(),
            new FixedMetadataSource(),
            new FirmwareQueryDiagnostics(),
            source);

        DiagnosticArchive result = await provider.CreateAsync(false, CancellationToken.None);

        using var archive = new ZipArchive(new MemoryStream(result.ZipBytes), ZipArchiveMode.Read);
        string content = await ReadEntryAsync(archive, "hid-descriptors.json");
        using JsonDocument json = JsonDocument.Parse(content);
        Assert.Equal("EnumerationFailed", json.RootElement.GetProperty("status").GetString());
        Assert.Equal("Win32Exception", json.RootElement.GetProperty("failureType").GetString());
        Assert.Equal(31, json.RootElement.GetProperty("win32Error").GetInt32());
        Assert.DoesNotContain("someone", content, StringComparison.Ordinal);
        Assert.Single(archive.Entries, entry => entry.FullName == "configuration.json");
    }

    [Fact]
    public async Task CreateAsync_PropagatesCancellationFromHidDescriptorCollection()
    {
        using CancellationTokenSource cancellation = new();
        var runtime = new SnapshotOnlyRuntime(CreateStatus());
        var source = new RecordingHidDescriptorSource((_, _) =>
        {
            cancellation.Cancel();
            throw new OperationCanceledException(cancellation.Token);
        });
        var provider = CreateProvider(
            runtime,
            new DiagnosticHistory(),
            new FixedMetadataSource(),
            new FirmwareQueryDiagnostics(),
            source);

        await Assert.ThrowsAnyAsync<OperationCanceledException>(() =>
            provider.CreateAsync(false, cancellation.Token));
    }

    // Every provider in these tests gets a fake HID source, so no test
    // enumerates the host's real HID devices.
    private static DiagnosticArchiveProvider CreateProvider(
        IServiceControlRuntime runtime,
        DiagnosticHistory history,
        IDiagnosticMetadataSource metadataSource,
        FirmwareQueryDiagnostics? queryDiagnostics = null,
        IHidDescriptorDiagnosticSource? hidDescriptors = null) =>
        new(
            runtime,
            history,
            metadataSource,
            queryDiagnostics ?? FirmwareQueryDiagnostics.Process,
            hidDescriptors ?? new RecordingHidDescriptorSource((vendorId, productId) =>
                new HidDescriptorDiagnosticReport(
                    HidDescriptorDiagnosticStatus.NoMatchingCollections,
                    $"{vendorId:X4}",
                    $"{productId:X4}",
                    [])));

    private sealed class RecordingHidDescriptorSource(
        Func<ushort, ushort, HidDescriptorDiagnosticReport> capture)
        : IHidDescriptorDiagnosticSource
    {
        public List<(ushort VendorId, ushort ProductId)> Calls { get; } = [];

        public HidDescriptorDiagnosticReport Capture(
            ushort vendorId,
            ushort productId,
            CancellationToken cancellationToken)
        {
            Calls.Add((vendorId, productId));
            return capture(vendorId, productId);
        }
    }
}
