using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using OpenBlade.NativeCustody;

namespace OpenBlade.Deployment.Tests;

// Fan records on battery (source 1), under the battery selectors (3 and 6) and under Silent
// (5), in the existing v3 and v4 contracts. WindowsNativeFanHistory records
// fan-history-v3-battery-source.json and the Rust FanRecord replays it, so the two readers
// cannot drift. Regenerate with OPENBLADE_REGENERATE_NATIVE_FAN_HISTORY_BATTERY set to the
// output directory.
public sealed class NativeFanBatteryHistoryTests
{
    private const string VectorsFile = "fan-history-v3-battery-source.json";
    private const string RegenerateVariable = "OPENBLADE_REGENERATE_NATIVE_FAN_HISTORY_BATTERY";
    private static readonly string[] Sections = ["cases", "rejected"];

    private static JsonObject Fan(int mode, bool entry, int selector, int source)
    {
        int setters = entry ? 4 : 2;
        int ids = setters + 1 + (entry && selector is 2 or 5 ? 1 : 0);
        return new JsonObject
        {
            ["contract"] = WindowsNativeFanHistory.CoexistenceContract,
            ["requested"] = new JsonObject { ["settings"] = null, ["value"] = null },
            ["intent"] = new JsonObject { ["mode"] = mode, ["rpm"] = mode is 2 or 3 ? 5400 : 3700 },
            ["selector"] = selector,
            ["entry"] = entry,
            ["source"] = source,
            ["preflight"] = NativeFanCurveHistoryTests.Pairs(1, 2),
            ["ids"] = NativeFanCurveHistoryTests.Pairs(5, ids),
            ["cleanup"] = NativeFanCurveHistoryTests.Pairs(5 + 2 * ids, mode == 0 ? 0 : 5),
        };
    }

    // What an explicit persistent Automatic request writes: it names its value, which
    // a clear does not.
    private static JsonObject AutomaticRequest(int selector, int source)
    {
        var fan = Fan(mode: 0, entry: false, selector, source);
        fan["requested"]!["value"] = new JsonObject { ["lifetime"] = 1, ["value"] = 0 };
        return fan;
    }

    private static JsonObject Curve(bool entry, int selector, int source)
    {
        var fan = Fan(mode: 2, entry, selector, source);
        fan["contract"] = WindowsNativeFanHistory.CurveContract;
        fan["targets"] = new JsonArray(entry ? 5400 : 2300, entry ? 5400 : 3100);
        return fan;
    }

    private static JsonArray Cases()
    {
        var rows = new JsonArray();
        foreach (var (name, fan) in new (string, JsonObject)[]
        {
            ("Fixed entry under Battery Saver on battery", Fan(1, entry: true, 3, 1)),
            ("Maximum entry under Battery Balanced on battery", Fan(3, entry: true, 6, 1)),
            ("Fixed entry under Balanced on battery", Fan(1, entry: true, 0, 1)),
            ("Fixed targets under Battery Saver on battery", Fan(1, entry: false, 3, 1)),
            ("Fixed targets under Balanced on battery", Fan(1, entry: false, 0, 1)),
            ("Maximum targets under Performance on battery", Fan(3, entry: false, 2, 1)),
            ("return to Battery Saver on battery", Fan(0, entry: false, 3, 1)),
            ("return to Battery Balanced on battery", Fan(0, entry: false, 6, 1)),
            ("return to Balanced on battery", Fan(0, entry: false, 0, 1)),
            ("return to Battery Saver on unclassified power", Fan(0, entry: false, 3, 3)),
            ("return to Battery Balanced on unclassified power", Fan(0, entry: false, 6, 3)),
            ("Automatic request under Battery Saver on unclassified power", AutomaticRequest(3, 3)),
            ("Automatic request under Battery Balanced on unclassified power", AutomaticRequest(6, 3)),
            ("Fixed entry under Battery Saver on full power", Fan(1, entry: true, 3, 0)),
            ("Maximum targets under Battery Balanced on limited power", Fan(3, entry: false, 6, 2)),
            ("curve entry under Battery Saver on limited power", Curve(entry: true, 3, 2)),
            ("curve step under Battery Balanced on full power", Curve(entry: false, 6, 0)),
            ("Fixed entry under Silent on full power", Fan(1, entry: true, 5, 0)),
            ("Maximum entry under Silent on limited power", Fan(3, entry: true, 5, 2)),
            ("Fixed entry under Silent on unclassified power", Fan(1, entry: true, 5, 3)),
            ("Fixed targets under Silent on full power", Fan(1, entry: false, 5, 0)),
            ("Maximum targets under Silent on unclassified power", Fan(3, entry: false, 5, 3)),
            ("Fixed targets under Silent on battery", Fan(1, entry: false, 5, 1)),
            ("return to Silent on limited power", Fan(0, entry: false, 5, 2)),
            ("curve entry under Silent on full power", Curve(entry: true, 5, 0)),
            ("curve step under Silent on unclassified power", Curve(entry: false, 5, 3)),
        })
        {
            string canonical = NativeFanCurveHistoryTests.Canonical(fan);
            string intent = NativeCanonical.Digest(Encoding.UTF8.GetBytes(canonical));
            int setters = fan["entry"]!.GetValue<bool>() ? 4 : 2;
            var (owned, settled) = NativeFanCurveHistoryTests.Journal(canonical, intent, setters);
            if (fan["intent"]!["mode"]!.GetValue<int>() == 0)
            {
                // A return to Automatic owns nothing: its last acknowledgement precedes 50.
                owned = string.Concat(new[] { 0, 10, 11, 12, 13 }.Select(p => NativeFanCurveHistoryTests.Row(canonical, intent, p)));
                settled = owned + NativeFanCurveHistoryTests.Row(canonical, intent, 50);
            }
            rows.Add(new JsonObject
            {
                ["name"] = name,
                ["fan"] = fan,
                ["canonical"] = canonical,
                ["intent"] = intent,
                ["owned"] = owned,
                ["settled"] = settled,
            });
        }
        return rows;
    }

