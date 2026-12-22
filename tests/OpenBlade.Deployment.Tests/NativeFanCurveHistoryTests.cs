using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

// The v4 fan history contract: a ManualCurve (mode 2) record with its per-channel targets.
// WindowsNativeFanHistory records fan-history-v4.json and the Rust FanRecord replays it, so
// the two readers cannot drift. The regression rows are the v1-v3 records already shared,
// whose canonical bytes and digests v4 must not change. Regenerate with
// OPENBLADE_REGENERATE_NATIVE_FAN_HISTORY_V4 set to the output directory.
public sealed class NativeFanCurveHistoryTests
{
    private const string VectorsFile = "fan-history-v4.json";
    private const string RegenerateVariable = "OPENBLADE_REGENERATE_NATIVE_FAN_HISTORY_V4";
    private const string Request = "aaaaaaaa-bbbb-cccc-dddd-000000000001";
    private const string Sid = "S-1-5-21-111-222-333-1002";
    private static readonly string Owner = new('7', 64);
    private static readonly string[] Sections = ["cases", "rejected", "regression"];

    private const string Curve =
        "{\"cpu\":[{\"speedRpm\":2000,\"temperatureCelsius\":40},{\"speedRpm\":2600,\"temperatureCelsius\":60},{\"speedRpm\":5400,\"temperatureCelsius\":90}],"
        + "\"gpu\":[{\"speedRpm\":2000,\"temperatureCelsius\":35},{\"speedRpm\":5400,\"temperatureCelsius\":80}],\"useHigherTemperatureForBoth\":false}";

    private static JsonObject Requested(bool explicitRequest) => explicitRequest
        ? JsonNode.Parse("{\"settings\":{\"fixedSpeedRpm\":3700,\"manualCurve\":" + Curve + ",\"mode\":2},\"value\":{\"lifetime\":1,\"value\":2}}")!.AsObject()
        : JsonNode.Parse("{\"settings\":null,\"value\":null}")!.AsObject();

    internal static JsonArray Pairs(int first, int count)
    {
        var pairs = new JsonArray();
        for (int i = 0; i < count; i++) { pairs.Add(new JsonArray(first + 2 * i, first + 2 * i + 1)); }
        return pairs;
    }

    // ids: setters + power reads + final read, Performance entry's intermediate read included.
    private static JsonObject Fan(bool entry, int selector, int source, int[] targets, bool explicitRequest = true)
    {
        int setters = entry ? 4 : 2;
        int ids = setters + 1 + (entry && selector == 2 ? 1 : 0);
        return new JsonObject
        {
            ["contract"] = WindowsNativeFanHistory.CurveContract,
            ["requested"] = Requested(explicitRequest),
            ["intent"] = new JsonObject { ["mode"] = 2, ["rpm"] = 5400 },
            ["selector"] = selector,
            ["entry"] = entry,
            ["source"] = source,
            ["preflight"] = Pairs(1, 2),
            ["ids"] = Pairs(5, ids),
            ["cleanup"] = Pairs(5 + 2 * ids, 5),
            ["targets"] = new JsonArray(targets[0], targets[1]),
        };
    }

    internal static string Canonical(JsonNode fan)
    {
        using var document = JsonDocument.Parse(fan.ToJsonString());
        return Encoding.UTF8.GetString(WindowsNativeFanHistory.Canonical(document.RootElement));
    }

    internal static string Row(string canonical, string intent, int progress) =>
        "{\"request\":\"" + Request + "\",\"owner\":\"" + Owner + "\",\"user_sid\":\"" + Sid
        + "\",\"caller_pid\":42,\"session\":7,\"requested\":null,\"destination\":0,\"intent\":\"" + intent
        + "\",\"progress\":" + progress + ",\"fan\":" + canonical + "}\n";

    // The owner's chain to 30 (mode-proven manual ownership), then its release to 50.
    internal static (string Owned, string Released) Journal(string canonical, string intent, int setters)
    {
        var owned = new StringBuilder(Row(canonical, intent, 0));
        for (int p = 10; p < 10 + setters * 2; p++) { owned.Append(Row(canonical, intent, p)); }
        owned.Append(Row(canonical, intent, 30));
        var released = new StringBuilder(owned.ToString());
        foreach (int p in new[] { 31, 40, 41, 42, 43, 50 }) { released.Append(Row(canonical, intent, p)); }
        return (owned.ToString(), released.ToString());
    }

