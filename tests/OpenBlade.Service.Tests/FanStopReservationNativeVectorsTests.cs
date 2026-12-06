using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.Contracts;

namespace OpenBlade.Service.Tests;

// The native guardian reservation store
// (rust/crates/openblade-domain/src/fan_stop/reservation.rs) is pinned against
// managed FanStopGuardianStore over a temporary machine-data directory. The
// Rust domain tests replay the same file over their memory store.
public sealed class FanStopReservationNativeVectorsTests : IDisposable
{
    private const string NativeFanStopReservationVectors = "fan-stop-reservation-vectors.json";
    private const string RegenerateNativeFanStopReservationVectors =
        "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_RESERVATION_VECTORS";

    private const string NativeFanStopReservationComment =
        "Recorded by FanStopReservationNativeVectorsTests; regenerate with "
        + "OPENBLADE_REGENERATE_NATIVE_FAN_STOP_RESERVATION_VECTORS set to this directory. Each row runs "
        + "FanStopGuardianStore over a new temporary machine-data directory whose path check fails "
        + "where the row says. A startup row creates the FanStopGuardian entries it lists (a file, or a "
        + "directory when directory is true) and records InspectStartup (Unknown 0, Clear 1, Unresolved 2). "
        + "An encode row reserves its reservation (settings merged over the defaults, camelCase) and records "
        + "pending.json as text. A decode row writes its text as pending.json and records whether "
        + "ReadReservation of its operation accepts it, and what it read. A transition row runs reserve, read, "
        + "finish and abandon steps and records whether each was accepted, InspectStartup after it and the "
        + "store's sorted entry names.";

    private static readonly string[] Sections = ["startup", "encode", "decode", "transitions"];
    private static readonly JsonSerializerOptions WebOptions = new(JsonSerializerDefaults.Web);
    private readonly string root = Path.Combine(Path.GetTempPath(), "OpenBlade.ReservationVectors", Guid.NewGuid().ToString("N"));

    public void Dispose()
    {
        if (Directory.Exists(root)) { Directory.Delete(root, recursive: true); }
    }

