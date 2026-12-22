using System.IO.Compression;
using System.Runtime.CompilerServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using Microsoft.Win32.SafeHandles;
using OpenBlade.Contracts;
using OpenBlade.Protocol;

namespace OpenBlade.Service.Tests;

// The native Service's firmware-queries.json is pinned against managed. Each script
// drives the managed session over scripted feature I/O with the command specifications
// the RZ09-0581 readers use, and records the exporter's text of what
// FirmwareQueryDiagnostics retained. The Rust tests replay the same exchanges through
// the native Reader. No device is opened: the I/O never leaves this process.
public sealed class NativeFirmwareQueryVectorTests
{
    private const string VectorFile = "firmware-query-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_FIRMWARE_QUERY_VECTORS";
    private const uint SetFeature = 0x000B0191;
    private const int FeatureLength = RazerReport.ReportLength + 1;

    private static readonly JsonSerializerOptions FileOptions = new()
    {
        WriteIndented = true,
        NewLine = "\n",
    };

    private static readonly Getter DeviceMode = new(new(0x00, 0x84, new byte[] { 0, 0 }, 2,
        payload => DeviceModeProtocol.TryDecodeQuery(payload.Span, out _)), "0300", "0100");
    private static readonly Getter McuVersion = new(new(0x00, 0x87, new byte[4], 4,
        payload => McuVersionProtocol.TryDecodeQuery(payload.Span, out _)), "01020304", null);
    private static readonly Getter GamingMode = new(new(0x00, 0x88, new byte[4], 4,
        payload => GamingModeProtocol.TryDecodeQuery(payload.Span, out _)), "01000000", "01000100");
    private static readonly Getter FunctionKeys = new(new(0x02, 0x86, new byte[] { 1, 0 }, 2,
        payload => FunctionKeyPrimaryProtocol.TryDecodeQuery(payload.Span, out _)), "0101", "0102");
    private static readonly Getter LogoState = new(new(0x03, 0x80, LogoLightingProtocol.QueryArguments(), 3,
        payload => LogoLightingProtocol.TryDecodeState(payload.Span, out _)), "010401", "010402");
    private static readonly Getter LogoEffect = new(new(0x03, 0x82, LogoLightingProtocol.QueryArguments(), 3,
        payload => LogoLightingProtocol.TryDecodeEffect(payload.Span, out _)), "010400", "010500");
    private static readonly Getter Brightness = new(new(0x03, 0x83,
        LightingBrightnessProtocol.QueryArguments.ToArray(), 3,
        payload => LightingBrightnessProtocol.TryDecodeQuery(payload.Span, out _)), "0105FF", "0104FF");
    private static readonly Getter AdapterPower = new(new(0x07, 0x8C, new byte[] { 0, 0 }, 2,
        payload => AdapterPowerProtocol.TryDecodeQuery(payload.Span, out _)), "1111", null);
    private static readonly Getter PowerFlags = new(new(0x07, 0x8F, new byte[] { 0 }, 1,
        payload => TemporaryFullChargeProtocol.TryDecodeQuery(payload.Span, out bool _)), "04", "10");
    private static readonly Getter BatteryPolicy = new(new(0x07, 0x92, new byte[] { 0 }, 1,
        payload => BatteryValidationProtocol.TryDecodeQuery(payload.Span, out _)), "D0", "FF");
    private static readonly Getter FirstThermal = Thermal(ThermalChannel.First, "01010200", "01010100");
    private static readonly Getter SecondThermal = Thermal(ThermalChannel.Second, "01020200", "01010200");
    private static readonly Getter CpuLevel = Level(CustomPerformanceDomain.Cpu, "010102", "010103");
    private static readonly Getter GpuLevel = Level(CustomPerformanceDomain.Gpu, "010202", "010102");
    private static readonly Getter FirstFan = Fan(FanRpmSelector.First, "010122", "010222");
    private static readonly Getter SecondFan = Fan(FanRpmSelector.Second, "010200", "000200");
    private static readonly Getter StartupAnimation = new(new(0x0F, 0x98, new byte[] { 0 }, 1,
        payload => StartupAnimationProtocol.TryDecodeQuery(payload.Span, out _)), "00", "02");

