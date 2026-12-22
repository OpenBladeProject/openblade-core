using System.Runtime.CompilerServices;
using Microsoft.Win32.SafeHandles;
using OpenBlade.Contracts;

namespace OpenBlade.Protocol.Tests;

/// <summary>The raw Windows source and firmware adapter reply that one trace case runs under.</summary>
internal sealed record TracePower(string Name, PowerSource Source, byte[] Adapter, byte AdapterStatus = 2)
{
    // The production callback reports Windows AC presence as ExternalUnknown; only 07/8C classifies it.
    internal static readonly TracePower Full = new("full", PowerSource.ExternalUnknown, [0x11, 0x11]);
    internal static readonly TracePower Limited = new("limited", PowerSource.ExternalUnknown, [0x07, 0x11]);
    internal static readonly TracePower Unclassified = new("unclassified", PowerSource.ExternalUnknown, [0x10, 0x10]);
    internal static readonly TracePower Rejected = new("rejected", PowerSource.ExternalUnknown, [0, 0], 5);
    internal static readonly TracePower Battery = new("battery", PowerSource.Battery, [0x00, 0x11]);
    internal static readonly TracePower Disagreeing = new("disagreeing", PowerSource.Battery, [0x11, 0x11]);
    internal static readonly TracePower[] All = [Full, Limited, Unclassified, Rejected, Battery, Disagreeing];
}

internal sealed record TraceRequest(byte Class, byte Command, byte[] Arguments, byte TransactionId, int Collection, int SetNumber)
{
    internal bool IsSet => (Command & 0x80) == 0;
    internal bool Is(byte commandClass, byte command) => Class == commandClass && Command == command;
}

internal enum TraceLoss
{
    None,
    /// <summary>The request reached the device and its reply never came back.</summary>
    Reply,
    /// <summary>Windows refused the request before the device could receive it.</summary>
    Request,
}

internal sealed record TraceReply(byte Status, byte[] Payload, TraceLoss Loss = TraceLoss.None)
{
    internal Action<byte[]>? Corrupt { get; init; }
    internal string? CorruptName { get; init; }
}

internal sealed record TraceEffect(byte Mode, byte Direction = 0, byte ColorCount = 0, RgbColor First = default, RgbColor Second = default);

/// <summary>
/// A stateful register model with the reviewed reply shapes. It is an oracle input, not a claim about a
/// physical laptop: a SET changes the register that the matching GET reports, and nothing else.
/// </summary>
internal sealed class TraceFirmware(ExperimentalBladeModel model)
{
    internal byte[] Mode { get; } = [0, 0];
    internal byte[] Manual { get; } = [0, 0];
    internal byte[] Levels { get; } = [1, 1];
    internal byte[] Targets { get; } = [30, 30];
    internal byte[] FanRange { get; set; } = [0, 0, 0, 0, 0, 0, 20, 0, 35, 0, 55, 0];
    internal byte[] Adapter { get; set; } = [0x11, 0x11];
    internal byte AdapterStatus { get; set; } = 2;
    internal byte PowerModeControl { get; set; }
    internal byte ChargePolicy { get; set; } = 0x50;
    internal byte[] McuVersion { get; set; } = [9, 0, 0, 0];
    internal byte KeyboardLayout { get; set; } = 1;
    internal byte Panel { get; set; } = 2;
    internal byte[] Startup { get; set; } = [0, 0];
    internal byte Brightness { get; set; } = 0xFF;
    // CH580/DI780/PI480 copy this saved value into the active bank with every 03/0A effect.
    internal byte SavedBrightness { get; set; } = 0x80;
    internal TraceEffect Keyboard { get; set; } = new(0);
    internal TraceEffect VaporChamber { get; set; } = new(0);
    internal byte VaporChamberEnabled { get; set; } = 1;
    internal byte TouchpadIndicator { get; set; } = 1;
    internal byte LogoState { get; set; }
    internal byte LogoEffect { get; set; }
    internal bool CompactEffectReply { get; set; }
    /// <summary>The first 0D/02 of a pair moves the fan flag of both zones, as shared-flag firmware does.</summary>
    internal bool SharedFanFlag { get; set; }

