using System.Text;
using System.Text.Json.Nodes;
using OpenBlade.Protocol;

namespace OpenBlade.Capture.Tests;

// The native host mailbox transaction and its reviewed contracts
// (rust/crates/openblade-domain/src/fan_stop/mailbox.rs and contract.rs) are
// pinned against managed So6120HostMailboxTransaction and FanStopModelContract.
// The Rust domain tests replay each transaction row through their copy of the
// scripted controller below.
public sealed class FanStopMailboxNativeVectorsTests
{
    private const string Vectors = "fan-stop-mailbox-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_MAILBOX_VECTORS";

    private const string Comment =
        "Recorded by FanStopMailboxNativeVectorsTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_MAILBOX_VECTORS set to this directory. The contracts row "
        + "lists FanStopModelContract.All. A transaction row runs one So6120HostMailboxTransaction Read or "
        + "WriteAndConfirm (op) with its timeoutMs (default 2000), maxPolls (default 128) and boardIdentity "
        + "over the scripted controller in this file: a 256-byte mailbox and mapped register file with the "
        + "row's initial bytes, whose command byte at 0x93 performs A1 (store 0xA0 at the 0x91 register) "
        + "or A0 (load it into 0xA0), sets status 0x94 and clears 0x93, as each publications entry n "
        + "(1-based) overrides with status, busy (0x93 reads that still return the command), replacement "
        + "(the byte 0x93 clears to), corrupt (a mailbox byte incremented after publication) and skipWrite. "
        + "The clock starts at 0 and each poll wait advances it by its milliseconds unless frozenClock "
        + "is set. A fault at [kind, n] (the nth port call, prepare, admit or wait) performs the call "
        + "unless perform is false, then applies advanceMs, advanceTicks (100 ns), mailbox and cancel, "
        + "then throws its throw type, returns its result "
        + "[succeeded, bytesReturned, nativeError, effect] (value from the performed read) or refuses. "
        + "It records the transaction result, its operations with request ordinals, every call in "
        + "order and the elapsed ticks.";

    private static readonly string[] Sections = ["contracts", "transactions"];

    [Fact]
    public void NativeFanStopMailboxVectors_MatchManagedTransactionAndContracts()
    {
        string? output = Environment.GetEnvironmentVariable(Regenerate);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, Vectors)
            : Path.Combine(output, Vectors);
        JsonObject vectors = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        Assert.Equal(["comment", .. Sections], vectors.Select(member => member.Key).ToArray());
        if (!string.IsNullOrEmpty(output)) { vectors["comment"] = Comment; }
        Assert.Equal(Comment, (string)vectors["comment"]!);
        var failures = new List<string>();
        var names = new HashSet<string>();

        foreach (JsonNode? entry in vectors["contracts"]!.AsArray())
        {
            JsonObject row = Named(entry, names);
            Record(row, "contracts", new JsonArray([.. FanStopModelContract.All.Select(Contract)]));
        }

        foreach (JsonNode? entry in vectors["transactions"]!.AsArray())
        {
            JsonObject row = Named(entry, names);
            var controller = new ScriptedController(row);
            So6120MailboxResult result = controller.Run();
            Record(row, "result", new JsonObject
            {
                ["failure"] = (int)result.Failure,
                ["value"] = result.Value is byte value ? value : null,
                ["possiblySubmitted"] = result.CommandsPossiblySubmitted,
                ["completed"] = result.CommandsCompleted,
                ["writeHandlerCompleted"] = result.WriteHandlerCompleted,
            });
            Record(row, "operations", new JsonArray([.. result.Operations.Select(controller.Operation)]));
            Record(row, "trace", controller.Trace);
            Record(row, "elapsedTicks", controller.Ticks);
        }

        if (!string.IsNullOrEmpty(output))
        {
            var text = new StringBuilder("{\n\"comment\":").Append(vectors["comment"]!.ToJsonString());
            foreach (string section in Sections)
            {
                text.Append(",\n\"").Append(section).Append("\":[\n")
                    .AppendJoin(",\n", vectors[section]!.AsArray().Select(row => row!.ToJsonString()))
                    .Append("\n]");
            }

            text.Append("\n}\n");
            File.WriteAllText(path, text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        }

        Assert.Empty(failures);

        void Record(JsonObject row, string member, JsonNode? observed)
        {
            if (!string.IsNullOrEmpty(output)) { row[member] = observed; }
            else if (!JsonNode.DeepEquals(row[member], observed))
            {
                failures.Add($"{row["name"]} {member}: {observed?.ToJsonString() ?? "null"}");
            }
        }
    }