    // Every getter the native Service sends on the RZ09-0581 mailbox that managed records.
    private static readonly Getter[] Recorded =
    [
        DeviceMode, McuVersion, GamingMode, FunctionKeys, LogoState, LogoEffect, Brightness, AdapterPower,
        PowerFlags, BatteryPolicy, FirstThermal, SecondThermal, CpuLevel, GpuLevel, FirstFan, SecondFan,
        StartupAnimation,
    ];

    // Commands managed keeps no record of: the layout query native sends, the serial
    // number query it does not, and one setter of each native family.
    private static readonly RazerCommandSpec[] Unrecorded =
    [
        KeyboardLayoutProtocol.CreateQuery(),
        new(0x00, 0x82, new byte[22], 22),
        new(0x00, 0x04, new byte[] { 3, 0 }, 2),
        new(0x03, 0x03, new byte[] { 1, 5, 0xFF }, 3),
        new(0x07, 0x0F, new byte[] { 4 }, 1),
        new(0x07, 0x12, new byte[] { 0xD0 }, 1),
        new(0x0D, 0x02, new byte[] { 1, 1, 2, 0 }, 4),
        new(0x0D, 0x07, new byte[] { 1, 1, 2 }, 3),
    ];

    [Fact]
    public async Task NativeFirmwareQueryVectors_MatchManagedRecorderAndExporter()
    {
        var catalog = new JsonArray();
        foreach (RazerCommandSpec command in Recorded.Select(getter => getter.Command).Concat(Unrecorded))
        {
            catalog.Add(new JsonObject
            {
                ["command"] = Name(command),
                ["request"] = Convert.ToHexString(command.Arguments.Span),
                ["recorded"] = FirmwareQueryDiagnostics.CanRecord(command),
            });
        }

        // The (mode, fan) pairs a channel reply may name, over every byte pair.
        var states = new JsonArray();
        for (int value = 0; value <= ushort.MaxValue; value++)
        {
            byte[] payload = [1, 1, (byte)(value >> 8), (byte)value];
            if (FirstThermal.Command.PayloadValidator!(payload))
            {
                states.Add(Convert.ToHexString(payload, 2, 2));
            }
        }

        var scripts = new JsonArray();
        foreach (Script script in Scripts())
        {
            scripts.Add(await RunAsync(script));
        }

        CompareOrWrite(new JsonObject
        {
            ["comment"] = "Recorded by NativeFirmwareQueryVectorTests from the managed session, recorder and "
                + "exporter; regenerate with " + Regenerate + " set to this directory.",
            ["catalog"] = catalog,
            ["thermalStates"] = states,
            ["scripts"] = scripts,
        });
    }

    // ProductionBatteryPort also rejects a classified adapter state the model does not
    // admit. RZ09-0581 admits SynapseAdapterStates, so that rejection has no case and the
    // native record has none.
    [Fact]
    public void Rz090581AdmitsEveryAdapterStateManagedClassifies()
    {
        for (int value = 0; value <= ushort.MaxValue; value++)
        {
            Assert.True(AdapterPowerProtocol.TryDecodeQuery(
                [(byte)(value >> 8), (byte)value], out AdapterPowerState state));
            Assert.True(state == AdapterPowerState.Unknown
                || AdapterPowerProtocol.SynapseAdapterStates.Contains(state));
        }
    }