    /// <summary>Replaces the reply of one request after its state change was applied.</summary>
    internal Func<TraceRequest, TraceReply, TraceReply>? Intercept { get; set; }

    internal Action<TraceRequest>? Received { get; set; }

    /// <summary>Acknowledges a SET without changing the register, so that readback disagrees.</summary>
    internal Func<TraceRequest, bool>? Ignore { get; set; }

    private bool ReviewedMcu => ExperimentalBladePort.SupportsReviewedMcuLighting(model);
    private bool LegacyEffectSetter => model.ProductId is 0x0245 or 0x028A or 0x028B or 0x028C;

    internal void Select(byte mode, bool manual = false)
    {
        Mode[0] = Mode[1] = mode;
        Manual[0] = Manual[1] = manual ? (byte)1 : (byte)0;
    }

    internal TraceReply Respond(TraceRequest request)
    {
        Received?.Invoke(request);
        TraceReply reply = request.IsSet
            ? Ignore?.Invoke(request) == true ? Ok(request.Arguments) : Apply(request)
            : Read(request);
        return Intercept?.Invoke(request, reply) ?? reply;
    }

    private TraceReply Read(TraceRequest request)
    {
        byte[] a = request.Arguments;
        return (request.Class, request.Command) switch
        {
            (0x0D, 0x82) => Ok([a[0], a[1], Mode[a[1] - 1], Manual[a[1] - 1]]),
            (0x0D, 0x81) => Ok([a[0], a[1], Targets[a[1] - 1]]),
            (0x0D, 0x83) => Ok(FanRange),
            (0x0D, 0x87) => Ok([a[0], a[1], Levels[a[1] - 1]]),
            (0x0D, 0x8F) => Ok([Panel]),
            (0x07, 0x8C) => new(AdapterStatus, AdapterStatus == 2 ? Adapter : a),
            (0x07, 0x8F) => Ok([PowerModeControl]),
            (0x07, 0x92) => Ok([ChargePolicy]),
            (0x00, 0x86) => Ok([KeyboardLayout, .. new byte[a.Length - 1]]),
            (0x00, 0x87) => Ok(McuVersion),
            (0x00, 0xD9) => Ok([0, 1, TouchpadIndicator]),
            (0x0F, 0x98) => Ok(Startup),
            (0x03, 0x83) => Ok([a[0], a[1], Brightness]),
            (0x03, 0x80) => Ok([a[0], a[1], a[1] == 38 ? VaporChamberEnabled : LogoState]),
            (0x03, 0x82) => Ok([a[0], a[1], LogoEffect]),
            (0x03, 0x8A) => Ok(StandardEffect()),
            (0x0F, 0x82) => Ok(EffectReply(a)),
            _ => throw new InvalidOperationException(
                $"The trace firmware has no register for GET {request.Class:X2}/{request.Command:X2} on {model.ModelNumber}."),
        };
    }

    private TraceReply Apply(TraceRequest request)
    {
        byte[] a = request.Arguments;
        switch (request.Class, request.Command)
        {
            case (0x0D, 0x01):
                Targets[a[1] - 1] = a[2];
                break;
            case (0x0D, 0x02):
                (Mode[a[1] - 1], Manual[a[1] - 1]) = (a[2], a[3]);
                Manual[1] = SharedFanFlag ? a[3] : Manual[1];
                break;
            case (0x0D, 0x07):
                Levels[a[1] - 1] = a[2];
                break;
            case (0x07, 0x0F):
                PowerModeControl = a[0];
                break;
            case (0x07, 0x12):
                ChargePolicy = a[0];
                break;
            case (0x0F, 0x18):
                Startup = [0, a[1]];
                break;
            case (0x00, 0x59):
                TouchpadIndicator = a[2];
                break;
            case (0x03, 0x00) when a[1] == 38:
                VaporChamberEnabled = a[2];
                break;
            case (0x03, 0x00):
                LogoState = a[2];
                break;
            case (0x03, 0x02):
                LogoEffect = a[2];
                break;
            case (0x03, 0x03):
                Brightness = a[2];
                break;
            case (0x03, 0x0A):
                ApplyMatrixEffect(a);
                break;
            case (0x03, 0x0B):
                break;
            case (0x0F, 0x02) when a[1] == 38:
                VaporChamber = Selected(a, VaporChamber);
                break;
            case (0x0F, 0x02):
                Keyboard = Selected(a, Keyboard);
                break;
            default:
                throw new InvalidOperationException(
                    $"The trace firmware has no register for SET {request.Class:X2}/{request.Command:X2} on {model.ModelNumber}.");
        }
        return Ok(a);
    }

