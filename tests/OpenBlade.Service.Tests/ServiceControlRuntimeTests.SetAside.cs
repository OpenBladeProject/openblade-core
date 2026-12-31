using System.Reflection;
using System.Runtime.ExceptionServices;
using System.Security.Principal;
using OpenBlade.Contracts;
using OpenBlade.NativeCustody;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// Setup set damaged native records aside: OpenBlade only reads until the user
// sets the fans to Automatic or applies their settings.
public sealed partial class ServiceControlRuntimeTests
{
    private static readonly NativeSetAsideNote SetAsideNote =
        new("0123456789abcdef0123456789abcdef", "2026-12-30T10:00:00Z", "damaged:Retired.bin");

    // What native may have left: every part differs from the saved profile, and
    // the fans are manual at a low speed.
    private static readonly ConfirmedDeviceState LeftBehind = new(PerformancePreset.Turbo, FanMode.Fixed,
        ConfirmedBattery(60), new LightingSettings(LightingEffect.Spectrum, new RgbColor(0, 0, 0), 40))
    { HyperBoostActive = false };

    private static readonly string[] HeldReads =
    [
        nameof(IBladeDevice.ReadCapabilitiesAsync), nameof(IBladeDevice.ReadStateAsync), nameof(IBladeDevice.ReadPerformanceFanStateAsync),
        nameof(IBladeDevice.ReadLightingStateAsync), nameof(IBladeDevice.ReadStateForPowerTransitionAsync), nameof(IBladeDevice.ReadFanRpmAsync),
        nameof(IBladeDevice.ReadAdapterPowerStateAsync), nameof(IBladeDevice.ReadMcuVersionAsync), nameof(IBladeDevice.ReadRz090581CapabilityDiagnosticsAsync),
        nameof(IBladeDevice.ReadDisplayModesAsync), nameof(IBladeDevice.ReadStartupAnimationAsync), nameof(IBladeDevice.ReadFunctionKeyPrimaryAsync),
        nameof(IBladeDevice.ReadGamingModeAsync), nameof(IBladeDevice.ReadDriverModeAsync), nameof(IBladeDevice.RequiresLightingRendererOwnership),
        nameof(IBladeDevice.ReadIndependentLightingStateAsync), nameof(IBladeDevice.ReadLightingRendererOwnershipAsync),
    ];

    // Reads, settings kept in memory and the read-only resume.
    private static readonly string[] HeldProviderCalls =
    [
        "get_FirmwareCompatibility", "get_RequiresUntestedFirmwareOverride", "get_IsExperimentalDevice", "get_ExperimentalSupportSource",
        "get_IsExperimentalWritesPaused", "get_ExperimentalCapabilities", "get_LaptopControlRecoveryIdentity",
        nameof(IVerifiedBladeDeviceProvider.SetAllowUntestedFirmware), nameof(IVerifiedBladeDeviceProvider.SetLightingRefreshRate),
        nameof(IVerifiedBladeDeviceProvider.SetRecoveryWriteAdmission), nameof(IVerifiedBladeDeviceProvider.SetBatterySaverFanStopContext),
        nameof(IVerifiedBladeDeviceProvider.GetExperimentalSupportDiagnostics), nameof(IVerifiedBladeDeviceProvider.GetCachedDeviceVerificationDiagnostics),
        nameof(IVerifiedBladeDeviceProvider.ResumeExperimentalWritesAsync), nameof(IVerifiedBladeDeviceProvider.TryGetVerifiedDevice),
        nameof(IVerifiedBladeDeviceProvider.TryGetRecentlyVerifiedReadOnlyDevice),
    ];

    private static NativeHandbackStore SetAsideStore(NativeSetAsideNote? note = null) =>
        new(() => NativeHandbackBinding.None with { SetAside = note ?? SetAsideNote });

    private string SetAsideReleasePath => Path.Combine(directory, SetAsideHold.FileName);

    // Backends with a device or driver of their own, which the held provider
    // cannot stop. All are available, so that a path to one of them shows.
    private readonly HeldBackends backends = new();

    private sealed class HeldBackends
    {
        internal readonly GuardianFanStopBackendTests.Client Guardian = new();
        internal readonly RecordingDisplayBrightnessHidController Brightness = new();
        internal readonly CpuLiveCurveTuningTransactionTests.MemoryStore CurveStore = new();
        internal readonly CpuLiveCurveTuningTransactionTests.FakeBackend Curve;
        private readonly CpuPowerTestData.FakeBackend power = new();
        internal HeldBackends() => Curve = new(CurveStore) { CheckPeer = peer => peer.Expected == power.Pair };
        internal CpuTuningController CreateCpuTuningController() => new(new NoSavedCpuTuning(),
            curveBackend: Curve, curveStore: CurveStore, powerBackend: power, powerStore: new CpuPowerTestData.MemoryStore());

        internal void AssertUnused() =>
            Assert.Equal((0, 0, 0, 0), (Guardian.StartCalls, Guardian.AutoCalls, Brightness.Usages.Count, Curve.Sent.Count));
    }

    private sealed class NoSavedCpuTuning : ICpuTuningObservationSource
    {
        public DeviceIdentity? ReadIdentity() => null;
        public SavedCpuFirmwareReadResult ReadSaved(DeviceIdentity identity) => throw new NotSupportedException();
        public CpuTuningBackendStatus InspectInstalled(DeviceIdentity identity, bool useInstalledBackend) => throw new NotSupportedException();
    }

    // The production start over set-aside records, after a managed run that did
    // not end cleanly, or after one that did. Every call that reaches the real
    // device is recorded, and Fan Stop asks the runtime for its admission, as
    // ServiceComposition wires it.
    private async Task<(TestContext Context, List<string> Calls)> StartHeldAsync(
        Action<TestContext>? arrange = null, ConfirmedDeviceState? left = null, bool cleanStop = false,
        bool ownDevices = true, NativeHandbackStore? store = null, ProfileSet? profiles = null,
        KeyboardLightingControlMode lightingControl = KeyboardLightingControlMode.OpenBlade)
    {
        Directory.CreateDirectory(directory);
        File.Delete(Path.Combine(directory, "service-running.json"));
        List<string> calls = [];
        var (context, _) = await StartProductionHandbackAsync(store ?? SetAsideStore(), left ?? LeftBehind, recoveringManagedRun: !cleanStop, arrange: context =>
        {
            backends.Guardian.AdmissionSource = context.Runtime.ReadFanStopServiceAdmissionAsync;
            context.Device.DriverModeActive = true;
            context.Device.LightingRendererOwnership = LightingRendererOwnershipState.None;
            context.Provider.SupportsLowPowerLightingOff = true;
            context.Device.Capabilities = HandbackCapabilities with
            {
                ChargeLimits = new HashSet<int> { 60, 80 },
                HasFanStopTrialEvidence = true,
                CpuVoltageOptimizer = new(new(-30, -1, 1), DeviceFeatureAccess.ReadWrite) { SupportsEnableDisable = true },
            };
            arrange?.Invoke(context);
            context.Provider.Device = Recorder<IBladeDevice>.Over(context.Device, calls);
        }, backends: ownDevices ? backends : null, profiles: profiles, lightingControl: lightingControl);
        return (context, calls);
    }

    private static Task<ControlOperationResult> ApplySettingsAsync(
        TestContext context, Func<bool>? controls = null, CancellationToken client = default, CancellationToken serviceStop = default) =>
        context.Runtime.ApplySettingsAfterSetAsideAsync(controls ?? (() => true), client, serviceStop);

    // 25 of the supported laptops have no battery protection, so nothing reads it.
    private Task<(TestContext Context, List<string> Calls)> StartHeldWithoutChargeLimitsAsync() => StartHeldAsync(
        context => context.Device.Capabilities = context.Device.Capabilities with { ChargeLimits = new HashSet<int>() },
        LeftBehind with { Battery = null });