    private static JsonArray Cases()
    {
        var rows = new JsonArray();
        foreach (var (name, fan) in new (string, JsonObject)[]
        {
            ("balanced entry at maximum", Fan(entry: true, selector: 0, source: 0, targets: [5400, 5400])),
            ("performance entry at maximum", Fan(entry: true, selector: 2, source: 0, targets: [5400, 5400])),
            ("step on full power", Fan(entry: false, selector: 0, source: 0, targets: [2300, 3100])),
            ("step on limited power", Fan(entry: false, selector: 2, source: 2, targets: [5400, 2000])),
            ("step on unclassified power", Fan(entry: false, selector: 0, source: 3, targets: [2000, 5400])),
            ("service step without a request", Fan(entry: false, selector: 0, source: 0, targets: [3700, 2600], explicitRequest: false)),
        })
        {
            string canonical = Canonical(fan);
            string intent = NativeCanonical.Digest(Encoding.UTF8.GetBytes(canonical));
            var (owned, released) = Journal(canonical, intent, fan["entry"]!.GetValue<bool>() ? 4 : 2);
            rows.Add(new JsonObject
            {
                ["name"] = name,
                ["fan"] = fan,
                ["canonical"] = canonical,
                ["intent"] = intent,
                ["owned"] = owned,
                ["released"] = released,
            });
        }
        return rows;
    }

    private static JsonArray Rejected()
    {
        JsonObject Step() => Fan(entry: false, selector: 0, source: 0, targets: [2300, 3100]);
        var rows = new JsonArray();
        void Add(string name, Action<JsonObject> change)
        {
            var fan = Step();
            change(fan);
            rows.Add(new JsonObject { ["name"] = name, ["fan"] = fan });
        }
        Add("v4 Fixed intent", f => f["intent"] = new JsonObject { ["mode"] = 1, ["rpm"] = 3700 });
        Add("v4 curve below maximum", f => f["intent"]!["rpm"] = 3000);
        Add("v4 without targets", f => f.Remove("targets"));
        Add("v4 null targets", f => f["targets"] = null);
        Add("v4 one target", f => f["targets"] = new JsonArray(3000));
        Add("v4 three targets", f => f["targets"] = new JsonArray(3000, 3000, 3000));
        Add("fan 1 above range", f => f["targets"] = new JsonArray(5500, 3000));
        Add("fan 2 below range", f => f["targets"] = new JsonArray(3000, 1900));
        Add("fan 1 off step", f => f["targets"] = new JsonArray(3050, 3000));
        Add("fan 2 off step", f => f["targets"] = new JsonArray(3000, 3010));
        Add("v4 under Custom", f => f["selector"] = 4);
        Add("v4 on battery", f => f["source"] = 1);
        Add("v4 with Custom levels", f => f["custom"] = new JsonArray(1, 1));
        Add("v4 requested Fixed", f => f["requested"]!["value"]!["value"] = 1);
        Add("v4 without cleanup", f => f["cleanup"] = new JsonArray());
        Add("v3 curve", f => f["contract"] = WindowsNativeFanHistory.CoexistenceContract);
        Add("v2 curve", f => f["contract"] = WindowsNativeFanHistory.Contract);
        Add("v3 Fixed with targets", f =>
        {
            f["contract"] = WindowsNativeFanHistory.CoexistenceContract;
            f["intent"] = new JsonObject { ["mode"] = 1, ["rpm"] = 3700 };
            f["requested"] = Requested(explicitRequest: false);
        });
        Add("unknown v5", f => f["contract"] = "service-fan-curve-v1/rz09-0581-fan-linked-v5");
        return rows;
    }

