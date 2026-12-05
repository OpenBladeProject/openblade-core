using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

public sealed partial class ExperimentalBladeFactoryTests
{
    // Issue #1031: running Razer services left an RZ09-0483 at ConflictCheck.
    // Source-reviewed models treat controllers as advisory, as validated ones do.
    public static TheoryData<bool, string[]> AdvisoryControllerObservations => new()
    {
        { false, ["Razer Chroma SDK Service", "Razer Gaming Services Updater"] },
        { false, ["RazerAppEngine", "Razer Synapse Service"] },
        { true, [] },
    };

    [Theory]
    [MemberData(nameof(AdvisoryControllerObservations))]
    public async Task ControllerPresence_IsAdvisoryForProbeSessionAndCommands(
        bool detectionFailed, string[] controllers)
    {
        var native = new Native(1);
        var io = new Io();
        var guard = new Guard { Fail = detectionFailed, Conflicts = controllers };
        var factory = new ExperimentalBladeFactory(ExperimentalBladeModels.All[0], new Identity(), native,
            guard, io, () => PowerSource.ExternalUnknown);

        BatteryValidationProbeResult probe = factory.Probe();
        HidSessionResult<IProductionBatteryPort> opened = await factory.OpenAsync(CancellationToken.None);

        Assert.Equal(BatteryValidationProbeClassification.Ready, probe.Classification);
        Assert.False(probe.ConflictCheckPassed);
        Assert.Null(opened.Failure);
        await using var port = Assert.IsType<ExperimentalBladePort>(opened.Value);
        await port.QueryPerformanceFanStateAsync(CancellationToken.None);
        Assert.NotEmpty(io.Commands);
        Assert.Equal(0, guard.CheckCount);
    }
}
