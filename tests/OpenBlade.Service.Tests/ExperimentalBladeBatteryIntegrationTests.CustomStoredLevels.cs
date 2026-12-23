using OpenBlade.Contracts;
using OpenBlade.Protocol;
using OpenBlade.Service;

namespace OpenBlade.Service.Tests;

// Synapse stores CPU level 4 while its CPU overclocking option is on, and level 3 on models where
// OpenBlade does not offer Boost. The whole service path must handle a laptop that is already in
// Custom at such a level, not only the firmware port.
public sealed partial class ExperimentalBladeBatteryIntegrationTests
{
    private static async Task WithStoredOverclockRuntimeAsync(int productId, Io io,
        Func<ServiceControlRuntime, Task> body)
    {
        string directory = Path.Combine(Path.GetTempPath(), "OpenBlade.StoredCustomLevels", Guid.NewGuid().ToString("N"));
        try
        {
            var store = new BatteryConfigurationStore(Path.Combine(directory, "profiles.json"),
                Path.Combine(directory, "preferences.json"), Path.Combine(directory, "commit.json"));
            BatteryConfiguration configuration = await store.LoadAsync(CancellationToken.None);
            using WindowsVerifiedBladeDeviceProvider provider = CreateProvider(io,
                native: new Native { ProductId = (ushort)productId }, productId: productId,
                power: () => PowerSource.PluggedIn);
            using var runtime = new ServiceControlRuntime(store,
                new PersistentOverrideStore(Path.Combine(directory, "overrides.json")),
                new StoredLevelPower(), new StoredLevelHub(), provider, new DiagnosticHistory(),
                new LowPowerGate(), new StoredLevelControllers());
            runtime.Initialize(configuration, PowerSource.PluggedIn);
            await runtime.ObserveAsync(CancellationToken.None);
            await body(runtime);
        }
        finally
        {
            if (Directory.Exists(directory))
            {
                Directory.Delete(directory, recursive: true);
            }
        }
    }

    [Theory]
    [InlineData(0x02C7, 4)]
    [InlineData(0x02E1, 4)]
    [InlineData(0x02B7, 4)]
    [InlineData(0x029F, 4)]
    [InlineData(0x0253, 3)]
    [InlineData(0x029D, 3)]
    public async Task StoredOverclockLevel_ActiveCustomIsShownChangedAndLeft(int productId, byte stored)
    {
        var io = new Io { Raw = 0xD0, Mode = 4, Cpu = stored, Gpu = 1 };
        await WithStoredOverclockRuntimeAsync(productId, io, async runtime =>
        {
            ConfirmedDeviceState observed = runtime.GetStatus().ConfirmedState!;
            Assert.Equal(PerformancePreset.Custom, observed.Performance);
            Assert.Null(observed.CustomPerformance);
            Assert.Equal(new((CustomPerformanceLevel)stored, CustomPerformanceLevel.Medium),
                observed.UnofferedCustomPerformance);

            var levels = new CustomPerformanceSettings(CustomPerformanceLevel.Medium, CustomPerformanceLevel.High);
            ControlOperationResult changed = await runtime.SetPerformanceConfigurationOverrideAsync(
                new(PerformancePreset.Custom, OverrideLifetime.UntilPowerSourceChange, levels), CancellationToken.None);
            Assert.True(changed.Status == ControlOperationStatus.Applied, changed.Message);
            Assert.Equal((4, 1, 2), ((int)io.Mode, (int)io.Cpu, (int)io.Gpu));
            Assert.Equal(levels, runtime.GetStatus().ConfirmedState!.CustomPerformance);

            io.Cpu = stored;
            await runtime.ObserveAsync(CancellationToken.None);
            ControlOperationResult left = await runtime.SetPerformanceConfigurationOverrideAsync(
                new(PerformancePreset.Balanced, OverrideLifetime.UntilPowerSourceChange), CancellationToken.None);
            Assert.True(left.Status == ControlOperationStatus.Applied, left.Message);
            Assert.Equal(0, io.Mode);
        });
    }

    [Theory]
    [InlineData(0x02C7, 4)]
    [InlineData(0x02E1, 4)]
    [InlineData(0x02B7, 4)]
    [InlineData(0x029F, 4)]
    [InlineData(0x0253, 3)]
    [InlineData(0x029D, 3)]
    public async Task StoredOverclockLevel_InterruptedEntryCanBeResumed(int productId, byte stored)
    {
        var io = new Io { Raw = 0xD0, Mode = 0, Cpu = stored, Gpu = 1 };
        await WithStoredOverclockRuntimeAsync(productId, io, async runtime =>
        {
            // The mode commands land, then the level read that follows them fails.
            io.RejectedGetter = (0x0D, 0x87);
            io.GetterFailureKind = 3;
            io.GetterFailureAfter = 2;
            var levels = new CustomPerformanceSettings(CustomPerformanceLevel.Medium, CustomPerformanceLevel.High);
            var request = new PerformanceOverride(PerformancePreset.Custom, OverrideLifetime.UntilPowerSourceChange, levels);
            ControlOperationResult interrupted = await runtime.SetPerformanceConfigurationOverrideAsync(
                request, CancellationToken.None);
            Assert.NotEqual(ControlOperationStatus.Applied, interrupted.Status);
            Assert.Equal((4, (int)stored), ((int)io.Mode, (int)io.Cpu));

            io.RejectedGetter = null;
            int before = io.Commands.Count;
            ControlOperationResult resumed = await runtime.ResumeExperimentalWritesAsync(() => true, CancellationToken.None);
            Assert.True(resumed.Status == ControlOperationStatus.Applied, resumed.Message);
            Assert.DoesNotContain(io.Commands.Skip(before), command => command is (0x0D, < 0x80));

            ControlOperationResult applied = await runtime.SetPerformanceConfigurationOverrideAsync(
                request, CancellationToken.None);
            Assert.True(applied.Status == ControlOperationStatus.Applied, applied.Message);
            Assert.Equal((4, 1, 2), ((int)io.Mode, (int)io.Cpu, (int)io.Gpu));
        });
    }

    private sealed class StoredLevelPower : IPowerStateProvider
    {
        public PowerSource CapturePowerSource() => PowerSource.PluggedIn;
        public int? CaptureBatteryPowerFlowMilliwatts() => null;
    }

    private sealed class StoredLevelHub : IStatusSubscriptionHub
    {
        public void Publish(ServiceStatusSnapshot snapshot) { }
        public StatusSubscriptionLease Subscribe(CancellationToken cancellationToken) => throw new NotSupportedException();
    }

    private sealed class StoredLevelControllers : IControllerPresenceMonitor
    {
        public ControllerPresenceObservation Observe() => new([], null);
    }
}
