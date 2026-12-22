using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Protocol.Tests;

// Each admitted model shares the 07/8F and 07/0F contract; derived classes pin the exact product.
public abstract class SourceReviewedTemporaryFullChargeTests
{
    [Theory]
    [InlineData(PowerSource.PluggedIn)]
    [InlineData(PowerSource.UsbC)]
    public async Task FullCharge_StableCapabilityAndRoundTripPreservePolicyWithoutThermalCommands(PowerSource source)
    {
        var session = new Session();
        await using var port = Create(session, source: source);
        Assert.True(port.Capabilities.SupportsTemporaryFullCharge);
        Assert.False(await port.QueryTemporaryFullChargeAsync(CancellationToken.None));
        Assert.True(port.Capabilities.SupportsTemporaryFullCharge);
        await port.SetTemporaryFullChargeAsync(true, CancellationToken.None);
        Assert.True(await port.QueryTemporaryFullChargeAsync(CancellationToken.None));
        await port.SetTemporaryFullChargeAsync(false, CancellationToken.None);
        Assert.False(await port.QueryTemporaryFullChargeAsync(CancellationToken.None));
        Assert.Equal(new byte[] { 4, 0 }, session.Writes.Select(command => command.Arguments.Span[0]));
        Assert.All(session.Commands, command => Assert.True(command.ClassId == 7 && command.CommandId is 0x92 or 0x8F or 0x0F));
        Assert.Equal(0xD0, session.PolicyRaw);
    }

