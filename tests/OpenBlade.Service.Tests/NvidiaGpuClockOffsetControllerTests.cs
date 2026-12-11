using System.Text;
using OpenBlade.Contracts;
using OpenBlade.Protocol;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

public sealed class NvidiaGpuClockOffsetControllerTests
{
    [Fact]
    public void Query_ReturnsDriverRangesAndCurrentOffsets()
    {
        var api = new FakeNvmlApi
        {
            CoreCurrent = 75,
            MemoryCurrent = 300,
        };

        GpuClockOffsetCapabilities? actual =
            new NvidiaGpuClockOffsetController(api).Query();

        Assert.NotNull(actual);
        Assert.Equal("NVIDIA GeForce RTX 5090 Laptop GPU", actual.DeviceName);
        Assert.Equal(new GpuClockOffsetRange(-1000, 1000, 75), actual.Core);
        Assert.Equal(new GpuClockOffsetRange(-1000, 3000, 150), actual.Memory);
        Assert.Equal(1, api.InitializeCalls);
        Assert.Equal(1, api.ShutdownCalls);
    }

    [Fact]
    public void Query_ReturnsUnavailableWhenNvmlCannotInitialize()
    {
        var api = new FakeNvmlApi { InitializeStatus = 3 };

        GpuClockOffsetCapabilities? actual =
            new NvidiaGpuClockOffsetController(api).Query();

        Assert.Null(actual);
        Assert.Equal(0, api.ShutdownCalls);
    }

    [Fact]
    public void Set_WritesBothOffsetsAndConfirmsReadback()
    {
        var api = new FakeNvmlApi();
        var requested = new GpuClockOffsetSettings(125, 500);

        GpuClockOffsetCapabilities confirmed =
            new NvidiaGpuClockOffsetController(api).Set(requested);

        Assert.Equal(requested, confirmed.Current);
        Assert.Equal(125, api.CoreCurrent);
        Assert.Equal(1000, api.MemoryCurrent);
        Assert.Equal(
            [
                (NvmlClockType.Graphics, 125),
                (NvmlClockType.Memory, 1000),
            ],
            api.Writes);
        Assert.Equal(1, api.ShutdownCalls);
    }

