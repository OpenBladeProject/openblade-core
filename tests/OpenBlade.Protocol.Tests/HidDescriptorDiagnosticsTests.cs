using System.Buffers.Binary;
using System.ComponentModel;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text.Json;
using System.Text.Json.Serialization;
using Microsoft.Win32.SafeHandles;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

public sealed class HidDescriptorDiagnosticsTests
{
    private const string KeyboardPath =
        @"\\?\HID#VID_1532&PID_0270&MI_00#8&1f2e3d4c&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
    private const string ConsumerPath =
        @"\\?\hid#vid_1532&pid_0270&mi_01&col02#8&serialish99&0&0001#{4d1e55b2-f16f-11cf-88cb-001111000030}";
    private const string ControlPath =
        @"\\?\hid#vid_1532&pid_0270&mi_02#8&abcdef01&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
    private const string OtherModelPath =
        @"\\?\hid#vid_1532&pid_02e0&mi_00#8&11111111&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
    private const string OtherVendorPath =
        @"\\?\hid#vid_046d&pid_c52b&mi_02&col01#8&22222222&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";

    [Theory]
    [InlineData(KeyboardPath, 0x1532, 0x0270, "MI_00", null)]
    [InlineData(ConsumerPath, 0x1532, 0x0270, "MI_01", "Col02")]
    [InlineData(@"\\?\hid#vid_1532&pid_0270#7&deadbeef&0&0000#{guid}", 0x1532, 0x0270, null, null)]
    [InlineData(@"\\?\hid#vid_1532&pid_0270&col0a#7&deadbeef&0&0000#{guid}", 0x1532, 0x0270, null, "Col0A")]
    public void PathParser_ReturnsOnlyHardwareIdTokens(
        string path,
        int vendorId,
        int productId,
        string? expectedInterface,
        string? expectedCollection)
    {
        Assert.True(HidDevicePathIdentityParser.TryParse(path, out HidDevicePathIdentity identity));

        Assert.Equal(
            new HidDevicePathIdentity(
                (ushort)vendorId,
                (ushort)productId,
                expectedInterface,
                expectedCollection),
            identity);
    }

    [Theory]
    [InlineData(null)]
    [InlineData("")]
    [InlineData(@"\\?\usb#vid_1532&pid_0270#serial#{guid}")]
    [InlineData(@"\\?\hid#{00001124-0000-1000-8000-00805f9b34fb}_vid&00021532_pid&0270#9&x#{guid}")]
    [InlineData(@"\\?\hid#vid_1532&pid_0270&mi_00&secret_value#8&x#{guid}")]
    [InlineData(@"\\?\hid#vid_1532&pid_0270")]
    public void PathParser_RejectsOtherShapes(string? path)
    {
        Assert.False(HidDevicePathIdentityParser.TryParse(path, out _));
    }

    [Fact]
    public void CapsParser_DecodesButtonCapsRangesAndSingleUsages()
    {
        byte[] buffer = new byte[2 * HidDescriptorCapsParser.CapsStructureSize];
        WriteCommon(buffer.AsSpan(0, 72), usagePage: 0x07, reportId: 0, bitField: 0x02, isRange: true, first: 0xE0, second: 0xE7);
        BinaryPrimitives.WriteUInt16LittleEndian(buffer.AsSpan(16), 8);
        WriteCommon(buffer.AsSpan(72, 72), usagePage: 0x0C, reportId: 2, bitField: 0x00, isRange: false, first: 0xE9, second: 0);
        BinaryPrimitives.WriteUInt16LittleEndian(buffer.AsSpan(72 + 16), 1);
        buffer[72 + 3] = 1;

        IReadOnlyList<HidDescriptorReportCap> caps =
            HidDescriptorCapsParser.ParseButtonCaps(buffer, count: 2, maximum: 128);

        Assert.Equal(
            [
                new HidDescriptorReportCap(0, "0x0007", null, "0x00E0", "0x00E7", "0x0002", 0, false, true, 8),
                new HidDescriptorReportCap(2, "0x000C", "0x00E9", null, null, "0x0000", 0, true, true, 1),
            ],
            caps);
        Assert.All(caps, cap => Assert.Null(cap.BitSize));
    }