    // Every v1-v3 record the readers already share, with the canonical bytes and digest
    // this reader produces: v4 must leave them unchanged.
    private static JsonArray Regression()
    {
        var rows = new JsonArray();
        void Add(string name, JsonElement fan)
        {
            byte[] canonical = WindowsNativeFanHistory.Canonical(fan);
            rows.Add(new JsonObject
            {
                ["name"] = name,
                ["fan"] = JsonNode.Parse(fan.GetRawText()),
                ["canonical"] = Encoding.UTF8.GetString(canonical),
                ["intent"] = NativeCanonical.Digest(canonical),
            });
        }
        foreach (string file in new[] { "fan-history-v2.json", "fan-history-v3.json", "fan-history-v3-limited-source.json", "fan-history-v3-unclassified-source.json" })
        {
            using var v = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, file)));
            Add(file, v.RootElement.GetProperty("fan"));
        }
        using var destinations = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, "fan-history-v3-destination-return.json")));
        foreach (var c in destinations.RootElement.GetProperty("cases").EnumerateArray())
        {
            Add("fan-history-v3-destination-return.json " + c.GetProperty("name").GetString(), c.GetProperty("fan"));
        }
        return rows;
    }

    [Fact]
    public void FanHistoryV4Vectors_MatchThisReader()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateVariable);
        var sections = new JsonObject { ["cases"] = Cases(), ["rejected"] = Rejected(), ["regression"] = Regression() };
        if (!string.IsNullOrEmpty(output))
        {
            var text = new StringBuilder("{");
            text.AppendJoin(",", Sections.Select(s => "\n\"" + s + "\":[\n" + string.Join(",\n", sections[s]!.AsArray().Select(r => r!.ToJsonString())) + "\n]"));
            text.Append("\n}\n");
            File.WriteAllText(Path.Combine(output, VectorsFile), text.ToString(), new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
            return;
        }
        JsonObject recorded = JsonNode.Parse(File.ReadAllText(Path.Combine(AppContext.BaseDirectory, VectorsFile)))!.AsObject();
        Assert.Equal(Sections, recorded.Select(member => member.Key));
        foreach (string section in Sections)
        {
            Assert.True(JsonNode.DeepEquals(recorded[section], sections[section]), $"{section} no longer matches this reader.");
        }
    }

    [Fact]
    public void CurveRecordsHaveProgressChainsAndRefusalsWithoutChangingEarlierRecords()
    {
        using var v = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, VectorsFile)));
        foreach (var c in v.RootElement.GetProperty("cases").EnumerateArray())
        {
            var fan = c.GetProperty("fan");
            Assert.Equal(c.GetProperty("canonical").GetString(), Encoding.UTF8.GetString(WindowsNativeFanHistory.Canonical(fan)));
            int end = fan.GetProperty("entry").GetBoolean() ? 17 : 13;
            Assert.True(WindowsNativeFanHistory.ValidProgress(fan, (byte)end));
            Assert.False(WindowsNativeFanHistory.ValidProgress(fan, (byte)(end + 1)));
            Assert.True(WindowsNativeFanHistory.Follows(fan, (byte)end, 30));
            Assert.False(WindowsNativeFanHistory.Follows(fan, (byte)end, 50));
            // v4 keeps the observed-Automatic close and the owned release.
            Assert.True(WindowsNativeFanHistory.ValidProgress(fan, 51));
            Assert.True(WindowsNativeFanHistory.Follows(fan, 30, 51));
            Assert.True(WindowsNativeFanHistory.Follows(fan, 43, 50));
            Assert.True(WindowsNativeFanHistory.Coexists(fan.GetProperty("contract").GetString()));
        }
        foreach (var rejected in v.RootElement.GetProperty("rejected").EnumerateArray())
        {
            Assert.Throws<IOException>(() => WindowsNativeFanHistory.Canonical(rejected.GetProperty("fan")));
        }
        foreach (var row in v.RootElement.GetProperty("regression").EnumerateArray())
        {
            Assert.Equal(row.GetProperty("canonical").GetString(), Encoding.UTF8.GetString(WindowsNativeFanHistory.Canonical(row.GetProperty("fan"))));
        }
        Assert.False(WindowsNativeFanHistory.Coexists(WindowsNativeFanHistory.Contract));
        Assert.False(WindowsNativeFanHistory.Coexists(null));
    }
}