    private static IEnumerable<Script> Scripts()
    {
        yield return new("no query", []);
        yield return new("every getter succeeds",
            [.. Recorded.Reverse().Select(getter => Session(Reply(getter, getter.Valid)))]);
        yield return new("every payload validator refuses",
        [
            .. Recorded.Where(getter => getter.Invalid is not null)
                .Select(getter => Session(Reply(getter, getter.Invalid!))),
        ]);

        // One failure at each phase, so each is the retained evidence of its script.
        foreach (Fault fault in Enum.GetValues<Fault>())
        {
            yield return new($"failure {fault}", [Session(new Exchange(FirstThermal, fault))]);
        }

        foreach (Corruption corruption in Enum.GetValues<Corruption>())
        {
            yield return new($"reply {corruption}",
                [Session(Reply(FirstThermal, FirstThermal.Valid) with { Corruption = corruption })]);
        }

        foreach (RazerCommandStatus status in (RazerCommandStatus[])[(RazerCommandStatus)0, (RazerCommandStatus)1,
            (RazerCommandStatus)3, (RazerCommandStatus)4, (RazerCommandStatus)5])
        {
            yield return new($"adapter status {(byte)status}",
                [Session(Reply(AdapterPower, AdapterPower.Valid) with { Status = (byte)status })]);
        }

        yield return new("a 90-byte reply", [Session(Reply(BatteryPolicy, "50") with { Length = 90 })]);
        yield return new("a short reply", [Session(Reply(BatteryPolicy, "50") with { Length = 89 })]);
        yield return new("a 90-byte reply under another report ID",
            [Session(Reply(BatteryPolicy, "50") with { Length = 90, Corruption = Corruption.ReportId })]);

        // The first and last failures, and the last with a reply, outlive a success.
        yield return new("failures survive recovery",
        [
            Session(Reply(BatteryPolicy, "D0")),
            Session(Reply(BatteryPolicy, "FF")),
            Session(Reply(BatteryPolicy, "D0") with { Status = 3 }),
            Session(new Exchange(BatteryPolicy, Fault.SetRefused)),
            Session(Reply(BatteryPolicy, "D0"), Reply(PowerFlags, "00")),
        ]);
        yield return new("an unknown adapter then a known one",
            [Session(Reply(AdapterPower, "FFFF"), Reply(AdapterPower, "1111"))]);

        yield return new("a thermal pair that disagrees",
        [
            Session(Reply(FirstThermal, "01010000"), Reply(SecondThermal, "01020200"), Rejection.ThermalPair),
            Session(Reply(FirstThermal, "01010000"), Reply(SecondThermal, "01020000")),
        ]);
        yield return new("a rejection is counted once",
        [
            Session(Reply(FirstThermal, "01010000"), Reply(SecondThermal, "01020200"), Rejection.ThermalPair,
                Rejection.ThermalPair),
        ]);
        yield return new("custom levels outside the model",
            [Session(Reply(CpuLevel, "010102"), Reply(GpuLevel, "010202"), Rejection.CustomLevels)]);
        yield return new("a logo state and effect that name no mode",
            [Session(Reply(LogoState, "010400"), Reply(LogoEffect, "010407"), Rejection.Logo)]);
    }

    private static async Task<JsonObject> RunAsync(Script script)
    {
        var diagnostics = new FirmwareQueryDiagnostics();
        var clock = new ScriptClock();
        var sessions = new JsonArray();
        byte transaction = 0;
        foreach (object[] steps in script.Sessions)
        {
            var recorded = new JsonArray();
            var io = new ScriptIo(clock);
            var context = new ValidationRunContext();
            Assert.True(context.TryAcquireActor(out ValidationRunContext.ActorLease lease));
            await using var session = new WindowsRazerHidSession(
                Handle(), io, new UnusedGuard(), clock, lease, ControllerExclusivityPolicy.Advisory,
                queryDiagnostics: diagnostics);
            foreach (object step in steps)
            {
                if (step is Rejection rejection)
                {
                    Reject(session, rejection);
                    recorded.Add(new JsonObject { ["reject"] = rejection.ToString() });
                    continue;
                }

                var exchange = (Exchange)step;
                transaction++;
                clock.Now += TimeSpan.FromTicks(10_000_001);
                io.Start(exchange, transaction);
                RazerCommandSpec command = exchange.Getter.Command;
                HidSessionResult<ReadOnlyMemory<byte>> result = await session.ExecuteAsync(
                    command, () => TransactionIdAssignment.Valid(transaction), TimeSpan.FromSeconds(1), io.Caller);
                if (result.Failure is null && command.ClassId == 0x07 && command.CommandId == 0x8C
                    && AdapterPowerProtocol.TryDecodeQuery(result.Value.Span, out AdapterPowerState power)
                    && power == AdapterPowerState.Unknown)
                {
                    // AdapterPowerCommandClient.QueryAsync.
                    session.RetainQueryFailure(0x07, 0x8C, FirmwareQueryOutcome.UnrecognizedValue);
                }

                recorded.Add(new JsonObject
                {
                    ["at"] = (clock.Now - DateTimeOffset.UnixEpoch).Ticks,
                    ["command"] = Name(command),
                    ["request"] = Convert.ToHexString(command.Arguments.Span),
                    ["transaction"] = transaction,
                    ["fault"] = exchange.Fault?.ToString(),
                    ["reply"] = io.Reply is { } reply ? Convert.ToHexString(reply) : null,
                    ["length"] = io.Reply is null ? null : exchange.Length,
                });
            }

            sessions.Add(recorded);
        }

        return new JsonObject
        {
            ["name"] = script.Name,
            ["sessions"] = sessions,
            ["expect"] = await ExportAsync(diagnostics.Snapshot()),
        };
    }

