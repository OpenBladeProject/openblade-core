using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

public sealed partial class SourceReviewedBladeModelTests
{
    // Every model on this path that offers Custom, whichever Synapse generation it came from.
    public static TheoryData<int> CustomProducts => [.. ExperimentalBladeModels.All
        .Where(model => ExperimentalBladePort.CreateCustomCapabilities(model).AllowedCombinations.Count > 0)
        .Select(model => (int)model.ProductId)];

    [Fact]
    public void CustomGpuBoost_IsOfferedOnlyWhereThePageListsItWithEveryPair()
    {
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All)
        {
            IReadOnlySet<CustomPerformanceCombination> allowed =
                ExperimentalBladePort.CreateCustomCapabilities(model).AllowedCombinations;
            bool listed = model.ProductId is 0x02C7 or 0x02E1;
            Assert.Equal(listed, allowed.Any(item => item.Gpu == CustomPerformanceLevel.Boost));
            Assert.Equal(listed, allowed.Count == 16);
            Assert.Equal(listed, ExperimentalBladeModels.FeatureEvidenceFor(model)
                .Any(item => item.Feature == "PerformanceAndCustomLevels0To3"));
        }
    }

    // Synapse offers Max for the CPU and the GPU on these models, so either can be stored
    // while another preset is active.
    [Theory]
    [InlineData(0x02C7, 3, 3)]
    [InlineData(0x02C7, 3, 0)]
    [InlineData(0x02C7, 0, 3)]
    [InlineData(0x02E1, 3, 3)]
    public async Task StoredSynapseMaxLevels_DoNotBlockEnteringCustom(int product, byte cpu, byte gpu)
    {
        var session = new Session { Mode = 2, Cpu = cpu, Gpu = gpu };
        await using var port = Create(product, session);

        await port.SetCustomPerformanceAsync(CustomPerformanceSettings.Default, default);

        Assert.Equal((4, 1, 2), ((int)session.Mode, (int)session.Cpu, (int)session.Gpu));
        AssertFreshAdapterBeforeSetters(session);
    }

    [Theory]
    [InlineData(0x02C7)]
    [InlineData(0x02E1)]
    public async Task CustomBoostLevels_AreReadSetAndLeft(int product)
    {
        var session = new Session { Mode = 4, Cpu = 3, Gpu = 3 };
        await using var port = Create(product, session);
        var boost = new CustomPerformanceSettings(CustomPerformanceLevel.Boost, CustomPerformanceLevel.Boost);
        Assert.Equal(boost, (await port.QueryPerformanceFanStateAsync(default)).CustomPerformance);

        await port.SetPerformanceAsync(PerformancePreset.Balanced, default);
        Assert.Equal((byte)0, session.Mode);

        (session.Cpu, session.Gpu) = (0, 0);
        await port.SetCustomPerformanceAsync(boost, default);
        Assert.Equal((4, 3, 3), ((int)session.Mode, (int)session.Cpu, (int)session.Gpu));
        AssertFreshAdapterBeforeSetters(session);
    }

    [Theory]
    [InlineData(0x02B8)]
    [InlineData(0x02B7)]
    public async Task OtherModels_StillRefuseAStoredOrRequestedGpuBoost(int product)
    {
        var session = new Session { Mode = 0, Gpu = 3 };
        await using var port = Create(product, session);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(CustomPerformanceSettings.Default, default));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetCustomPerformanceAsync(
            new(CustomPerformanceLevel.High, CustomPerformanceLevel.Boost), default));

        Assert.DoesNotContain(session.Commands, command => command.ClassId == 0x0D && command.CommandId < 0x80);
    }

    // Synapse can store a pair this model does not offer in OpenBlade: Boost where OpenBlade
    // does not offer it, or High/High on 029D, 02C5 and 0255. No model may refuse Custom over that.
    public static TheoryData<int, byte, byte> StorablePairs
    {
        get
        {
            var data = new TheoryData<int, byte, byte>();
            foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All)
            {
                CustomPerformanceLevel[] gpuLevels = [.. ExperimentalBladePort.CreateCustomCapabilities(model)
                    .AllowedCombinations.Select(pair => pair.Gpu).Distinct().Order()];
                for (byte cpu = 0; cpu <= 4; cpu++)
                {
                    foreach (CustomPerformanceLevel gpu in gpuLevels) { data.Add(model.ProductId, cpu, (byte)gpu); }
                }
            }
            return data;
        }
    }

    [Theory]
    [MemberData(nameof(StorablePairs))]
    public async Task EveryPairSynapseCanStore_LeavesCustomUsable(int product, byte cpu, byte gpu)
    {
        CustomPerformanceCapabilities offered = ExperimentalBladePort.CreateCustomCapabilities(Model(product));
        bool known = offered.AllowedCombinations.Contains(new((CustomPerformanceLevel)cpu, (CustomPerformanceLevel)gpu));
        var session = new Session { Mode = 0, Cpu = cpu, Gpu = gpu, EchoThermalAck = product == 0x029D };
        await using var port = Create(product, session);

        await port.SetCustomPerformanceAsync(CustomPerformanceSettings.Default, default);
        Assert.Equal((4, 1, 2), ((int)session.Mode, (int)session.Cpu, (int)session.Gpu));

        (session.Cpu, session.Gpu) = (cpu, gpu);
        CustomPerformanceSettings? read = (await port.QueryPerformanceFanStateAsync(default)).CustomPerformance;
        Assert.Equal(known ? new((CustomPerformanceLevel)cpu, (CustomPerformanceLevel)gpu) : null, read);
        await port.SetCustomPerformanceAsync(new(CustomPerformanceLevel.Low, CustomPerformanceLevel.Low), default);
        Assert.Equal((4, 0, 0), ((int)session.Mode, (int)session.Cpu, (int)session.Gpu));

        (session.Cpu, session.Gpu) = (cpu, gpu);
        await port.SetPerformanceAsync(PerformancePreset.Balanced, default);
        Assert.Equal((byte)0, session.Mode);
        Assert.All(session.Commands.Where(command => command.ClassId == 0x0D && command.CommandId == 0x07),
            command => Assert.InRange(command.Arguments.Span[2], (byte)0, (byte)2));
        AssertFreshAdapterBeforeSetters(session);
    }

    // Synapse stores CPU level 4 while its overclocking option is on and replaces it with
    // the requested level directly. The first level write must replace it, on every model.
    [Theory]
    [MemberData(nameof(CustomProducts))]
    public async Task StoredSynapseOverclockLevel_IsReplacedWhenEnteringCustom(int product)
    {
        var session = new Session { Mode = 0, Cpu = 4, Gpu = 2, EchoThermalAck = product == 0x029D };
        await using var port = Create(product, session);
        var requested = new CustomPerformanceSettings(CustomPerformanceLevel.High, CustomPerformanceLevel.Low);

        await port.SetCustomPerformanceAsync(requested, default);

        Assert.Equal((4, 2, 0), ((int)session.Mode, (int)session.Cpu, (int)session.Gpu));
        byte[][] levels = [.. session.Commands.Where(command => command.ClassId == 0x0D && command.CommandId == 0x07)
            .Select(command => command.Arguments.ToArray())];
        Assert.Equal((byte)1, levels[0][1]);
        Assert.All(levels, level => Assert.InRange(level[2], (byte)0, (byte)3));
        Assert.Equal(requested, (await port.QueryPerformanceFanStateAsync(default)).CustomPerformance);
        AssertFreshAdapterBeforeSetters(session);
    }

    [Theory]
    [MemberData(nameof(CustomProducts))]
    public async Task ActiveSynapseOverclockLevel_CanBeReplacedOrLeftButIsNeverReportedAsALevel(int product)
    {
        var session = new Session { Mode = 4, Cpu = 4, Gpu = 1, EchoThermalAck = product == 0x029D };
        await using var port = Create(product, session);
        ProductionPerformanceFanState active = await port.QueryPerformanceFanStateAsync(default);
        Assert.Equal((PerformancePreset.Custom, FanMode.Automatic), (active.Performance, active.Fans));
        Assert.Null(active.CustomPerformance);

        await port.SetCustomPerformanceAsync(
            new(CustomPerformanceLevel.Medium, CustomPerformanceLevel.Medium), default);
        Assert.Equal((4, 1, 1), ((int)session.Mode, (int)session.Cpu, (int)session.Gpu));

        session.Cpu = 4;
        await port.SetPerformanceAsync(PerformancePreset.Balanced, default);
        Assert.Equal((0, 4), ((int)session.Mode, (int)session.Cpu));
        AssertFreshAdapterBeforeSetters(session);
    }

    [Theory]
    [InlineData(5, 1)]
    [InlineData(4, 4)]
    [InlineData(255, 1)]
    public async Task UnknownStoredLevels_StillStopCustomBeforeAnyWrite(byte cpu, byte gpu)
    {
        var session = new Session { Mode = 0, Cpu = cpu, Gpu = gpu };
        var policy = new ExperimentalFeaturesPolicy(Model(0x02C7));
        await using var port = Create(0x02C7, session, policy);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(CustomPerformanceSettings.Default, default));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.True(policy.WritesAllowed);
        Assert.DoesNotContain(session.Commands, command => command.ClassId == 0x0D && command.CommandId < 0x80);
    }

    [Fact]
    public async Task StoredSynapseOverclockLevel_ThatTheLaptopKeepsPausesWritesWithoutReplay()
    {
        var session = new Session { Mode = 0, Cpu = 4, Gpu = 2 };
        session.BeforeSubmission = command => session.IgnoreWrites = command is { ClassId: 0x0D, CommandId: 0x07 };
        var policy = new ExperimentalFeaturesPolicy(Model(0x02C7));
        await using var port = Create(0x02C7, session, policy);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetCustomPerformanceAsync(CustomPerformanceSettings.Default, default));

        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        Assert.Single(session.Commands, command => command.ClassId == 0x0D && command.CommandId == 0x07);

        // The interrupted entry left Custom active with the stored level, which must stay readable
        // or the write pause could never end.
        session.BeforeSubmission = null;
        session.Commands.Clear();
        ConfirmedDeviceState recovered = await port.ReadRecoveryStateAsync(default);
        Assert.Equal(PerformancePreset.Custom, recovered.Performance);
        Assert.Null(recovered.CustomPerformance);
        Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);
    }

    [Theory]
    [InlineData(0x029F)]
    [InlineData(0x029D)]
    public async Task ActiveSynapseOverclockLevel_StillAllowsFanChanges(int product)
    {
        var session = new Session { Mode = 4, Cpu = 4, Gpu = 1, EchoThermalAck = product == 0x029D };
        await using var port = Create(product, session);

        await port.SetFanTargetsAsync(3000, 3000, default);
        Assert.Equal((1, 30, 30), ((int)session.Manual, (int)session.Fan1, (int)session.Fan2));
        await port.SetFanModeAsync(FanMode.Automatic, default);

        Assert.Equal((4, 4, 1, 0), ((int)session.Mode, (int)session.Cpu, (int)session.Gpu, (int)session.Manual));
        Assert.DoesNotContain(session.Commands, command => command.ClassId == 0x0D && command.CommandId == 0x07);
    }

    // The reported levels are null before and after, so only the stored ones reveal the change.
    [Fact]
    public async Task ActiveSynapseOverclockLevel_FanChangeStillNoticesAMovedGpuLevel()
    {
        var session = new Session { Mode = 4, Cpu = 4, Gpu = 1 };
        session.BeforeSubmission = command =>
        {
            if (command is { ClassId: 0x0D, CommandId: 0x02 }) { session.Gpu = 2; }
        };
        var policy = new ExperimentalFeaturesPolicy(Model(0x029F));
        await using var port = Create(0x029F, session, policy);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetFanTargetsAsync(3000, 3000, default));

        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
    }

    [Fact]
    public async Task ActiveSynapseOverclockLevel_FixedFansWithMaximumFansStillBlockLeavingCustom()
    {
        var session = new Session { Mode = 4, Cpu = 4, Gpu = 1, Manual = 1, Fan1 = 30, Fan2 = 30, Flags = 2 };
        await using var port = Create(0x029F, session);

        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetPerformanceAsync(PerformancePreset.Balanced, default));

        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.DoesNotContain(session.Commands, command => command.CommandId < 0x80);
    }

    // The stored CPU level is unknown here, but the Maximum Fans flag is not: leaving Custom
    // must still clear it.
    [Fact]
    public async Task ActiveSynapseOverclockLevel_LeavingCustomStillClearsMaximumFans()
    {
        const int product = 0x029F;
        var session = new Session { Mode = 4, Cpu = 4, Gpu = 1, Flags = 2 };
        await using var port = Create(product, session);

        await port.SetPerformanceAsync(PerformancePreset.Balanced, default);

        Assert.Equal((0, 0), ((int)session.Mode, (int)session.Flags));
        AssertFreshAdapterBeforeSetters(session);
    }
}