    [Fact]
    public void Set_RejectsOffsetsOutsideDriverRangeWithoutWriting()
    {
        var api = new FakeNvmlApi();

        BladeWriteException error = Assert.Throws<BladeWriteException>(() =>
            new NvidiaGpuClockOffsetController(api).Set(
                new GpuClockOffsetSettings(1001, 0)));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, error.SubmissionState);
        Assert.Empty(api.Writes);
        Assert.Equal(1, api.ShutdownCalls);
    }

    [Fact]
    public void Set_RestoresCoreWhenMemoryWriteFails()
    {
        var api = new FakeNvmlApi
        {
            CoreCurrent = 50,
            MemoryCurrent = 400,
            FailFirstMemoryWrite = true,
        };

        BladeWriteException error = Assert.Throws<BladeWriteException>(() =>
            new NvidiaGpuClockOffsetController(api).Set(
                new GpuClockOffsetSettings(125, 500)));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, error.SubmissionState);
        Assert.Contains("restored", error.Message, StringComparison.OrdinalIgnoreCase);
        Assert.Equal(50, api.CoreCurrent);
        Assert.Equal(400, api.MemoryCurrent);
        Assert.Equal(
            [
                (NvmlClockType.Graphics, 125),
                (NvmlClockType.Memory, 1000),
                (NvmlClockType.Graphics, 50),
                (NvmlClockType.Memory, 400),
            ],
            api.Writes);
        Assert.Equal(1, api.ShutdownCalls);
    }

    [Theory]
    [InlineData(false, false)]
    [InlineData(true, false)]
    [InlineData(false, true)]
    [InlineData(true, true)]
    public void Set_ErrorAfterMutationRestoresOrReportsIndeterminate(
        bool failMemory,
        bool failRestoration)
    {
        NvmlClockType failingType = failMemory
            ? NvmlClockType.Memory
            : NvmlClockType.Graphics;
        var api = new FakeNvmlApi
        {
            CoreCurrent = 50,
            MemoryCurrent = 400,
            FailAfterMutation = failingType,
            FailRestoration = failRestoration,
        };

        BladeWriteException error = Assert.Throws<BladeWriteException>(() =>
            new NvidiaGpuClockOffsetController(api).Set(
                new GpuClockOffsetSettings(125, 500)));

        Assert.Equal(
            failRestoration
                ? WriteSubmissionState.Indeterminate
                : WriteSubmissionState.KnownNotApplied,
            error.SubmissionState);
        Assert.Equal(failRestoration && !failMemory ? 125 : 50, api.CoreCurrent);
        Assert.Equal(failRestoration && failMemory ? 1000 : 400, api.MemoryCurrent);
        Assert.Equal(2, api.Writes.Count(write => write.Type == failingType));
        Assert.Equal(failMemory ? 4 : 2, api.Writes.Count);
        Assert.Equal(1, api.ShutdownCalls);
        if (failRestoration)
        {
            Assert.DoesNotContain("were restored", error.Message, StringComparison.Ordinal);
        }
        else
        {
            Assert.Contains("were restored", error.Message, StringComparison.Ordinal);
        }
    }

    // A driver that refuses every clock-offset write, the restore included, still
    // shows the prior offsets: the fresh readback proves nothing was applied.
    [Fact]
    public void Set_EveryWriteRefused_IsKnownNotAppliedFromTheReadback()
    {
        var api = new FakeNvmlApi
        {
            CoreCurrent = 50,
            MemoryCurrent = 400,
            RefuseEveryWrite = true,
        };

        BladeWriteException error = Assert.Throws<BladeWriteException>(() =>
            new NvidiaGpuClockOffsetController(api).Set(
                new GpuClockOffsetSettings(125, 500)));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, error.SubmissionState);
        Assert.Equal((50, 400), (api.CoreCurrent, api.MemoryCurrent));
        Assert.Equal(
            [
                (NvmlClockType.Graphics, 125),
                (NvmlClockType.Graphics, 50),
            ],
            api.Writes);
        Assert.Equal(1, api.ShutdownCalls);
    }

    // The memory restore is still attempted when the core restore fails, so the
    // driver keeps as little unconfirmed change as possible.
    [Fact]
    public void Set_CoreRestoreRefused_StillRestoresMemory()
    {
        var api = new FakeNvmlApi
        {
            CoreCurrent = 50,
            MemoryCurrent = 400,
            FailAfterMutation = NvmlClockType.Memory,
            RefuseCoreRestore = true,
        };

        BladeWriteException error = Assert.Throws<BladeWriteException>(() =>
            new NvidiaGpuClockOffsetController(api).Set(
                new GpuClockOffsetSettings(125, 500)));

        Assert.Equal(WriteSubmissionState.Indeterminate, error.SubmissionState);
        Assert.Equal((125, 400), (api.CoreCurrent, api.MemoryCurrent));
        Assert.Equal(
            [
                (NvmlClockType.Graphics, 125),
                (NvmlClockType.Memory, 1000),
                (NvmlClockType.Graphics, 50),
                (NvmlClockType.Memory, 400),
            ],
            api.Writes);
    }

    // With no NVIDIA GPU or several, there is no single tuning target.
    [Theory]
    [InlineData(0)]
    [InlineData(2)]
    public void NoSingleGpu_QueryIsUnavailableAndSetRejectsWithoutWrites(int count)
    {
        var api = new FakeNvmlApi { DeviceCount = checked((uint)count) };
        var controller = new NvidiaGpuClockOffsetController(api);

        Assert.Null(controller.Query());
        BladeWriteException error = Assert.Throws<BladeWriteException>(() =>
            controller.Set(new GpuClockOffsetSettings(5, 5)));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, error.SubmissionState);
        Assert.Empty(api.Writes);
        Assert.Equal(2, api.ShutdownCalls);
    }

    [Theory]
    [InlineData(2, 0)]
    [InlineData(1, 3)]
    public void Set_RechecksGpuTargetAfterSuccessfulQuery(int count, int clockOffsetStatus)
    {
        var api = new FakeNvmlApi();
        var controller = new NvidiaGpuClockOffsetController(api);
        Assert.NotNull(controller.Query());
        api.DeviceCount = checked((uint)count);
        api.GetClockOffsetsStatus = clockOffsetStatus;

        BladeWriteException error = Assert.Throws<BladeWriteException>(() =>
            controller.Set(new GpuClockOffsetSettings(5, 5)));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, error.SubmissionState);
        Assert.Empty(api.Writes);
        Assert.Equal(2, api.ShutdownCalls);
        Assert.True(controller.ReadInstalledGpuClockOffsetSupport());
    }

    // Issue #1069: the GPU model is not an admission input. Any single NVIDIA
    // GPU whose driver reports offset ranges is queried and written, laptop or
    // not; the driver's ranges bound the write.
    [Theory]
    [InlineData("NVIDIA GeForce RTX 5060 Laptop GPU")]
    [InlineData("NVIDIA GeForce RTX 5070 Ti Laptop GPU")]
    [InlineData("NVIDIA GeForce RTX 5080 Laptop GPU")]
    [InlineData("NVIDIA GeForce RTX 5090 Laptop GPU")]
    [InlineData("NVIDIA GeForce RTX 4090 Laptop GPU")]
    [InlineData("NVIDIA GeForce RTX 5090")]
    public void AnySingleNvidiaGpu_AdmitsQueryAndWrite(string name)
    {
        var api = new FakeNvmlApi { DeviceName = name };
        var controller = new NvidiaGpuClockOffsetController(api);

        Assert.Equal(name, controller.Query()?.DeviceName);
        Assert.Equal(new GpuClockOffsetSettings(25, 100), controller.Set(new GpuClockOffsetSettings(25, 100)).Current);
        Assert.True(controller.ReadInstalledGpuClockOffsetSupport());
    }

    // NVML's own "not supported" answers refuse the GPU; nothing is written.
    [Theory]
    [InlineData(3)]
    [InlineData(13)]
    public void UnsupportedClockOffsets_QueryIsUnavailableAndSetRejectsWithoutWrites(int status)
    {
        var api = new FakeNvmlApi { GetClockOffsetsStatus = status };
        var controller = new NvidiaGpuClockOffsetController(api);

        Assert.Null(controller.Query());
        BladeWriteException error = Assert.Throws<BladeWriteException>(() =>
            controller.Set(new GpuClockOffsetSettings(5, 5)));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, error.SubmissionState);
        Assert.Empty(api.Writes);
        Assert.False(controller.ReadInstalledGpuClockOffsetSupport());
    }

    // The probe reads the driver's ranges once, never writes, and the service
    // withdraws writable tuning only on NVML's "not supported" answer.
    [Theory]
    [InlineData(0, true)]
    [InlineData(3, false)]
    [InlineData(13, false)]
    public void ReadInstalledGpuClockOffsetSupport_ReportsTheDriverVerdictOnce(
        int clockOffsetStatus,
        bool expected)
    {
        var api = new FakeNvmlApi
        {
            DeviceName = "NVIDIA GeForce RTX 5080 Laptop GPU",
            GetClockOffsetsStatus = clockOffsetStatus,
        };
        var controller = new NvidiaGpuClockOffsetController(api);

        Assert.Equal(expected, controller.ReadInstalledGpuClockOffsetSupport());
        Assert.Equal(expected, controller.ReadInstalledGpuClockOffsetSupport());

        Assert.Equal(1, api.InitializeCalls);
        Assert.Equal(1, api.ShutdownCalls);
        Assert.Empty(api.Writes);
    }

    // No GPU, a second GPU, an NVML failure or any other offset-read failure
    // is not a verdict, and the probe is not repeated on its own.
    [Theory]
    [InlineData(0, 0, 0)]
    [InlineData(2, 0, 0)]
    [InlineData(1, 3, 0)]
    [InlineData(1, 0, 999)]
    public void ReadInstalledGpuClockOffsetSupport_StaysUnknownWithoutADriverVerdict(
        int count,
        int initializeStatus,
        int clockOffsetStatus)
    {
        var api = new FakeNvmlApi
        {
            DeviceCount = checked((uint)count),
            InitializeStatus = initializeStatus,
            GetClockOffsetsStatus = clockOffsetStatus,
        };
        var controller = new NvidiaGpuClockOffsetController(api);

        Assert.Null(controller.ReadInstalledGpuClockOffsetSupport());
        Assert.Null(controller.ReadInstalledGpuClockOffsetSupport());

        Assert.Equal(1, api.InitializeCalls);
        Assert.Empty(api.Writes);
    }

    // Query and Set read the ranges anyway, so they settle the verdict without a
    // separate probe, and a later probe reuses it.
    [Fact]
    public void ReadInstalledGpuClockOffsetSupport_ReusesTheVerdictOfAnEarlierQuery()
    {
        var api = new FakeNvmlApi { GetClockOffsetsStatus = 3 };
        var controller = new NvidiaGpuClockOffsetController(api);

        Assert.Null(controller.Query());
        Assert.False(controller.ReadInstalledGpuClockOffsetSupport());

        Assert.Equal(1, api.InitializeCalls);
    }

    // After the driver reported ranges, a refused read during a later query or
    // write is not proof, so writable tuning is not withdrawn.
    [Fact]
    public void ReadInstalledGpuClockOffsetSupport_ConfirmedSupportSurvivesALaterRefusal()
    {
        var api = new FakeNvmlApi();
        var controller = new NvidiaGpuClockOffsetController(api);
        Assert.NotNull(controller.Query());
        api.GetClockOffsetsStatus = 3;

        Assert.Null(controller.Query());
        Assert.Throws<BladeWriteException>(() => controller.Set(new GpuClockOffsetSettings(5, 5)));

        Assert.True(controller.ReadInstalledGpuClockOffsetSupport());
        Assert.Empty(api.Writes);
    }

    [Fact]
    public void ReadInstalledGpuClockOffsetSupport_ALaterRangeReadClearsARefusal()
    {
        var api = new FakeNvmlApi { GetClockOffsetsStatus = 13 };
        var controller = new NvidiaGpuClockOffsetController(api);
        Assert.False(controller.ReadInstalledGpuClockOffsetSupport());
        api.GetClockOffsetsStatus = 0;

        Assert.NotNull(controller.Query());
        Assert.True(controller.ReadInstalledGpuClockOffsetSupport());
    }

    // An nvml.dll without the offset entry points is the same answer as status 13.
    [Fact]
    public void ReadInstalledGpuClockOffsetSupport_MissingOffsetEntryPointIsARefusal()
    {
        var api = new FakeNvmlApi { MissingClockOffsetEntryPoint = true };
        var controller = new NvidiaGpuClockOffsetController(api);

        Assert.False(controller.ReadInstalledGpuClockOffsetSupport());
        Assert.Null(controller.Query());
        Assert.Throws<BladeWriteException>(() => controller.Set(new GpuClockOffsetSettings(5, 5)));
        Assert.Empty(api.Writes);
    }

    private sealed class FakeNvmlApi : INvidiaNvmlClockOffsetApi
    {
        public int InitializeStatus { get; init; }

        public int InitializeCalls { get; private set; }

        public int ShutdownCalls { get; private set; }

        public uint DeviceCount { get; set; } = 1;

        public string DeviceName { get; set; } = "NVIDIA GeForce RTX 5090 Laptop GPU";

        public int CoreCurrent { get; set; }

        public int MemoryCurrent { get; set; }

        public bool FailFirstMemoryWrite { get; init; }

        public NvmlClockType? FailAfterMutation { get; init; }

        public bool FailRestoration { get; init; }

        public bool RefuseEveryWrite { get; init; }

        public bool RefuseCoreRestore { get; init; }

        public List<(NvmlClockType Type, int Offset)> Writes { get; } = [];

        public int ClockOffsetReads { get; private set; }

        public int GetClockOffsetsStatus { get; set; }

        public bool MissingClockOffsetEntryPoint { get; init; }

        public int Initialize()
        {
            InitializeCalls++;
            return InitializeStatus;
        }

        public int Shutdown()
        {
            ShutdownCalls++;
            return 0;
        }

        public int GetDeviceCount(out uint count)
        {
            count = DeviceCount;
            return 0;
        }

        public int GetDeviceHandleByIndex(uint index, out nint device)
        {
            device = (nint)1;
            return 0;
        }

        public int GetDeviceName(nint device, StringBuilder name, uint length)
        {
            name.Append(DeviceName);
            return 0;
        }

        public int GetClockOffsets(nint device, ref NvmlClockOffset info)
        {
            ClockOffsetReads++;
            if (MissingClockOffsetEntryPoint)
            {
                throw new EntryPointNotFoundException("nvmlDeviceGetClockOffsets");
            }

            if (GetClockOffsetsStatus != 0)
            {
                return GetClockOffsetsStatus;
            }

            if (info.Type == NvmlClockType.Graphics)
            {
                info.MinimumMegahertz = -1000;
                info.MaximumMegahertz = 1000;
                info.CurrentMegahertz = CoreCurrent;
            }
            else
            {
                info.MinimumMegahertz = -2000;
                info.MaximumMegahertz = 6000;
                info.CurrentMegahertz = MemoryCurrent;
            }

            return 0;
        }

        public int SetClockOffsets(nint device, ref NvmlClockOffset info)
        {
            Writes.Add((info.Type, info.CurrentMegahertz));
            if (RefuseEveryWrite)
            {
                return 999;
            }
            NvmlClockType type = info.Type;
            int channelWrites = Writes.Count(write => write.Type == type);
            if (RefuseCoreRestore && type == NvmlClockType.Graphics && channelWrites > 1)
            {
                return 3;
            }
            if (FailRestoration && FailAfterMutation == type && channelWrites > 1)
            {
                return 3;
            }
            if (info.Type == NvmlClockType.Memory
                && FailFirstMemoryWrite
                && Writes.Count(write => write.Type == NvmlClockType.Memory) == 1)
            {
                return 3;
            }

            if (info.Type == NvmlClockType.Graphics)
            {
                CoreCurrent = info.CurrentMegahertz;
            }
            else
            {
                MemoryCurrent = info.CurrentMegahertz;
            }

            return FailAfterMutation == type && channelWrites == 1 ? 3 : 0;
        }
    }
}
