using System.IO.Compression;
using System.Text.Json;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

public sealed partial class DiagnosticArchiveProviderTests
{
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task CreateAsync_ExportsDisplayModesAndTheirRawReplies(bool read)
    {
        var runtime = new SnapshotOnlyRuntime(CreateStatus() with
        {
            Capabilities = DeviceCapabilities.Unavailable() with
            {
                GpuModeAccess = read ? DeviceFeatureAccess.ReadOnly : null,
                NativePanelModeAccess = read ? DeviceFeatureAccess.ReadOnly : null,
            },
            GpuMode = read ? new GpuModeReadout(FirmwareGpuMode.AdvancedOptimus, true) : null,
            NativePanelMode = read ? new NativePanelModeReadout(3840, 2400, 240) : null,
        });
        var queries = new FirmwareQueryDiagnostics();
        queries.Record(new RazerCommandSpec(0x0D, 0x8A, new byte[2], 2),
            new HidSessionResult<ReadOnlyMemory<byte>>(default, null) { QueryResponsePayloadHex = "0107" }, DateTimeOffset.UnixEpoch);
        var provider = CreateProvider(runtime, new DiagnosticHistory(), new FixedMetadataSource(), queries);

        DiagnosticArchive result = await provider.CreateAsync(liveReadingsEnabled: false, CancellationToken.None);

        using var archive = new ZipArchive(new MemoryStream(result.ZipBytes), ZipArchiveMode.Read);
        using JsonDocument capabilities = JsonDocument.Parse(await ReadEntryAsync(archive, "capabilities.json"));
        Assert.Equal(read, capabilities.RootElement.GetProperty("display.gpuMode.read").GetBoolean());
        Assert.Equal(read, capabilities.RootElement.GetProperty("display.nativePanelMode.read").GetBoolean());
        string everything = string.Concat(await Task.WhenAll(archive.Entries
            .Select(entry => entry.FullName).ToArray().Select(name => ReadEntryAsync(archive, name))));
        Assert.Contains("0107", everything, StringComparison.Ordinal);
        Assert.Equal(read, everything.Contains("AdvancedOptimus", StringComparison.Ordinal));
        Assert.Equal(read, everything.Contains("3840x2400@240", StringComparison.Ordinal));
    }
}