    // The rejections ProductionBatteryPort (QueryThermalModeStateCoreAsync and
    // MapThermalStateAsync) and ProductionLightingPort (QueryLogoModeCoreAsync) retain.
    private static void Reject(WindowsRazerHidSession session, Rejection rejection)
    {
        switch (rejection)
        {
            case Rejection.ThermalPair:
                session.RetainQueryFailure(0x0D, 0x82, FirmwareQueryOutcome.ContentRejected);
                break;
            case Rejection.CustomLevels:
                session.RetainQueryFailure(0x0D, 0x87, FirmwareQueryOutcome.ModelAdmissionRejected);
                break;
            case Rejection.Logo:
                session.RetainQueryFailure(0x03, 0x80, FirmwareQueryOutcome.ContentRejected);
                session.RetainQueryFailure(0x03, 0x82, FirmwareQueryOutcome.ContentRejected);
                break;
            default:
                throw new InvalidDataException($"Unknown rejection {rejection}.");
        }
    }

    private static async Task<string> ExportAsync(IReadOnlyList<FirmwareQueryDiagnostic> queries)
    {
        using var stream = new MemoryStream();
        await DiagnosticBundleExporter.ExportAsync(stream, new DiagnosticBundle(
            new DiagnosticVersions("1.0.0", "Windows", "Unavailable"),
            new DiagnosticDeviceIdentity("Unavailable", "Unavailable", "Unavailable", null),
            new Dictionary<string, bool>(),
            new Dictionary<string, string>(),
            [],
            [],
            // Sensitive tokens that occur in the hex and names: the entry keeps them.
            ["01", "0D", "Succeeded"])
        {
            FirmwareQueries = queries,
        });
        using var archive = new ZipArchive(new MemoryStream(stream.ToArray()), ZipArchiveMode.Read);
        using var reader = new StreamReader(
            archive.GetEntry("firmware-queries.json")!.Open(),
            new UTF8Encoding(false, throwOnInvalidBytes: true));
        return await reader.ReadToEndAsync();
    }

