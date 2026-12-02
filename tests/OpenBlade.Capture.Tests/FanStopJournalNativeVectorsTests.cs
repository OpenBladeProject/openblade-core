using System.Buffers.Binary;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;
using OpenBlade.FanStop;

namespace OpenBlade.Capture.Tests;

// The native direct-duty journal and coordinator
// (rust/crates/openblade-domain/src/fan_stop/journal.rs and duty.rs) are pinned
// against managed So6120DirectDutyJournal and So6120DirectDutyCoordinator. The
// Rust domain tests replay the same file over their memory store and their
// copy of the scripted boundary below.
public sealed class FanStopJournalNativeVectorsTests : IDisposable
{
    private const string Vectors = "fan-stop-journal-vectors.json";
    private const string Regenerate = "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_JOURNAL_VECTORS";

    private const string Comment =
        "Recorded by FanStopJournalNativeVectorsTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_JOURNAL_VECTORS set to this directory. A journal row creates "
        + "So6120DirectDutyJournal in a new run root for its identity and runs its steps through the public "
        + "journal API, the steps of So6120DirectDutyJournalTests' fixture; fault fails the given append "
        + "(1 is the binding) at its So6120JournalWriteStage. It records every attempted record body, as "
        + "Append serializes it, whether Append accepted it, how many frames are in the file, the file's "
        + "SHA-256 and Inspect. A body row frames its text after the first records frames of its base "
        + "journal with a valid hash chain; a frame row damages its base journal's file. Both record "
        + "Inspect. A coordinator row drives So6120DirectDutyCoordinator and So6120DirectDutyAutoExit "
        + "over the scripted boundary in this file: a simulated controller whose fault list overrides "
        + "the call with that index. It records every boundary call and each result.";

    private static readonly string[] Sections = ["journals", "bodies", "frames", "coordinator"];
    private static readonly Type JournalType = typeof(So6120DirectDutyJournal);
    private static readonly JsonSerializerOptions Options = (JsonSerializerOptions)JournalType
        .GetField("Options", BindingFlags.NonPublic | BindingFlags.Static)!.GetValue(null)!;
    private static readonly Type RecordType = JournalType.GetNestedType("Record", BindingFlags.NonPublic)!;
    private static readonly Type KindType = JournalType.GetNestedType("Kind", BindingFlags.NonPublic)!;
    private readonly string root = Path.Combine(Path.GetTempPath(), "OpenBlade.JournalVectors", Guid.NewGuid().ToString("N"));

    public void Dispose()
    {
        if (Directory.Exists(root)) { Directory.Delete(root, recursive: true); }
    }

    [Fact]
    public void NativeFanStopJournalVectors_MatchManagedJournalAndCoordinator()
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
        var files = new Dictionary<string, byte[]>();

        foreach (JsonNode? entry in vectors["journals"]!.AsArray())
        {
            JsonObject row = Named(entry, names);
            var builder = new JournalBuilder(row, Path.Combine(root, (string)row["name"]!));
            builder.Run();
            byte[] bytes = File.Exists(builder.FilePath) ? File.ReadAllBytes(builder.FilePath) : [];
            files[(string)row["name"]!] = bytes;
            Record(row, "records", builder.Records);
            Record(row, "frames", Frames(bytes).Count);
            Record(row, "sha256", Convert.ToHexStringLower(SHA256.HashData(bytes)));
            Record(row, "inspection", File.Exists(builder.FilePath) ? Inspection(builder.Root) : null);
        }

        foreach (JsonNode? entry in vectors["bodies"]!.AsArray())
        {
            JsonObject row = Named(entry, names);
            byte[] bytes = files[(string)row["base"]!];
            List<(int Offset, int End)> frames = Frames(bytes);
            int keep = (int)row["records"]!;
            int end = keep == 0 ? 11 : frames[keep - 1].End;
            byte[] previous = keep == 0 ? new byte[32] : bytes[(end - 32)..end];
            byte[] body = Encoding.UTF8.GetBytes((string)row["body"]!);
            byte[] hash = SHA256.HashData([.. previous, .. body]);
            byte[] length = new byte[4];
            BinaryPrimitives.WriteInt32LittleEndian(length, body.Length);
            Record(row, "inspection", InspectBytes((string)row["name"]!, [.. bytes[..end], .. length, .. body, .. hash]));
        }