    [Fact]
    public void CapsParser_DecodesValueCapsGeometryAndSignedLogicalRange()
    {
        byte[] buffer = new byte[HidDescriptorCapsParser.CapsStructureSize];
        WriteCommon(buffer, usagePage: 0x07, reportId: 4, bitField: 0x00, isRange: true, first: 0x00, second: 0xFF);
        buffer[16] = 1;
        BinaryPrimitives.WriteUInt16LittleEndian(buffer.AsSpan(18), 8);
        BinaryPrimitives.WriteUInt16LittleEndian(buffer.AsSpan(20), 15);
        BinaryPrimitives.WriteInt32LittleEndian(buffer.AsSpan(40), -127);
        BinaryPrimitives.WriteInt32LittleEndian(buffer.AsSpan(44), 255);

        HidDescriptorReportCap cap = Assert.Single(
            HidDescriptorCapsParser.ParseValueCaps(buffer, count: 1, maximum: 128));

        Assert.Equal(4, cap.ReportId);
        Assert.Equal("0x0007", cap.UsagePage);
        Assert.Equal(("0x0000", "0x00FF"), (cap.UsageMinimum, cap.UsageMaximum));
        Assert.Null(cap.Usage);
        Assert.Equal(15, cap.ReportCount);
        Assert.Equal(8, cap.BitSize);
        Assert.Equal(-127, cap.LogicalMinimum);
        Assert.Equal(255, cap.LogicalMaximum);
        Assert.True(cap.HasNull);
    }

    [Fact]
    public void CapsParser_BoundsEntriesAndRejectsShortBuffers()
    {
        byte[] buffer = new byte[3 * HidDescriptorCapsParser.CapsStructureSize];

        Assert.Equal(2, HidDescriptorCapsParser.ParseButtonCaps(buffer, count: 3, maximum: 2).Count);
        Assert.Throws<ArgumentException>(() =>
            HidDescriptorCapsParser.ParseValueCaps(buffer, count: 4, maximum: 128));
    }

    [Fact]
    public void Collect_ReadsOnlyExactModelCollectionsWithZeroAccessAndNoPathData()
    {
        FakeDescriptorNative native = new();
        native.Paths.AddRange([OtherVendorPath, ConsumerPath, OtherModelPath, KeyboardPath]);
        native.Reads[KeyboardPath] = Read(usagePage: 0x01, usage: 0x06, input: 9, output: 2, feature: 0);
        native.Reads[ConsumerPath] = Read(usagePage: 0x0C, usage: 0x01, input: 3, output: 0, feature: 0);

        HidDescriptorDiagnosticReport report = HidDescriptorDiagnosticsCollector.Collect(
            native,
            0x1532,
            0x0270,
            CancellationToken.None);

        Assert.Equal(HidDescriptorDiagnosticStatus.Collected, report.Status);
        Assert.Equal(("1532", "0270"), (report.VendorId, report.ProductId));
        Assert.Equal(2, report.MatchedPathCount);
        Assert.Equal([ConsumerPath, KeyboardPath], native.Opened);
        Assert.All(native.OpenParameters, parameters => Assert.Equal(
            new HidOpenParameters(DesiredAccess: 0, ShareMode: 3, CreationDisposition: 3, FlagsAndAttributes: 0, Inheritable: false),
            parameters));
        Assert.Equal(2, native.Disposed);
        Assert.Collection(
            report.Collections,
            keyboard =>
            {
                Assert.Equal(("MI_00", null), (keyboard.Interface, keyboard.Collection));
                Assert.Equal(HidDescriptorCollectionStatus.Read, keyboard.Status);
                Assert.Equal(("0x0001", "0x0006"), (keyboard.UsagePage, keyboard.Usage));
                Assert.Equal((9, 2, 0), (keyboard.InputReportByteLength, keyboard.OutputReportByteLength, keyboard.FeatureReportByteLength));
                Assert.Single(keyboard.InputButtonCaps);
            },
            consumer =>
            {
                Assert.Equal(("MI_01", "Col02"), (consumer.Interface, consumer.Collection));
                Assert.Equal(3, consumer.InputReportByteLength);
            });

        string json = Serialize(report);
        foreach (string fragment in new[] { "1f2e3d4c", "serialish99", "4d1e55b2", "\\\\?", "hid#", "8&" })
        {
            Assert.DoesNotContain(fragment, json, StringComparison.OrdinalIgnoreCase);
        }
    }