    private void AssertOnlyRead(TestContext context, List<string> calls)
    {
        Assert.Empty(calls.Distinct().Except(HeldReads));
        backends.AssertUnused();
        Assert.Equal((0, 0, 0, 0), (context.Provider.LowPowerOffWrites, context.Provider.InvalidationCount,
            context.Provider.RelinquishCount, context.Provider.GuardianLeaseAcquisitions));
        AssertNoHardwareWrite(context);
    }

    private static void AssertHeld(TestContext context)
    {
        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.True(status.WritesBlocked);
        Assert.Equal(ControlsOffReason.RecordsSetAside, status.ControlsOffReason);
        Assert.Empty(status.UnconfirmedWrites);
    }

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task SetAside_NothingIsWrittenOnAnyAutomaticPathOrAtASecondStart(bool chargeLimits)
    {
        for (int start = 0; start < 2; start++)
        {
            (TestContext context, List<string> calls) = chargeLimits ? await StartHeldAsync() : await StartHeldWithoutChargeLimitsAsync();
            ServiceStatusSnapshot first = context.Runtime.GetStatus();
            Assert.Equal((FanMode.Fixed, PerformancePreset.Turbo), (first.ConfirmedState!.Fans, first.ConfirmedState.Performance));
            Assert.Equal(SetAsideHold.Message, first.Message);

            await ActivateAndTickAsync(context);
            await context.Runtime.MaintainDriverModeAsync(default);
            await context.Runtime.RestoreLightingRendererAsync(default);
            context.Telemetry.Current = CreateTelemetry(PowerSource.Battery);
            await context.Runtime.HandlePowerSourceChangedAsync(default);
            await context.Runtime.ObserveAsync(default);
            await context.Runtime.SetLightingSuppressionAsync(LightingSuppressionReason.DisplayOff, true, default);
            await context.Runtime.SetLightingSuppressionAsync(LightingSuppressionReason.DisplayOff, false, default);
            Assert.True(context.LowPowerGate.Enter());
            await context.Runtime.PrepareForLowPowerAsync(context.LowPowerGate.Generation, () => true, default);
            await context.Runtime.InvalidateLightingRendererForLowPowerAsync(default);
            Assert.True(context.LowPowerGate.Exit());
            await context.Runtime.InvalidateLightingRendererAsync(default);
            await context.Runtime.BeginResumeValidationAsync(default);
            context.Telemetry.Current = CreateTelemetry(PowerSource.PluggedIn);
            await context.Runtime.HandlePowerSourceChangedAsync(default);
            await context.Runtime.RestoreLightingRendererAsync(default);
            await context.Runtime.CompleteResumeValidationAsync(default);
            await context.Runtime.ObserveAsync(default);
            AssertHeld(context);
            Assert.Equal(FanMode.Fixed, context.Runtime.GetStatus().ConfirmedState!.Fans);

            await context.Runtime.PrepareForShutdownAsync(default);
            AssertOnlyRead(context, calls);
            Assert.False(File.Exists(SetAsideReleasePath));
        }
    }

    // Every method of the runtime, so a new one is covered without a new test.
    // A request that is refused is not kept either: it would otherwise be
    // applied later without the user. The one that ends the hold has its own tests.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task SetAside_NoRuntimeMethodWritesOrKeepsARequest(bool lowPower)
    {
        (TestContext context, List<string> calls) = await StartHeldAsync();
        await ActivateAndTickAsync(context);
        if (lowPower)
        {
            Assert.True(context.LowPowerGate.Enter());
            ControlOperationResult lighting = await context.Runtime.SetLightingOverrideAsync(
                new ManualOverride<LightingSettings>(LightingSettingsFactory.SpectrumCycling(70), OverrideLifetime.Persistent), default);
            Assert.Equal((ControlOperationStatus.Blocked, SetAsideHold.Message), (lighting.Status, lighting.Message));
        }
        MethodInfo[] methods = [.. typeof(IServiceControlRuntime).GetMethods()
            .Where(method => typeof(Task).IsAssignableFrom(method.ReturnType)
                && method.Name != nameof(IServiceControlRuntime.ApplySettingsAfterSetAsideAsync))
            .OrderBy(method => method.Name.StartsWith("PrepareFor", StringComparison.Ordinal))];
        Assert.True(methods.Length > 60);
        foreach (MethodInfo method in methods)
        {
            foreach (bool flag in new[] { true, false })
            {
                using var bounded = new CancellationTokenSource(TimeSpan.FromSeconds(10));
                if (method.Name == nameof(IServiceControlRuntime.RunThermalConvergenceAsync)) { bounded.CancelAfter(200); }
                object?[] arguments = [.. method.GetParameters().Select(p => HeldArgument(p, flag, bounded.Token))];
                try
                {
                    var task = (Task)method.Invoke(context.Runtime, arguments)!;
                    await task;
                    if (task is Task<ControlOperationResult> { Result.Status: ControlOperationStatus.Applied } applied)
                    { Assert.Contains(method.Name, AppliedWhileHeld); }
                }
                catch (OperationCanceledException) when (bounded.IsCancellationRequested) { }
                Assert.True(calls.All(HeldReads.Contains), $"{method.Name} wrote: {string.Join(", ", calls.Except(HeldReads))}");
                Assert.True(backends.Brightness.Usages.Count == 0 && backends.Guardian.StartCalls == 0 && backends.Curve.Sent.Count == 0,
                    $"{method.Name} reached a backend with its own device.");
            }
        }
        AssertOnlyRead(context, calls);
        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.True(status.WritesBlocked);
        Assert.Null(status.PerformanceOverride);
        Assert.Null(status.FanOverride);
        Assert.Null(status.LightingOverride);
        Assert.Null(status.BatteryPolicyOverride);
        Assert.Null(status.BatteryProtectionOverride);
        Assert.False(status.FullChargeOverride);
    }

    // They change a preference or nothing at all, never the laptop.
    private static readonly string[] AppliedWhileHeld = [];

    private static object? HeldArgument(ParameterInfo parameter, bool flag, CancellationToken token)
    {
        Type type = Nullable.GetUnderlyingType(parameter.ParameterType) ?? parameter.ParameterType;
        ServiceClientContext client = new(new SecurityIdentifier(HandbackSid), 1, false, ServiceClientLogonKind.Interactive);
        object? value = type switch
        {
            _ when type == typeof(CancellationToken) => token,
            _ when type == typeof(bool) => flag,
            _ when type == typeof(long) => 0L,
            _ when type == typeof(string) => HandbackSid,
            _ when type == typeof(Guid) => Guid.NewGuid(),
            _ when type == typeof(Func<bool>) => (Func<bool>)(() => true),
            _ when type == typeof(SecurityIdentifier) => client.UserSid,
            _ when type == typeof(ServiceClientContext) => client,
            _ when type.IsEnum => flag ? Enum.GetValues(type).Cast<object>().Last() : Enum.GetValues(type).GetValue(0),
            _ when type == typeof(ProfileSet) => ProfileDefaults.CreateSafeDefaults(),
            _ when type == typeof(BatteryPolicy) => new BatteryPolicy(flag ? 70 : 60),
            _ when type == typeof(ManualOverride<PerformancePreset>) => new ManualOverride<PerformancePreset>(PerformancePreset.Silent, OverrideLifetime.Persistent),
            _ when type == typeof(PerformanceOverride) => new PerformanceOverride(PerformancePreset.Silent, OverrideLifetime.Persistent),
            _ when type == typeof(ManualOverride<FanMode>) => flag ? new ManualOverride<FanMode>(FanMode.Maximum, OverrideLifetime.Persistent) : null,
            _ when type == typeof(FanControlSettings) => null,
            _ when type == typeof(ManualOverride<LightingSettings>) => new ManualOverride<LightingSettings>(LightingSettingsFactory.Off(), OverrideLifetime.Persistent),
            _ when type == typeof(ManualOverride<IndependentLightingSettings>) => new ManualOverride<IndependentLightingSettings>(new(Brightness: 10), OverrideLifetime.Persistent),
            _ when type == typeof(CpuTuningSettings) => new CpuTuningSettings(null, new(true, -2)),
            _ when type == typeof(GpuClockTuningSettings) => GpuClockTuningSettings.Disabled,
            _ when type == typeof(FanStopSettings) => new FanStopSettings(),
            _ when type == typeof(CoolingPadSettings) => new CoolingPadSettings { FanMode = CoolingPadFanMode.Fixed, FixedRpm = 1500 },
            _ when type == typeof(ReactiveKeyPulse) => new ReactiveKeyPulse(1),
            _ when type == typeof(AmbientLightingFrame) => new AmbientLightingFrame([.. Enumerable.Repeat(new RgbColor(0, 0, 0), AmbientLightingFrame.SlotCount)]),
            _ when type == typeof(UniformLightingFrame) => new UniformLightingFrame(new RgbColor(1, 2, 3)),
            _ when type == typeof(ApplyOneShotLaptopControl) => new ApplyOneShotLaptopControl(OneShotLaptopControl.GamingMode, Enabled: flag),
            _ when typeof(ServiceRequest).IsAssignableFrom(type) => Activator.CreateInstance(type,
                [.. type.GetConstructors()[0].GetParameters().Select(p => p.Name == "Version" ? OpenBladeIpc.ProtocolVersion : HeldArgument(p, flag, token))]),
            _ when type == typeof(int) => 1500,
            _ => throw new NotSupportedException($"Give {parameter.Member.Name} an argument for {type}, so that this test covers it."),
        };
        return value;
    }