    private static JsonObject Named(JsonNode? entry, HashSet<string> names)
    {
        JsonObject row = entry!.AsObject();
        Assert.True(names.Add((string)row["name"]!), (string?)row["name"]);
        return row;
    }

    private static JsonNode Contract(FanStopModelContract contract) => new JsonObject
    {
        ["model"] = contract.Model,
        ["productId"] = contract.ProductId,
        ["productName"] = contract.Host.ProductName,
        ["firmwareIdentity"] = contract.FirmwareIdentity,
        ["ecVersion"] = new JsonArray(contract.EcVersion.Major, contract.EcVersion.Minor),
        ["firmwareSha256"] = contract.FirmwareSha256,
        ["contractSha256"] = contract.ContractSha256,
        ["physicallyValidated"] = contract.PhysicallyValidated,
        ["boardSsid"] = contract.BoardSsid is ushort ssid ? ssid : null,
        ["deviceIdentity"] = contract.DeviceIdentity,
    };

    // A deterministic controller and clock. Every port call, admission
    // callback and poll wait is numbered by kind so a fault names one exactly.
    private sealed class ScriptedController : ISo6120MailboxBytePort, ISo6120MailboxPrerequisites
    {
        private readonly JsonObject row;
        private readonly byte[] mailbox = new byte[256];
        private readonly byte[] registers = new byte[256];
        private readonly Dictionary<string, JsonObject> faults = [];
        private readonly Dictionary<int, JsonObject> publications = [];
        private readonly CancellationTokenSource cancellation = new();
        private readonly Clock clock = new();
        private readonly List<Guid> requests = [];
        private readonly Dictionary<string, int> counts = [];
        private int pendingReads;
        private byte clearTo;
        private int published;
        private byte index;

        public ScriptedController(JsonObject row)
        {
            this.row = row;
            foreach (JsonNode? pair in row["registers"]?.AsArray() ?? []) { registers[(int)pair![0]!] = (byte)(int)pair[1]!; }
            foreach (JsonNode? pair in row["mailbox"]?.AsArray() ?? []) { mailbox[(int)pair![0]!] = (byte)(int)pair[1]!; }
            foreach (JsonNode? item in row["publications"]?.AsArray() ?? [])
            {
                publications.Add((int)item!["n"]!, item.AsObject());
            }
            foreach (JsonNode? item in row["faults"]?.AsArray() ?? [])
            {
                JsonArray at = item!["at"]!.AsArray();
                Assert.True(faults.TryAdd($"{(string)at[0]!}:{(int)at[1]!}", item.AsObject()), (string?)row["name"]);
            }
        }

        public JsonArray Trace { get; } = [];
        public long Ticks => clock.Ticks;

        public So6120MailboxResult Run()
        {
            var transaction = new So6120HostMailboxTransaction(this, this, clock,
                TimeSpan.FromMilliseconds((int?)row["timeoutMs"] ?? 2000), (int?)row["maxPolls"] ?? 128,
                Wait, (bool?)row["boardIdentity"] == true);
            JsonArray op = row["op"]!.AsArray();
            var register = (So6120MailboxRegister)(int)op[1]!;
            return (string)op[0]! switch
            {
                "read" => transaction.Read(register, cancellation.Token),
                "write" => transaction.WriteAndConfirm(register, (byte)(int)op[2]!, cancellation.Token),
                _ => throw new InvalidOperationException($"{row["name"]}: unknown op"),
            };
        }

        public JsonNode Operation(So6120MailboxPortObservation item) => new JsonArray(
            requests.IndexOf(item.RequestId), item.Phase, (int)item.Operation,
            item.Argument is byte argument ? argument : null,
            item.Result is { } result
                ? new JsonArray(result.Succeeded, result.BytesReturned, result.Value, result.NativeError, (int)result.Effect)
                : null,
            item.ExceptionType);

        public bool Prepare(So6120MailboxRequest request)
        {
            requests.Add(request.Id);
            Trace.Add(new JsonArray("prepare", requests.Count - 1, (int)request.Register,
                request.WriteValue is byte value ? value : null));
            return Callback("prepare");
        }