    private static void CompareOrWrite(JsonObject observed)
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        if (!string.IsNullOrEmpty(output))
        {
            File.WriteAllText(
                Path.Combine(output, VectorFile),
                observed.ToJsonString(FileOptions) + "\n",
                new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }

        JsonNode recorded = JsonNode.Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, VectorFile)))!;
        Assert.True(JsonNode.DeepEquals(recorded, observed), observed.ToJsonString(FileOptions));
    }

    private static string Name(RazerCommandSpec command) => $"{command.ClassId:X2}/{command.CommandId:X2}";

    private static Getter Thermal(ThermalChannel channel, string valid, string invalid) => new(
        new(0x0D, 0x82, ThermalModeProtocol.CreateQueryPayload(channel), 4,
            payload => ThermalModeProtocol.TryDecodeQuery(
                payload.Span, channel, out _, decodePresetManualStates: true)),
        valid,
        invalid);

    private static Getter Level(CustomPerformanceDomain domain, string valid, string invalid) => new(
        new(0x0D, 0x87, CustomPerformanceProtocol.CreateQueryPayload(domain), 3,
            payload => CustomPerformanceProtocol.TryDecodeQuery(payload.Span, domain, out _)),
        valid,
        invalid);

    private static Getter Fan(FanRpmSelector selector, string valid, string invalid) => new(
        new(0x0D, 0x88, new byte[] { 1, (byte)selector, 0 }, 3,
            payload => FanRpmProtocol.TryDecodeQuery(payload.Span, selector, out _)),
        valid,
        invalid);

    private static object[] Session(params object[] steps) => steps;

    private static Exchange Reply(Getter getter, string payload) => new(getter, null) { Payload = payload };

    // A handle the scripted I/O never uses.
    private static OpenedHidHandle Handle() => new(
        (SafeFileHandle)RuntimeHelpers.GetUninitializedObject(typeof(SafeFileHandle)),
        (ThreadPoolBoundHandle)RuntimeHelpers.GetUninitializedObject(typeof(ThreadPoolBoundHandle)),
        () => { },
        () => { });

    // Where an exchange ends without a reply the Reader accepts.
    private enum Fault
    {
        UnsentCanceled,
        UnsentTimeout,
        SetRefused,
        SetPendingCanceled,
        SetPendingTimeout,
        SetFailed,
        SetFailedCanceled,
        SettleCanceled,
        SettleTimeout,
        GetRefused,
        GetPendingCanceled,
        GetPendingTimeout,
        GetFailed,
        GetFailedCanceled,
        ReceivedCanceled,
        ReceivedTimeout,
    }

    private enum Corruption
    {
        None,
        ReportId,
        Checksum,
        Transaction,
        Class,
        Command,
        PayloadLength,
    }

    private enum Rejection
    {
        ThermalPair,
        CustomLevels,
        Logo,
    }

    // One getter, a payload its validator accepts and one it refuses, if any.
    private sealed record Getter(RazerCommandSpec Command, string Valid, string? Invalid);

    private sealed record Exchange(Getter Getter, Fault? Fault)
    {
        public string Payload { get; init; } = Getter.Valid;
        public byte Status { get; init; } = (byte)RazerCommandStatus.Successful;
        public Corruption Corruption { get; init; }
        public int Length { get; init; } = FeatureLength;

        public byte[] Encode(byte transaction)
        {
            byte[] payload = Convert.FromHexString(Payload);
            byte[] feature = new byte[FeatureLength];
            RazerReport.Create(
                (byte)(transaction + (Corruption == Corruption.Transaction ? 1 : 0)),
                (byte)(Getter.Command.ClassId + (Corruption == Corruption.Class ? 1 : 0)),
                (byte)(Getter.Command.CommandId + (Corruption == Corruption.Command ? 1 : 0)),
                Corruption == Corruption.PayloadLength ? [.. payload, 0] : payload).Encode().CopyTo(feature, 1);
            // The checksum does not cover the status byte.
            feature[1] = Status;
            feature[0] = (byte)(Corruption == Corruption.ReportId ? 1 : 0);
            feature[89] ^= (byte)(Corruption == Corruption.Checksum ? 1 : 0);
            return feature;
        }
    }

    private sealed record Script(string Name, object[][] Sessions);

    private sealed class ScriptIo(ScriptClock clock) : IHidFeatureIo
    {
        private Exchange exchange = null!;
        private CancellationTokenSource caller = new();
        private byte transaction;

        public CancellationToken Caller => caller.Token;

        public byte[]? Reply { get; private set; }

        public void Start(Exchange next, byte id)
        {
            exchange = next;
            transaction = id;
            caller = new();
            Reply = null;
        }

        public Task<HidFeatureIoResult> ExecuteAsync(
            OpenedHidHandle handle,
            uint controlCode,
            byte[] buffer,
            CancellationToken callerCancellation,
            CancellationToken deadlineCancellation) =>
            Task.FromResult(controlCode == SetFeature ? Set() : Get(buffer));

        private HidFeatureIoResult Set()
        {
            switch (exchange.Fault)
            {
                case Fault.UnsentCanceled:
                    return Unsent(HidFeatureTermination.CallerCanceled);
                case Fault.UnsentTimeout:
                    return Unsent(HidFeatureTermination.DeadlineExpired);
                case Fault.SetRefused:
                    return Refused(31);
                case Fault.SetPendingCanceled:
                    return Pending(HidFeatureTermination.CallerCanceled);
                case Fault.SetPendingTimeout:
                    return Pending(HidFeatureTermination.DeadlineExpired);
                case Fault.SetFailed:
                    return Completed(succeeded: false, 0, 1167);
                case Fault.SetFailedCanceled:
                    caller.Cancel();
                    return Completed(succeeded: false, 0, 1167);
                case Fault.SettleCanceled:
                    caller.Cancel();
                    break;
                case Fault.SettleTimeout:
                    clock.Expire();
                    break;
            }

            return Completed(succeeded: true, FeatureLength, 0);
        }

        private HidFeatureIoResult Get(byte[] buffer)
        {
            switch (exchange.Fault)
            {
                case Fault.GetRefused:
                    return Refused(31);
                case Fault.GetPendingCanceled:
                    return Pending(HidFeatureTermination.CallerCanceled);
                case Fault.GetPendingTimeout:
                    return Pending(HidFeatureTermination.DeadlineExpired);
                case Fault.GetFailed:
                    return Completed(succeeded: false, 0, 1167);
                case Fault.GetFailedCanceled:
                    caller.Cancel();
                    return Completed(succeeded: false, 0, 1167);
                case Fault.ReceivedCanceled:
                    caller.Cancel();
                    break;
                case Fault.ReceivedTimeout:
                    clock.Expire();
                    break;
            }

            Reply = exchange.Encode(transaction);
            Reply.CopyTo(buffer, 0);
            return Completed(succeeded: true, exchange.Length, 0);
        }

        // Each result is the one the overlapped transport's own operation state publishes.
        private static HidFeatureIoResult Unsent(HidFeatureTermination termination) =>
            Publish(state => state.AbandonBeforeSubmission(termination));

        private static HidFeatureIoResult Refused(int error) => Publish(state =>
        {
            Assert.True(state.TryBeginSubmission(out NativeUseLease lease));
            using (lease)
            {
                state.RecordImmediateFailure(new(false, 0, error));
            }
        });

        private static HidFeatureIoResult Pending(HidFeatureTermination termination) => Publish(state =>
        {
            Submit(state);
            state.RecordCancellationIntent(termination);
            state.PublishSubmittedCancellationWithoutNativeCompletion();
        });

        private static HidFeatureIoResult Completed(bool succeeded, int bytes, int error) => Publish(state =>
        {
            Submit(state);
            state.RecordCompletion(new(succeeded, bytes, error));
        });

        private static void Submit(NativeOperationState state)
        {
            Assert.True(state.TryBeginSubmission(out NativeUseLease lease));
            using (lease)
            {
                state.RecordSubmitted();
            }
        }

        private static HidFeatureIoResult Publish(Action<NativeOperationState> script)
        {
            var state = new NativeOperationState(() => { });
            script(state);
            Assert.True(state.Completion.IsCompletedSuccessfully);
            return state.Completion.Result;
        }
    }

    // A clock that moves only between exchanges and whose timers fire only on Expire.
    private sealed class ScriptClock : TimeProvider
    {
        private readonly List<ScriptTimer> timers = [];

        public DateTimeOffset Now { get; set; } =
            new(2026, 12, 21, 9, 59, 59, TimeSpan.Zero);

        public override DateTimeOffset GetUtcNow() => Now;

        public override ITimer CreateTimer(TimerCallback callback, object? state, TimeSpan dueTime, TimeSpan period)
        {
            var timer = new ScriptTimer(() => callback(state));
            timers.Add(timer);
            return timer;
        }

        public void Expire()
        {
            foreach (ScriptTimer timer in timers.ToArray())
            {
                timer.Fire();
            }
        }

        private sealed class ScriptTimer(Action fire) : ITimer
        {
            private bool done;

            public bool Change(TimeSpan dueTime, TimeSpan period) => !done;

            public void Dispose() => done = true;

            public ValueTask DisposeAsync()
            {
                Dispose();
                return ValueTask.CompletedTask;
            }

            public void Fire()
            {
                if (!done)
                {
                    done = true;
                    fire();
                }
            }
        }
    }

    // RZ09-0581 sessions are advisory: no exchange asks the guard.
    private sealed class UnusedGuard : IHardwareAccessGuard
    {
        public HardwareAccessDecision Check() => throw new InvalidOperationException("The guard was asked.");
    }
}