    [Fact]
    public void NativeFanStopReservationVectors_MatchManagedStore()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateNativeFanStopReservationVectors);
        string path = string.IsNullOrEmpty(output)
            ? Path.Combine(AppContext.BaseDirectory, NativeFanStopReservationVectors)
            : Path.Combine(output, NativeFanStopReservationVectors);
        JsonObject vectors = JsonNode.Parse(File.ReadAllText(path))!.AsObject();
        Assert.Equal(["comment", .. Sections], vectors.Select(member => member.Key).ToArray());
        if (!string.IsNullOrEmpty(output)) { vectors["comment"] = NativeFanStopReservationComment; }
        Assert.Equal(NativeFanStopReservationComment, (string)vectors["comment"]!);
        var failures = new List<string>();
        var names = new HashSet<string>();
        foreach (JsonNode? entry in vectors["startup"]!.AsArray())
        {
            JsonObject row = Named(entry, names);
            FanStopGuardianStore store = Store(row);
            foreach (JsonNode? item in row["entries"]?.AsArray() ?? [])
            {
                Directory.CreateDirectory(store.DirectoryPath);
                string target = Path.Combine(store.DirectoryPath, (string)item!["name"]!);
                if ((bool?)item["directory"] == true) { Directory.CreateDirectory(target); }
                else { File.WriteAllText(target, "{}"); }
            }

            Record(row, "disposition", (int)store.InspectStartup());
        }

        foreach (JsonNode? entry in vectors["encode"]!.AsArray())
        {
            JsonObject row = Named(entry, names);
            FanStopGuardianStore store = Store(row);
            store.Reserve(ReservationFrom(row["reservation"]!));
            Record(row, "text", File.ReadAllText(store.PendingPath, Encoding.UTF8));
        }

        foreach (JsonNode? entry in vectors["decode"]!.AsArray())
        {
            JsonObject row = Named(entry, names);
            FanStopGuardianStore store = Store(row);
            Directory.CreateDirectory(store.DirectoryPath);
            File.WriteAllText(store.PendingPath, (string)row["text"]!, new UTF8Encoding(false));
            JsonNode? read;
            try
            {
                read = Encoded(store.ReadReservation(Guid.Parse((string)row["operation"]!)));
            }
            catch (Exception exception) when (exception is IOException or InvalidDataException or JsonException or UnauthorizedAccessException)
            {
                read = null;
            }

            Record(row, "read", read);
        }

        foreach (JsonNode? entry in vectors["transitions"]!.AsArray())
        {
            JsonObject row = Named(entry, names);
            FanStopGuardianStore store = Store(row);
            var steps = new JsonArray();
            foreach (JsonNode? item in row["steps"]!.AsArray())
            {
                JsonObject step = item!.AsObject();
                Assert.Single(step);
                (string kind, JsonNode? value) = step.Single();
                bool accepted = true;
                try
                {
                    switch (kind)
                    {
                        case "reserve": store.Reserve(ReservationFrom(value!)); break;
                        case "read": _ = store.ReadReservation(Guid.Parse((string)value!)); break;
                        case "finish": store.Finish(Guid.Parse((string)value!)); break;
                        case "abandon": store.AbandonBeforeLaunch(Guid.Parse((string)value!)); break;
                        default: Assert.Fail($"{row["name"]}: unknown step {kind}"); break;
                    }
                }
                catch (Exception exception) when (exception is IOException or InvalidDataException or JsonException or UnauthorizedAccessException)
                {
                    accepted = false;
                }

                steps.Add(new JsonObject
                {
                    ["accepted"] = accepted,
                    ["disposition"] = (int)store.InspectStartup(),
                    ["entries"] = new JsonArray([.. Entries(store).Select(name => (JsonNode)name)]),
                });
            }

            Record(row, "expect", steps);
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

    // A path check that fails for the parent machine-data directory, the
    // store directory or a pending file, as the row names.
    private FanStopGuardianStore Store(JsonObject row)
    {
        string machineData = Path.Combine(root, ((string)row["name"]!).Replace('/', '_'));
        Directory.CreateDirectory(machineData);
        string? fail = (string?)row["failPath"];
        return new FanStopGuardianStore(machineData, (candidate, _) =>
        {
            string name = Path.GetFileName(candidate);
            if (fail == "parent" && candidate == Path.GetFullPath(machineData)
                || fail == "store" && name == "FanStopGuardian"
                || fail == "pending" && name == "pending.json")
            {
                throw new UnauthorizedAccessException("refused by the vector");
            }
        });
    }

    private static IEnumerable<string> Entries(FanStopGuardianStore store) => Directory.Exists(store.DirectoryPath)
        ? Directory.EnumerateFileSystemEntries(store.DirectoryPath).Select(Path.GetFileName).Order(StringComparer.Ordinal)!
        : [];

    private static FanStopGuardianReservation ReservationFrom(JsonNode node)
    {
        JsonObject value = node.AsObject();
        var reservation = new FanStopGuardianReservation(
            Guid.Parse((string)value["operationId"]!),
            (int)value["servicePid"]!,
            (long)value["serviceStartUtcTicks"]!);
        return value["settings"] is { } settings
            ? reservation with { Settings = JsonSerializer.Deserialize<FanStopSettings>(settings.ToJsonString(), WebOptions)! }
            : reservation;
    }

    private static JsonObject Encoded(FanStopGuardianReservation reservation) => new()
    {
        ["operationId"] = reservation.OperationId.ToString("D"),
        ["servicePid"] = reservation.ServicePid,
        ["serviceStartUtcTicks"] = reservation.ServiceStartUtcTicks,
        ["settings"] = JsonSerializer.SerializeToNode(reservation.Settings, WebOptions),
    };
}