    // Everything the held provider does not list as a read ends in the held
    // provider. A new member fails here until someone decides about it.
    [Fact]
    public async Task SetAside_OnlyListedReadsReachTheRealProviderAndDevice()
    {
        List<string> deviceCalls = [], providerCalls = [];
        var inner = new CountingProvider(available: true, Recorder<IBladeDevice>.Over(new CountingBladeDevice(), deviceCalls))
        { IsExperimentalWritesPaused = true };
        var held = new SetAsideHeldDeviceProvider(Recorder<IVerifiedBladeDeviceProvider>.Over(inner, providerCalls));
        Assert.True(held.TryGetVerifiedDevice(out IBladeDevice device));
        Assert.True(held.TryGetVerifiedDevice(out IBladeDevice again));
        Assert.Same(device, again);
        // An optional interface is another way to a write, and nothing else here would see it.
        Assert.Equal([nameof(IBladeDevice), nameof(IDeviceStateReadDiagnostics)], device.GetType().GetInterfaces().Select(i => i.Name).Order());
        Assert.Equal([nameof(IVerifiedBladeDeviceProvider)], held.GetType().GetInterfaces().Select(i => i.Name));

        foreach (Type contract in new[] { typeof(IVerifiedBladeDeviceProvider), typeof(IBladeDevice) })
        {
            object target = contract == typeof(IBladeDevice) ? device : held;
            InterfaceMapping map = target.GetType().GetInterfaceMap(contract);
            foreach ((MethodInfo member, MethodInfo implementation) in map.InterfaceMethods.Zip(map.TargetMethods))
            {
                // A default implementation could hide a new write from this list.
                Assert.True(implementation.DeclaringType == target.GetType(), $"{contract.Name}.{member.Name} is not decided in the held provider.");
                object?[] arguments = [.. member.GetParameters().Select(p => p.IsOut ? null : p.ParameterType == typeof(CancellationToken) ? CancellationToken.None
                    : p.ParameterType == typeof(Func<bool>) ? (Func<bool>)(() => true)
                    : p.ParameterType.IsValueType ? Activator.CreateInstance(p.ParameterType) : null)];
                try
                {
                    if (member.Invoke(target, arguments) is Task task) { await task; }
                    Assert.Contains(member.Name, contract == typeof(IBladeDevice)
                        ? HeldReads : [.. HeldProviderCalls, .. OwnedNothing]);
                }
                catch (Exception error) when (contract == typeof(IBladeDevice) && !HeldReads.Contains(member.Name))
                {
                    var refused = Assert.IsType<BladeWriteException>(error);
                    Assert.Equal((WriteSubmissionState.KnownNotApplied, SetAsideHold.Message), (refused.SubmissionState, refused.Message));
                }
                catch (Exception) when (HeldReads.Contains(member.Name) || HeldProviderCalls.Contains(member.Name)
                    || member.Name == nameof(IVerifiedBladeDeviceProvider.AcquireFanStopHardwareLeaseAsync))
                {
                }
            }
        }
        Assert.Equal(HeldReads.Order(), deviceCalls.Distinct().Order());
        Assert.Equal(HeldProviderCalls.Order(), providerCalls.Distinct().Order());
    }

    private static readonly string[] OwnedNothing =
    [
        nameof(IVerifiedBladeDeviceProvider.TryGetOwnedKeyTriggeredLightingDevice), nameof(IVerifiedBladeDeviceProvider.TryGetOwnedAmbientLightingDevice),
        nameof(IVerifiedBladeDeviceProvider.RelinquishLightingRendererAsync), nameof(IVerifiedBladeDeviceProvider.TurnOffRetainedLightingForLowPowerAsync),
        nameof(IVerifiedBladeDeviceProvider.ReleaseRetainedDriverModeForLowPowerAsync), nameof(IVerifiedBladeDeviceProvider.InvalidateLightingRendererAsync),
        nameof(IVerifiedBladeDeviceProvider.InvalidateLightingRendererForLowPowerAsync),
    ];

    // Every path reads the runtime's one provider field, so none can hold the
    // real provider or name it, except the two user actions. The last part looks
    // for the word: a file that reached the field under another name would pass.
    [Fact]
    public async Task SetAside_OnlyTheTwoUserActionsKnowTheRealProvider()
    {
        (TestContext held, _) = await StartHeldAsync();
        Assert.Equal(["heldProvider"], ProviderFields(held));
        string sources = Path.Combine(RepositoryRoot(), "src", "OpenBlade.Service");
        Assert.Equal(["ServiceControlRuntime.SetAside.cs"], Directory.GetFiles(sources, "*.cs", SearchOption.AllDirectories)
            .Where(file => File.ReadAllText(file).Contains("heldProvider", StringComparison.Ordinal)).Select(Path.GetFileName));
        // The production factory opens the hardware, so its argument is read instead.
        Assert.Contains("setAsideReleasePath: Path.Combine(machineDataDirectory, SetAsideHold.FileName),",
            File.ReadAllText(Path.Combine(sources, "ServiceComposition.cs")), StringComparison.Ordinal);
    }