    private void ApplyMatrixEffect(byte[] a)
    {
        if (a[0] == 5)
        {
            // Custom-frame activation: these generations keep reporting the built-in effect underneath.
            return;
        }
        Keyboard = a[0] switch
        {
            0 => new(0),
            1 => new(4, a[1]),
            3 when a[1] == 3 => new(2),
            3 => new(2, 0, a[1], Color(a, 2), a.Length > 5 ? Color(a, 5) : default),
            4 => new(3),
            6 => new(1, 0, 1, Color(a, 1)),
            _ => throw new InvalidOperationException("The trace firmware received an unknown matrix effect."),
        };
        if (LegacyEffectSetter)
        {
            Brightness = SavedBrightness;
        }
    }

    private TraceEffect Selected(byte[] a, TraceEffect current)
    {
        byte mode = a[2];
        if (!ReviewedMcu)
        {
            return new(mode, mode == 4 ? a[3] : (byte)0);
        }
        switch (mode)
        {
            case 1 when model.ProductId == 0x02B8 && current.Mode == 1:
                // KI8100 returns before copying RGB when Static is already selected.
                return current;
            case 1:
                return new(1, 0, 1, Color(a, 6));
            case 2:
                byte count = a.Length > 5 ? a[5] : (byte)0;
                // SO6100, KI8100 and KI8110 return before copying RGB at an unchanged color count.
                return current.Mode == 2 && current.ColorCount == count ? current
                    : new(2, 0, count, count > 0 ? Color(a, 6) : default, count > 1 ? Color(a, 9) : default);
            case 4:
                return new(4, a[3]);
            default:
                return new(mode);
        }
    }

    private byte[] EffectReply(byte[] a)
    {
        TraceEffect effect = a[1] == 38 ? VaporChamber : Keyboard;
        if (a.Length == 12)
        {
            return [a[0], a[1], effect.Mode, effect.Direction, effect.Mode == 4 ? (byte)40 : (byte)0, effect.ColorCount,
                effect.First.Red, effect.First.Green, effect.First.Blue,
                effect.Second.Red, effect.Second.Green, effect.Second.Blue];
        }
        bool direction = effect.Mode == 4 && !CompactEffectReply;
        return direction ? [a[0], a[1], effect.Mode, effect.Direction]
            : [a[0], a[1], effect.Mode, .. new byte[CompactEffectReply ? 0 : a.Length - 3]];
    }

    private byte[] StandardEffect() => Keyboard switch
    {
        { Mode: 1, First: var c } => [6, c.Red, c.Green, c.Blue, 0],
        { Mode: 2, ColorCount: 1, First: var c } => [3, 1, c.Red, c.Green, c.Blue],
        _ => [0, 0, 0, 0, 0],
    };

    private static RgbColor Color(byte[] a, int offset) => new(a[offset], a[offset + 1], a[offset + 2]);

    private static TraceReply Ok(byte[] payload) => new(2, payload);
}

/// <summary>One physical HID collection of the scripted laptop.</summary>
internal sealed class TraceCollection(TraceFirmware? firmware)
{
    internal TraceFirmware? Firmware { get; } = firmware;
    internal ushort VendorId { get; init; } = 0x1532;
    internal ushort? ProductId { get; init; }
    internal ushort FeatureLength { get; init; } = 91;
    internal bool DenyOperationalOpen { get; init; }
    internal bool DenyEveryOpen { get; init; }
    internal ushort? VersionAfterFirstIdentityRead { get; init; }
}