    [Fact]
    public void Collect_ReportsEnumerationFailureWithoutOpening()
    {
        FakeDescriptorNative native = new() { EnumerationFailure = new Win32Exception(5) };

        HidDescriptorDiagnosticReport report = HidDescriptorDiagnosticsCollector.Collect(
            native,
            0x1532,
            0x0270,
            CancellationToken.None);

        Assert.Equal(HidDescriptorDiagnosticStatus.EnumerationFailed, report.Status);
        Assert.Equal(5, report.Win32Error);
        Assert.Equal(nameof(Win32Exception), report.FailureType);
        Assert.Empty(report.Collections);
        Assert.Empty(native.Opened);
    }

    [Fact]
    public void Collect_RecordsCollectionsThatDisappearAndKeepsTheRest()
    {
        FakeDescriptorNative native = new();
        native.Paths.AddRange([KeyboardPath, ConsumerPath, ControlPath]);
        native.OpenErrors[KeyboardPath] = 2;
        native.ReadFailures[ConsumerPath] = new Win32Exception(1167);
        native.Reads[ControlPath] = Read(usagePage: 0xFF00, usage: 0x02, input: 0, output: 0, feature: 91);

        HidDescriptorDiagnosticReport report = HidDescriptorDiagnosticsCollector.Collect(
            native,
            0x1532,
            0x0270,
            CancellationToken.None);

        Assert.Equal(HidDescriptorDiagnosticStatus.Collected, report.Status);
        Assert.Collection(
            report.Collections,
            vanishedBeforeOpen =>
            {
                Assert.Equal("MI_00", vanishedBeforeOpen.Interface);
                Assert.Equal(HidDescriptorCollectionStatus.OpenFailed, vanishedBeforeOpen.Status);
                Assert.Equal(2, vanishedBeforeOpen.Win32Error);
                Assert.Null(vanishedBeforeOpen.UsagePage);
            },
            vanishedDuringRead =>
            {
                Assert.Equal(("MI_01", "Col02"), (vanishedDuringRead.Interface, vanishedDuringRead.Collection));
                Assert.Equal(HidDescriptorCollectionStatus.ReadFailed, vanishedDuringRead.Status);
                Assert.Equal(1167, vanishedDuringRead.Win32Error);
                Assert.Null(vanishedDuringRead.InputReportByteLength);
            },
            control =>
            {
                Assert.Equal(HidDescriptorCollectionStatus.Read, control.Status);
                Assert.Equal(91, control.FeatureReportByteLength);
            });
        Assert.Equal(2, native.Disposed);
    }

    [Fact]
    public void Collect_RecordsDescriptorParseStatusAndThrownOpenFailures()
    {
        FakeDescriptorNative native = new();
        native.Paths.AddRange([KeyboardPath, ConsumerPath]);
        native.OpenThrows[KeyboardPath] = new IOException("gone");
        native.ReadFailures[ConsumerPath] = new HidDescriptorParseException("HidP_GetCaps", unchecked((int)0xC0110001));

        HidDescriptorDiagnosticReport report = HidDescriptorDiagnosticsCollector.Collect(
            native,
            0x1532,
            0x0270,
            CancellationToken.None);

        Assert.Equal(nameof(IOException), report.Collections[0].FailureType);
        Assert.Null(report.Collections[0].Win32Error);
        Assert.Equal("0xC0110001", report.Collections[1].NtStatus);
        Assert.DoesNotContain("gone", Serialize(report), StringComparison.Ordinal);
    }

