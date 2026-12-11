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

    [Theory]
    [InlineData(0, "NVIDIA GeForce RTX 5090 Laptop GPU")]
    [InlineData(2, "NVIDIA GeForce RTX 5090 Laptop GPU")]
    [InlineData(1, "NVIDIA GeForce RTX 5080 Laptop GPU")]
    public void UnadmittedGpu_QueryIsUnavailableAndSetRejectsWithoutWrites(
        int count,
        string name)
    {
        var api = new FakeNvmlApi
        {
            DeviceCount = checked((uint)count),
            DeviceName = name,
        };
        var controller = new NvidiaGpuClockOffsetController(api);

        Assert.Null(controller.Query());
        BladeWriteException error = Assert.Throws<BladeWriteException>(() =>
            controller.Set(new GpuClockOffsetSettings(5, 5)));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, error.SubmissionState);
        Assert.Empty(api.Writes);
        Assert.Equal(2, api.ShutdownCalls);
    }

    [Theory]
    [InlineData(2, "NVIDIA GeForce RTX 5090 Laptop GPU")]
    [InlineData(1, "NVIDIA GeForce RTX 5080 Laptop GPU")]
    public void Set_RechecksGpuTargetAfterSuccessfulQuery(int count, string name)
    {
        var api = new FakeNvmlApi();
        var controller = new NvidiaGpuClockOffsetController(api);
        Assert.NotNull(controller.Query());
        api.DeviceCount = checked((uint)count);
        api.DeviceName = name;

        BladeWriteException error = Assert.Throws<BladeWriteException>(() =>
            controller.Set(new GpuClockOffsetSettings(5, 5)));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, error.SubmissionState);
        Assert.Empty(api.Writes);
        Assert.Equal(2, api.ShutdownCalls);
    }

    [Theory]
    [InlineData("NVIDIA GeForce RTX 5060 Laptop GPU")]
    [InlineData("NVIDIA GeForce RTX 5070 Laptop GPU")]
    [InlineData("NVIDIA GeForce RTX 5070 Ti Laptop GPU")]
    [InlineData("NVIDIA GeForce RTX 5080 Laptop GPU")]
    [InlineData("NVIDIA GeForce RTX 5090 Laptop GPU")]
    public void LaptopGpuForm_AdmitsQueryAndWrite(string name)
    {
        var api = new FakeNvmlApi { DeviceName = name };
        var controller = new NvidiaGpuClockOffsetController(api, admitNvidiaLaptopGpuForm: true);

        Assert.Equal(name, controller.Query()?.DeviceName);
        Assert.Equal(new GpuClockOffsetSettings(25, 100), controller.Set(new GpuClockOffsetSettings(25, 100)).Current);
    }

    [Theory]
    [InlineData(1, "NVIDIA GeForce RTX 5090")]
    [InlineData(1, "NVIDIA GeForce RTX 5090 Ti")]
    [InlineData(1, "AMD Radeon RX 7900 Laptop GPU")]
    [InlineData(1, "Intel Arc A770 Laptop GPU")]
    [InlineData(1, "NVIDIA GeForce RTX  Laptop GPU")]
    [InlineData(1, "NVIDIA GeForce RTX 5070 Laptop GPU extra")]
    [InlineData(1, "")]
    [InlineData(2, "NVIDIA GeForce RTX 5070 Laptop GPU")]
    public void LaptopGpuForm_RefusesOtherNamesAndMultipleGpusWithoutWrites(int count, string name)
    {
        var api = new FakeNvmlApi { DeviceCount = checked((uint)count), DeviceName = name };
        var controller = new NvidiaGpuClockOffsetController(api, admitNvidiaLaptopGpuForm: true);

        Assert.Null(controller.Query());
        BladeWriteException error = Assert.Throws<BladeWriteException>(() =>
            controller.Set(new GpuClockOffsetSettings(5, 5)));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, error.SubmissionState);
        Assert.Empty(api.Writes);
    }

    [Fact]
    public void LaptopGpuForm_RechecksNameAfterSuccessfulQuery()
    {
        var api = new FakeNvmlApi { DeviceName = "NVIDIA GeForce RTX 5070 Laptop GPU" };
        var controller = new NvidiaGpuClockOffsetController(api, admitNvidiaLaptopGpuForm: true);
        Assert.NotNull(controller.Query());
        api.DeviceName = "NVIDIA GeForce RTX 5090";

        Assert.Throws<BladeWriteException>(() => controller.Set(new GpuClockOffsetSettings(5, 5)));
        Assert.Empty(api.Writes);
    }

    // The form is an ordinal, whole-string match of ASCII words separated by
    // single spaces. Older RTX laptop names also match, which the single-GPU,
    // exact-laptop admission bounds.
    [Theory]
    [InlineData("NVIDIA GeForce RTX 5090 Laptop GPU", true)]
    [InlineData("NVIDIA GeForce RTX 5070 Ti Laptop GPU", true)]
    [InlineData("NVIDIA GeForce RTX 4090 Laptop GPU", true)]
    [InlineData("NVIDIA GeForce RTX 3080 Ti Laptop GPU", true)]
    [InlineData("NVIDIA GeForce RTX Laptop GPU Laptop GPU", true)]
    [InlineData("NVIDIA GeForce RTX 5090 Laptop GPU\n", false)]
    [InlineData("NVIDIA GeForce RTX 5090 Laptop GPU ", false)]
    [InlineData(" NVIDIA GeForce RTX 5090 Laptop GPU", false)]
    [InlineData("NVIDIA GeForce RTX Laptop GPU", false)]
    [InlineData("NVIDIA GeForce RTX 5070\tTi Laptop GPU", false)]
    [InlineData("NVIDIA GeForce RTX 5070  Ti Laptop GPU", false)]
    [InlineData("nvidia geforce rtx 5070 laptop gpu", false)]
    [InlineData("NVIDIA GeForce RTX ５０７０ Laptop GPU", false)]
    [InlineData("NVIDIA GeForce GTX 1650 Laptop GPU", false)]
    [InlineData("NVIDIA RTX 5000 Ada Generation Laptop GPU", false)]
    [InlineData("NVIDIA GeForce RTX 5090", false)]
    [InlineData("NVIDIA GeForce RTX 5070 Laptop GPU\0", false)]
    [InlineData("X NVIDIA GeForce RTX 5070 Laptop GPU", false)]
    [InlineData("NVIDIA GeForce RTX 5070-Ti Laptop GPU", false)]
    public void LaptopGpuForm_NamePredicateIsExact(string name, bool expected)
    {
        Assert.Equal(expected, NvidiaGpuClockOffsetController.IsAdmittedDeviceName(name, admitNvidiaLaptopGpuForm: true));
        Assert.Equal(
            name == "NVIDIA GeForce RTX 5090 Laptop GPU",
            NvidiaGpuClockOffsetController.IsAdmittedDeviceName(name, admitNvidiaLaptopGpuForm: false));
    }

    [Theory]
    [InlineData("NVIDIA GeForce RTX 5070 Ti Laptop GPU")]
    [InlineData("NVIDIA GeForce RTX 5080 Laptop GPU")]
    public void DefaultController_StillAdmitsOnlyTheValidatedRtx5090LaptopGpu(string name)
    {
        var api = new FakeNvmlApi { DeviceName = name };

        Assert.Null(new NvidiaGpuClockOffsetController(api).Query());
        Assert.Null(new NvidiaGpuClockOffsetController(api, admitNvidiaLaptopGpuForm: false).Query());
        Assert.Empty(api.Writes);
    }

    // Issue #1069: an RTX 5080 RZ09-0528 is refused by the exact RTX 5090 pin.
    // The identity probe reports that from the GPU name alone, without touching
    // offsets, so the service can withdraw writable tuning for that variant.
    [Theory]
    [InlineData("NVIDIA GeForce RTX 5090 Laptop GPU", false, true)]
    [InlineData("NVIDIA GeForce RTX 5080 Laptop GPU", false, false)]
    [InlineData("NVIDIA GeForce RTX 5070 Ti Laptop GPU", false, false)]
    [InlineData("NVIDIA GeForce RTX 5080 Laptop GPU", true, true)]
    [InlineData("NVIDIA GeForce RTX 5090", true, false)]
    public void ReadInstalledGpuAdmission_ReportsTheNameVerdictWithoutReadingOffsets(
        string name,
        bool admitLaptopForm,
        bool expected)
    {
        var api = new FakeNvmlApi { DeviceName = name };
        var controller = new NvidiaGpuClockOffsetController(api, admitLaptopForm);

        Assert.Equal(expected, controller.ReadInstalledGpuAdmission());
        Assert.Equal(expected, controller.ReadInstalledGpuAdmission());

        Assert.Equal(1, api.InitializeCalls);
        Assert.Equal(1, api.ShutdownCalls);
        Assert.Equal(0, api.ClockOffsetReads);
        Assert.Empty(api.Writes);
    }

    // Only a single NVIDIA GPU's name is a verdict. No GPU, a second GPU or an
    // NVML failure stays unknown, and the probe is not repeated on its own.
    [Theory]
    [InlineData(0, 0)]
    [InlineData(2, 0)]
    [InlineData(1, 3)]
    public void ReadInstalledGpuAdmission_StaysUnknownWithoutOneReadableGpuName(
        int count,
        int initializeStatus)
    {
        var api = new FakeNvmlApi
        {
            DeviceCount = checked((uint)count),
            InitializeStatus = initializeStatus,
        };
        var controller = new NvidiaGpuClockOffsetController(api);

        Assert.Null(controller.ReadInstalledGpuAdmission());
        Assert.Null(controller.ReadInstalledGpuAdmission());

        Assert.Equal(1, api.InitializeCalls);
        Assert.Equal(0, api.ClockOffsetReads);
    }

    // Query and Set read the name anyway, so they settle the verdict without a
    // separate probe, and a later probe reuses it.
    [Fact]
    public void ReadInstalledGpuAdmission_ReusesTheVerdictOfAnEarlierQuery()
    {
        var api = new FakeNvmlApi { DeviceName = "NVIDIA GeForce RTX 5080 Laptop GPU" };
        var controller = new NvidiaGpuClockOffsetController(api);

        Assert.Null(controller.Query());
        Assert.False(controller.ReadInstalledGpuAdmission());

        Assert.Equal(1, api.InitializeCalls);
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