/// <summary>Enumerates scripted collections and records which are opened, bound and closed.</summary>
internal sealed class TraceNative(ExperimentalBladeModel model, IReadOnlyList<TraceCollection> collections, TraceLog log)
    : IHidCandidateNative
{
    private const string PadPath = @"\\?\hid#vid_1532&pid_0f43&mi_00#trace";
    private readonly Dictionary<OpenedCandidateHandle, int> opened = [];
    private readonly Dictionary<nint, int> bound = [];
    private readonly int[] identityReads = new int[collections.Count];
    private int nextHandle = 0x100;

    internal bool CoolingPadPresent { get; set; }
    internal bool RecordHandles { get; init; }

    internal TraceCollection Collection(int index) => collections[index];

    internal int CollectionOf(OpenedHidHandle handle) => bound[handle.FileHandle.DangerousGetHandle()];

    public IReadOnlyList<string> EnumerateDevicePaths() =>
        [.. Enumerable.Range(0, collections.Count).Select(index => $"c{index}"), .. CoolingPadPresent ? [PadPath] : Array.Empty<string>()];

    public HidCandidateOpenResult TryOpen(string path, HidOpenParameters parameters) => log.Guard(() => Open(path, parameters));

    private HidCandidateOpenResult Open(string path, HidOpenParameters parameters)
    {
        if (path == PadPath)
        {
            var pad = new OpenedCandidateHandle(new SafeFileHandle(nextHandle++, ownsHandle: false));
            opened.Add(pad, -1);
            return new(pad, null);
        }
        int index = int.Parse(path.AsSpan(1), System.Globalization.CultureInfo.InvariantCulture);
        TraceCollection collection = collections[index];
        bool operational = parameters == WindowsRazerHidEvidenceEvaluator.OperationalOpenParameters;
        if (collection.DenyEveryOpen || collection.DenyOperationalOpen && operational)
        {
            Record($"c{index} open {(operational ? "operational" : "metadata")} denied");
            return new(null, 5);
        }
        Record($"c{index} open {(operational ? "operational" : "metadata")}");
        var file = new SafeFileHandle(nextHandle++, ownsHandle: false);
        var handle = new OpenedCandidateHandle(file, () =>
        {
            Record($"c{index} close");
            file.Dispose();
        });
        opened.Add(handle, index);
        return new(handle, null);
    }

    public HidHandleIdentity ReadIdentity(OpenedCandidateHandle handle) => log.Guard(() => Identify(handle));

    private HidHandleIdentity Identify(OpenedCandidateHandle handle)
    {
        int index = opened[handle];
        if (index < 0)
        {
            return new(0x1532, 0x0F43, 0x000C, 0x0001, 91, 0x0200);
        }
        TraceCollection collection = collections[index];
        ushort version = ++identityReads[index] > 1 && collection.VersionAfterFirstIdentityRead is { } changed ? changed : (ushort)0x0200;
        return new(collection.VendorId, collection.ProductId ?? model.ProductId, 1, 2, collection.FeatureLength, version);
    }

    public OpenedHidHandle BindSelected(OpenedCandidateHandle handle) => log.Guard(() => Bind(handle));

    private OpenedHidHandle Bind(OpenedCandidateHandle handle)
    {
        int index = opened[handle];
        SafeFileHandle file = handle.TransferOwnership();
        bound.Add(file.DangerousGetHandle(), index);
        return new(file, (ThreadPoolBoundHandle)RuntimeHelpers.GetUninitializedObject(typeof(ThreadPoolBoundHandle)),
            () => { }, () =>
            {
                Record($"c{index} release");
                file.Dispose();
            });
    }

    internal OpenedHidHandle OpenOnly() => BindSelected(
        TryOpen("c0", WindowsRazerHidEvidenceEvaluator.OperationalOpenParameters).Candidate!);

    private void Record(string line)
    {
        if (RecordHandles)
        {
            log.Note(line);
        }
    }
}

/// <summary>
/// The native feature-report boundary. Everything above it is production code, so each recorded byte left the
/// real session, framing and guard. It also proves the 90-byte frame that the compact trace omits.
/// </summary>
internal sealed class TraceIo(TraceNative native, TraceLog log) : IHidFeatureIo
{
    private const uint SetFeature = 0x000B0191;
    private const uint GetFeature = 0x000B0192;
    private readonly Dictionary<int, (byte[] Request, TraceReply Reply)> pending = [];
    private int sets;