    [Fact]
    public void Collect_DropsIdentityMismatchAndReportsNoMatchingCollections()
    {
        FakeDescriptorNative native = new();
        native.Paths.AddRange([KeyboardPath, OtherModelPath]);
        native.Reads[KeyboardPath] = Read(0x01, 0x06, 9, 2, 0) with { ProductId = 0x02E0 };

        HidDescriptorDiagnosticReport report = HidDescriptorDiagnosticsCollector.Collect(
            native,
            0x1532,
            0x0270,
            CancellationToken.None);

        Assert.Equal(HidDescriptorDiagnosticStatus.NoMatchingCollections, report.Status);
        Assert.Equal(1, report.IdentityMismatchCount);
        Assert.Empty(report.Collections);
        Assert.Equal([KeyboardPath], native.Opened);
    }

    [Fact]
    public void Collect_BoundsCollectionsAndCaps()
    {
        FakeDescriptorNative native = new();
        for (int index = 0; index < HidDescriptorDiagnosticsCollector.MaximumCollections + 3; index++)
        {
            string path = $@"\\?\hid#vid_1532&pid_0270&mi_00&col{index & 0xFF:x2}#8&x{index}&0&0000#{{guid}}";
            native.Paths.Add(path);
            HidDescriptorReportCap cap = new(1, "0x0001", "0x0001", null, null, "0x0002", 0, false, true, 1);
            native.Reads[path] = Read(0x01, 0x06, 9, 0, 0) with
            {
                InputButtonCapCount = 500,
                InputButtonCaps = Enumerable.Repeat(cap, 200).ToArray(),
            };
        }

        HidDescriptorDiagnosticReport report = HidDescriptorDiagnosticsCollector.Collect(
            native,
            0x1532,
            0x0270,
            CancellationToken.None);

        Assert.True(report.CollectionsTruncated);
        Assert.Equal(HidDescriptorDiagnosticsCollector.MaximumCollections + 3, report.MatchedPathCount);
        Assert.Equal(HidDescriptorDiagnosticsCollector.MaximumCollections, report.Collections.Count);
        Assert.Equal(HidDescriptorDiagnosticsCollector.MaximumCollections, native.Opened.Count);
        Assert.All(report.Collections, collection =>
        {
            Assert.Equal(500, collection.InputButtonCapCount);
            Assert.Equal(HidDescriptorDiagnosticsCollector.MaximumCapsPerKind, collection.InputButtonCaps.Count);
        });
    }

    [Fact]
    public void Collect_ObservesCancellationBetweenCollections()
    {
        using CancellationTokenSource source = new();
        FakeDescriptorNative native = new();
        native.Paths.AddRange([KeyboardPath, ConsumerPath]);
        native.Reads[KeyboardPath] = Read(0x01, 0x06, 9, 2, 0);
        native.OnRead = source.Cancel;

        Assert.Throws<OperationCanceledException>(() => HidDescriptorDiagnosticsCollector.Collect(
            native,
            0x1532,
            0x0270,
            source.Token));
        Assert.Equal([KeyboardPath], native.Opened);
        Assert.Equal(1, native.Disposed);
    }