    [Theory]
    [InlineData(1)]
    [InlineData(2)]
    [InlineData(8)]
    [InlineData(11)]
    public async Task FullCharge_OtherSharedBitsBlockWholeByteReplacement(byte otherBits)
    {
        var session = new Session { Flags = otherBits };
        await using var port = Create(session);
        var failure = await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(true, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
        session.Flags = (byte)(otherBits | 4);
        failure = await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(false, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
    }

    // Another program can change the shared byte after OpenBlade's last status read.
    // The set reads it again and refuses instead of erasing the new option.
    [Theory]
    [InlineData(1)]
    [InlineData(2)]
    [InlineData(8)]
    public async Task FullCharge_OptionTurnedOnSinceLastReadIsSeenBeforeWrite(byte otherBit)
    {
        var session = new Session();
        var policy = new ExperimentalFeaturesPolicy(Model);
        await using var port = Create(session, policy);
        foreach (bool enabled in new[] { true, false })
        {
            session.Flags = enabled ? (byte)0 : (byte)4;
            Assert.Equal(!enabled, await port.QueryTemporaryFullChargeAsync(CancellationToken.None));
            session.Flags |= otherBit;
            var failure = await Assert.ThrowsAsync<BladeWriteException>(
                () => port.SetTemporaryFullChargeAsync(enabled, CancellationToken.None));
            Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        }
        Assert.Empty(session.Writes);
        Assert.True(policy.WritesAllowed);
    }

    // The other option appears after the write. The readback is not the exact
    // requested byte, so writes pause without a second attempt.
    [Theory]
    [InlineData(true, 2)]
    [InlineData(false, 2)]
    [InlineData(true, 8)]
    [InlineData(false, 8)]
    public async Task FullCharge_OptionTurnedOnAfterWritePausesWithoutReplay(bool enabled, byte otherBit)
    {
        var session = new Session { Flags = enabled ? (byte)0 : (byte)4 };
        session.AfterSet = () => session.Flags |= otherBit;
        var policy = new ExperimentalFeaturesPolicy(Model);
        await using var port = Create(session, policy);
        var failure = await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetTemporaryFullChargeAsync(enabled, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        Assert.True(policy.TemporaryFullChargeRecoveryRequired);
        await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(enabled, CancellationToken.None));
        Assert.Single(session.Writes);
    }

    // The limiter keeps its value under the override and accepts a new one only
    // after the override is confirmed off.
    [Fact]
    public async Task FullCharge_HandsBackToChargeLimitAfterConfirmedCancel()
    {
        var session = new Session();
        await using var port = Create(session);
        await port.SetTemporaryFullChargeAsync(true, CancellationToken.None);
        var failure = await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetChargeLimitAsync(70, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Equal(0xD0, session.PolicyRaw);

        await port.SetTemporaryFullChargeAsync(false, CancellationToken.None);
        Assert.Equal(0xD0, session.PolicyRaw);
        await port.SetChargeLimitAsync(70, CancellationToken.None);

        Assert.Equal(0xC6, session.PolicyRaw);
        Assert.Equal(new (byte, byte)[] { (0x0F, 4), (0x0F, 0), (0x12, 0xC6) },
            session.Writes.Select(command => (command.CommandId, command.Arguments.Span[0])));
    }

    [Theory]
    [InlineData("")]
    [InlineData("10")]
    [InlineData("0000")]
    public async Task FullCharge_InvalidReadbackDoesNotAdmitOrWrite(string hex)
    {
        var session = new Session { MaskReply = Convert.FromHexString(hex) };
        var policy = new ExperimentalFeaturesPolicy(Model);
        await using var port = Create(session, policy);
        Assert.Null(await port.QueryTemporaryFullChargeAsync(CancellationToken.None));
        Assert.True(port.Capabilities.SupportsTemporaryFullCharge);
        var failure = await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(true, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
        Assert.True(policy.WritesAllowed);
    }

    [Fact]
    public async Task FullCharge_ProtectionOffBlocksEnableButAllowsCancelAndPreservesRawPolicy()
    {
        var session = new Session { PolicyRaw = 73 };
        await using var port = Create(session);
        var failure = await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(true, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
        session.Flags = 4;
        await port.SetTemporaryFullChargeAsync(false, CancellationToken.None);
        Assert.Equal(73, session.PolicyRaw);
        Assert.Equal(0, Assert.Single(session.Writes).Arguments.Span[0]);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task FullCharge_AlreadyMatchingDoesNotWrite(bool active)
    {
        var session = new Session { Flags = active ? (byte)4 : (byte)0 };
        await using var port = Create(session);
        await port.SetTemporaryFullChargeAsync(active, CancellationToken.None);
        Assert.Empty(session.Writes);
        Assert.Equal(new byte[] { 0x92, 0x8F }, session.Commands.Select(command => command.CommandId));
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task FullCharge_PostWriteMismatchPausesAndDoesNotReplay(bool policyChanged)
    {
        // 0xC6 (enabled, 70%) is inside every admitted model's limits, so only the
        // raw-policy comparison can reject it.
        var session = new Session { IgnoreSet = !policyChanged, PolicyAfterSet = policyChanged ? (byte)0xC6 : null };
        var policy = new ExperimentalFeaturesPolicy(Model);
        await using var port = Create(session, policy);
        var failure = await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(true, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.False(policy.WritesAllowed);
        await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(true, CancellationToken.None));
        Assert.Single(session.Writes);
    }

    [Fact]
    public async Task FullCharge_DisabledPolicyRawChangeIsNotHiddenByNormalizedState()
    {
        var session = new Session { PolicyRaw = 73, Flags = 4, PolicyAfterSet = 80 };
        await using var port = Create(session);
        var failure = await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(false, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.Indeterminate, failure.SubmissionState);
        Assert.Single(session.Writes);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task FullCharge_FreshIdentityOrControllerLossBlocksSubmission(bool atSubmission)
    {
        bool admitted = true;
        var session = new Session();
        if (atSubmission) { session.BeforeSet = () => admitted = false; }
        else { session.AfterMask = () => admitted = false; }
        await using var port = Create(session, present: () => admitted);
        var failure = await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(true, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task FullCharge_CancellationTracksPossibleSubmission(bool afterSet)
    {
        using var cancellation = new CancellationTokenSource();
        var session = new Session();
        if (afterSet) { session.AfterSet = cancellation.Cancel; }
        else { session.AfterMask = cancellation.Cancel; }
        var policy = new ExperimentalFeaturesPolicy(Model);
        await using var port = Create(session, policy);
        var failure = await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(true, cancellation.Token));
        Assert.Equal(afterSet ? WriteSubmissionState.Indeterminate : WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Equal(afterSet ? 1 : 0, session.Writes.Count());
        Assert.Equal(!afterSet, policy.WritesAllowed);
    }

    [Fact]
    public async Task FullCharge_RecoveryReadsRealFlagAndPolicyBeforeResuming()
    {
        var policy = new ExperimentalFeaturesPolicy(Model);
        var session = new Session { FailSet = true };
        await using var port = Create(session, policy);
        await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(true, CancellationToken.None));
        Assert.False(policy.WritesAllowed);
        session.MaskReply = [16];
        await Assert.ThrowsAsync<IOException>(() => port.ReadRecoveryStateAsync(CancellationToken.None));
        session.MaskReply = null;
        Assert.True(await port.QueryTemporaryFullChargeAsync(CancellationToken.None));
        var recovered = await port.ReadRecoveryStateAsync(CancellationToken.None);
        Assert.True(recovered.Battery!.TemporaryFullCharge);
        Assert.True(recovered.Battery.ProtectionEnabled);
        Assert.Equal(80, recovered.Battery.ChargeLimitPercent);
        Assert.False(policy.WritesAllowed); // Only factory recovery resumes all writes.
        Assert.Single(session.Writes);
    }

    [Fact]
    public async Task FullCharge_ActiveOverrideBlocksDirectChargePolicyChange()
    {
        var session = new Session { Flags = 4 };
        await using var port = Create(session);
        await Assert.ThrowsAsync<BladeWriteException>(() => port.SetChargeLimitAsync(70, CancellationToken.None));
        await Assert.ThrowsAsync<BladeWriteException>(() => port.SetProtectionOffAsync(CancellationToken.None));
        Assert.Empty(session.Writes);
    }

    [Fact]
    public async Task FullCharge_OtherModelsDoNotQueryOrWrite()
    {
        var session = new Session();
        var other = ExperimentalBladeModels.All.Single(item => item.ProductId == 0x029F);
        await using var port = new ExperimentalBladePort(session, new(), other, new(other), () => true, () => PowerSource.PluggedIn);
        Assert.Null(await port.QueryTemporaryFullChargeAsync(CancellationToken.None));
        await Assert.ThrowsAsync<CapabilityUnavailableException>(() => port.SetTemporaryFullChargeAsync(true, CancellationToken.None));
        Assert.Empty(session.Commands);
    }

    // Production reports Windows AC presence as ExternalUnknown, which counts as
    // external power exactly as for the other experimental writes.
    [Fact]
    public async Task FullCharge_WindowsExternalPresenceAdmitsEnable()
    {
        var session = new Session();
        await using var port = Create(session, source: PowerSource.ExternalUnknown);
        await port.SetTemporaryFullChargeAsync(true, CancellationToken.None);
        Assert.Equal(4, Assert.Single(session.Writes).Arguments.Span[0]);
        Assert.Equal(4, session.Flags);
    }

    [Theory]
    [InlineData(PowerSource.Battery)]
    [InlineData((PowerSource)99)]
    public async Task FullCharge_UnconfirmedExternalPowerBlocksEnableButAllowsCancel(PowerSource source)
    {
        var session = new Session();
        await using var port = Create(session, source: source);
        var failure = await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(true, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
        session.Flags = 4;
        await port.SetTemporaryFullChargeAsync(false, CancellationToken.None);
        Assert.Equal(0, Assert.Single(session.Writes).Arguments.Span[0]);
    }

    // The power check repeats after the baseline reads, before the guarded submission.
    [Fact]
    public async Task FullCharge_PowerLossAfterBaselineIsRefusedBeforeSubmission()
    {
        PowerSource source = PowerSource.PluggedIn;
        var session = new Session { AfterMask = () => source = PowerSource.Battery };
        await using var port = new ExperimentalBladePort(session, new(), Model, new(Model), () => true, () => source);
        var failure = await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(true, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Contains("requires external power", failure.Message);
        Assert.Empty(session.Writes);
    }

    [Theory]
    [InlineData("", true)]
    [InlineData("04", true)]
    [InlineData("0400", false)]
    public async Task FullCharge_SetAcknowledgmentCarriesAtMostOneByte(string ackHex, bool accepted)
    {
        var session = new Session { SetAck = Convert.FromHexString(ackHex) };
        var policy = new ExperimentalFeaturesPolicy(Model);
        await using var port = Create(session, policy);
        Exception? failure = await Record.ExceptionAsync(() => port.SetTemporaryFullChargeAsync(true, CancellationToken.None));
        if (accepted)
        {
            Assert.Null(failure);
            Assert.True(policy.WritesAllowed);
        }
        else
        {
            Assert.Equal(WriteSubmissionState.Indeterminate, Assert.IsType<BladeWriteException>(failure).SubmissionState);
            Assert.False(policy.WritesAllowed);
        }
        Assert.Single(session.Writes);
    }

    // 07/8F has not been observed on every admitted model. An undecodable mask
    // must not block the limiter, become Off, or be retried while unreadable.
    [Fact]
    public async Task ChargeLimit_UnreadableOverrideKeepsLimiterOnlyWrite()
    {
        var session = new Session { MaskReply = [16] };
        var policy = new ExperimentalFeaturesPolicy(Model);
        await using var port = Create(session, policy);
        await port.SetChargeLimitAsync(70, CancellationToken.None);
        Assert.Equal(0xC6, session.PolicyRaw);
        Assert.True(policy.TemporaryFullChargeReadUnavailable);
        int overrideReads = session.Commands.Count(command => command.CommandId == 0x8F);
        await port.SetChargeLimitAsync(75, CancellationToken.None);
        Assert.Equal(0xCB, session.PolicyRaw);
        Assert.Equal(overrideReads, session.Commands.Count(command => command.CommandId == 0x8F));
        Assert.Equal(new byte[] { 0xC6, 0xCB }, session.Writes.Select(command => command.Arguments.Span[0]));
        Assert.True(policy.WritesAllowed);
        session.MaskReply = null;
        Assert.False(await port.QueryTemporaryFullChargeAsync(CancellationToken.None));
        Assert.False(policy.TemporaryFullChargeReadUnavailable);
    }

    // Only a possibly submitted override write needs 07/8F to recover. A limiter
    // pause recovers as before and reports an unreadable flag as unknown.
    [Fact]
    public async Task Recovery_LimiterPauseDoesNotDependOnOverrideQuery()
    {
        var session = new Session { FailLimiterSet = true };
        var policy = new ExperimentalFeaturesPolicy(Model);
        await using var port = Create(session, policy);
        await Assert.ThrowsAsync<BladeWriteException>(() => port.SetChargeLimitAsync(70, CancellationToken.None));
        Assert.False(policy.WritesAllowed);
        Assert.False(policy.TemporaryFullChargeRecoveryRequired);
        session.MaskReply = [16];
        var recovered = await port.ReadRecoveryStateAsync(CancellationToken.None);
        Assert.Null(recovered.Battery!.TemporaryFullCharge);
        Assert.Equal(70, recovered.Battery.ChargeLimitPercent);
        int overrideReads = session.Commands.Count(command => command.CommandId == 0x8F);
        recovered = await port.ReadRecoveryStateAsync(CancellationToken.None);
        Assert.Null(recovered.Battery!.TemporaryFullCharge);
        Assert.Equal(overrideReads, session.Commands.Count(command => command.CommandId == 0x8F));
    }

    [Fact]
    public async Task FullCharge_PowerLossAtSubmissionBlocksEnable()
    {
        PowerSource source = PowerSource.PluggedIn;
        var session = new Session { BeforeSet = () => source = PowerSource.Battery };
        await using var port = new ExperimentalBladePort(session, new(), Model, new(Model), () => true, () => source);
        var failure = await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(true, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.Empty(session.Writes);
    }

    // A decoded active override is remembered while 07/8F is unreadable: a
    // limiter write under bit 04 leaves a state Synapse never produces.
    [Fact]
    public async Task ChargePolicy_LastSeenActiveOverrideBlocksLimiterWhileUnreadable()
    {
        var session = new Session { Flags = 4 };
        var policy = new ExperimentalFeaturesPolicy(Model);
        await using var port = Create(session, policy);
        Assert.True(await port.QueryTemporaryFullChargeAsync(CancellationToken.None));
        session.MaskReply = [16];
        foreach (Func<Task> write in new Func<Task>[]
        {
            () => port.SetChargeLimitAsync(70, CancellationToken.None),
            () => port.SetProtectionOffAsync(CancellationToken.None),
        })
        {
            var failure = await Assert.ThrowsAsync<BladeWriteException>(write);
            Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
            Assert.Equal(ExperimentalBladePort.TemporaryFullChargeLastSeenActiveMessage, failure.Message);
        }
        Assert.Empty(session.Writes);
        Assert.True(policy.TemporaryFullChargeReadUnavailable);
        Assert.True(policy.TemporaryFullChargeLastKnownActive);
        Assert.True(policy.WritesAllowed);
    }

    // A confirmed enable counts as last seen active; a later readable Off clears it.
    [Fact]
    public async Task ChargePolicy_ConfirmedEnableBlocksLimiterUntilOverrideReadsOff()
    {
        var session = new Session();
        var policy = new ExperimentalFeaturesPolicy(Model);
        await using var port = Create(session, policy);
        await port.SetTemporaryFullChargeAsync(true, CancellationToken.None);
        Assert.True(policy.TemporaryFullChargeLastKnownActive);
        session.MaskReply = [16];
        var failure = await Assert.ThrowsAsync<BladeWriteException>(
            () => port.SetChargeLimitAsync(70, CancellationToken.None));
        Assert.Equal(ExperimentalBladePort.TemporaryFullChargeLastSeenActiveMessage, failure.Message);
        Assert.Single(session.Writes);

        session.MaskReply = null;
        session.Flags = 0;
        Assert.False(await port.QueryTemporaryFullChargeAsync(CancellationToken.None));
        Assert.False(policy.TemporaryFullChargeLastKnownActive);
        await port.SetChargeLimitAsync(70, CancellationToken.None);
        Assert.Equal(0xC6, session.PolicyRaw);
    }

    // Protection off with bit 04 set has no confirmed representation. Both
    // recovery readers publish the override as unknown instead of throwing.
    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task Recovery_ProtectionOffWithOverrideBitPublishesUnknownOverride(bool overrideWritePause)
    {
        var session = new Session { FailSet = overrideWritePause };
        var policy = new ExperimentalFeaturesPolicy(Model);
        await using var port = Create(session, policy);
        if (overrideWritePause)
        {
            await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(true, CancellationToken.None));
            Assert.True(policy.TemporaryFullChargeRecoveryRequired);
        }
        session.Flags = 4;
        session.PolicyRaw = 0x50;

        ConfirmedDeviceState recovered = await port.ReadRecoveryStateAsync(CancellationToken.None);

        Assert.False(recovered.Battery!.ProtectionEnabled);
        Assert.Null(recovered.Battery.TemporaryFullCharge);
        Assert.True(policy.TemporaryFullChargeLastKnownActive);
        Assert.Contains(session.Commands, command => command.CommandId == 0x8F);
        Assert.True(port.LastAdmissionFailure?.FailureCategory == "TemporaryFullChargeWithProtectionOff"
            || policy.Snapshot().Observations.Any(item => item.FailureCategory == "TemporaryFullChargeWithProtectionOff"));
        await Assert.ThrowsAnyAsync<Exception>(() => port.SetChargeLimitAsync(70, CancellationToken.None));
        Assert.DoesNotContain(session.Writes, command => command.CommandId == 0x12);
    }

    // An unreadable override refuses its own SET with a message that names the read.
    [Fact]
    public async Task FullCharge_UnreadableOverrideRefusesSetBeforeWrite()
    {
        var session = new Session { MaskReply = [16] };
        var policy = new ExperimentalFeaturesPolicy(Model);
        await using var port = Create(session, policy);
        foreach (bool enabled in new[] { true, false })
        {
            var failure = await Assert.ThrowsAsync<BladeWriteException>(
                () => port.SetTemporaryFullChargeAsync(enabled, CancellationToken.None));
            Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
            Assert.Contains("can't read temporary full charge right now", failure.Message);
            Exception? cause = failure;
            while (cause is not null and not IOException) { cause = cause.InnerException; }
            Assert.NotNull(cause);
        }
        Assert.Empty(session.Writes);
        Assert.True(policy.WritesAllowed);
    }

    protected abstract ushort ProductId { get; }
    private ExperimentalBladeModel Model => ExperimentalBladeModels.All.Single(item => item.ProductId == ProductId);
    private ExperimentalBladePort Create(Session session, ExperimentalFeaturesPolicy? policy = null,
        Func<bool>? present = null, PowerSource source = PowerSource.PluggedIn) =>
        new(session, new(), Model, policy ?? new(Model), present ?? (() => true), () => source);

    private sealed class Session : IRazerCommandSession
    {
        internal byte Flags { get; set; }
        internal byte PolicyRaw { get; set; } = 0xD0;
        internal byte[]? MaskReply { get; set; }
        internal byte? PolicyAfterSet { get; init; }
        internal bool IgnoreSet { get; init; }
        internal bool FailSet { get; init; }
        internal bool FailLimiterSet { get; init; }
        internal byte[] SetAck { get; init; } = [];
        internal Action? BeforeSet { get; set; }
        internal Action? AfterSet { get; set; }
        internal Action? AfterMask { get; set; }
        internal List<RazerCommandSpec> Commands { get; } = [];
        internal IEnumerable<RazerCommandSpec> Writes => Commands.Where(command => command.CommandId < 0x80);
        public RazerCommandSessionDisposition Disposition => RazerCommandSessionDisposition.Healthy;
        public Task<HidSessionResult<ReadOnlyMemory<byte>>> ExecuteAsync(RazerCommandSpec command,
            Func<TransactionIdAssignment> assignTransactionId, TimeSpan exchangeTimeout, CancellationToken token)
        {
            token.ThrowIfCancellationRequested();
            if (command.CommandId == 0x0F) { BeforeSet?.Invoke(); }
            if (command.SubmissionAllowed?.Invoke() == false)
            {
                return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(default, HidSessionFailureKind.IdentityBlocked)
                { Diagnostic = new(HidSessionFailurePhase.Guard, HidSessionFailureKind.IdentityBlocked, null, null) });
            }
            _ = assignTransactionId();
            Commands.Add(command);
            byte[] response;
            switch ((command.ClassId, command.CommandId))
            {
                case (7, 0x92): response = [PolicyRaw]; break;
                case (7, 0x8F): response = MaskReply ?? [Flags]; AfterMask?.Invoke(); break;
                case (7, 0x0F):
                    if (!IgnoreSet) { Flags = command.Arguments.Span[0]; }
                    if (PolicyAfterSet is { } policy) { PolicyRaw = policy; }
                    AfterSet?.Invoke();
                    if (FailSet) { return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(default, HidSessionFailureKind.Timeout)); }
                    response = SetAck; break; // Do not infer state from vendor ACK.
                case (7, 0x12):
                    PolicyRaw = command.Arguments.Span[0];
                    if (FailLimiterSet) { return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(default, HidSessionFailureKind.Timeout)); }
                    response = command.Arguments.ToArray(); break;
                case (0x0D, 0x82): response = [command.Arguments.Span[0], command.Arguments.Span[1], 0, 0]; break;
                case (3, 0x80): response = command.Arguments.ToArray(); break;
                // RZ09-0529 lighting recovery reads zero brightness, the Off effect and an off indicator.
                case (3, 0x83) or (0x0F, 0x82) or (0, 0xD9): response = command.Arguments.ToArray(); break;
                default: throw new InvalidOperationException($"Unexpected {command.ClassId:X2}/{command.CommandId:X2}");
            }
            return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(response, null));
        }
        public ValueTask DisposeAsync() => ValueTask.CompletedTask;
    }
}

public sealed class Blade18TemporaryFullChargeTests : SourceReviewedTemporaryFullChargeTests
{
    protected override ushort ProductId => 0x02A0;
}

public sealed class Rz090529TemporaryFullChargeTests : SourceReviewedTemporaryFullChargeTests
{
    protected override ushort ProductId => 0x02C7;

    // Products 694, 695, 696, 709, 711 and 737 each pin their own rzDevice25 and 6737 helpers;
    // no other source-reviewed model inherits the contract.
    [Fact]
    public void Admission_IsLimitedToProductsWithReviewedHelpers()
    {
        foreach (ExperimentalBladeModel model in ExperimentalBladeModels.All)
        {
            bool admitted = model.ProductId is 0x02A0 or 0x02B6 or 0x02B7 or 0x02B8 or 0x02C5 or 0x02C7 or 0x02E1;
            Assert.Equal(admitted, ExperimentalBladePort.CreateCapabilities(model, enabled: true).SupportsTemporaryFullCharge);
            Assert.False(ExperimentalBladePort.CreateCapabilities(model, enabled: false).SupportsTemporaryFullCharge);
        }
        AssertEvidence(0x02B6,
            "https://apps.razer.com/synapse/products/694/mw/rzDevice25.06135650b7453937e0e8.js;SHA256=0E5BD5C21DD610E5D889F608B2EBB1D80BFC7CA90237FBBC3A292ADBAF06EF90",
            "https://apps.razer.com/synapse/products/694/mw/6737.63910b6756fd6d249dc6.js;SHA256=488D72368F0EBFB2A4DD80BE68E8C2BAB8020CBBCC65CA786757FEA79507B997",
            "https://apps.razer.com/synapse/products/694/mw/main.1b1b68e07824e5af9833.js;SHA256=F1AEEAFF4BBDB631B4E66BF8B2B6415FB0EADDF24343A146787B091F89AA7BDC");
        AssertEvidence(0x02B7,
            "https://apps.razer.com/synapse/products/695/mw/rzDevice25.60bfcef58690c8bb715d.js;SHA256=2D69449422DAC50C23A0EC81A5421CAB178BD04610725273FA67497574195491",
            "https://apps.razer.com/synapse/products/695/mw/6737.7ec91e479ef65c194b6c.js;SHA256=22D359EB7EDA08A9D2F4766EB6898A875A5F009EDB666BA4CD5A0425491AD1DA",
            "https://apps.razer.com/synapse/products/695/mw/main.27df2e7ddab0b6bc34cc.js;SHA256=A12CD7047CC1CF093DBB458D703BA4D18CFE77110F47391B180EA5B33BA5E379");
        AssertEvidence(0x02B8,
            "https://apps.razer.com/synapse/products/696/mw/rzDevice25.6339454cb5b2fe587300.js;SHA256=8780AA380D11665A2D551174D162C7278404465772219D0530A29B09E297BC81",
            "https://apps.razer.com/synapse/products/696/mw/6737.2463f7361e4d145671a2.js;SHA256=4EF6AFB6402DD50CD6DE07CA96E191F475797903507C82CAE194F0AF63E32ECC",
            "https://apps.razer.com/synapse/products/696/mw/main.ded18de8aee09a8f8238.js;SHA256=1A9CC3E1E8E28BB827AD17A720A03E6C62BA7A37F27774E8FA1B1B8E827E281F");
        AssertEvidence(0x02C7,
            "https://apps.razer.com/synapse/products/711/mw/rzDevice25.c8da1ead63e6cf002d32.js;SHA256=02C55B78B3EABDCC104D725C64C94CADE500FA78D29713ACE5FEF520D243EBB9",
            "https://apps.razer.com/synapse/products/711/mw/6737.c63928b0e4fd1b7673b4.js;SHA256=3EF16C0BEB5E8399CDEE51E9995A717E029CDF2125324735440B68A34D2D7B88",
            "https://apps.razer.com/synapse/products/711/mw/main.1f8e0c604f19af3ea24c.js;SHA256=C8C0C794D6D01867CD9C6020869808428B81CB98AE297E46EC700F3B935BFF7E");
        AssertEvidence(0x02E1,
            "https://apps.razer.com/synapse/products/737/mw/rzDevice25.9aa2eada1e54a4c94cc6.js;SHA256=C748D9F1502784A24DE91670DDCB09229ACF5EC89E6F89E1EC1746D504E4FC99",
            "https://apps.razer.com/synapse/products/737/mw/6737.fd73d47a440529775da0.js;SHA256=4D34FED38AFD0B14DD87A859C9956489D2061D3514813165A1E5A7E3BDF07C68",
            "https://apps.razer.com/synapse/products/737/mw/main.f1fb6a3ef6248bea1114.js;SHA256=3917D8F430B6336C01B76DA722234AA1E00B577CF59E36E69B254ADD773C034C");
        AssertEvidence(0x02C5,
            "https://apps.razer.com/synapse/products/709/mw/rzDevice25.d532642d8de7a9cfcf5d.js;SHA256=9109826D790FEB8597BBFC115231066CA66E2C480ED9769BB85F3F91188AAD0A",
            "https://apps.razer.com/synapse/products/709/mw/6737.d34a3f9a638030f35c6a.js;SHA256=4758FB7E2D8296564FB9CE971F6DCE3D580ED5407EEF07A69E1C362A04FF28C0",
            "https://apps.razer.com/synapse/products/709/mw/main.bb0dd1873a58a987c63a.js;SHA256=CC8E0EFD2B37F1ED5AF6C8CC8C3AB1327B9502927DC05F20EE7465486AB006F1");
    }

    // 02C7 admits the status-only 07/0F ACK only through its reviewed thermal
    // policy. Without that contract the guard refuses before any write.
    [Fact]
    public async Task FullCharge_WithoutReviewedAckContractRefusesBeforeWrite()
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == 0x02C7) with { ThermalPolicy = null };
        Assert.False(ExperimentalBladePort.UsesSourceBackedSetAckContract(model));
        var session = new AckSession();
        await using var port = new ExperimentalBladePort(session, new(), model, new(model), () => true, () => PowerSource.PluggedIn);
        var failure = await Assert.ThrowsAsync<BladeWriteException>(() => port.SetTemporaryFullChargeAsync(false, CancellationToken.None));
        Assert.Equal(WriteSubmissionState.KnownNotApplied, failure.SubmissionState);
        Assert.IsType<CapabilityUnavailableException>(failure.InnerException);
        Assert.DoesNotContain(session.Commands, command => command.CommandId == 0x0F);
    }

    private sealed class AckSession : IRazerCommandSession
    {
        internal List<RazerCommandSpec> Commands { get; } = [];
        public RazerCommandSessionDisposition Disposition => RazerCommandSessionDisposition.Healthy;
        public Task<HidSessionResult<ReadOnlyMemory<byte>>> ExecuteAsync(RazerCommandSpec command,
            Func<TransactionIdAssignment> assignTransactionId, TimeSpan exchangeTimeout, CancellationToken token)
        {
            _ = assignTransactionId();
            Commands.Add(command);
            // Protection off (no limits apply without the thermal policy); override active.
            byte[] response = (command.ClassId, command.CommandId) switch
            {
                (7, 0x92) => [0x50],
                (7, 0x8F) => [4],
                _ => [],
            };
            return Task.FromResult(new HidSessionResult<ReadOnlyMemory<byte>>(response, null));
        }
        public ValueTask DisposeAsync() => ValueTask.CompletedTask;
    }

    // These admitted backends already accept status-only SET ACKs for their other
    // source-reviewed setters; the pinned 07/0F helpers parse payload only when present.
    [Fact]
    public void Admission_UsesEachModelsReviewedStatusOnlySetAckContract()
    {
        foreach (ushort product in new ushort[] { 0x02B6, 0x02B7, 0x02B8, 0x02C5, 0x02C7, 0x02E1 })
        {
            ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == product);
            Assert.True(ExperimentalBladePort.UsesSourceBackedSetAckContract(model));
        }
    }

    private static void AssertEvidence(ushort product, params string[] sources)
    {
        ExperimentalBladeModel model = ExperimentalBladeModels.All.Single(item => item.ProductId == product);
        ExperimentalFeatureEvidence evidence = Assert.Single(ExperimentalBladeModels.FeatureEvidenceFor(model),
            item => item.Feature == "TemporaryFullCharge");
        Assert.Equal("SynapseSourceBackedWithoutPhysicalValidation", evidence.Basis);
        Assert.Equal(sources, evidence.Sources);
    }
}

public sealed class Rz090530TemporaryFullChargeTests : SourceReviewedTemporaryFullChargeTests
{
    protected override ushort ProductId => 0x02C5;
}

public sealed class Rz090508TemporaryFullChargeTests : SourceReviewedTemporaryFullChargeTests
{
    protected override ushort ProductId => 0x02B6;
}

public sealed class Rz090510TemporaryFullChargeTests : SourceReviewedTemporaryFullChargeTests
{
    protected override ushort ProductId => 0x02B7;
}

public sealed class Rz090509TemporaryFullChargeTests : SourceReviewedTemporaryFullChargeTests
{
    protected override ushort ProductId => 0x02B8;
}

public sealed class Rz090582TemporaryFullChargeTests : SourceReviewedTemporaryFullChargeTests
{
    protected override ushort ProductId => 0x02E1;
}