    public Task<HidFeatureIoResult> ExecuteAsync(OpenedHidHandle handle, uint controlCode, byte[] buffer,
        CancellationToken callerCancellation, CancellationToken deadlineCancellation) =>
        log.Guard(() => Execute(handle, controlCode, buffer));

    private Task<HidFeatureIoResult> Execute(OpenedHidHandle handle, uint controlCode, byte[] buffer)
    {
        int collection = native.CollectionOf(handle);
        if (controlCode == SetFeature)
        {
            byte[] frame = buffer.ToArray();
            VerifyFrame(frame);
            byte[] arguments = frame[9..(9 + frame[6])];
            bool isSet = (frame[8] & 0x80) == 0;
            var request = new TraceRequest(frame[7], frame[8], arguments, frame[2], collection, isSet ? ++sets : 0);
            log.Request(request);
            TraceReply reply = native.Collection(collection).Firmware!.Respond(request);
            if (reply.Loss == TraceLoss.Request)
            {
                log.Reply(collection, "refused");
                return Failed();
            }
            pending[collection] = (frame, reply);
            return Completed(buffer.Length);
        }
        Assert.Equal(GetFeature, controlCode);
        (byte[] Request, TraceReply Reply) exchange = pending[collection];
        if (exchange.Reply.Loss == TraceLoss.Reply)
        {
            log.Reply(collection, "lost");
            return Failed();
        }
        Array.Clear(buffer);
        exchange.Request.AsSpan(0, 9).CopyTo(buffer);
        byte[] payload = exchange.Reply.Payload;
        buffer[1] = exchange.Reply.Status;
        buffer[6] = (byte)payload.Length;
        payload.CopyTo(buffer, 9);
        exchange.Reply.Corrupt?.Invoke(buffer);
        buffer[89] = Checksum(buffer);
        if (exchange.Reply.CorruptName == "bad-checksum")
        {
            buffer[89] ^= 0xFF;
        }
        byte[] arguments2 = exchange.Request[9..(9 + exchange.Request[6])];
        bool set = (exchange.Request[8] & 0x80) == 0;
        log.Reply(collection, exchange.Reply.CorruptName
            ?? (exchange.Reply.Status != 2 ? $"!{exchange.Reply.Status:X2}"
                : payload.Length == 0 ? "-"
                : set && payload.AsSpan().SequenceEqual(arguments2) ? "="
                : TraceText.Bytes(payload)));
        return Completed(buffer.Length);
    }

    private static void VerifyFrame(byte[] frame)
    {
        Assert.Equal(91, frame.Length);
        Assert.Equal(0, frame[0]);
        Assert.Equal(0, frame[1]);
        Assert.NotEqual(0, frame[2]);
        Assert.Equal([0, 0, 0], frame[3..6]);
        Assert.InRange(frame[6], 1, 80);
        Assert.DoesNotContain(frame[(9 + frame[6])..89], static value => value != 0);
        Assert.Equal(Checksum(frame), frame[89]);
        Assert.Equal(0, frame[90]);
    }

    private static byte Checksum(byte[] frame)
    {
        byte value = 0;
        foreach (byte item in frame.AsSpan(3, 86))
        {
            value ^= item;
        }
        return value;
    }

    private static Task<HidFeatureIoResult> Completed(int length) =>
        Task.FromResult(new HidFeatureIoResult(new(true, length, 0), true, HidFeatureTermination.Completed));

    private static Task<HidFeatureIoResult> Failed() =>
        Task.FromResult(new HidFeatureIoResult(new(false, 0, 31), false, HidFeatureTermination.Completed));
}

/// <summary>The lines of one operation and the ID of its first request that prints none.</summary>
internal sealed record TraceBody(IReadOnlyList<string> Lines, byte? FirstTransaction, int Sets)
{
    internal static readonly TraceBody Empty = new([], null, 0);
}

/// <summary>Collects the ordered trace lines of one operation and checks transaction allocation.</summary>
internal sealed class TraceLog(ExperimentalBladeModel model)
{
    private readonly Lock sync = new();
    private readonly List<string> lines = [];
    private readonly Dictionary<int, int> pending = [];
    private byte lastTransaction;
    private byte? firstTransaction;
    private bool restarted;
    private Exception? broken;

