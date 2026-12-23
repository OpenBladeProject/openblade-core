using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

public sealed class DirectFanValidationAccessGuardTests
{
    [Theory]
    [InlineData("OpenBlade.Service")]
    [InlineData("openblade.tray")]
    [InlineData("OpenBlade.SessionAgent")]
    [InlineData("USBPcapCMD")]
    public void Check_BlocksInstalledOrCaptureProcessOwners(string processName)
    {
        var guard = new DirectFanValidationAccessGuard(
            new FixedGuard(new HardwareAccessDecision([], null)),
            new ProcessSource([processName]),
            new ServiceSource([]));

        HardwareAccessDecision result = guard.Check();

        Assert.False(result.Safe);
        Assert.Contains("owner is active", result.Conflicts.Single());
    }

    [Theory]
    [InlineData(WindowsServiceState.Other)]
    [InlineData(WindowsServiceState.Running)]
    [InlineData(WindowsServiceState.StartPending)]
    [InlineData(WindowsServiceState.ContinuePending)]
    public void Check_BlocksOpenBladeServiceUnlessStopped(WindowsServiceState state)
    {
        var guard = new DirectFanValidationAccessGuard(
            new FixedGuard(new HardwareAccessDecision([], null)),
            new ProcessSource([]),
            new ServiceSource([new("OpenBlade", "OpenBlade", state)]));

        Assert.False(guard.Check().Safe);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void Check_FailsClosedWhenOwnerInventoryIsUnavailable(bool processFails)
    {
        IRunningProcessSource processes = processFails
            ? new ThrowingProcessSource()
            : new ProcessSource([]);
        IWindowsServiceSource services = processFails
            ? new ServiceSource([])
            : new ThrowingServiceSource();
        var guard = new DirectFanValidationAccessGuard(
            new FixedGuard(new HardwareAccessDecision([], null)),
            processes,
            services);

        HardwareAccessDecision result = guard.Check();

        Assert.False(result.Safe);
        Assert.Equal(
            "The validation owner inventory is unavailable.",
            result.DetectionFailure);
    }

    [Fact]
    public void Check_PreservesControllerGuardBlockWithoutReadingOwnerInventory()
    {
        var controllerDecision = new HardwareAccessDecision(
            ["Razer Synapse"],
            "controller inventory warning");
        var guard = new DirectFanValidationAccessGuard(
            new FixedGuard(controllerDecision),
            new ThrowingProcessSource(),
            new ThrowingServiceSource());

        HardwareAccessDecision result = guard.Check();

        Assert.Same(controllerDecision, result);
    }

    private sealed class FixedGuard(HardwareAccessDecision decision) : IHardwareAccessGuard
    {
        public HardwareAccessDecision Check() => decision;
    }

    private sealed class ProcessSource(IReadOnlyList<string> names) : IRunningProcessSource
    {
        public IReadOnlyList<string> GetProcessNames() => names;
    }

    private sealed class ServiceSource(IReadOnlyList<WindowsServiceSnapshot> services)
        : IWindowsServiceSource
    {
        public IReadOnlyList<WindowsServiceSnapshot> GetServices() => services;
    }

    private sealed class ThrowingProcessSource : IRunningProcessSource
    {
        public IReadOnlyList<string> GetProcessNames() =>
            throw new InvalidOperationException("process inventory unavailable");
    }

    private sealed class ThrowingServiceSource : IWindowsServiceSource
    {
        public IReadOnlyList<WindowsServiceSnapshot> GetServices() =>
            throw new InvalidOperationException("service inventory unavailable");
    }
}
