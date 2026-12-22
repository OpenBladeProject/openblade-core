using System.Runtime.CompilerServices;
using Microsoft.Win32.SafeHandles;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

public sealed partial class ExperimentalBladeFactoryTests
{
    [Theory]
    [InlineData(true)]
    [InlineData(false)]
    public void Rz090530Capabilities_ReportWritableRznb11ThxAudio(bool enabled)
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(
            item => item.ProductId == 0x02C5);

        DeviceCapabilities capabilities = ExperimentalBladePort.CreateCapabilities(model, enabled);

        ThxAudioCapabilities capability =
            Assert.IsType<ThxAudioCapabilities>(capabilities.ThxAudio);
        Assert.Equal(DeviceFeatureAccess.ReadWrite, capability.Access);
        Assert.Equal(ThxAudioProductIds.Rznb11, capability.ProductId);
    }

    [Theory]
    [InlineData(0x029F)]
    [InlineData(0x029D)]
    [InlineData(0x0255)]
    [InlineData(0x02A0)]
    public void OtherExperimentalCapabilities_DoNotReportThxAudio(int productId)
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(
            item => item.ProductId == productId);

        Assert.Null(ExperimentalBladePort.CreateCapabilities(model, true).ThxAudio);
    }

    [Theory]
    [InlineData(0x0F, 0x98)]
    [InlineData(0x07, 0x8F)]
    public async Task Blade18Factory_DoesNotProbeOptionalGettersAndKeepsCoreReadsAvailable(
        int optionalClass,
        int optionalCommand)
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == 0x02A0);
        var native = new Native(1) { ProductId = model.ProductId };
        var io = new Io
        {
            StatusFailure = ((byte)optionalClass, (byte)optionalCommand),
            StatusFailuresRemaining = 1,
        };
        var factory = new ExperimentalBladeFactory(model, new Identity(model.ProductName), native,
            new Guard(), io, () => PowerSource.ExternalUnknown);
        IProductionLightingPortFactory lighting = factory.CreateLightingFactory();
        Assert.Contains(LightingEffect.Spectrum, lighting.Capabilities.LightingEffects);
        Assert.Contains(LightingEffect.Spectrum, factory.PotentialCapabilities.LightingEffects);
        Assert.True(lighting.Capabilities.SupportsKeyboardBrightness);
        Assert.DoesNotContain(OneShotLaptopControl.StartupAnimation, factory.Capabilities.OneShotLaptopControls);
        Assert.True(factory.Capabilities.SupportsTemporaryFullCharge);
        Assert.True(factory.PotentialCapabilities.SupportsTemporaryFullCharge);
        bool active = true;
        HidSessionResult<IProductionLightingPort> opened = await lighting.OpenAsync(() => active, CancellationToken.None);
        Assert.Null(opened.Failure);
        await using ExperimentalBladePort port = Assert.IsType<ExperimentalBladePort>(opened.Value);
        Assert.Equal(new byte[] { 0x82, 0x82, 0x86 }, io.Commands);
        Assert.DoesNotContain((byte)optionalCommand, io.Commands);
        Assert.Equal(1, io.StatusFailuresRemaining);
        Assert.Equal((byte)12, port.Capabilities.Blade18KeyboardLayoutId);
        Assert.DoesNotContain(OneShotLaptopControl.StartupAnimation, factory.Capabilities.OneShotLaptopControls);
        Assert.True(factory.Capabilities.SupportsTemporaryFullCharge);
        Assert.Contains(OneShotLaptopControl.StartupAnimation, factory.PotentialCapabilities.OneShotLaptopControls);
        Assert.True(factory.PotentialCapabilities.SupportsTemporaryFullCharge);

        ProductionPerformanceFanState thermal =
            await port.QueryPerformanceFanStateAsync(CancellationToken.None);
        ConfirmedBatteryState battery = await port.QueryProtectionAsync(CancellationToken.None);
        LightingSettings? lightingState = await port.ReadStateAsync(CancellationToken.None);

        Assert.Equal(PerformancePreset.Balanced, thermal.Performance);
        Assert.Equal(FanMode.Automatic, thermal.Fans);
        Assert.False(battery.ProtectionEnabled);
        Assert.Null(battery.ChargeLimitPercent);
        Assert.Null(battery.TemporaryFullCharge);
        Assert.Equal(LightingEffect.Off, lightingState?.Effect);
        Assert.DoesNotContain((byte)optionalCommand, io.Commands);
        Assert.Equal(1, io.StatusFailuresRemaining);
        Assert.All(io.Commands, command => Assert.True(command >= 0x80));

        active = false;
        int commandCount = io.Commands.Count;
        BladeWriteException failure = await Assert.ThrowsAsync<BladeWriteException>(() =>
            port.SetLightingAsync(LightingSettingsFactory.SpectrumCycling(77), CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Equal(commandCount, io.Commands.Count);
        Assert.Contains(LightingEffect.Spectrum, port.Capabilities.LightingEffects);
        Assert.True(port.Capabilities.SupportsKeyboardBrightness);
    }

    [Fact]
    public async Task Blade18LayoutStatusFailure_RetiresBeforeOneFreshInterfaceOnlyReopen()
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == 0x02A0);
        var identity = new Identity(model.ProductName);
        var guard = new Guard();
        var native = new Native(1) { ProductId = model.ProductId };
        var io = new Io
        {
            Events = native.Events,
            StatusFailure = (0x00, 0x86),
            StatusFailuresRemaining = 1,
        };
        var factory = new ExperimentalBladeFactory(model, identity, native, guard, io,
            () => PowerSource.ExternalUnknown);

        HidSessionResult<IProductionBatteryPort> opened =
            await factory.OpenAsync(CancellationToken.None);

        Assert.Null(opened.Failure);
        ExperimentalBladePort port = Assert.IsType<ExperimentalBladePort>(opened.Value);
        Assert.Equal(new byte[] { 0x82, 0x82, 0x86, 0x82, 0x82 }, io.Commands);
        Assert.Equal(2, native.BoundCount);
        Assert.Equal(1, native.DisposeCounts[0]);
        Assert.True(identity.ReadCount >= 2);
        Assert.Null(port.Capabilities.Blade18KeyboardLayoutId);
        Assert.True(native.Events.IndexOf("close:500") < native.Events.IndexOf("open:501"));
        int closed = native.Events.IndexOf("close:500");
        Assert.DoesNotContain(native.Events.Skip(closed + 1),
            item => item.StartsWith("query:500:", StringComparison.Ordinal));

        ProductionPerformanceFanState thermal =
            await port.QueryPerformanceFanStateAsync(CancellationToken.None);
        ConfirmedBatteryState battery = await port.QueryProtectionAsync(CancellationToken.None);
        LightingSettings? lighting = await port.ReadStateAsync(CancellationToken.None);

        Assert.Equal(PerformancePreset.Balanced, thermal.Performance);
        Assert.False(battery.ProtectionEnabled);
        Assert.Equal(LightingEffect.Off, lighting?.Effect);
        Assert.All(io.Commands, command => Assert.True(command >= 0x80));
        await port.DisposeAsync();
        Assert.Equal(2, native.DisposeCounts[0]);
    }

    [Fact]
    public async Task Blade14Factory_ReadsEditionOnceBeforePublishingThePort()
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == 0x02C5);
        var native = new Native(1) { ProductId = model.ProductId };
        var io = new Io();
        var factory = new ExperimentalBladeFactory(model, new Identity(model.ProductName), native,
            new Guard(), io, () => PowerSource.ExternalUnknown);

        HidSessionResult<IProductionBatteryPort> opened = await factory.OpenAsync(CancellationToken.None);

        Assert.Null(opened.Failure);
        await using ExperimentalBladePort port = Assert.IsType<ExperimentalBladePort>(opened.Value);
        Assert.Equal(new byte[] { 0x82, 0x82, 0x86 }, io.Commands);
        Assert.All(io.Commands, command => Assert.True(command >= 0x80));
        Assert.Equal((byte)12, port.Capabilities.Blade14KeyboardEdition);
        Assert.Null(port.Capabilities.Blade18KeyboardLayoutId);
        Assert.Equal(1, native.BoundCount);
    }

    [Fact]
    public async Task Blade14EditionStatusFailure_ReopensOnceWithoutRepeatingTheReadOrGuessing()
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == 0x02C5);
        var native = new Native(1) { ProductId = model.ProductId };
        var io = new Io
        {
            Events = native.Events,
            StatusFailure = (0x00, 0x86),
            StatusFailuresRemaining = 1,
        };
        var factory = new ExperimentalBladeFactory(model, new Identity(model.ProductName), native,
            new Guard(), io, () => PowerSource.ExternalUnknown);

        HidSessionResult<IProductionBatteryPort> opened = await factory.OpenAsync(CancellationToken.None);

        Assert.Null(opened.Failure);
        await using ExperimentalBladePort port = Assert.IsType<ExperimentalBladePort>(opened.Value);
        Assert.Equal(new byte[] { 0x82, 0x82, 0x86, 0x82, 0x82 }, io.Commands);
        Assert.Equal(2, native.BoundCount);
        Assert.Null(port.Capabilities.Blade14KeyboardEdition);
        Assert.Equal(KeyboardLightingLayoutIds.Rz09_0530, port.Capabilities.KeyboardLightingLayoutId);
    }

    [Fact]
    public async Task Blade18LayoutStatusFailure_CancellationAtRetirementStopsBeforeReopen()
    {
        using var cancellation = new CancellationTokenSource();
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == 0x02A0);
        var native = new Native(1)
        {
            ProductId = model.ProductId,
            AfterSessionClosed = cancellation.Cancel,
        };
        var io = new Io
        {
            StatusFailure = (0x00, 0x86),
            StatusFailuresRemaining = 1,
        };
        var factory = new ExperimentalBladeFactory(model, new Identity(model.ProductName), native,
            new Guard(), io, () => PowerSource.ExternalUnknown);

        HidSessionResult<IProductionBatteryPort> result = await factory.OpenAsync(cancellation.Token);

        Assert.Null(result.Value);
        Assert.Equal(HidSessionFailureKind.Canceled, result.Failure);
        Assert.Equal(1, native.BoundCount);
        Assert.Equal(1, native.DisposeCounts[0]);
        Assert.Equal(new byte[] { 0x82, 0x82, 0x86 }, io.Commands);
        Assert.All(io.Commands, command => Assert.True(command >= 0x80));
    }

    [Fact]
    public async Task Blade18LayoutStatusFailure_CleanupFailureStopsBeforeReopen()
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == 0x02A0);
        var native = new Native(1)
        {
            ProductId = model.ProductId,
            AfterSessionClosed = () => throw new IOException("Test cleanup failure."),
        };
        var io = new Io
        {
            StatusFailure = (0x00, 0x86),
            StatusFailuresRemaining = 1,
        };
        var factory = new ExperimentalBladeFactory(model, new Identity(model.ProductName), native,
            new Guard(), io, () => PowerSource.ExternalUnknown);

        IOException failure = await Assert.ThrowsAsync<IOException>(() => factory.OpenAsync(CancellationToken.None));

        Assert.Equal("Test cleanup failure.", failure.Message);
        Assert.Equal(1, native.BoundCount);
        Assert.Equal(1, native.DisposeCounts[0]);
        Assert.Equal(new byte[] { 0x82, 0x82, 0x86 }, io.Commands);
        Assert.All(io.Commands, command => Assert.True(command >= 0x80));
    }

    [Fact]
    public async Task Blade18LayoutStatusFailure_FreshAdmissionFailureDoesNotReturnPoisonedPort()
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == 0x02A0);
        var identity = new Identity(model.ProductName);
        var native = new Native(1) { ProductId = model.ProductId };
        native.AfterSessionClosed = () => identity.Present = false;
        var io = new Io
        {
            StatusFailure = (0x00, 0x86),
            StatusFailuresRemaining = 1,
        };
        var factory = new ExperimentalBladeFactory(model, identity, native,
            new Guard(), io, () => PowerSource.ExternalUnknown);

        HidSessionResult<IProductionBatteryPort> result =
            await factory.OpenAsync(CancellationToken.None);

        Assert.Null(result.Value);
        Assert.Equal(HidSessionFailureKind.IdentityBlocked, result.Failure);
        Assert.Equal(1, native.BoundCount);
        Assert.Equal(1, native.DisposeCounts[0]);
        Assert.Equal(new byte[] { 0x82, 0x82, 0x86 }, io.Commands);
        Assert.All(io.Commands, command => Assert.True(command >= 0x80));
    }

    [Theory]
    [InlineData(0x029F)]
    [InlineData(0x029D)]
    [InlineData(0x02C5)]
    [InlineData(0x0255)]
    public async Task LightingAdapter_AllExperimentalModelsOpenExactHid(int productId)
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == productId);
        var native = new Native(1) { ProductId = model.ProductId };
        var io = new Io();
        var factory = new ExperimentalBladeFactory(model, new Identity(model.ProductName), native,
            new Guard(), io, () => PowerSource.ExternalUnknown);
        IProductionLightingPortFactory lighting = factory.CreateLightingFactory();

        Assert.True(lighting.Capabilities.SupportsKeyboardBrightness);
        Assert.NotEmpty(lighting.Capabilities.LightingEffects);
        HidSessionResult<IProductionLightingPort> result = await lighting.OpenAsync(CancellationToken.None);

        Assert.Null(result.Failure);
        await using IProductionLightingPort port = Assert.IsType<ExperimentalBladePort>(result.Value);
        // Only RZ09-0530 adds its exact read-only edition getter after the two admission reads.
        Assert.Equal(productId == 0x02C5 ? new byte[] { 0x82, 0x82, 0x86 } : new byte[] { 0x82, 0x82 }, io.Commands);
        Assert.Equal(1, native.BoundCount);
        Assert.True(port.Capabilities.SupportsKeyboardBrightness);
        Assert.NotEmpty(port.Capabilities.LightingEffects);
    }

    [Fact]
    public async Task CancellationAfterSelectingFirstInterface_ReturnsCanceledAndDisposesBothHandles()
    {
        using var cancellation = new CancellationTokenSource();
        var native = new Native(2) { BeforeSecondInterfaceRecheck = cancellation.Cancel };
        var io = new Io();
        var factory = Create(native, io);

        HidSessionResult<IProductionBatteryPort> result = await factory.OpenAsync(cancellation.Token);

        Assert.Null(result.Value);
        Assert.Equal(HidSessionFailureKind.Canceled, result.Failure);
        Assert.Equal(2, native.BoundCount);
        Assert.All(native.DisposeCounts, count => Assert.Equal(1, count));
        Assert.Equal(2, io.Commands.Count);
        Assert.All(io.Commands, command => Assert.Equal((byte)0x82, command));
    }

    [Fact]
    public async Task CancellationDuringFunctionalProbe_ReturnsCanceledAndDisposesHandle()
    {
        using var cancellation = new CancellationTokenSource();
        var native = new Native(1);
        var io = new Io { AfterGet = cancellation.Cancel };
        var factory = Create(native, io);

        HidSessionResult<IProductionBatteryPort> result = await factory.OpenAsync(cancellation.Token);

        Assert.Null(result.Value);
        Assert.Equal(HidSessionFailureKind.Canceled, result.Failure);
        Assert.Equal(1, native.BoundCount);
        Assert.Equal(1, native.DisposeCounts[0]);
        Assert.Single(io.Commands);
        Assert.Equal((byte)0x82, io.Commands[0]);
    }

    [Fact]
    public async Task CancellationWhileSharedGateIsHeld_BlocksAdmissionAndDisposesHandle()
    {
        using var sharedCommandGate = new SemaphoreSlim(0, 1);
        using var cancellation = new CancellationTokenSource();
        var native = new Native(1);
        var io = new Io();
        var factory = new ExperimentalBladeFactory(
            ExperimentalBladeModels.All[0],
            new Identity(),
            native,
            new Guard(),
            io,
            () => PowerSource.ExternalUnknown,
            sharedCommandGate);

        Task<HidSessionResult<IProductionBatteryPort>> opening =
            factory.OpenAsync(cancellation.Token);

        Assert.False(opening.IsCompleted);
        Assert.Equal(1, native.BoundCount);
        Assert.Empty(io.Commands);

        cancellation.Cancel();
        HidSessionResult<IProductionBatteryPort> result =
            await opening.WaitAsync(TimeSpan.FromSeconds(1));

        Assert.Null(result.Value);
        Assert.Equal(HidSessionFailureKind.Canceled, result.Failure);
        Assert.Empty(io.Commands);
        Assert.Equal(1, native.DisposeCounts[0]);
    }

    [Fact]
    public async Task SharedGateAdmissionTimeout_PreservesResourceFailureInsteadOfRejectingIdentity()
    {
        using var sharedCommandGate = new SemaphoreSlim(0, 1);
        var native = new Native(1);
        var io = new Io();
        var factory = new ExperimentalBladeFactory(
            ExperimentalBladeModels.All[0], new Identity(), native, new Guard(), io,
            () => PowerSource.ExternalUnknown, sharedCommandGate);

        HidSessionResult<IProductionBatteryPort> result =
            await factory.OpenAsync(CancellationToken.None).WaitAsync(TimeSpan.FromSeconds(5));

        Assert.Null(result.Value);
        Assert.Equal(HidSessionFailureKind.Exhausted, result.Failure);
        Assert.Equal(HidSessionFailurePhase.SharedGateAdmission, result.Diagnostic?.Phase);
        Assert.Empty(io.Commands);
        Assert.Equal(1, native.DisposeCounts[0]);
        Assert.Contains(factory.GetDiagnostics().Observations,
            item => item.Operation == "InterfaceAdmission"
                && item.FailureCategory == "Exhausted/SharedGateAdmission");
        Assert.DoesNotContain(factory.GetDiagnostics().Observations,
            item => item.FailureCategory == "NoRespondingInterface");
    }

    [Fact]
    public async Task NonRespondingCandidate_DoesNotPolluteAcceptedInterfaceHistory()
    {
        var native = new Native(2);
        var io = new Io { RejectSecondInterface = true };
        var factory = Create(native, io);
        HidSessionResult<IProductionBatteryPort> result = await factory.OpenAsync(CancellationToken.None);
        Assert.Null(result.Failure);
        Assert.NotNull(result.Value);
        await using IProductionBatteryPort port = result.Value!;
        // The admitted session's HyperBoost SKU recheck is its only open-time record.
        Assert.DoesNotContain(factory.GetDiagnostics().Observations, item => item.Operation != "HyperBoostSystemSku");
        await port.QueryPerformanceFanStateAsync(CancellationToken.None);
        ExperimentalControlObservation observation = Assert.Single(factory.GetDiagnostics().Observations,
            item => item.Operation != "HyperBoostSystemSku");
        Assert.Equal("Confirmed", observation.Outcome);
        Assert.Equal("Performance", observation.Operation);
    }

    [Fact]
    public async Task UnsupportedMode_AdmitsInterfaceButRejectsThermalState()
    {
        var factory = Create(new Native(1), new Io { PerformanceMode = 99 });
        HidSessionResult<IProductionBatteryPort> result = await factory.OpenAsync(CancellationToken.None);
        Assert.Null(result.Failure);
        await using IProductionBatteryPort port = Assert.IsType<ExperimentalBladePort>(result.Value);
        RazerProtocolException failure = await Assert.ThrowsAsync<RazerProtocolException>(() =>
            port.QueryPerformanceFanStateAsync(CancellationToken.None));
        Assert.Equal(DeviceStateQuery.PerformanceAndFans, failure.StateQuery);
        Assert.Contains(factory.GetDiagnostics().Observations,
            item => item.Outcome == "UnsupportedState" && item.ConfirmedValue == "ReportedMode=99");
    }

    [Theory]
    [InlineData(true, false, 1)]
    [InlineData(false, true, 1)]
    [InlineData(false, false, 2)]
    public async Task WrongSelectorsTransportOrAmbiguousInterfaces_StillBlockAdmission(bool wrongSelector, bool failRead, int candidates)
    {
        var native = new Native(candidates);
        var io = new Io { WrongSelector = wrongSelector, FailRead = failRead, PerformanceMode = 99 };
        var factory = Create(native, io);
        HidSessionResult<IProductionBatteryPort> result = await factory.OpenAsync(CancellationToken.None);
        Assert.Null(result.Value);
        Assert.Equal(HidSessionFailureKind.IdentityBlocked, result.Failure);
        Assert.All(native.DisposeCounts, count => Assert.Equal(1, count));
        Assert.All(io.Commands, command => Assert.Equal((byte)0x82, command));
    }

    [Fact]
    public async Task MissingHostIdentity_BlocksInterfaceAdmissionBeforeQueries()
    {
        var native = new Native(1);
        var io = new Io();
        var factory = new ExperimentalBladeFactory(ExperimentalBladeModels.All[0], new Identity { Present = false },
            native, new Guard(), io, () => PowerSource.ExternalUnknown);
        HidSessionResult<IProductionBatteryPort> result = await factory.OpenAsync(CancellationToken.None);
        Assert.Equal(HidSessionFailureKind.IdentityBlocked, result.Failure);
        Assert.Null(result.Value);
        Assert.Empty(io.Commands);
        Assert.Equal(0, native.BoundCount);
    }

    [Fact]
    public async Task DarkLightingRecovery_UsesFreshSessionAndDrainsBeforeAcceptanceWithoutWriting()
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == 0x0255);
        var native = new Native(1) { ProductId = model.ProductId };
        var io = new Io { TrackLightingEffect = true };
        var factory = new ExperimentalBladeFactory(model, new Identity(model.ProductName), native,
            new Guard(), io, () => PowerSource.PluggedIn);
        HidSessionResult<IProductionBatteryPort> opened = await factory.OpenAsync(CancellationToken.None);
        var port = Assert.IsType<ExperimentalBladePort>(opened.Value);
        await Assert.ThrowsAsync<BladeWriteException>(() => port.SetLightingAsync(
            LightingSettingsFactory.SpectrumCycling(50), CancellationToken.None));
        Assert.True(factory.IsWritesPaused);
        Assert.Equal(3, io.LightingEffect);
        await port.DisposeAsync();
        int beforeRecovery = io.Commands.Count;

        ConfirmedDeviceState recovered = await factory.ResumeWritesAsync(observed =>
        {
            Assert.Null(observed.Lighting);
            Assert.True(factory.IsWritesPaused);
            Assert.Equal(2, native.DisposeCounts[0]);
            return true;
        }, () => true, CancellationToken.None);

        Assert.Null(recovered.Lighting);
        Assert.False(factory.IsWritesPaused);
        Assert.Equal(2, native.BoundCount);
        Assert.All(io.Commands.Skip(beforeRecovery), command => Assert.True(command >= 0x80));
    }

    [Theory]
    [InlineData(0x029F)]
    [InlineData(0x029D)]
    public async Task Recovery_WithoutFullChargeQueryPreservesUnknownLikeOrdinaryBatteryRead(int productId)
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == productId);
        var native = new Native(1) { ProductId = model.ProductId };
        var io = new Io { TrackLightingEffect = true };
        var factory = new ExperimentalBladeFactory(model, new Identity(model.ProductName), native,
            new Guard(), io, () => PowerSource.PluggedIn);
        HidSessionResult<IProductionBatteryPort> opened = await factory.OpenAsync(CancellationToken.None);
        await using var port = Assert.IsType<ExperimentalBladePort>(opened.Value);

        Assert.False(port.SupportsTemporaryFullChargeQuery);
        Assert.Null((await port.QueryProtectionAsync(CancellationToken.None)).TemporaryFullCharge);
        ConfirmedDeviceState recovered = await port.ReadRecoveryStateAsync(CancellationToken.None);

        Assert.NotNull(recovered.Battery);
        Assert.Null(recovered.Battery.TemporaryFullCharge);
        Assert.DoesNotContain((byte)0x8F, io.Commands);
        Assert.All(io.Commands, command => Assert.True(command >= 0x80));
    }

    [Theory]
    [InlineData(0x02B7, "RZ09-0510TEH3", true)]
    [InlineData(0x02B7, "RZ09-0510SEH3", false)]
    [InlineData(0x02B7, null, true)]
    [InlineData(0x029F, "RZ09-0483TEH3", true)]
    [InlineData(0x029F, "RZ09-04835EH3", false)]
    [InlineData(0x029F, "RZ09-04", true)]
    [InlineData(0x029D, null, true)]
    public async Task HyperBoostSkuRecheck_UsesAdmittedHostSkuForEntryOnly(int productId, string? sku, bool entryAdmitted)
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == productId);
        var native = new Native(1) { ProductId = model.ProductId };
        var factory = new ExperimentalBladeFactory(model, new Identity(model.ProductName, sku), native,
            new Guard(), new Io(), () => PowerSource.PluggedIn);
        // Before a session reads the host SKU, HyperBoost access and entry are admitted, as in Synapse.
        Assert.Equal(DeviceFeatureAccess.ReadWrite, factory.Capabilities.HyperBoostAccess);
        Assert.Null(factory.Capabilities.HyperBoostEntryRestriction);
        Assert.Equal(DeviceFeatureAccess.ReadWrite, factory.PotentialCapabilities.HyperBoostAccess);
        HidSessionResult<IProductionBatteryPort> opened = await factory.OpenAsync(CancellationToken.None);
        await using var port = Assert.IsType<ExperimentalBladePort>(opened.Value);

        // The recheck never changes exit or restore access; it only declines entry.
        foreach (DeviceCapabilities capabilities in new[] { port.Capabilities, factory.Capabilities })
        {
            Assert.Equal(DeviceFeatureAccess.ReadWrite, capabilities.HyperBoostAccess);
            Assert.Equal(DeviceFeatureAccess.ReadWrite, capabilities.HyperBoostWithoutCoolingPadAccess);
            Assert.NotNull(capabilities.HyperBoostBaseModes);
            Assert.Equal(entryAdmitted ? null : HyperBoostEntryRestriction.VendorSystemSku,
                capabilities.HyperBoostEntryRestriction);
            Assert.Equal(entryAdmitted, HyperBoostCapabilityPolicy.IsWritable(capabilities));
            Assert.True(HyperBoostCapabilityPolicy.CanExit(capabilities));
        }
        Assert.Equal(port.Capabilities.PerformancePresets, factory.PotentialCapabilities.PerformancePresets);
        bool writable = entryAdmitted;
        ExperimentalControlObservation[] records = factory.GetDiagnostics().Observations
            .Where(item => item.Operation == "HyperBoostSystemSku").ToArray();
        if (productId == 0x029D)
        {
            Assert.Empty(records);
            return;
        }
        ExperimentalControlObservation record = Assert.Single(records);
        Assert.Equal(writable ? "Confirmed" : "Blocked", record.Outcome);
        Assert.Equal(sku is not { Length: > 9 } ? "SkuCharacter9=Unavailable" : $"SkuCharacter9={sku[9]}", record.ConfirmedValue);
        // Diagnostics never carry the full SKU.
        Assert.DoesNotContain(factory.GetDiagnostics().Observations,
            item => sku is not null && (item.ConfirmedValue?.Contains(sku, StringComparison.Ordinal) == true));
    }

    // The host SKU is re-read on every open. A later failed read (null) admits entry
    // like Synapse, and an excluded SKU only declines entry: exit access never closes.
    [Theory]
    [InlineData(0x02B7, "RZ09-0510TEH3", "RZ09-0510SEH3")]
    [InlineData(0x02B7, "RZ09-0510SEH3", null)]
    [InlineData(0x029F, "RZ09-0483TEH3", "RZ09-0483SEH3")]
    [InlineData(0x029F, "RZ09-0483SEH3", null)]
    public async Task HyperBoostSkuRecheck_RereadOnEveryOpenNeverClosesExitAccess(
        int productId, string? first, string? later)
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == productId);
        var native = new Native(1) { ProductId = model.ProductId };
        var identity = new MutableSkuIdentity(model.ProductName) { Sku = first };
        var factory = new ExperimentalBladeFactory(model, identity, native, new Guard(), new Io(),
            () => PowerSource.PluggedIn);
        bool panelUnresolved = ExperimentalBladePort.SupportsLocalDimmingClear(model);
        foreach (string? sku in new[] { first, later, first })
        {
            identity.Sku = sku;
            int readsBefore = identity.ReadCount;
            HidSessionResult<IProductionBatteryPort> opened = await factory.OpenAsync(CancellationToken.None);
            await using var port = Assert.IsType<ExperimentalBladePort>(opened.Value);
            // One admission read per open, plus the exact-host check before the
            // one-time mini-LED panel read on local-dimming models.
            Assert.Equal(panelUnresolved ? 2 : 1, identity.ReadCount - readsBefore);
            panelUnresolved = false;
            bool excluded = sku is { Length: > 9 } && sku[9] is 'R' or 'S' or '5' or '6';
            Assert.Equal(DeviceFeatureAccess.ReadWrite, port.Capabilities.HyperBoostAccess);
            Assert.Equal(DeviceFeatureAccess.ReadWrite, factory.Capabilities.HyperBoostAccess);
            Assert.NotNull(port.Capabilities.HyperBoostBaseModes);
            Assert.Equal(excluded ? HyperBoostEntryRestriction.VendorSystemSku : null,
                port.Capabilities.HyperBoostEntryRestriction);
            Assert.Equal(port.Capabilities.HyperBoostEntryRestriction,
                factory.Capabilities.HyperBoostEntryRestriction);
        }
    }

    private sealed class MutableSkuIdentity(string product) : IHostIdentitySource
    {
        internal string? Sku { get; set; }
        internal int ReadCount { get; private set; }
        public HostIdentityReadResult ReadExactIdentity()
        {
            ReadCount++;
            return new(new HostIdentityEvidence("Razer", product, Sku, "test-firmware"), null);
        }
    }

    private static ExperimentalBladeFactory Create(Native native, Io io) =>
        new(ExperimentalBladeModels.All[0], new Identity(), native, new Guard(), io,
            () => PowerSource.ExternalUnknown);

    private sealed class Identity(string product = "Blade 16 - RZ09-0483", string? sku = null) : IHostIdentitySource
    {
        internal int ReadCount { get; private set; }
        internal bool Present { get; set; } = true;
        public HostIdentityReadResult ReadExactIdentity()
        {
            ReadCount++;
            return Present
                ? new(new HostIdentityEvidence("Razer", product, sku, "test-firmware"), null)
                : new(null, HidSessionFailureKind.IdentityBlocked);
        }
    }

    private sealed class Guard : IHardwareAccessGuard
    {
        internal bool Fail { get; set; }
        internal IReadOnlyList<string> Conflicts { get; set; } = [];
        internal int CheckCount { get; private set; }
        public HardwareAccessDecision Check()
        {
            CheckCount++;
            return new(Conflicts, Fail ? "Unavailable" : null);
        }
    }

    private sealed class Native : IHidCandidateNative
    {
        private readonly int count;
        private readonly int[] reads;
        private readonly Dictionary<OpenedCandidateHandle, int> handleIndexes = [];
        private int nextHandle = 500;
        internal ushort ProductId { get; init; } = 0x029F;
        // When set, one handle per listed product replaces count handles of ProductId.
        internal ushort[]? PresentProducts { get; set; }
        internal bool FailEnumeration { get; set; }
        internal ushort VersionNumber { get; set; }
        internal int[] DisposeCounts { get; }
        internal int BoundCount { get; private set; }
        internal int OpenedCount => nextHandle - 500;
        internal List<string> Events { get; } = [];
        internal Action? BeforeSecondInterfaceRecheck { get; init; }
        internal Action? AfterSessionClosed { get; set; }

        internal Native(int count)
        {
            this.count = count;
            DisposeCounts = new int[count];
            reads = new int[count];
        }

        public IReadOnlyList<string> EnumerateDevicePaths() => FailEnumeration
            ? throw new IOException("Enumeration failed.")
            : Enumerable.Range(0, PresentProducts?.Length ?? count).Select(index => index.ToString()).ToArray();

        public HidCandidateOpenResult TryOpen(string path, HidOpenParameters parameters)
        {
            int index = int.Parse(path);
            var file = new SafeFileHandle(new IntPtr(nextHandle++), ownsHandle: false);
            var handle = new OpenedCandidateHandle(file, () =>
            {
                DisposeCounts[index]++;
                file.Dispose();
            });
            handleIndexes.Add(handle, index);
            return new(handle, null);
        }

        public HidHandleIdentity ReadIdentity(OpenedCandidateHandle handle)
        {
            int index = handleIndexes[handle];
            if (++reads[index] == 2 && index == 1)
            {
                BeforeSecondInterfaceRecheck?.Invoke();
            }
            return new(0x1532, PresentProducts?[index] ?? ProductId, 1, 2, 91, VersionNumber);
        }

        public OpenedHidHandle BindSelected(OpenedCandidateHandle handle)
        {
            int index = handleIndexes[handle];
            BoundCount++;
            SafeFileHandle file = handle.TransferOwnership();
            long id = file.DangerousGetHandle().ToInt64();
            Events.Add($"open:{id}");
            var bound = (ThreadPoolBoundHandle)RuntimeHelpers.GetUninitializedObject(typeof(ThreadPoolBoundHandle));
            return new(file, bound, () => { }, () =>
            {
                DisposeCounts[index]++;
                Events.Add($"close:{id}");
                file.Dispose();
                AfterSessionClosed?.Invoke();
            });
        }
    }

    private sealed class Io : IHidFeatureIo
    {
        private byte[] lastRequest = [];
        internal List<byte> Commands { get; } = [];
        internal List<(byte Class, byte Id, byte Region)> Requests { get; } = [];
        internal List<string>? Events { get; init; }
        internal Action? AfterGet { get; init; }
        internal bool RejectSecondInterface { get; init; }
        internal byte PerformanceMode { get; init; }
        internal bool TrackLightingEffect { get; init; }
        internal byte LightingEffect { get; set; }
        internal bool WrongSelector { get; init; }
        internal bool FailRead { get; init; }
        internal (byte Class, byte Id)? StatusFailure { get; init; }
        internal int StatusFailuresRemaining { get; set; }
        internal byte? LayoutReplyDataSize { get; init; }
        // Restricts StatusFailure to requests whose second argument is this region.
        internal byte? StatusFailureRegion { get; init; }

        public Task<HidFeatureIoResult> ExecuteAsync(OpenedHidHandle handle, uint controlCode,
            byte[] buffer, CancellationToken callerCancellation, CancellationToken deadlineCancellation)
        {
            if (controlCode == 0x000B0191)
            {
                lastRequest = buffer.ToArray();
                if (TrackLightingEffect && buffer[7] == 0x0F && buffer[8] == 0x02)
                {
                    LightingEffect = buffer[11];
                }
                Commands.Add(buffer[8]);
                Requests.Add((buffer[7], buffer[8], buffer[10]));
                Events?.Add($"query:{handle.FileHandle.DangerousGetHandle().ToInt64()}:{buffer[7]:X2}/{buffer[8]:X2}");
            }
            else
            {
                if (FailRead || RejectSecondInterface && handle.FileHandle.DangerousGetHandle() == new IntPtr(501))
                {
                    return Task.FromResult(new HidFeatureIoResult(new(false, 0, 31), false,
                        HidFeatureTermination.Completed));
                }
                lastRequest.CopyTo(buffer, 0);
                if (StatusFailuresRemaining > 0
                    && StatusFailure is { } failure
                    && failure == (lastRequest[7], lastRequest[8])
                    && (StatusFailureRegion is not { } region || lastRequest[10] == region))
                {
                    buffer[1] = 0x05;
                    StatusFailuresRemaining--;
                }
                else
                {
                    buffer[1] = 0x02;
                }
                if (lastRequest[8] == 0x86)
                {
                    buffer[9] = 12;
                    buffer[89] ^= 12;
                    if (LayoutReplyDataSize is { } size)
                    {
                        buffer[89] ^= (byte)(buffer[6] ^ size);
                        buffer[6] = size;
                    }
                }
                if (TrackLightingEffect && lastRequest[7] == 0x0F)
                {
                    byte effect = lastRequest[8] == 0x82 ? LightingEffect : lastRequest[11];
                    buffer[11] = effect;
                    buffer[89] ^= (byte)(lastRequest[11] ^ effect);
                }
                else
                {
                    buffer[11] = PerformanceMode;
                    buffer[89] ^= PerformanceMode;
                }
                if (WrongSelector)
                {
                    buffer[89] ^= buffer[10];
                    buffer[10] = 0;
                }
                AfterGet?.Invoke();
            }
            return Task.FromResult(new HidFeatureIoResult(new(true, buffer.Length, 0), true,
                HidFeatureTermination.Completed));
        }
    }
}