    internal bool RecordCollections { get; init; }
    internal int SetCount { get; private set; }
    internal List<byte> TransactionIds { get; } = [];

    internal byte MaximumTransactionId { get; } =
        model.ThermalPolicy?.MaximumTransactionId ?? (model.ProductId == 0x02A0 ? (byte)0x1F : byte.MaxValue);

    internal void Request(TraceRequest request)
    {
        lock (sync)
        {
            SetCount += request.IsSet ? 1 : 0;
            TransactionIds.Add(request.TransactionId);
            byte expected = lastTransaction >= MaximumTransactionId ? (byte)1 : (byte)(lastTransaction + 1);
            if (restarted)
            {
                expected = request.TransactionId == 1 ? (byte)1 : expected;
                restarted = false;
            }
            string id = request.TransactionId == expected ? string.Empty : $"@{request.TransactionId:X2}";
            // A new session starts again at 1. A fixed vendor ID does not advance the allocator.
            if (id.Length == 0 || request.TransactionId == 1)
            {
                lastTransaction = request.TransactionId;
            }
            firstTransaction ??= id.Length == 0 ? request.TransactionId : null;
            pending[request.Collection] = lines.Count;
            lines.Add($"{(RecordCollections ? $"c{request.Collection} " : "")}{(request.IsSet ? 'S' : 'G')}{id} "
                + $"{request.Class:X2}/{request.Command:X2} {TraceText.Payload(request)} > .");
        }
    }

    internal void Reply(int collection, string reply)
    {
        lock (sync)
        {
            int index = pending[collection];
            lines[index] = lines[index][..^1] + reply;
        }
    }

    internal void Note(string line)
    {
        lock (sync)
        {
            lines.Add(line);
        }
    }

    /// <summary>
    /// Keeps an exception that the scripted laptop throws. Production code treats it as an I/O failure, so
    /// without this record a defect of the fake would be frozen as managed behavior.
    /// </summary>
    internal T Guard<T>(Func<T> respond)
    {
        try
        {
            return respond();
        }
        catch (Exception error)
        {
            lock (sync)
            {
                broken ??= error;
            }
            throw;
        }
    }

    internal void RequireIntactFake()
    {
        lock (sync)
        {
            if (broken is not null)
            {
                throw new InvalidOperationException($"The scripted {model.ModelNumber} failed, so its trace is not managed behavior.\n"
                    + string.Join("\n", lines), broken);
            }
        }
    }

    /// <summary>Drops the open trace. The discovery area records that IDs restart there.</summary>
    internal void StartOperation()
    {
        _ = Take();
        restarted = true;
    }

    internal TraceBody Take()
    {
        RequireIntactFake();
        lock (sync)
        {
            var taken = new TraceBody([.. lines], firstTransaction, SetCount);
            lines.Clear();
            pending.Clear();
            TransactionIds.Clear();
            firstTransaction = null;
            SetCount = 0;
            return taken;
        }
    }
}

/// <summary>A clock that moves only when a scenario says so and shows when a renderer waits on it.</summary>
internal sealed class TraceClock(TraceLog log) : TimeProvider
{
    private readonly Lock sync = new();
    private readonly List<Timer> timers = [];
    private long ticks;
    private int armed;

    public override long TimestampFrequency => TimeSpan.TicksPerSecond;
    public override long GetTimestamp() => Interlocked.Read(ref ticks);
    public override DateTimeOffset GetUtcNow() => DateTimeOffset.UnixEpoch.AddTicks(GetTimestamp());

    internal int Armed => Volatile.Read(ref armed);

    public override ITimer CreateTimer(TimerCallback callback, object? state, TimeSpan dueTime, TimeSpan period)
    {
        var timer = new Timer(log, callback, state, GetTimestamp() + dueTime.Ticks);
        lock (sync)
        {
            timers.Add(timer);
        }
        Interlocked.Increment(ref armed);
        return timer;
    }