    private static JsonArray Rejected()
    {
        var rows = new JsonArray();
        void Add(string name, JsonObject fan) => rows.Add(new JsonObject { ["name"] = name, ["fan"] = fan });
        JsonObject Custom(int selector, int source)
        {
            var fan = Fan(0, entry: false, selector, source);
            fan["custom"] = new JsonArray(1, 1);
            fan["ids"] = NativeFanCurveHistoryTests.Pairs(5, 6);
            return fan;
        }
        Add("entry under Performance on battery", Fan(1, entry: true, 2, 1));
        Add("return to Performance on battery", Fan(0, entry: false, 2, 1));
        Add("return to Silent on battery", Fan(0, entry: false, 5, 1));
        Add("entry under Silent on battery", Fan(1, entry: true, 5, 1));
        Add("curve step under Silent on battery", Curve(entry: false, 5, 1));
        Add("return to Custom on battery", Custom(4, 1));
        Add("return to Battery Saver with Custom levels on battery", Custom(3, 1));
        Add("targets under an unknown selector on battery", Fan(1, entry: false, 1, 1));
        Add("targets under Custom on battery", Fan(1, entry: false, 4, 1));
        Add("entry under HyperBoost on battery", Fan(1, entry: true, 7, 1));
        Add("curve entry on battery", Curve(entry: true, 3, 1));
        Add("curve step under Balanced on battery", Curve(entry: false, 0, 1));
        Add("curve step under Performance on battery", Curve(entry: false, 2, 1));
        Add("entry under Battery Saver on unclassified power", Fan(1, entry: true, 3, 3));
        Add("targets under Battery Balanced on unclassified power", Fan(1, entry: false, 6, 3));
        Add("Maximum under Battery Balanced on unclassified power", Fan(3, entry: false, 6, 3));
        Add("curve step under Battery Saver on unclassified power", Curve(entry: false, 3, 3));
        var noIntermediate = Fan(1, entry: true, 5, 0);
        noIntermediate["ids"] = NativeFanCurveHistoryTests.Pairs(5, 5);
        Add("entry under Silent without its readback before the targets", noIntermediate);
        var levels = Fan(1, entry: false, 5, 0);
        levels["custom"] = new JsonArray(1, 1);
        levels["ids"] = NativeFanCurveHistoryTests.Pairs(5, 6);
        Add("targets under Silent with Custom levels", levels);
        Add("return to Battery Saver with Custom levels on unclassified power", Custom(3, 3));
        var entered = Fan(0, entry: false, 3, 3);
        entered["entry"] = true;
        entered["ids"] = NativeFanCurveHistoryTests.Pairs(5, 5);
        Add("return with an entry under Battery Saver on unclassified power", entered);
        var reserved = Fan(0, entry: false, 6, 3);
        reserved["cleanup"] = NativeFanCurveHistoryTests.Pairs(11, 5);
        Add("return with cleanup pairs under Battery Balanced on unclassified power", reserved);
        return rows;
    }

    [Fact]
    public void BatteryFanHistoryVectors_MatchThisReader()
    {
        string? output = Environment.GetEnvironmentVariable(RegenerateVariable);
        var sections = new JsonObject { ["cases"] = Cases(), ["rejected"] = Rejected() };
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
    public void BatteryFanRecordsKeepTheirProgressChainsAndRefusals()
    {
        using var v = JsonDocument.Parse(File.ReadAllBytes(Path.Combine(AppContext.BaseDirectory, VectorsFile)));
        foreach (var c in v.RootElement.GetProperty("cases").EnumerateArray())
        {
            var fan = c.GetProperty("fan");
            bool manual = fan.GetProperty("intent").GetProperty("mode").GetInt32() != 0;
            byte end = fan.GetProperty("entry").GetBoolean() ? (byte)17 : (byte)13;
            Assert.True(WindowsNativeFanHistory.ValidProgress(fan, end));
            Assert.False(WindowsNativeFanHistory.ValidProgress(fan, (byte)(end + 1)));
            Assert.Equal(manual, WindowsNativeFanHistory.Follows(fan, end, 30));
            Assert.Equal(!manual, WindowsNativeFanHistory.Follows(fan, end, 50));
            Assert.Equal(manual, WindowsNativeFanHistory.Follows(fan, 30, 51));
        }
        foreach (var rejected in v.RootElement.GetProperty("rejected").EnumerateArray())
        {
            Assert.Throws<IOException>(() => WindowsNativeFanHistory.Canonical(rejected.GetProperty("fan")));
        }
    }
}