    // Without the two notes nothing changes: the same provider, no hold, no file.
    [Fact]
    public async Task SetAside_WithoutNotesTheRuntimeIsUnchanged()
    {
        Directory.CreateDirectory(directory);
        var (context, _) = await StartProductionHandbackAsync(NativeHandbackStore.Unbound, LeftBehind);
        Assert.Equal(["deviceProvider"], ProviderFields(context));
        Assert.Null(typeof(ServiceControlRuntime).GetField("setAsideHold", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(context.Runtime));
        Assert.True(context.Device.TotalSetterCalls > 0);
        Assert.False(context.Runtime.GetStatus().WritesBlocked);
        Assert.Equal(ControlsOffReason.None, context.Runtime.GetStatus().ControlsOffReason);
        Assert.False(File.Exists(SetAsideReleasePath));
        Assert.Equal(ControlOperationStatus.Blocked, (await ApplySettingsAsync(context)).Status);
    }

    private static string[] ProviderFields(TestContext context) => [.. typeof(ServiceControlRuntime)
        .GetFields(BindingFlags.Instance | BindingFlags.NonPublic)
        .Where(field => ReferenceEquals(field.GetValue(context.Runtime), context.Provider)).Select(field => field.Name)];

    private static string RepositoryRoot()
    {
        string? current = AppContext.BaseDirectory;
        while (current is not null && !File.Exists(Path.Combine(current, "OpenBlade.slnx"))) { current = Path.GetDirectoryName(current); }
        return current ?? throw new InvalidOperationException("The repository root was not found.");
    }

    private static Task<ControlOperationResult> SetFansAutomaticAsync(TestContext context) =>
        context.Runtime.SetFanControlOverrideAsync(new(FanMode.Automatic, OverrideLifetime.Persistent), null, () => true, default);

    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task SetAside_SetFansToAutomaticIsOneCommandAndTheHoldStays(bool chargeLimits)
    {
        (TestContext context, _) = chargeLimits ? await StartHeldAsync() : await StartHeldWithoutChargeLimitsAsync();
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;

        Assert.Equal(new(ControlOperationStatus.Applied, "The fans are set to Automatic."), await SetFansAutomaticAsync(context));

        Assert.Equal([FanMode.Automatic], context.Device.FanWrites);
        Assert.Equal(1, context.Device.TotalSetterCalls);
        Assert.Equal(FanMode.Automatic, context.Runtime.GetStatus().ConfirmedState!.Fans);
        Assert.Null(context.Runtime.GetStatus().FanOverride);
        AssertHeld(context);
        // Already Automatic: a second click reads and sends nothing.
        Assert.Equal(ControlOperationStatus.Applied, (await SetFansAutomaticAsync(context)).Status);
        await ActivateAndTickAsync(context);
        Assert.Equal(1, context.Device.TotalSetterCalls);
        Assert.False(File.Exists(SetAsideReleasePath));
    }

    [Theory]
    [InlineData("fans unread")]
    [InlineData("read failed")]
    [InlineData("competing controller")]
    [InlineData("session changed")]
    [InlineData("low power")]
    [InlineData("paused")]
    [InlineData("no laptop")]
    [InlineData("unread request")]
    public async Task SetAside_AUserActionIsRefusedWithoutItsAdmission(string missing)
    {
        if (missing == "unread request")
        {
            Directory.CreateDirectory(directory);
            File.WriteAllText(Path.Combine(directory, "laptop-control-pending.json"), "{damaged");
        }
        (TestContext context, _) = await StartHeldAsync();
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;
        bool controls = true;
        switch (missing)
        {
            case "fans unread": context.Device.ConfirmedState = LeftBehind with { Fans = null }; break;
            case "read failed": context.Device.ReadStateFailure = new IOException("The laptop did not answer."); break;
            case "competing controller": context.Monitor.Current = new(["RazerAppEngine"], null); break;
            case "session changed": controls = false; break;
            case "low power": context.LowPowerGate.Enter(); break;
            case "paused": context.Provider.IsExperimentalWritesPaused = true; break;
            case "no laptop": context.Provider.Available = false; break;
        }
        ControlOperationResult fans = await context.Runtime.SetFanControlOverrideAsync(
            new(FanMode.Automatic, OverrideLifetime.Persistent), null, () => controls, default);
        Assert.True(fans.Status is ControlOperationStatus.Blocked or ControlOperationStatus.Failed, fans.Message);
        if (missing == "unread request")
        {
            // The hold's text names the two actions, and this refuses both.
            await context.Runtime.ObserveAsync(default);
            ControlOperationResult performance = await context.Runtime.SetPerformanceOverrideAsync(
                new ManualOverride<PerformancePreset>(PerformancePreset.Silent, OverrideLifetime.Persistent), default);
            Assert.Equal(ControlOperationStatus.Blocked, performance.Status);
            Assert.StartsWith("Laptop-control recovery is paused", performance.Message, StringComparison.Ordinal);
            Assert.DoesNotContain(SetAsideHold.Message, context.Runtime.GetStatus().Message, StringComparison.Ordinal);
        }
        // An unreadable part does not keep the user from applying the rest.
        if (missing != "fans unread")
        {
            ControlOperationResult apply = await ApplySettingsAsync(context, () => controls);
            Assert.True(apply.Status is ControlOperationStatus.Blocked or ControlOperationStatus.Failed, apply.Message);
        }
        AssertNoHardwareWrite(context);
        Assert.False(File.Exists(SetAsideReleasePath));
        AssertHeld(context);
    }

    // Before the user's sign-in there are no settings to apply.
    [Fact]
    public async Task SetAside_ApplyWaitsForTheUsersSettings()
    {
        (TestContext context, _) = await StartHeldAsync();
        context.Provider.Device = context.Device;
        ControlOperationResult early = await ApplySettingsAsync(context);
        Assert.Equal((ControlOperationStatus.Blocked, "OpenBlade has not loaded your settings yet."), (early.Status, early.Message));
        AssertNoHardwareWrite(context);
        AssertHeld(context);
        await ActivateAndTickAsync(context);
        ControlOperationResult applied = await ApplySettingsAsync(context);
        Assert.True(applied.Status == ControlOperationStatus.Applied, applied.Message);
    }

    // HyperBoost keeps the performance mode and the fans. The ordinary answer
    // promises them for later, but nothing follows an Apply that failed.
    [Theory]
    [InlineData(true, "HyperBoost is on, so the performance mode and the fans were not changed.")]
    [InlineData(null, "OpenBlade could not check whether HyperBoost is on, so the performance mode and the fans were not changed.")]
    public async Task SetAside_ApplyWithHyperBoostPromisesNothing(bool? active, string expected)
    {
        (TestContext context, _) = await StartHeldAsync(left: LeftBehind with { HyperBoostActive = active });
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;
        ControlOperationResult applied = await ApplySettingsAsync(context);
        Assert.Equal(ControlOperationStatus.Failed, applied.Status);
        Assert.StartsWith($"{SetAsideEndedUnapplied} {expected}", applied.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("deferred", applied.Message, StringComparison.Ordinal);
        Assert.DoesNotContain("paused", applied.Message, StringComparison.Ordinal);
        Assert.Equal((0, 0), (SetterCalls(context).Item1, SetterCalls(context).Item2));
    }

    // A control this laptop does not offer owes nothing, and neither does lighting that
    // Windows controls. The answer does not name it, and the rest is applied.
    [Theory]
    [InlineData("no charge limits", "Battery")]
    [InlineData("Windows lighting", "ighting")]
    [InlineData("no Gaming mode", "Gaming")]
    public async Task SetAside_ApplyOwesNothingForWhatItCannotChange(string missing, string unnamed)
    {
        bool windows = missing == "Windows lighting";
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        if (missing == "no Gaming mode")
        {
            profiles = profiles with { PluggedIn = profiles.PluggedIn with { LaptopBehavior = LaptopBehaviorProfileSettings.Unconfigured() with { GamingModeEnabled = true } } };
        }
        (TestContext context, _) = missing == "no charge limits" ? await StartHeldWithoutChargeLimitsAsync()
            : await StartHeldAsync(profiles: profiles, lightingControl: windows ? KeyboardLightingControlMode.WindowsDynamicLighting : default);
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;

        ControlOperationResult applied = await ApplySettingsAsync(context);

        Assert.True(applied.Status == ControlOperationStatus.Applied, applied.Message);
        Assert.DoesNotContain(unnamed, applied.Message, StringComparison.Ordinal);
        Assert.StartsWith("Performance", applied.Message, StringComparison.Ordinal);
        Assert.Equal(applied.Message, context.Runtime.GetStatus().Message);
        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.Equal((status.DesiredState.Performance.Value, status.DesiredState.Fans.Value),
            (context.Device.ConfirmedState.Performance, context.Device.ConfirmedState.Fans));
        Assert.Equal((missing != "no charge limits", !windows), (SetterCalls(context).Battery > 0, SetterCalls(context).Lighting > 0));
        int writes = context.Device.TotalSetterCalls;
        await ActivateAndTickAsync(context);
        Assert.Equal(writes, context.Device.TotalSetterCalls);
    }

    // Offered and unread, or not even known to be offered, is no reason to call it applied.
    [Theory]
    [InlineData("battery unread", "Battery")]
    [InlineData("lighting not read", "Lighting")]
    [InlineData("capabilities not read", "Performance")]
    public async Task SetAside_ApplyFailsForWhatItCouldNotRead(string missing, string named)
    {
        (TestContext context, _) = await StartHeldAsync();
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;
        if (missing == "battery unread") { context.Device.ConfirmedState = context.Device.ConfirmedState with { Battery = null }; }
        else
        {
            context.Device.Capabilities = missing == "capabilities not read" ? DeviceCapabilities.Unavailable()
                : context.Device.Capabilities with { LightingEffects = new HashSet<LightingEffect>() };
        }

        ControlOperationResult applied = await ApplySettingsAsync(context);

        Assert.Equal(ControlOperationStatus.Failed, applied.Status);
        Assert.StartsWith(SetAsideEndedUnapplied, applied.Message, StringComparison.Ordinal);
        Assert.Contains(named, applied.Message, StringComparison.Ordinal);
    }

    // The rule reads "none" as "not offered" only where that is a fact about the model.
    [Fact]
    public void SetAside_EverySupportedModelOffersAllButBatteryProtection()
    {
        Assert.All(ExperimentalBladeModels.All, model =>
        {
            DeviceCapabilities offered = ExperimentalBladePort.CreateCapabilities(model, enabled: true);
            Assert.True(SavedSettingsScope.Offers(offered, DeviceSubsystem.Performance));
            Assert.True(SavedSettingsScope.Offers(offered, DeviceSubsystem.Fans));
            Assert.True(SavedSettingsScope.Offers(offered, DeviceSubsystem.Lighting));
            Assert.Equal(offered.ChargeLimits.Count > 0, SavedSettingsScope.Offers(offered, DeviceSubsystem.Battery));
            // Paused controls report less, which says nothing about the model.
            Assert.All(Enum.GetValues<DeviceSubsystem>(), subsystem => Assert.NotEqual(
                false, SavedSettingsScope.Offers(ExperimentalBladePort.CreateCapabilities(model, enabled: false), subsystem)));
        });
        Assert.All(Enum.GetValues<DeviceSubsystem>(), subsystem => Assert.Null(SavedSettingsScope.Offers(DeviceCapabilities.Unavailable(), subsystem)));
    }

    // The fans may be Automatic or not. Nothing is sent again without a click,
    // and Apply waits until the fans can be read.
    [Fact]
    public async Task SetAside_ADoubtfulSetFansToAutomaticIsReadBeforeAnythingElse()
    {
        (TestContext context, _) = await StartHeldAsync();
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;
        context.Device.FanFailures.Enqueue(new BladeWriteException(WriteSubmissionState.Indeterminate, "No answer."));

        ControlOperationResult first = await SetFansAutomaticAsync(context);
        Assert.Equal(ControlOperationStatus.Failed, first.Status);
        int sent = context.Device.FanSetCalls;
        await ActivateAndTickAsync(context);
        context.Device.ConfirmedState = LeftBehind with { Fans = null };
        Assert.Equal(ControlOperationStatus.Failed, (await ApplySettingsAsync(context)).Status);
        Assert.Equal((sent, false), (context.Device.FanSetCalls, File.Exists(SetAsideReleasePath)));

        // It did arrive: the next click reads that and sends nothing.
        context.Device.ConfirmedState = LeftBehind with { Fans = FanMode.Automatic };
        Assert.Equal(ControlOperationStatus.Applied, (await SetFansAutomaticAsync(context)).Status);
        Assert.Equal(sent, context.Device.FanSetCalls);
        Assert.Equal(sent, context.Device.TotalSetterCalls);
        AssertHeld(context);
    }

    [Fact]
    public async Task SetAside_ApplyMySettingsEndsTheHoldForGoodAndAppliesTheProfileOnce()
    {
        (TestContext context, _) = await StartHeldAsync();
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;
        bool? storedFirst = null;
        context.Device.AfterSetter = _ => storedFirst ??= File.Exists(SetAsideReleasePath);
        Assert.Equal(ControlsOffReason.RecordsSetAside, context.Hub.Published[^1].ControlsOffReason);

        ControlOperationResult applied = await ApplySettingsAsync(context);

        Assert.True(applied.Status == ControlOperationStatus.Applied, applied.Message);
        Assert.True(storedFirst);
        // Every window learns it from its status, whoever clicked.
        Assert.Equal(ControlsOffReason.None, context.Hub.Published[^1].ControlsOffReason);
        ServiceStatusSnapshot status = context.Runtime.GetStatus();
        Assert.Equal(ControlsOffReason.None, status.ControlsOffReason);
        DesiredDeviceState desired = status.DesiredState!;
        Assert.Equal((desired.Performance.Value, desired.Fans.Value, desired.Lighting.Value),
            (context.Device.ConfirmedState.Performance, context.Device.ConfirmedState.Fans, context.Device.ConfirmedState.Lighting));
        Assert.False(status.WritesBlocked);
        Assert.Equal(["deviceProvider"], ProviderFields(context));
        int writes = context.Device.TotalSetterCalls;
        await ActivateAndTickAsync(context);
        Assert.Equal(writes, context.Device.TotalSetterCalls);
        Assert.Equal(ControlOperationStatus.Applied, (await context.Runtime.SetPerformanceOverrideAsync(
            new(PerformancePreset.Silent, OverrideLifetime.Persistent), default)).Status);
        Assert.Equal(new(ControlOperationStatus.Blocked, SetAsideEnded), await ApplySettingsAsync(context));

        // The notes stay in the store, and the next start is an ordinary one.
        File.Delete(Path.Combine(directory, "service-running.json"));
        var (next, _) = await StartProductionHandbackAsync(SetAsideStore(), LeftBehind);
        Assert.Equal(["deviceProvider"], ProviderFields(next));
        Assert.True(next.Device.TotalSetterCalls > 0);
    }

    // Every window shows the hold until a status without it arrives, so its end is
    // published even when nothing else changes with it.
    [Fact]
    public async Task SetAside_ItsEndAloneIsPublished()
    {
        (TestContext context, _) = await StartHeldAsync();
        await ActivateAndTickAsync(context);
        var hold = (SetAsideHold)typeof(ServiceControlRuntime)
            .GetField("setAsideHold", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(context.Runtime)!;
        int before = context.Hub.Published.Count;

        await hold.ReleaseAsync();
        Assert.Equal(ControlsOffReason.None, context.Runtime.GetStatus().ControlsOffReason);
        typeof(ServiceControlRuntime).GetMethod("PublishStatusUpdate", BindingFlags.Instance | BindingFlags.NonPublic)!
            .Invoke(context.Runtime, [(Func<ServiceStatusSnapshot, ServiceStatusSnapshot>)(status => status)]);

        Assert.Equal(before + 1, context.Hub.Published.Count);
        Assert.Equal(ControlsOffReason.None, context.Hub.Published[^1].ControlsOffReason);
    }

    // Nothing is sent unless the end of the hold is stored first.
    [Fact]
    public async Task SetAside_ApplySendsNothingWhenItsEndCannotBeStored()
    {
        (TestContext context, _) = await StartHeldAsync();
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;
        Directory.CreateDirectory(SetAsideReleasePath);

        ControlOperationResult applied = await ApplySettingsAsync(context);

        Assert.Equal(ControlOperationStatus.Failed, applied.Status);
        await ActivateAndTickAsync(context);
        AssertNoHardwareWrite(context);
        AssertHeld(context);
    }

    // The first change of Apply is doubtful. The hold is over, and the ordinary
    // confirmation keeps it from being sent again.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task SetAside_ADoubtfulChangeOfApplyIsHeldByTheOrdinaryConfirmation(bool stepsRemain)
    {
        (TestContext context, _) = await StartHeldAsync();
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;
        if (stepsRemain)
        {
            context.Device.MutatePerformanceBeforeQueuedFailure = true;
            context.Device.PerformanceFailures.Enqueue(new BladeWriteException(WriteSubmissionState.Indeterminate, "The laptop did not answer."));
            context.Device.BeforeQueuedPerformanceFailure = () => context.Device.ReadStateFailure = new IOException("The laptop did not answer.");
        }
        else { context.Device.AfterSetter = _ => context.Device.ReadStateFailure = new IOException("The laptop did not answer."); }

        ControlOperationResult applied = await ApplySettingsAsync(context);

        Assert.Equal(ControlOperationStatus.Failed, applied.Status);
        Assert.StartsWith(SetAsideEndedUnapplied, applied.Message, StringComparison.Ordinal);
        Assert.True(File.Exists(SetAsideReleasePath));
        Assert.Equal(ControlsOffReason.None, context.Runtime.GetStatus().ControlsOffReason);
        int sent = context.Device.TotalSetterCalls;
        Assert.NotEmpty(context.Runtime.GetStatus().UnconfirmedWrites);
        Assert.True(stepsRemain == sent < 4, $"{sent} changes were sent.");
        Assert.Null(typeof(ServiceControlRuntime).GetField("pendingTransitionContinuation", BindingFlags.Instance | BindingFlags.NonPublic)!.GetValue(context.Runtime));
        await ActivateAndTickAsync(context);
        Assert.Equal(sent, context.Device.TotalSetterCalls);

        // The laptop answers again and confirms that change. The steps after it are not sent by themselves.
        context.Device.AfterSetter = null;
        context.Device.ReadStateFailure = null;
        await context.Runtime.ObserveAsync(default);
        Assert.Empty(context.Runtime.GetStatus().UnconfirmedWrites);
        await ActivateAndTickAsync(context);
        await context.Runtime.RestoreLightingRendererAsync(default);
        Assert.Equal(sent, context.Device.TotalSetterCalls);
        Assert.False(context.Runtime.GetStatus().WritesBlocked);
    }

    private const string SetAsideEnded = "OpenBlade can control this laptop again. Use the controls as usual.";
    private const string SetAsideEndedUnapplied =
        "OpenBlade can control this laptop again, but not all of your settings were applied. Check your settings and choose again any that did not apply.";

    // The hold closes writes. It is not an unresolved transaction, so Fan Stop
    // is refused and not fenced, and both actions and a normal stop still work.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task SetAside_FanStopIsRefusedAndNotFencedWhileHeld(bool cleanStop)
    {
        (TestContext context, _) = await StartHeldAsync(cleanStop: cleanStop,
            left: LeftBehind with { Performance = PerformancePreset.Balanced });
        async Task NotFencedAsync()
        {
            Assert.Equal(FanStopState.Inactive, context.Runtime.GetStatus().FanStopStatus.State);
            Assert.False(context.Runtime.GetStatus().FanStopStatus.CanStop);
            FanStopAdmission admission = await context.Runtime.ReadFanStopServiceAdmissionAsync(default);
            Assert.Equal((true, false, false), (admission.TransactionResolved, admission.WritesOpen, admission.CanStop));
            context.Runtime.RequireMailboxGuardianQuiescent();
        }
        await context.Runtime.MaintainFanCurveAsync(default);
        await NotFencedAsync();
        await ActivateAndTickAsync(context);
        await NotFencedAsync();
        ControlOperationResult stop = await context.Runtime.SetFanStopModeAsync(FanStopMode.Stop, () => true, default);
        Assert.Equal((ControlOperationStatus.Blocked, SetAsideHold.Message), (stop.Status, stop.Message));
        backends.AssertUnused();
        await NotFencedAsync();
        // The shown state still follows the laptop.
        context.Device.ConfirmedState = context.Device.ConfirmedState with { Fans = FanMode.Maximum };
        await context.Runtime.ObserveAsync(default);
        Assert.Equal(FanMode.Maximum, context.Runtime.GetStatus().ConfirmedState!.Fans);

        context.Provider.Device = context.Device;
        ControlOperationResult fans = await SetFansAutomaticAsync(context);
        Assert.True(fans.Status == ControlOperationStatus.Applied, fans.Message);
        await context.Runtime.MaintainFanCurveAsync(default);
        await NotFencedAsync();
        ControlOperationResult applied = await ApplySettingsAsync(context);
        Assert.True(applied.Status == ControlOperationStatus.Applied, applied.Message);
        await ActivateAndTickAsync(context);
        FanStopAdmission open = await context.Runtime.ReadFanStopServiceAdmissionAsync(default);
        Assert.Equal((true, true), (open.TransactionResolved, open.WritesOpen));
        await context.Runtime.PrepareForShutdownAsync(default);
        context.Runtime.RequireMailboxGuardianQuiescent();
    }

    [Fact]
    public async Task SetAside_ANormalStopWhileHeldLeavesFanStopQuiet()
    {
        (TestContext context, List<string> calls) = await StartHeldAsync();
        await ActivateAndTickAsync(context);
        await context.Runtime.PrepareForShutdownAsync(default);
        context.Runtime.RequireMailboxGuardianQuiescent();
        AssertOnlyRead(context, calls);
    }

    // What fences Fan Stop without a hold fences it with one.
    [Theory]
    [InlineData("open reservation")]
    [InlineData("lost guardian")]
    [InlineData("write in doubt")]
    public async Task SetAside_ARealFanStopFenceStillFencesWhileHeld(string fence)
    {
        if (fence == "open reservation") { backends.Guardian.StartupDisposition = FanStopStartupDisposition.Unresolved; }
        if (fence == "write in doubt")
        {
            Directory.CreateDirectory(directory);
            File.WriteAllText(Path.Combine(directory, "laptop-control-pending.json"), "{damaged");
        }
        (TestContext context, _) = await StartHeldAsync();
        if (fence == "lost guardian") { backends.Guardian.Set(backends.Guardian.Snapshot with { Unresolved = true }); }
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;

        Assert.Equal(FanStopState.RecoveryRequired, context.Runtime.GetStatus().FanStopStatus.State);
        ControlOperationResult refused = new(ControlOperationStatus.Blocked, "Fan Stop has not finished. Nothing was changed.");
        Assert.Equal(refused, await SetFansAutomaticAsync(context));
        Assert.Equal(refused, await ApplySettingsAsync(context));
        AssertNoHardwareWrite(context);
        Assert.False(File.Exists(SetAsideReleasePath));
        Assert.Throws<IOException>(context.Runtime.RequireMailboxGuardianQuiescent);
    }

    // The proof that the held tests would see these backends: they answer once
    // the hold is over.
    [Fact]
    public async Task SetAside_BackendsWithTheirOwnDeviceWorkAgainAfterApply()
    {
        (TestContext context, _) = await StartHeldAsync();
        await ActivateAndTickAsync(context);
        Assert.Equal(new(ControlOperationStatus.Blocked, SetAsideHold.Message),
            await context.Runtime.SetDisplayBrightnessHidUsageAsync(DisplayBrightnessHidUsage.Released, default));
        backends.AssertUnused();
        context.Provider.Device = context.Device;
        Assert.Equal(ControlOperationStatus.Applied, (await ApplySettingsAsync(context)).Status);

        Assert.Equal(ControlOperationStatus.Applied,
            (await context.Runtime.SetDisplayBrightnessHidUsageAsync(DisplayBrightnessHidUsage.Released, default)).Status);
        Assert.Equal([DisplayBrightnessHidUsage.Released], backends.Brightness.Usages);
        ControlOperationResult cpu = await context.Runtime.SetCpuTuningAsync(CpuTuningTarget.LiveNow, new(null, new(true, -2)), () => true, default);
        Assert.True(backends.Curve.Sent.Count > 0, cpu.Message);
    }

    // The admission of the ordinary fan command, configuration included.
    [Fact]
    public async Task SetAside_AQuarantinedConfigurationRefusesBothActions()
    {
        Directory.CreateDirectory(directory);
        TestContext context = CreateContext(providerAvailable: true, initialize: false, nativeHandbackStore: SetAsideStore());
        context.Device.Capabilities = HandbackCapabilities;
        context.Device.ConfirmedState = LeftBehind;
        BatteryConfiguration loaded = await context.Store.LoadAsync(default);
        context.Runtime.Initialize(loaded with
        {
            Disposition = ConfigurationLoadDisposition.Quarantined,
            QuarantineReason = ConfigurationQuarantineReason.InvalidDocument,
        }, PowerSource.PluggedIn);
        await context.Runtime.ObserveAsync(default);

        ControlOperationResult fans = await SetFansAutomaticAsync(context);
        Assert.Equal(ControlOperationStatus.Blocked, fans.Status);
        Assert.Contains("read-only", fans.Message, StringComparison.Ordinal);
        Assert.Equal(fans, await ApplySettingsAsync(context));
        AssertNoHardwareWrite(context);
        Assert.False(File.Exists(SetAsideReleasePath));
    }

    // One admission for both: what refuses the ordinary fan command refuses the
    // held one with the same words, and it refuses Apply before its end is stored.
    [Theory]
    [InlineData("session")]
    [InlineData("session during admission")]
    [InlineData("unread request")]
    [InlineData("unknown adapter")]
    public async Task SetAside_AHeldActionIsRefusedAsTheOrdinaryFanCommandIs(string missing)
    {
        async Task<(TestContext Context, Func<bool> Controls)> StartAsync(NativeHandbackStore? store)
        {
            Directory.CreateDirectory(directory);
            string pending = Path.Combine(directory, "laptop-control-pending.json");
            if (missing == "unread request") { File.WriteAllText(pending, "{damaged"); }
            (TestContext context, _) = await StartHeldAsync(ownDevices: false, store: store);
            await ActivateAndTickAsync(context);
            context.Provider.Device = context.Device;
            if (missing == "unknown adapter")
            {
                context.Telemetry.Current = CreateTelemetry(PowerSource.ExternalUnknown);
                context.Device.AdapterPowerState = AdapterPowerState.Unknown;
                await context.Runtime.HandlePowerSourceChangedAsync(default);
                await context.Runtime.ObserveAsync(default);
            }
            int asked = 0;
            return (context, () => missing switch { "session" => false, "session during admission" => ++asked == 1, _ => true });
        }
        static Task<ControlOperationResult> FansAsync(TestContext context, Func<bool> controls) =>
            context.Runtime.SetFanControlOverrideAsync(new(FanMode.Automatic, OverrideLifetime.Persistent), null, controls, default);

        (TestContext ordinary, Func<bool> ordinaryControls) = await StartAsync(NativeHandbackStore.Unbound);
        ControlOperationResult expected = await FansAsync(ordinary, ordinaryControls);
        Assert.Equal(ControlOperationStatus.Blocked, expected.Status);

        (TestContext held, Func<bool> heldControls) = await StartAsync(null);
        ControlOperationResult fans = await FansAsync(held, heldControls);
        // The ordinary command says first that it stored the setting. The held one stores none.
        const string stored = "Fan override intent was stored. Hardware result: ";
        Assert.Equal((expected.Status, expected.Message.Replace(stored, "", StringComparison.Ordinal)), (fans.Status, fans.Message));
        (held, heldControls) = await StartAsync(null);
        Assert.Equal(ControlOperationStatus.Blocked, (await ApplySettingsAsync(held, heldControls)).Status);
        AssertNoHardwareWrite(held);
        Assert.False(File.Exists(SetAsideReleasePath));
    }

    // The last read before the write or before the stored end has passed. What
    // changes after it still stops the action.
    [Theory]
    [InlineData("fans", "low power")]
    [InlineData("fans", "session")]
    [InlineData("fans", "configuration")]
    [InlineData("fans", "paused")]
    [InlineData("apply", "low power")]
    [InlineData("apply", "session")]
    [InlineData("apply", "paused")]
    public async Task SetAside_AnActionChecksAgainRightBeforeItsFirstChange(string action, string change)
    {
        (TestContext context, _) = await StartHeldAsync();
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;
        bool controls = true;
        context.Device.AfterReadState = () =>
        {
            context.Device.AfterReadState = null;
            switch (change)
            {
                case "low power": context.LowPowerGate.Enter(); break;
                case "session": controls = false; break;
                case "paused": context.Provider.IsExperimentalWritesPaused = true; break;
                case "configuration":
                    typeof(ServiceControlRuntime).GetField("activeConfigurationDisposition", BindingFlags.Instance | BindingFlags.NonPublic)!
                        .SetValue(context.Runtime, (int)ConfigurationLoadDisposition.Quarantined);
                    break;
            }
        };

        ControlOperationResult result = action == "apply"
            ? await ApplySettingsAsync(context, () => controls)
            : await context.Runtime.SetFanControlOverrideAsync(new(FanMode.Automatic, OverrideLifetime.Persistent), null, () => controls, default);

        Assert.Equal(ControlOperationStatus.Blocked, result.Status);
        Assert.Null(context.Device.AfterReadState);
        AssertNoHardwareWrite(context);
        Assert.False(File.Exists(SetAsideReleasePath));
        Assert.True(context.Runtime.GetStatus().WritesBlocked);
    }

    // A power adapter OpenBlade cannot classify admits the fans for a laptop
    // that supports it, as without a hold. A whole profile needs the source.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task SetAside_AnUnclassifiedAdapterAdmitsOnlyTheFansAndOnlyWhereSupported(bool supported)
    {
        (TestContext context, _) = await StartHeldAsync(context => context.Device.Capabilities = context.Device.Capabilities with
        { SupportsOrdinaryThermalControlOnUnclassifiedExternalPower = supported });
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;
        context.Telemetry.Current = CreateTelemetry(PowerSource.ExternalUnknown);
        context.Device.AdapterPowerState = AdapterPowerState.Unknown;
        await context.Runtime.HandlePowerSourceChangedAsync(default);
        // The user still reads why nothing changes, not only that the adapter is unknown.
        Assert.Contains(SetAsideHold.Message, context.Runtime.GetStatus().Message, StringComparison.Ordinal);
        await context.Runtime.ObserveAsync(default);
        Assert.Contains(SetAsideHold.Message, context.Runtime.GetStatus().Message, StringComparison.Ordinal);

        Assert.Equal(ControlOperationStatus.Blocked, (await ApplySettingsAsync(context)).Status);
        ControlOperationResult fans = await SetFansAutomaticAsync(context);

        Assert.True(fans.Status == (supported ? ControlOperationStatus.Applied : ControlOperationStatus.Blocked), fans.Message);
        Assert.Equal(supported ? 1 : 0, context.Device.TotalSetterCalls);
        Assert.False(File.Exists(SetAsideReleasePath));
        AssertHeld(context);

        // The adapter is known again, and nothing of that time keeps writes closed.
        context.Telemetry.Current = CreateTelemetry(PowerSource.PluggedIn);
        await context.Runtime.HandlePowerSourceChangedAsync(default);
        AssertHeld(context);
        ControlOperationResult applied = await ApplySettingsAsync(context);
        Assert.True(applied.Status == ControlOperationStatus.Applied, applied.Message);
        Assert.False(context.Runtime.GetStatus().WritesBlocked);
    }

    // The end is stored, so the user has asked for the settings: a client that
    // goes away does not stop them.
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task SetAside_AClientThatLeavesAfterTheStoredEndDoesNotStopTheSettings(bool cleanStop)
    {
        (TestContext context, _) = await StartHeldAsync(cleanStop: cleanStop);
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;
        using var client = new CancellationTokenSource();

        ControlOperationResult applied = await ApplySettingsAsync(context, () =>
        {
            if (File.Exists(SetAsideReleasePath)) { client.Cancel(); }
            return true;
        }, client.Token);

        Assert.True(client.IsCancellationRequested);
        Assert.True(applied.Status == ControlOperationStatus.Applied, applied.Message);
        Assert.Equal((PerformancePreset.Balanced, FanMode.Automatic), (context.Device.ConfirmedState.Performance, context.Device.ConfirmedState.Fans));
    }

    // Before the stored end, a client that leaves changes nothing.
    [Fact]
    public async Task SetAside_AClientThatLeavesBeforeTheStoredEndKeepsTheHold()
    {
        (TestContext context, _) = await StartHeldAsync();
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;
        using var client = new CancellationTokenSource();
        client.Cancel();
        await Assert.ThrowsAnyAsync<OperationCanceledException>(() => ApplySettingsAsync(context, client: client.Token));
        Assert.False(File.Exists(SetAsideReleasePath));
        AssertHeld(context);
        AssertNoHardwareWrite(context);
    }

    // The end is stored and the settings then fail. The answer says so, nothing
    // is applied later without the user, and the ordinary controls work.
    [Theory]
    [InlineData(true, "session")]
    [InlineData(false, "session")]
    [InlineData(true, "laptop")]
    [InlineData(false, "laptop")]
    [InlineData(true, "service stop")]
    [InlineData(false, "service stop")]
    [InlineData(true, "low power")]
    [InlineData(false, "low power")]
    [InlineData(true, "error")]
    public async Task SetAside_SettingsThatFailAfterTheStoredEndAreNotAppliedLater(bool cleanStop, string failure)
    {
        // The laptop has the plugged-in profile, except for its lighting. Otherwise
        // the change of the power source below would count as one from outside
        // OpenBlade, which already holds back everything later.
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        LightingSettings lighting = LightingSettingsFactory.SpectrumCycling(50);
        profiles = profiles with { PluggedIn = profiles.PluggedIn with { Lighting = lighting }, Battery = profiles.Battery with { Lighting = lighting } };
        (TestContext context, _) = await StartHeldAsync(cleanStop: cleanStop, profiles: profiles, left: LeftBehind with
        { Performance = profiles.PluggedIn.Performance, Fans = profiles.PluggedIn.Fans, Lighting = LightingSettingsFactory.SpectrumCycling(40) });
        await ActivateAndTickAsync(context);
        context.Provider.Device = context.Device;
        // The power source changed while the hold stood; it must not start a transition later either.
        context.Telemetry.Current = CreateTelemetry(PowerSource.Battery);
        using var stop = new CancellationTokenSource();
        int reads = context.Device.StateReadCalls;
        bool Controls()
        {
            if (failure == "laptop" && context.Device.StateReadCalls > reads) { context.Provider.Available = false; }
            if (failure == "service stop" && context.Device.StateReadCalls > reads) { stop.Cancel(); }
            if (failure == "error" && File.Exists(SetAsideReleasePath)) { throw new IOException("The session could not be read."); }
            return failure != "session" || !File.Exists(SetAsideReleasePath);
        }
        if (failure == "low power")
        { context.Device.AfterReadState = () => { if (File.Exists(SetAsideReleasePath)) { context.LowPowerGate.Enter(); } }; }

        if (failure == "service stop")
        { await Assert.ThrowsAnyAsync<OperationCanceledException>(() => ApplySettingsAsync(context, Controls, serviceStop: stop.Token)); }
        else
        {
            ControlOperationResult applied = await ApplySettingsAsync(context, Controls);
            Assert.Equal(ControlOperationStatus.Failed, applied.Status);
            Assert.StartsWith(SetAsideEndedUnapplied, applied.Message, StringComparison.Ordinal);
            Assert.DoesNotContain("will be applied", applied.Message, StringComparison.Ordinal);
        }

        Assert.True(File.Exists(SetAsideReleasePath));
        AssertNoHardwareWrite(context);
        context.Provider.Available = true;
        context.Device.AfterReadState = null;
        if (failure == "low power") { Assert.True(context.LowPowerGate.Exit()); }
        await context.Runtime.RestoreLightingRendererAsync(default);
        await context.Runtime.ObserveAsync(default);
        await ActivateAndTickAsync(context);
        await context.Runtime.RestoreLightingRendererAsync(default);
        await context.Runtime.ObserveAsync(default);
        AssertNoHardwareWrite(context);

        ControlOperationResult ended = new(ControlOperationStatus.Blocked, SetAsideEnded);
        Assert.Equal(ended, await ApplySettingsAsync(context));
        Assert.False(context.Runtime.GetStatus().WritesBlocked);
        ControlOperationResult ordinary = await context.Runtime.SetFanControlOverrideAsync(
            new(FanMode.Maximum, OverrideLifetime.Persistent), null, () => true, default);
        Assert.True(ordinary.Status == ControlOperationStatus.Applied, ordinary.Message);
    }

    [Theory]
    [InlineData("missing", true)]
    [InlineData("empty", true)]
    [InlineData("cut", true)]
    [InlineData("longer", true)]
    [InlineData("another", true)]
    [InlineData("same", false)]
    public async Task SetAside_OnlyTheStoredEndOfThisSetAsideEndsTheHold(string stored, bool holds)
    {
        Directory.CreateDirectory(directory);
        SetAsideHold written = SetAsideHold.Open(SetAsideNote, SetAsideReleasePath)!;
        await written.ReleaseAsync();
        Assert.False(written.Stands);
        byte[] end = File.ReadAllBytes(SetAsideReleasePath);
        switch (stored)
        {
            case "missing": File.Delete(SetAsideReleasePath); break;
            case "empty": File.WriteAllBytes(SetAsideReleasePath, []); break;
            case "cut": File.WriteAllBytes(SetAsideReleasePath, end[..^1]); break;
            case "longer": File.WriteAllBytes(SetAsideReleasePath, [.. end, 10]); break;
        }
        NativeSetAsideNote note = stored == "another" ? SetAsideNote with { Id = new string('0', 32) } : SetAsideNote;
        Assert.Equal(holds, SetAsideHold.Open(note, SetAsideReleasePath)?.Stands == true);
    }

    // The cooling pad has its own HID device, which the held provider cannot stop.
    [Fact]
    public async Task SetAside_TheCoolingPadIsHeldToo()
    {
        Directory.CreateDirectory(directory);
        var pad = new LifecyclePad();
        var user = new SecurityIdentifier(HandbackSid);
        ProfileSet profiles = ProfileDefaults.CreateSafeDefaults();
        var settings = new CoolingPadSettings { FanMode = CoolingPadFanMode.Fixed, FixedRpm = 1500 };
        var repository = new RecordingUserConfigurationRepository(new Dictionary<string, ProfileSet>
        {
            [user.Value] = profiles with { PluggedIn = profiles.PluggedIn with { CoolingPad = settings } },
            ["S-1-5-21-1-2-3-1002"] = profiles,
        }, directory);
        TestContext context = CreateContext(providerAvailable: true, userConfigurationRepository: repository,
            coolingPadDeviceProvider: new LifecyclePadProvider(pad), nativeHandbackStore: SetAsideStore());
        await context.Runtime.ObserveAsync(default);
        await context.Runtime.ActivateUserAsync(user, () => true, default);
        for (int tick = 0; tick < 3; tick++) { await context.Runtime.MaintainCoolingPadAsync(default); }

        ControlOperationResult result = await context.Runtime.SetCoolingPadSettingsAsync(settings, user, () => true, default);
        await context.Runtime.ActivateUserAsync(new SecurityIdentifier("S-1-5-21-1-2-3-1002"), () => true, default);

        Assert.NotEqual(ControlOperationStatus.Applied, result.Status);
        Assert.Equal((0, 0), (pad.FanWrites, pad.RestoreCalls));
    }

    public class Recorder<T> : DispatchProxy where T : class
    {
        private T inner = null!;
        private List<string> calls = null!;

        internal static T Over(T inner, List<string> calls)
        {
            T proxy = Create<T, Recorder<T>>();
            (((Recorder<T>)(object)proxy).inner, ((Recorder<T>)(object)proxy).calls) = (inner, calls);
            return proxy;
        }

        protected override object? Invoke(MethodInfo? targetMethod, object?[]? args)
        {
            lock (calls) { calls.Add(targetMethod!.Name); }
            try { return targetMethod.Invoke(inner, args); }
            catch (TargetInvocationException error) { ExceptionDispatchInfo.Throw(error.InnerException!); throw; }
        }
    }
}