    internal void Advance(TimeSpan amount)
    {
        Timer[] due;
        lock (sync)
        {
            long now = Interlocked.Add(ref ticks, amount.Ticks);
            due = [.. timers.Where(timer => timer.Due <= now)];
            timers.RemoveAll(timer => timer.Due <= now);
        }
        foreach (Timer timer in due)
        {
            timer.Fire();
        }
    }

    private sealed class Timer(TraceLog log, TimerCallback callback, object? state, long due) : ITimer
    {
        private int completed;
        internal long Due { get; } = due;
        internal void Fire()
        {
            if (Interlocked.Exchange(ref completed, 1) == 0)
            {
                callback(state);
            }
        }
        public bool Change(TimeSpan dueTime, TimeSpan period) => log.Guard<bool>(static () => throw new NotSupportedException());
        public void Dispose() => Interlocked.Exchange(ref completed, 1);
        public ValueTask DisposeAsync()
        {
            Dispose();
            return ValueTask.CompletedTask;
        }
    }
}

internal sealed class TraceIdentity(string product, string? sku) : IHostIdentitySource
{
    internal bool Present { get; set; } = true;

    public HostIdentityReadResult ReadExactIdentity() => Present
        ? new(new HostIdentityEvidence("Razer", product, sku, "trace-firmware"), null)
        : new(null, HidSessionFailureKind.IdentityBlocked);
}

internal sealed class TraceGuard : IHardwareAccessGuard
{
    public HardwareAccessDecision Check() => new([], null);
}

/// <summary>One laptop with a real production port over the scripted firmware.</summary>
internal sealed class TraceRig : IAsyncDisposable
{
    private static readonly TimeSpan StuckStep = TimeSpan.FromMinutes(2);
    private readonly string journalDirectory;

    private TraceRig(ExperimentalBladeModel model, TracePower power, string? sku, string journalDirectory)
    {
        Model = model;
        Firmware = new(model) { Adapter = power.Adapter, AdapterStatus = power.AdapterStatus };
        Source = power.Source;
        Log = new(model);
        Clock = new(Log);
        Native = new(model, [new(Firmware)], Log);
        Identity = new(model.ProductName, sku);
        this.journalDirectory = journalDirectory;
    }

    internal ExperimentalBladeModel Model { get; }
    internal TraceFirmware Firmware { get; }
    internal TraceLog Log { get; }
    internal TraceNative Native { get; }
    internal TraceIdentity Identity { get; }
    internal TraceClock Clock { get; }
    internal PowerSource Source { get; set; }
    internal ExperimentalBladePort Port { get; private set; } = null!;
    internal ExperimentalFeaturesPolicy? Policy { get; private set; }
    internal ExperimentalBladeFactory? Factory { get; private set; }

    /// <summary>
    /// Repeats the factory's admission steps without its 30 ms settle delay. The factory cross-check in
    /// WindowsModelCommandTraceTests proves that both open with the same trace.
    /// </summary>
    internal static async Task<TraceRig> OpenAsync(ExperimentalBladeModel model, TracePower power, string journalDirectory,
        string? sku = null, Action<TraceFirmware>? prepare = null)
    {
        var rig = new TraceRig(model, power, sku, journalDirectory);
        var context = new ValidationRunContext();
        Assert.True(context.TryAcquireActor(out ValidationRunContext.ActorLease lease));
        var session = new RazerCommandSessionGate(
            new WindowsRazerHidSession(rig.Native.OpenOnly(), new TraceIo(rig.Native, rig.Log), new TraceGuard(),
                TimeProvider.System, lease, ControllerExclusivityPolicy.Advisory, TimeSpan.Zero),
            new SemaphoreSlim(1, 1), ownsInner: true);
        rig.Policy = new(model);
        rig.Port = new(session, context, model, rig.Policy,
            () => rig.Identity.ReadExactIdentity() is { Evidence: not null, Failure: null }, () => rig.Source,
            confirmationDelay: (delay, _) =>
            {
                rig.Log.Note($"wait {delay.TotalMilliseconds:0}ms");
                return Task.CompletedTask;
            },
            recordQueries: false,
            sharedLightingOwnership: rig.CreateFactory().LightingOwnership,
            coolingPadDiscovery: new WindowsHyperBoostEligibilitySource(rig.Native),
            lightingTimeProvider: rig.Clock,
            systemSku: sku);
        await rig.Port.ValidateControlInterfaceAsync(CancellationToken.None);
        rig.Port.EnableQueryRecording();
        HostIdentityEvidence host = rig.Identity.ReadExactIdentity().Evidence!.Value;
        var descriptor = new HidHandleIdentity(0x1532, model.ProductId, 1, 2, 91, 0x0200);
        rig.Port.BindKeyboardLayoutMetadata(new(), new(host, descriptor));
        rig.Port.BindVaporChamberAvailability(new(), new(host, descriptor));
        await rig.Port.InitializeBlade18KeyboardLayoutAsync(CancellationToken.None);
        await rig.Port.InitializeBlade14KeyboardEditionAsync(CancellationToken.None);
        await rig.Port.InitializeLocalDimmingPanelAsync(CancellationToken.None);
        await rig.Port.InitializeRz090529VaporChamberAvailabilityAsync(CancellationToken.None);
        prepare?.Invoke(rig.Firmware);
        return rig;
    }