        public bool AdmitPublication(So6120MailboxRequest request)
        {
            Trace.Add(new JsonArray("admit", requests.IndexOf(request.Id)));
            return Callback("admit");
        }

        public So6120PortResult SelectIndex(byte value)
        {
            Trace.Add(new JsonArray("select", value));
            return Port(() => { index = value; return 0; }, read: false);
        }

        public So6120PortResult ReadData()
        {
            Trace.Add(new JsonArray("read"));
            return Port(ReadMailbox, read: true);
        }

        public So6120PortResult WriteData(byte value)
        {
            Trace.Add(new JsonArray("write", value));
            return Port(() => { WriteMailbox(value); return 0; }, read: false);
        }

        private void Wait(int milliseconds, CancellationToken token)
        {
            Trace.Add(new JsonArray("wait", milliseconds));
            if ((bool?)row["frozenClock"] != true) { clock.Ticks += TimeSpan.FromMilliseconds(milliseconds).Ticks; }
            if (Fault("wait") is { } fault)
            {
                After(fault);
                Throw(fault);
            }
        }

        private bool Callback(string kind)
        {
            if (Fault(kind) is not { } fault) { return true; }
            After(fault);
            Throw(fault);
            return (bool?)fault["refuse"] != true;
        }

        private So6120PortResult Port(Func<byte> operation, bool read)
        {
            JsonObject? fault = Fault("call");
            byte value = fault is null || (bool?)fault["perform"] != false ? operation() : (byte)0;
            if (fault is null) { return new(true, read ? 1u : 10u, value, 0, So6120PortEffect.Performed); }
            After(fault);
            Throw(fault);
            if (fault["result"] is not JsonArray result)
            {
                return new(true, read ? 1u : 10u, value, 0, So6120PortEffect.Performed);
            }
            return new((bool)result[0]!, (uint)result[1]!, value, (int)result[2]!, (So6120PortEffect)(int)result[3]!);
        }

        private JsonObject? Fault(string kind)
        {
            int count = counts[kind] = counts.GetValueOrDefault(kind) + 1;
            return faults.GetValueOrDefault($"{kind}:{count}");
        }

        private void After(JsonObject fault)
        {
            if ((int?)fault["advanceMs"] is int advance) { clock.Ticks += TimeSpan.FromMilliseconds(advance).Ticks; }
            if ((long?)fault["advanceTicks"] is long ticks) { clock.Ticks += ticks; }
            foreach (JsonNode? pair in fault["mailbox"]?.AsArray() ?? []) { mailbox[(int)pair![0]!] = (byte)(int)pair[1]!; }
            if ((bool?)fault["cancel"] == true) { cancellation.Cancel(); }
        }

        private static void Throw(JsonObject fault)
        {
            switch ((string?)fault["throw"])
            {
                case null: return;
                case "System.IO.IOException": throw new IOException("Injected by the vector");
                case "System.OperationCanceledException": throw new OperationCanceledException("Injected by the vector");
                case "System.InvalidOperationException": throw new InvalidOperationException("Injected by the vector");
                case string other: throw new InvalidOperationException($"Unknown vector exception {other}");
            }
        }

        private byte ReadMailbox()
        {
            byte value = mailbox[index];
            if (index == 0x93 && pendingReads > 0 && --pendingReads == 0) { mailbox[0x93] = clearTo; }
            return value;
        }

        private void WriteMailbox(byte value)
        {
            mailbox[index] = value;
            if (index != 0x93) { return; }
            published++;
            JsonObject? publication = publications.GetValueOrDefault(published);
            if (value == 0xA1 && (bool?)publication?["skipWrite"] != true) { registers[mailbox[0x91]] = mailbox[0xA0]; }
            if (value == 0xA0) { mailbox[0xA0] = registers[mailbox[0x91]]; }
            mailbox[0x94] = (byte)((int?)publication?["status"] ?? 0x80);
            clearTo = (byte)((int?)publication?["replacement"] ?? 0);
            pendingReads = (int?)publication?["busy"] ?? 0;
            if (pendingReads == 0) { mailbox[0x93] = clearTo; }
            if ((int?)publication?["corrupt"] is int field) { mailbox[field]++; }
        }
    }

    private sealed class Clock : TimeProvider
    {
        public long Ticks;
        public override long TimestampFrequency => TimeSpan.TicksPerSecond;
        public override long GetTimestamp() => Ticks;
    }
}