        foreach (JsonNode? entry in vectors["frames"]!.AsArray())
        {
            JsonObject row = Named(entry, names);
            byte[] bytes = [.. files[(string)row["base"]!]];
            JsonObject damage = row["damage"]!.AsObject();
            Assert.Single(damage);
            (string kind, JsonNode? value) = damage.Single();
            switch (kind)
            {
                case "truncate": bytes = bytes[..^(int)value!]; break;
                case "flip": bytes[Offset((int)value!, bytes.Length)] ^= 0x01; break;
                case "header": Encoding.ASCII.GetBytes((string)value!).CopyTo(bytes, 0); break;
                case "length":
                    {
                        (int Offset, int End) frame = Frames(bytes)[(int)value![0]!];
                        BinaryPrimitives.WriteInt32LittleEndian(bytes.AsSpan(frame.Offset, 4), (int)value[1]!);
                        break;
                    }
                case "append": bytes = [.. bytes, .. Convert.FromHexString((string)value!)]; break;
                default: Assert.Fail($"{row["name"]}: unknown damage {kind}"); break;
            }

            Record(row, "inspection", InspectBytes((string)row["name"]!, bytes));
        }

        foreach (JsonNode? entry in vectors["coordinator"]!.AsArray())
        {
            JsonObject row = Named(entry, names);
            var boundary = new ScriptedBoundary(row);
            var operation = new So6120DirectDutyOperation(ScriptedBoundary.OwnerFor(row), boundary, boundary.ThreeChannels);
            var results = new JsonArray();
            foreach (JsonNode? item in row["ops"]!.AsArray())
            {
                JsonObject op = item!.AsObject();
                Assert.Single(op);
                (string kind, JsonNode? value) = op.Single();
                So6120DutyResult result;
                switch (kind)
                {
                    case "enter":
                        {
                            var profile = (PerformancePreset)(int)value![0]!;
                            byte first = (byte)(int)value[1]!, second = (byte)(int)value[2]!;
                            int max = (int)value[4]!;
                            var coordinator = new So6120DirectDutyCoordinator(operation);
                            result = value[3] is { } third
                                ? coordinator.EnterThreeChannel(profile, first, second, (byte)(int)third, max, boundary.Token)
                                : coordinator.Enter(profile, first, second, max, boundary.Token);
                            break;
                        }
                    case "enterPrepared":
                        result = new So6120DirectDutyCoordinator(operation).EnterPrepared(
                            (PerformancePreset)(int)value!["profile"]!, boundary.Plan(value.AsObject()));
                        break;
                    case "restore":
                        result = new So6120DirectDutyAutoExit(operation).Restore(operation.Latest!, boundary.Token);
                        break;
                    default: throw new InvalidOperationException($"{row["name"]}: unknown op {kind}");
                }

                results.Add(DutyResult(result));
            }

            Record(row, "calls", boundary.Calls);
            Record(row, "results", results);
            Record(row, "final", new JsonObject
            {
                ["latest"] = operation.Latest is { } latest ? Checkpoint(latest) : null,
                ["fenced"] = operation.Fenced,
            });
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

    private static int Offset(int value, int length) => value < 0 ? length + value : value;

    private static JsonObject Named(JsonNode? entry, HashSet<string> names)
    {
        JsonObject row = entry!.AsObject();
        Assert.True(names.Add((string)row["name"]!), (string?)row["name"]);
        return row;
    }

    // Complete frames from the header, stopping at the first incomplete one.
    private static List<(int Offset, int End)> Frames(byte[] bytes)
    {
        var frames = new List<(int, int)>();
        int offset = 11;
        while (bytes.Length >= 11 && offset + 4 <= bytes.Length)
        {
            int count = BinaryPrimitives.ReadInt32LittleEndian(bytes.AsSpan(offset, 4));
            if (count <= 0 || (long)offset + 4 + count + 32 > bytes.Length) { break; }
            frames.Add((offset, offset + 4 + count + 32));
            offset += 4 + count + 32;
        }

        return frames;
    }

    private JsonObject InspectBytes(string name, byte[] bytes)
    {
        string run = Path.Combine(root, "inspect", name.Replace('/', '_'));
        Directory.CreateDirectory(run);
        File.WriteAllBytes(Path.Combine(run, So6120DirectDutyJournal.FileName), bytes);
        return Inspection(run);
    }

    private static JsonObject Inspection(string run)
    {
        So6120JournalInspection inspection = So6120DirectDutyJournal.Inspect(run);
        Assert.False(inspection.CanResume);
        return new JsonObject
        {
            ["complete"] = inspection.Complete,
            ["corrupt"] = inspection.Corrupt,
            ["fenced"] = inspection.Fenced,
            ["unresolvedWork"] = inspection.UnresolvedWork,
            ["permissionPublicationPossible"] = inspection.PermissionPublicationPossible,
            ["permissionRestoredConfirmed"] = inspection.PermissionRestoredConfirmed,
            ["records"] = inspection.Records,
            ["checkpointGeneration"] = inspection.CheckpointGeneration,
            ["lastConfirmedControls"] = inspection.LastConfirmedControls is { } controls ? Controls(controls) : null,
            ["identity"] = inspection.Identity is { } identity ? Serialized(identity) : null,
            ["formatVersion"] = inspection.FormatVersion,
        };
    }

    private static string Serialized<T>(T value) => JsonSerializer.Serialize(value, Options);

    private static JsonArray Controls(So6120DutyControls controls) =>
        [controls.Selector, controls.Manual, controls.Override, controls.Staged1, controls.Staged2,
            controls.Cycle, controls.PolicyCommand, controls.Staged3];

    private static JsonObject Checkpoint(So6120DutyCheckpoint checkpoint) => new()
    {
        ["generation"] = checkpoint.Generation,
        ["owned"] = (int)checkpoint.Owned,
        ["expected"] = Controls(checkpoint.Expected),
        ["observation"] = checkpoint.Observation.Sequence,
    };

    private static JsonObject DutyResult(So6120DutyResult result) => new()
    {
        ["failure"] = (int)result.Failure,
        ["cleanup"] = result.CleanupCheckpoint is { } cleanup ? Checkpoint(cleanup) : null,
        ["directEntryConfirmed"] = result.DirectEntryConfirmed,
        ["normalModeObserved"] = result.NormalModeObserved,
        ["cleanupConfirmed"] = result.CleanupConfirmed,
        ["commandsFenced"] = result.CommandsFenced,
        ["durableFenceConfirmed"] = result.DurableFenceConfirmed,
        ["permissionPublicationPossible"] = result.PermissionPublicationPossible,
        ["permissionEnabledConfirmed"] = result.PermissionEnabledConfirmed,
        ["permissionRestoredConfirmed"] = result.PermissionRestoredConfirmed,
        ["observations"] = new JsonArray([.. result.Observations.Select(item => (JsonNode)item.Sequence)]),
        ["writes"] = new JsonArray([.. result.Writes.Select(item => (JsonNode)(int)item.Disposition)]),
    };

    private static Guid Id(int value) => Guid.Parse($"00000000-0000-0000-0000-{value:x12}");

    // So6120DirectDutyJournalTests' fixture with deterministic identifiers.
    private sealed class JournalBuilder
    {
        private readonly JsonObject row;
        private readonly bool three;
        private readonly So6120JournalIdentity identity;
        private readonly So6120DutyControls baseline;
        private readonly int faultAppend;
        private readonly So6120JournalWriteStage faultStage;
        private So6120DirectDutyJournal? journal;
        private So6120DutyControls controls;
        private So6120DutyObservation? latest;
        private So6120DutyCheckpoint? checkpoint;
        private So6120MailboxRequest? request;
        private So6120DutyMutation? mutation;
        private So6120SilentTrialPlan? plan;
        private int appends;
        private int accepted;
        private int nextId = 0x100;
        private byte actual1 = 50;
        private byte actual2 = 60;

        public JournalBuilder(JsonObject row, string runRoot)
        {
            this.row = row;
            Root = runRoot;
            three = (bool?)row["three"] == true;
            var profile = (PerformancePreset)((int?)row["profile"] ?? (int)PerformancePreset.Silent);
            JsonArray? duties = row["duties"]?.AsArray();
            byte? first = duties is null ? 30 : (byte?)(int?)duties[0];
            byte? second = duties is null ? 40 : (byte?)(int?)duties[1];
            identity = new So6120JournalIdentity(
                new(Id(1), (string?)row["device"] ?? "SO6120 synthetic device",
                    (string?)row["firmware"] ?? "EC1.04 synthetic evidence", Id(2)),
                profile, first, second, new('a', 64), new('b', 64), Id(3), new('c', 64),
                (string?)row["boot"] ?? "synthetic-boot");
            if (three) { identity = identity with { RequestedDuty3 = 0 }; }
            JsonArray? initial = row["baseline"]?.AsArray();
            baseline = initial is null
                ? new(5, 0, 0x11, 10, 20, 183, 0)
                : new((byte)(int)initial[0]!, (byte)(int)initial[1]!, (byte)(int)initial[2]!,
                    (byte)(int)initial[3]!, (byte)(int)initial[4]!, (byte)(int)initial[5]!, (byte)(int)initial[6]!);
            if (three) { baseline = baseline with { Staged3 = 30 }; }
            controls = baseline;
            faultAppend = (int?)row["fault"]?[0] ?? 0;
            faultStage = (So6120JournalWriteStage)((int?)row["fault"]?[1] ?? 0);
        }

        public string Root { get; }
        public string FilePath => Path.Combine(Root, So6120DirectDutyJournal.FileName);
        public JsonArray Records { get; } = [];

        public void Run()
        {
            try
            {
                Attempt(0, identity, () => journal = So6120DirectDutyJournal.Create(Root, identity, Fault));
                if (journal is null) { return; }
                foreach (JsonNode? step in row["steps"]!.AsArray())
                {
                    if (step is JsonValue) { Step((string)step!, []); }
                    else
                    {
                        JsonArray items = step!.AsArray();
                        Step((string)items[0]!, [.. items.Skip(1)]);
                    }
                }
            }
            finally { journal?.Dispose(); }
        }

        private void Fault(So6120JournalWriteStage stage)
        {
            if (appends == faultAppend && stage == faultStage) { throw new IOException("fault injected by the vector"); }
        }

        private void Step(string kind, JsonNode?[] args)
        {
            switch (kind)
            {
                case "initialize":
                    ClaimEntry();
                    Observe();
                    Commit(new(identity.Owner, 1, identity.CapturedProfile, baseline, controls, So6120DutyOwnedFields.None, latest!));
                    break;
                case "change": Change(Register(args[0]), Byte(args[1]), restoring: false); break;
                case "restore": Change(Register(args[0]), Byte(args[1]), restoring: true); break;
                case "observe": Observe(); break;
                case "replayObservation": Attempt(3, latest!, () => journal!.RecordObservation(latest!)); break;
                case "beginWrite":
                    BeginWrite(Register(args[0]), Byte(args[1]), observeAfterIntent: args.Length > 2 && (bool)args[2]!);
                    break;
                case "actual": actual1 = Byte(args[0]); actual2 = Byte(args[1]); break;
                case "beginRead":
                    {
                        var transfer = new So6120JournalTransfer(Id(nextId++), So6120MailboxRegister.ActualDuty1, null);
                        Attempt(5, transfer, () => journal!.BeginTransfer(transfer));
                        Prepare(new(Id(nextId++), So6120MailboxRegister.ActualDuty1, null));
                        break;
                    }
                case "publish": Attempt(7, request!.Id, () => journal!.RecordPublication(request!.Id)); break;
                case "result":
                    {
                        So6120MailboxResult result = Result((string)args[0]!);
                        Attempt(8, result, () => journal!.RecordTransferResult(result));
                        break;
                    }
                case "transferNotSubmitted":
                    {
                        So6120MailboxResult result = Result((string)args[0]!);
                        Attempt(9, result, () => journal!.RecordTransferNotSubmitted(result));
                        break;
                    }
                case "intentNotSubmitted":
                    {
                        var reason = (So6120DutyFailure)(int)args[0]!;
                        object payload = Private("Resolution", identity.Owner, mutation!, reason);
                        Attempt(10, payload, () => journal!.RecordNotSubmitted(identity.Owner, mutation!, reason));
                        break;
                    }
                case "claimExit": Attempt(2, checkpoint!, () => journal!.ClaimExit(checkpoint!)); break;
                case "fence":
                    {
                        var reason = (So6120DutyFailure)(int)args[0]!;
                        Attempt(12, Private("Fence", identity.Owner, reason), () => journal!.RecordFence(identity.Owner, reason));
                        break;
                    }
                case "complete":
                    {
                        long generation = checkpoint!.Generation + (args.Length > 0 ? (int)args[0]! : 0);
                        long sequence = latest!.Sequence;
                        Attempt(13, Private("Completion", identity.Owner, generation, sequence),
                            () => journal!.Complete(identity.Owner, generation, sequence));
                        break;
                    }
                case "checkpointJump":
                    Commit(checkpoint! with { Generation = checkpoint.Generation + 2 });
                    break;
                case "plan":
                    {
                        Attempt(14, identity.Owner, () => journal!.ClaimPreparation(identity.Owner));
                        Observe();
                        plan = new So6120SilentTrialPlan(Id(nextId++), latest!, 54, 64, latest!.CompletedTimestamp)
                        { AllowBoundedPwmDrift = (bool)args[0]! };
                        var approval = new So6120SilentTrialApproval(plan.PlanId, plan.PlanSha256, Id(nextId++), new('A', 64));
                        Attempt(15, Private("ApprovedPlan", plan, approval), () => journal!.ApprovePlan(plan, approval));
                        ClaimEntry();
                        break;
                    }
                case "planCheckpoint":
                    Commit(new(identity.Owner, 1, identity.CapturedProfile, baseline, controls, So6120DutyOwnedFields.None, plan!.Baseline));
                    break;
                case "planCheckpointLive":
                    Commit(new(identity.Owner, 1, identity.CapturedProfile, baseline, controls, So6120DutyOwnedFields.None, latest!));
                    break;
                default: throw new InvalidOperationException($"{row["name"]}: unknown step {kind}");
            }
        }

        private static So6120MailboxRegister Register(JsonNode? value) => (So6120MailboxRegister)(int)value!;
        private static byte Byte(JsonNode? value) => (byte)(int)value!;

        private void ClaimEntry() =>
            Attempt(1, Private("Claim", identity.Owner, identity.CapturedProfile),
                () => journal!.ClaimEntry(identity.Owner, identity.CapturedProfile));

        private void Observe()
        {
            long sequence = (latest?.Sequence ?? 0) + 1;
            var snapshot = new So6120DutySnapshot(controls, actual1, actual2, 20, 20, 0, 1);
            if (three) { snapshot = snapshot with { Actual3 = 70, Tach3 = 20 }; }
            latest = new(identity.Owner, sequence, sequence * 10, sequence * 10 + 1, snapshot);
            Attempt(3, latest, () => journal!.RecordObservation(latest));
        }

        private void Commit(So6120DutyCheckpoint candidate)
        {
            checkpoint = candidate;
            Attempt(11, candidate, () => journal!.RecordCheckpoint(candidate));
        }

        private void Prepare(So6120MailboxRequest next)
        {
            request = next;
            Attempt(6, next, () => journal!.PrepareRequest(next));
        }

        private void BeginWrite(So6120MailboxRegister register, byte value, bool observeAfterIntent = false)
        {
            Observe();
            mutation = new(register, value, controls);
            object intent = Private("Intent", identity.Owner, mutation, latest!);
            Attempt(4, intent, () => journal!.RecordIntent(identity.Owner, mutation, latest!));
            // A planned trial's drift-tolerant policies need a fresh snapshot
            // between the intent and the transfer.
            if (observeAfterIntent) { Observe(); }
            var transfer = new So6120JournalTransfer(Id(nextId++), register, value);
            Attempt(5, transfer, () => journal!.BeginTransfer(transfer));
            Prepare(new(Id(nextId++), register, value));
        }

        private void Change(So6120MailboxRegister register, byte value, bool restoring)
        {
            BeginWrite(register, value);
            So6120MailboxRequest write = request!;
            Attempt(7, write.Id, () => journal!.RecordPublication(write.Id));
            Prepare(new(Id(nextId++), register, null));
            So6120MailboxRequest confirmation = request!;
            Attempt(7, confirmation.Id, () => journal!.RecordPublication(confirmation.Id));
            So6120MailboxResult result = Success(value, write, confirmation);
            Attempt(8, result, () => journal!.RecordTransferResult(result));
            controls = controls.With(register, value);
            Observe();
            So6120DutyOwnedFields field = So6120DutyControls.OwnedField(register);
            Commit(checkpoint! with
            {
                Generation = checkpoint.Generation + 1,
                Expected = controls,
                Owned = restoring ? checkpoint.Owned & ~field : checkpoint.Owned | field,
                Observation = latest!,
            });
        }

        // So6120DirectDutyJournalTests' Success and Unsubmitted ledgers.
        private So6120MailboxResult Result(string kind) => kind switch
        {
            "notPerformed" => Unsubmitted(So6120PortEffect.NotPerformed),
            "mayHavePerformed" => Unsubmitted(So6120PortEffect.MayHavePerformed),
            "ambiguous" => Unsubmitted(So6120PortEffect.MayHavePerformed) with { CommandsPossiblySubmitted = 1 },
            "readSuccess" => Success(7, request!) with { WriteHandlerCompleted = false },
            "handlerCompleted" => Unsubmitted(So6120PortEffect.NotPerformed) with { WriteHandlerCompleted = true },
            _ => throw new InvalidOperationException(kind),
        };

        private So6120MailboxResult Unsubmitted(So6120PortEffect effect) => new(
            So6120MailboxFailure.PortFailure, null, 0, 0, false,
            [new(request!.Id, "publish", So6120PortOperation.WriteData, request.Command, new(false, 0, 0, 5, effect), null)]);

        private static So6120MailboxResult Success(byte value, params So6120MailboxRequest[] requests) => new(
            So6120MailboxFailure.None, value, requests.Length, requests.Length, requests.Length == 2,
            [.. requests.Select(x => new So6120MailboxPortObservation(x.Id, "publish", So6120PortOperation.WriteData, x.Command,
                new(true, 10, 0, 0, So6120PortEffect.Performed), null)),
                new(requests[^1].Id, "completion", So6120PortOperation.SelectIndex, 0xA0, new(true, 10, 0, 0, So6120PortEffect.Performed), null),
                new(requests[^1].Id, "completion", So6120PortOperation.ReadData, null, new(true, 1, value, 0, So6120PortEffect.Performed), null)]);

        private static object Private(string name, params object[] values) =>
            Activator.CreateInstance(JournalType.GetNestedType(name, BindingFlags.NonPublic)!, values)!;

        // Records the body Append serializes for this attempt, then whether
        // the journal accepted it.
        private void Attempt(int kind, object payload, Action append)
        {
            appends++;
            object record = Activator.CreateInstance(RecordType, (long)accepted + 1, Enum.ToObject(KindType, kind),
                JsonSerializer.SerializeToElement(payload, payload.GetType(), Options))!;
            string body = Encoding.UTF8.GetString(JsonSerializer.SerializeToUtf8Bytes(record, RecordType, Options));
            bool ok = true;
            try { append(); }
            catch (Exception exception) when (exception is IOException or InvalidDataException or InvalidOperationException
                or JsonException or ArgumentException)
            {
                ok = false;
            }

            if (ok) { accepted++; }
            Records.Add(new JsonObject { ["body"] = body, ["accepted"] = ok });
        }
    }

    // A simulated controller behind ISo6120DirectDutyBoundary. Every call has
    // an index; a fault at that index overrides the call's simulated outcome.
    private sealed class ScriptedBoundary : ISo6120DirectDutyBoundary
    {
        private readonly JsonObject faults;
        private readonly CancellationTokenSource cancellation = new();
        private readonly bool pwmFollows;
        private readonly byte[] actual;
        private readonly byte[] tach;
        private readonly DirectDutyOwner owner;
        private So6120DutyControls controls;
        private byte[] current;
        private byte status;
        private byte active;
        private long sequence;
        private long clock;
        private int index;

        public ScriptedBoundary(JsonObject row)
        {
            ThreeChannels = (bool?)row["three"] == true;
            faults = row["faults"]?.AsObject() ?? [];
            pwmFollows = (bool?)row["pwmFollows"] != false;
            owner = OwnerFor(row);
            JsonArray initial = row["controls"]?.AsArray() ?? [5, 0, 0x11, 10, 20, 183, 0];
            controls = new((byte)(int)initial[0]!, (byte)(int)initial[1]!, (byte)(int)initial[2]!,
                (byte)(int)initial[3]!, (byte)(int)initial[4]!, (byte)(int)initial[5]!, (byte)(int)initial[6]!);
            if (ThreeChannels) { controls = controls with { Staged3 = initial.Count > 7 ? (byte)(int)initial[7]! : (byte)30 }; }
            actual = [.. (row["actual"]?.AsArray() ?? [50, 60, 70]).Select(value => (byte)(int)value!)];
            tach = [.. (row["tach"]?.AsArray() ?? [20, 20, 20]).Select(value => (byte)(int)value!)];
            current = [.. actual];
            status = (byte)((int?)row["status"] ?? 0);
            active = (byte)((int?)row["active"] ?? 1);
        }

        public bool ThreeChannels { get; }
        public CancellationToken Token => cancellation.Token;
        public JsonArray Calls { get; } = [];

        public static DirectDutyOwner OwnerFor(JsonObject row) =>
            new(Id(1), (string?)row["device"] ?? "SO6120 synthetic device", "EC1.04 synthetic evidence", Id(2));

        // The fault for this call, after logging it.
        private string Call(JsonArray call)
        {
            string fault = (string?)faults[index.ToString(System.Globalization.CultureInfo.InvariantCulture)] ?? "";
            index++;
            Calls.Add(call);
            if (fault == "cancel") { cancellation.Cancel(); }
            if (fault == "throw") { throw new IOException("fault injected by the vector"); }
            return fault;
        }

        private bool Flag(JsonArray call) => Call(call) != "false";

        public bool ClaimEntry(DirectDutyOwner who, PerformancePreset profile) => Flag(["claimEntry", (int)profile]);
        public bool ClaimExit(So6120DutyCheckpoint checkpoint) => Flag(["claimExit", checkpoint.Generation]);

        public bool RecordIntent(DirectDutyOwner who, So6120DutyMutation mutation, So6120DutyObservation observation) =>
            Flag(["intent", (int)mutation.Register, mutation.Value, observation.Sequence]);

        public bool AdmitWrite(DirectDutyOwner who, So6120DutyMutation mutation) =>
            Flag(["admit", (int)mutation.Register, mutation.Value]);

        public bool RecordNotSubmitted(DirectDutyOwner who, So6120DutyMutation mutation, So6120DutyFailure reason) =>
            Flag(["notSubmitted", (int)mutation.Register, mutation.Value, (int)reason]);

        public bool RecordCheckpoint(So6120DutyCheckpoint checkpoint) =>
            Flag(["checkpoint", checkpoint.Generation, (int)checkpoint.Owned, Controls(checkpoint.Expected), checkpoint.Observation.Sequence]);

        public bool RecordFence(DirectDutyOwner who, So6120DutyFailure reason) => Flag(["fence", (int)reason]);

        public So6120DutyReadResult ReadSnapshot(CancellationToken token)
        {
            switch (Call(["read"]))
            {
                case "unsubmitted": return new(So6120DutyIoDisposition.DefinitelyUnsubmitted, null);
                case "unresolved": return new(So6120DutyIoDisposition.Unresolved, null);
                case "missing": return new(So6120DutyIoDisposition.Confirmed, null);
                case "drift": controls = controls with { Selector = 7 }; break;
                case "inactive": return new(So6120DutyIoDisposition.Confirmed, Observation(sequence + 1, 0));
                case "replay": return new(So6120DutyIoDisposition.Confirmed, Observation(sequence, active));
                case "tachStopped": tach.AsSpan().Clear(); break;
            }

            sequence++;
            return new(So6120DutyIoDisposition.Confirmed, Observation(sequence, active));
        }

        // An approved plan whose baseline is this controller's present state
        // unless the op overrides its controls, PWM or owner.
        public So6120SilentTrialPlan Plan(JsonObject op)
        {
            JsonArray duties = op["duties"]!.AsArray();
            JsonArray? planned = op["actual"]?.AsArray();
            JsonArray? initial = op["controls"]?.AsArray();
            So6120DutyControls baseline = initial is null ? controls
                : new((byte)(int)initial[0]!, (byte)(int)initial[1]!, (byte)(int)initial[2]!,
                    (byte)(int)initial[3]!, (byte)(int)initial[4]!, (byte)(int)initial[5]!, (byte)(int)initial[6]!);
            var snapshot = new So6120DutySnapshot(baseline,
                planned is null ? current[0] : (byte)(int)planned[0]!, planned is null ? current[1] : (byte)(int)planned[1]!,
                tach[0], tach[1], status, active);
            DirectDutyOwner who = (bool?)op["otherOwner"] == true ? owner with { ControllerSession = Id(9) } : owner;
            return new(Id(0x900), new(who, 0, 0, 0, snapshot), (byte)(int)duties[0]!, (byte)(int)duties[1]!, 0)
            {
                AllowBoundedPwmDrift = (bool?)op["drift"] == true,
                TargetPolicy = (So6120TrialTargetPolicy)((int?)op["policy"] ?? 0),
            };
        }

        private So6120DutyObservation Observation(long number, byte activeState)
        {
            long started = clock;
            clock += 10;
            var snapshot = new So6120DutySnapshot(controls, current[0], current[1], tach[0], tach[1], status, activeState);
            if (ThreeChannels) { snapshot = snapshot with { Actual3 = current[2], Tach3 = tach[2] }; }
            return new(owner, number, started, clock, snapshot);
        }

        public So6120DutyWriteResult WriteAndConfirm(So6120DutyMutation mutation, So6120DutyObservation before,
            CancellationToken token)
        {
            string fault = Call(["write", (int)mutation.Register, mutation.Value, before.Sequence]);
            So6120MailboxResult confirmed = new(So6120MailboxFailure.None, mutation.Value, 2, 2, true, []);
            switch (fault)
            {
                case "unsubmitted":
                    return new(So6120DutyIoDisposition.DefinitelyUnsubmitted,
                        new(So6120MailboxFailure.Cancelled, null, 0, 0, false, []));
                case "unsubmittedPossible":
                    return new(So6120DutyIoDisposition.DefinitelyUnsubmitted,
                        new(So6120MailboxFailure.Cancelled, null, 1, 0, false, []));
                case "unsubmittedHandler":
                    return new(So6120DutyIoDisposition.DefinitelyUnsubmitted,
                        new(So6120MailboxFailure.Cancelled, null, 0, 0, true, []));
                case "unresolved": return new(So6120DutyIoDisposition.Unresolved, null);
                case "mismatch": return new(So6120DutyIoDisposition.Confirmed, confirmed with { Value = (byte)(mutation.Value ^ 1) });
                case "partial": return new(So6120DutyIoDisposition.Confirmed, confirmed with { CommandsCompleted = 1 });
                case "ignored": return new(So6120DutyIoDisposition.Confirmed, confirmed);
            }

            controls = controls.With(mutation.Register, mutation.Value);
            if (pwmFollows)
            {
                current = controls.Selector == 0xFE
                    ? [controls.Staged1, controls.Staged2, controls.Staged3 ?? 0]
                    : [.. actual];
            }

            return new(So6120DutyIoDisposition.Confirmed, confirmed);
        }
    }
}