    /// <summary>Opens the same laptop through the real factory, which recovery and discovery need.</summary>
    internal static async Task<TraceRig> OpenFactoryAsync(ExperimentalBladeModel model, TracePower power,
        string journalDirectory)
    {
        var rig = new TraceRig(model, power, sku: null, journalDirectory);
        rig.Factory = rig.CreateFactory();
        await rig.ReopenAsync();
        return rig;
    }

    internal async Task ReopenAsync()
    {
        HidSessionResult<IProductionBatteryPort> opened = await Factory!.OpenAsync(CancellationToken.None);
        Port = Assert.IsType<ExperimentalBladePort>(opened.Value);
    }

    /// <summary>
    /// Runs one scenario step to its typed outcome. A step that waits on its own manual clock fails with its trace.
    /// </summary>
    internal async Task<string> RunAsync(string name, Func<Task<string?>> step)
    {
        try
        {
            return await TraceText.OutcomeAsync(step).WaitAsync(StuckStep);
        }
        catch (TimeoutException)
        {
            throw new TimeoutException($"{Model.ModelNumber} did not finish: {name}\n{string.Join("\n", Log.Take().Lines)}");
        }
    }

    /// <summary>Runs one representative write to its typed outcome.</summary>
    internal Task<string> RunAsync(TraceWrite write) => RunAsync(write.Name, async () =>
    {
        await write.Run(Port);
        return null;
    });

    /// <summary>Establishes what a write builds on. A model without that control refuses it and keeps its state.</summary>
    internal async Task PrepareAsync(TraceWrite write)
    {
        if (write.Before is { } before)
        {
            _ = await RunAsync($"before {write.Name}", async () =>
            {
                await before(Port);
                return null;
            });
        }
    }

    internal string EndState =>
        PauseState + (Port.IsRecoverySessionHealthy || Port.IsDisposed ? string.Empty : " session-ended");

    internal string PauseState => (Factory?.IsWritesPaused ?? Policy!.IsPaused)
        ? Policy is null ? " paused" : $" paused={Policy.RecoveryScope}"
        : string.Empty;

    /// <summary>The models whose lighting baseline survives a restart in a journal file.</summary>
    internal static bool UsesJournal(ExperimentalBladeModel model) =>
        model.ProductId == 0x02C7 || ExperimentalBladePort.SupportsReviewedMcuKeyboardFrames(model);

    internal static ExperimentalLightingBaselineJournal CreateJournal(ExperimentalBladeModel model, string directory) =>
        new(directory, model.ModelNumber, model.ProductId, storageVerifier: static _ => { });

    // The production factory builds the lighting ownership, also for a port that this rig opens directly.
    private ExperimentalBladeFactory CreateFactory() => new(Model, Identity, Native, new TraceGuard(), new TraceIo(Native, Log),
        () => Source, lightingJournal: CreateJournal(Model, journalDirectory));

    public async ValueTask DisposeAsync()
    {
        await Port.DisposeAsync();
        Log.RequireIntactFake();
    }
}