    [Fact]
    public void NativeLayouts_MatchHidpiHeader()
    {
        // HIDP_CAPS is 64 bytes; HIDP_BUTTON_CAPS and HIDP_VALUE_CAPS are 72,
        // with the usage union at offset 56 (hidpi.h).
        Type caps = typeof(WindowsHidNative).GetNestedType("HidCaps", BindingFlags.NonPublic)!;
        Assert.Equal(64, Marshal.SizeOf(caps));
        Assert.Equal(4, (int)Marshal.OffsetOf(caps, "InputReportByteLength"));
        Assert.Equal(6, (int)Marshal.OffsetOf(caps, "OutputReportByteLength"));
        Assert.Equal(8, (int)Marshal.OffsetOf(caps, "FeatureReportByteLength"));
        Assert.Equal(46, (int)Marshal.OffsetOf(caps, "NumberInputButtonCaps"));
        Assert.Equal(48, (int)Marshal.OffsetOf(caps, "NumberInputValueCaps"));
        Assert.Equal(72, HidDescriptorCapsParser.CapsStructureSize);
    }

    private static void WriteCommon(
        Span<byte> entry,
        ushort usagePage,
        byte reportId,
        ushort bitField,
        bool isRange,
        ushort first,
        ushort second)
    {
        BinaryPrimitives.WriteUInt16LittleEndian(entry, usagePage);
        entry[2] = reportId;
        BinaryPrimitives.WriteUInt16LittleEndian(entry[4..], bitField);
        entry[12] = isRange ? (byte)1 : (byte)0;
        entry[15] = 1;
        BinaryPrimitives.WriteUInt16LittleEndian(entry[56..], first);
        BinaryPrimitives.WriteUInt16LittleEndian(entry[58..], second);
    }

    private static HidDescriptorRead Read(
        ushort usagePage,
        ushort usage,
        ushort input,
        ushort output,
        ushort feature) =>
        new(
            0x1532,
            0x0270,
            usagePage,
            usage,
            input,
            output,
            feature,
            1,
            [new HidDescriptorReportCap(0, "0x0007", null, "0x00E0", "0x00E7", "0x0002", 0, false, true, 8)],
            0,
            []);

    private static string Serialize(HidDescriptorDiagnosticReport report) =>
        JsonSerializer.Serialize(
            report,
            new JsonSerializerOptions
            {
                PropertyNamingPolicy = JsonNamingPolicy.CamelCase,
                Converters = { new JsonStringEnumConverter() },
            });

    private sealed class FakeDescriptorNative : IHidDescriptorNative
    {
        public List<string> Paths { get; } = [];
        public Dictionary<string, HidDescriptorRead> Reads { get; } = [];
        public Dictionary<string, int> OpenErrors { get; } = [];
        public Dictionary<string, Exception> OpenThrows { get; } = [];
        public Dictionary<string, Exception> ReadFailures { get; } = [];
        public List<string> Opened { get; } = [];
        public List<HidOpenParameters> OpenParameters { get; } = [];
        public Exception? EnumerationFailure { get; init; }
        public Action? OnRead { get; set; }
        public int Disposed { get; private set; }
        private readonly Dictionary<SafeFileHandle, string> handles = [];

        public IReadOnlyList<string> EnumerateDevicePaths() =>
            EnumerationFailure is null ? Paths.ToArray() : throw EnumerationFailure;

        public HidCandidateOpenResult TryOpen(string path, HidOpenParameters parameters)
        {
            Opened.Add(path);
            OpenParameters.Add(parameters);
            if (OpenThrows.TryGetValue(path, out Exception? thrown))
            {
                throw thrown;
            }

            if (OpenErrors.TryGetValue(path, out int error))
            {
                return new HidCandidateOpenResult(null, error);
            }

            SafeFileHandle handle = new(new IntPtr(handles.Count + 1), ownsHandle: false);
            handles[handle] = path;
            return new HidCandidateOpenResult(
                new OpenedCandidateHandle(handle, () => Disposed++),
                null);
        }

        public HidDescriptorRead ReadDescriptor(OpenedCandidateHandle handle)
        {
            string path = handles[handle.FileHandle];
            OnRead?.Invoke();
            if (ReadFailures.TryGetValue(path, out Exception? failure))
            {
                throw failure;
            }

            return Reads[path];
        }
    }
}
